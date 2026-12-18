//! 管理已知的 TSF 登錄、安裝權限及事件供應者。
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_NO_MORE_FILES, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    Authorization::{
        BuildTrusteeWithNameW, BuildTrusteeWithSidW, ConvertStringSidToSidW, GetSecurityInfo,
        SetEntriesInAclW, SetSecurityInfo, EXPLICIT_ACCESS_W, SET_ACCESS, SE_FILE_OBJECT,
    },
    DACL_SECURITY_INFORMATION,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};
use windows_sys::Win32::System::{
    Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    },
    Threading::{
        OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    },
};

use super::{events, fonts, profile, setup, uninstall, windows, RELEASE};
use crate::broker;
use crate::project_files::{self, Binary};
use crate::tsf::registration::{InputLanguage, CLASS_KEY, SERVER_KEY, TIP_KEY};
use crate::win32::{
    hidden_command,
    registry::{Key, HKLM},
    wide, LocalMemory,
};

const RUN_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "OxideIme";
const VIEW_64: u32 = 0x0100;
const VIEW_32: u32 = 0x0200;
const QUERY: u32 = 0x0001;
const SET: u32 = 0x0002;

fn owned(bin: &Path, path: &Path, binary: Binary) -> bool {
    path.is_absolute()
        && std::path::absolute(path).is_ok_and(|path| {
            path.parent()
                .is_some_and(|parent| windows::same_path(parent, bin))
                && binary.matches(&path)
        })
}

fn ordinary(path: &Path, directory: bool) -> Result<(), String> {
    let metadata =
        fs::symlink_metadata(path).map_err(|error| format!("{}：{error}", path.display()))?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (directory && !metadata.is_dir())
        || (!directory && !metadata.is_file())
    {
        return Err(format!(
            "程式路徑含有重新解析點或類型不符。{}",
            path.display()
        ));
    }
    Ok(())
}

fn existing_key(view: u32, name: &str, access: u32) -> Result<Option<Key>, String> {
    Key::open_optional(HKLM, name, view | access)
        .map_err(|code| format!("無法開啟 Windows 登錄 {name}（{code}）"))
}

fn read(view: u32, path: &str, name: Option<&str>) -> Result<Option<OsString>, String> {
    let Some(key) = existing_key(view, path, QUERY)? else {
        return Ok(None);
    };
    key.string(name)
        .map_err(|code| format!("無法讀取 Windows 登錄 {path}（{code}）"))
        .map(|value| value.filter(|value| !value.is_empty()))
}

fn set(view: u32, path: &str, name: Option<&str>, value: &OsStr) -> Result<(), String> {
    existing_key(view, path, SET)?
        .ok_or_else(|| format!("找不到既有 Windows 登錄 {path}"))?
        .set_string(name, value)
        .map_err(|code| format!("無法寫入 Windows 登錄 {path}（{code}）"))
}

fn delete(view: u32, path: &str, name: &str) -> Result<(), String> {
    if let Some(key) = existing_key(view, path, SET)? {
        key.remove_value(name)
            .map_err(|code| format!("無法移除 Windows 登錄 {path}（{code}）"))?;
    }
    Ok(())
}

fn com_server(view: u32, dll: &Path) -> Result<(), String> {
    ordinary(dll, false)?;
    let system = windows::system_directory()?;
    let directory = if view == VIEW_32 {
        system
            .parent()
            .ok_or("找不到 Windows 目錄")?
            .join("SysWOW64")
    } else {
        system
    };
    let result = hidden_command(directory.join("regsvr32.exe"))
        .arg("/s")
        .arg(dll)
        .status()
        .map_err(|error| error.to_string())?;
    if result.success() {
        Ok(())
    } else {
        Err(format!(
            "無法更新 TSF 登錄（{}，{result}）。",
            dll.display()
        ))
    }
}

fn unregister_server(view: u32) -> Result<(), String> {
    let x86 = view == VIEW_32;
    // SAFETY: 已核對目標登錄檢視屬於本次安裝，函數自行管理 COM 工作階段。
    unsafe { profile::unregister_owned_view(x86) }.map_err(|hr| {
        let architecture = if x86 { "x86" } else { "x64" };
        format!("無法移除 {architecture} TSF 登錄（0x{:08X}）", hr as u32)
    })
}

fn grant_read(path: &Path, directory: bool, event_service: bool) -> Result<(), String> {
    let result = |error| format!("無法授予讀取權限 {}（{error}）", path.display());
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | WRITE_DAC)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(result)?;
    let metadata = file.metadata().map_err(result)?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || metadata.is_dir() != directory
    {
        return Err(format!(
            "無法變更重新解析點或類型不符路徑的權限。{}",
            path.display()
        ));
    }
    let handle = file.as_raw_handle();
    let mut old_acl = ptr::null_mut();
    let mut security = LocalMemory(ptr::null_mut());
    // SAFETY: 物件控制代碼喺查詢期間有效，描述配置由 LocalMemory 持有，ACL 借用該配置。
    win32_result(unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut old_acl,
            ptr::null_mut(),
            &mut security.0,
        )
    })
    .map_err(result)?;
    // 空指標表示無 DACL，已允許讀取。
    if old_acl.is_null() {
        return Ok(());
    }

    let mut sids = [LocalMemory(ptr::null_mut()), LocalMemory(ptr::null_mut())];
    let mut entries = [EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        grfAccessMode: SET_ACCESS,
        ..Default::default()
    }; 2];
    let entries = if event_service {
        &mut entries[..1]
    } else {
        for ((entry, sid), value) in entries
            .iter_mut()
            .zip(&mut sids)
            .zip(["S-1-15-2-1", "S-1-15-2-2"])
        {
            // SAFETY: SID 字串以 NUL 結尾，轉換成功後由 LocalMemory 接管。
            if unsafe { ConvertStringSidToSidW(wide(value).as_ptr(), &mut sid.0) } == 0 {
                return Err(result(io::Error::last_os_error()));
            }
            // SAFETY: ACL 建立期間保留 Trustee 所借用嘅 SID 配置。
            unsafe { BuildTrusteeWithSidW(&mut entry.Trustee, sid.0) };
        }
        &mut entries[..]
    };
    let service_name = wide(r"NT SERVICE\EventLog");
    if event_service {
        // SAFETY: 帳戶名稱以 NUL 結尾，儲存期間涵蓋 ACL 合併。
        unsafe { BuildTrusteeWithNameW(&mut entries[0].Trustee, service_name.as_ptr()) };
    }
    let mut new_acl = ptr::null_mut();
    // SAFETY: 權限陣列數目匹配，所有 Trustee 同原 ACL 保持至新 ACL 建立。
    win32_result(unsafe {
        SetEntriesInAclW(
            entries.len() as u32,
            entries.as_ptr(),
            old_acl,
            &mut new_acl,
        )
    })
    .map_err(result)?;
    let acl = LocalMemory(new_acl.cast());
    // SAFETY: 目標控制代碼及 ACL 有效至權限套用完畢。
    win32_result(unsafe {
        SetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl.0.cast(),
            ptr::null(),
        )
    })
    .map_err(result)
}

fn win32_result(status: u32) -> io::Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

fn stop_owned(bin: &Path) -> Result<(), String> {
    // 先停止可能啟動 Broker 的維護程序，再重新取得程序清單。
    stop_binary(bin, Binary::Maintenance)?;
    stop_binary(bin, Binary::Broker)
}

fn stop_binary(bin: &Path, binary: Binary) -> Result<(), String> {
    // SAFETY: 僅要求程序快照，成功先接管傳回值。
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(format!(
            "無法列出執行中的程序（{}）",
            io::Error::last_os_error()
        ));
    }
    // SAFETY: 已排除 INVALID_HANDLE_VALUE，快照擁有權只轉移一次。
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: entry 已設定 dwSize，快照仍然開啟。
    let mut found = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    let mut image = vec![0u16; 32_768];
    while found != 0 {
        let name = OsString::from_wide(
            entry
                .szExeFile
                .split(|unit| *unit == 0)
                .next()
                .unwrap_or(&[]),
        );
        if entry.th32ProcessID != std::process::id() && binary.matches(Path::new(&name)) {
            let mut owned_image = |handle| {
                let mut length = image.len() as u32;
                // SAFETY: image 容量以 UTF-16 單元傳入，程序保持開啟。
                let result = unsafe {
                    QueryFullProcessImageNameW(handle, 0, image.as_mut_ptr(), &mut length)
                };
                result != 0
                    && owned(
                        bin,
                        Path::new(&OsString::from_wide(&image[..length as usize])),
                        binary,
                    )
            };
            // SAFETY: 以快照 PID 查詢程序，失敗嘅空控制代碼唔會被接管。
            let raw = unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | SYNCHRONIZE,
                    0,
                    entry.th32ProcessID,
                )
            };
            if raw.is_null() {
                let error = io::Error::last_os_error();
                // SAFETY: 以同一 PID 取得程序控制代碼，成功後重新核對映像。
                let query = unsafe {
                    OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID)
                };
                if !query.is_null() {
                    // SAFETY: 已排除空值，控制代碼只由此 OwnedHandle 關閉。
                    let process = unsafe { OwnedHandle::from_raw_handle(query) };
                    if owned_image(process.as_raw_handle()) {
                        return Err(format!("未能停止 Oxide IME 程序（{error}）"));
                    }
                }
            } else {
                // SAFETY: 已確認程序控制代碼非空，原始值唔再另行關閉。
                let process = unsafe { OwnedHandle::from_raw_handle(raw) };
                let handle = process.as_raw_handle();
                if owned_image(handle) {
                    stop_process(handle)?;
                }
            }
        }
        // SAFETY: 沿用有效快照及已設定大小嘅 entry。
        found = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
        Ok(())
    } else {
        Err(format!("未能完成程序清單（{error}）"))
    }
}

fn stop_process(process: std::os::windows::io::RawHandle) -> Result<(), String> {
    // SAFETY: 目標程序身分已核對，持有控制代碼至停止要求返回。
    if unsafe { TerminateProcess(process, 0) } == 0 {
        let error = io::Error::last_os_error();
        // SAFETY: 等候期間程序控制代碼仍由呼叫端持有。
        if unsafe { WaitForSingleObject(process, 0) } == WAIT_OBJECT_0 {
            return Ok(());
        }
        return Err(format!("未能停止 Oxide IME 程序（{error}）"));
    }
    // SAFETY: 等候期間保留程序控制代碼，唔會按 PID 重新開啟。
    match unsafe { WaitForSingleObject(process, 4_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err("Oxide IME 程序未能在限時內停止".into()),
        _ => Err(format!(
            "未能確認 Oxide IME 程序已停止（{}）",
            io::Error::last_os_error()
        )),
    }
}

fn run_path(value: &str) -> Option<&Path> {
    Some(Path::new(
        value.strip_prefix('"')?.strip_suffix("\" --session")?,
    ))
}

fn active_install_root() -> Result<PathBuf, String> {
    if !cfg!(target_arch = "x86_64") || !broker::is_elevated()? {
        return Err("安裝準備需要 x64 管理員維護程式".into());
    }
    if !project_files::installation_in_progress()? {
        return Err("找不到正在執行的 Oxide IME 安裝程式".into());
    }
    project_files::install_root()
}

pub(super) fn prepare_install() -> Result<(), String> {
    let root = active_install_root()?;
    let bin = root.join("bin");
    if setup::plain(&root, true)? && setup::plain(&bin, true)? {
        Existing::read(&bin, true)?;
        stop_owned(&bin)?;
    }
    setup::prepare_folders(&root)
}

// 不接受外部傳入的資料或程式路徑。只在已安裝 1.x 或 2.x 時處理。
pub(super) fn cleanup_legacy_data() -> Result<(), String> {
    const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\{4F7BC212-59FE-424E-80CF-B13713B28EDA}_is1";
    let root = active_install_root()?;
    let version = read(VIEW_64, UNINSTALL, Some("DisplayVersion"))?;
    let Some(release) = version.as_deref().and_then(OsStr::to_str) else {
        return Err("無法確認需要額外清理的舊版安裝。".into());
    };
    let bin = root.join("bin");
    let maintenance = Binary::Maintenance.path(&bin, release);
    if !(release.starts_with("v1.") || release.starts_with("v2."))
        || !owned(&bin, &maintenance, Binary::Maintenance)
    {
        return Err("只可清理 Oxide IME 3.0 之前的資料。".into());
    }
    ordinary(&root, true)?;
    ordinary(&bin, true)?;
    ordinary(&maintenance, false)?;
    Existing::read(&bin, true)?;
    stop_owned(&bin)?;
    // 舊版即使移除字體失敗也會清除收據。先核實並清理，失敗便保留收據供重試。
    let early = matches!(release, "v1.0" | "v1.1");
    if !early {
        fonts::remove_owned()?;
    }
    uninstall::legacy_user_data(&root)?;
    // 最早兩版的卸載工具只處理系統登錄，舊版自動啟動核准及使用者 TSF 快取亦須清理。
    if early {
        uninstall::current_user(&root, false, true, |value| {
            value
                .to_str()
                .and_then(run_path)
                .is_some_and(|path| owned(&bin, path, Binary::Maintenance))
        })?;
    }
    Ok(())
}

struct Existing {
    dll64: Option<PathBuf>,
    dll32: Option<PathBuf>,
    profiles: Vec<(InputLanguage, Option<OsString>)>,
    resource: Option<PathBuf>,
}

impl Existing {
    fn read(bin: &Path, installed: bool) -> Result<Self, String> {
        let server = |view, binary| -> Result<_, String> {
            let value = read(view, SERVER_KEY, None)?.map(PathBuf::from);
            if value.as_ref().is_some_and(|path| !owned(bin, path, binary)) {
                return Err("Windows 正登記另一套 Oxide IME。請先在該安裝解除登錄。".into());
            }
            Ok(value)
        };
        let dll64 = server(VIEW_64, Binary::Dll64)?;
        let dll32 = server(VIEW_32, Binary::Dll32)?;
        let run = if installed {
            read(VIEW_64, RUN_KEY, Some(RUN_NAME))?
        } else {
            None
        };
        if let Some(run) = &run {
            if !run
                .to_str()
                .and_then(run_path)
                .is_some_and(|path| owned(bin, path, Binary::Maintenance))
            {
                return Err("同名登入啟動項目由其他目錄持有。".into());
            }
        }

        let resource = events::resource_path()
            .map_err(|error| format!("無法讀取 Oxide IME 事件供應者（{error}）"))?;
        if resource
            .as_ref()
            .is_some_and(|path| !owned(bin, path, Binary::Maintenance))
        {
            return Err("Oxide IME 事件通道由另一個安裝登記。".into());
        }
        let mut profiles = Vec::new();
        if dll64.is_some() {
            for language in InputLanguage::ALL {
                if let Some(key) = existing_key(VIEW_64, &language.profile_key(), QUERY)? {
                    let icon = key
                        .string(Some("IconFile"))
                        .map_err(|code| format!("無法讀取 Windows 輸入法圖示（{code}）"))?;
                    profiles.push((language, icon));
                }
            }
        }
        Ok(Self {
            dll64,
            dll32,
            profiles,
            resource,
        })
    }
}

#[derive(Default)]
struct Changes {
    dll64: bool,
    dll32: bool,
    events: bool,
    added_profiles: Vec<InputLanguage>,
}

fn profile_error(hr: i32) -> String {
    format!("無法更新 Windows 輸入法設定檔（0x{:08X}）", hr as u32)
}

impl Changes {
    fn restore(&self, old: &Existing, manifest: &Path) -> Vec<String> {
        let restore = |view, previous: Option<&Path>| {
            if let Some(path) = previous {
                set(view, SERVER_KEY, None, path.as_os_str())
            } else {
                unregister_server(view)
            }
        };
        let mut errors = Vec::new();
        let mut attempt = |result: Result<(), String>| {
            if let Err(error) = result {
                errors.push(error);
            }
        };
        if self.events {
            if let Some(resource) = &old.resource {
                attempt(events::install_manifest(manifest, resource));
            } else {
                attempt(events::remove_manifest(manifest));
            }
        }
        if self.dll32 {
            attempt(restore(VIEW_32, old.dll32.as_deref()));
        }
        if self.dll64 {
            attempt(restore(VIEW_64, old.dll64.as_deref()));
            if old.dll64.is_some() {
                for &language in self.added_profiles.iter().rev() {
                    attempt(profile::unregister_language(language).map_err(profile_error));
                }
                for (language, icon) in &old.profiles {
                    let key = language.profile_key();
                    attempt(match icon {
                        Some(icon) => set(VIEW_64, &key, Some("IconFile"), icon),
                        None => delete(VIEW_64, &key, "IconFile"),
                    });
                }
            }
        }
        errors
    }
}

fn register(
    bin: &Path,
    exe: &Path,
    installed: bool,
    manifest: &Path,
    old: &Existing,
) -> Result<(), String> {
    let dll64 = Binary::Dll64.path(bin, RELEASE);
    let dll32 = Binary::Dll32.path(bin, RELEASE);
    ordinary(&dll64, false)?;
    ordinary(&dll32, false)?;
    if installed {
        grant_read(bin, true, false)?;
    } else {
        grant_read(exe, false, true)?;
    }
    grant_read(&dll64, false, false)?;
    grant_read(&dll32, false, false)?;

    let mut changes = Changes::default();
    let result = (|| {
        if old.dll64.is_some() {
            changes.dll64 = true;
            set(VIEW_64, SERVER_KEY, None, dll64.as_os_str())?;
            for new in InputLanguage::ALL {
                if old.profiles.iter().any(|(existing, _)| *existing == new) {
                    set(
                        VIEW_64,
                        &new.profile_key(),
                        Some("IconFile"),
                        dll64.as_os_str(),
                    )?;
                } else {
                    profile::register_language(new, dll64.as_os_str()).map_err(profile_error)?;
                    changes.added_profiles.push(new);
                }
            }
        } else {
            com_server(VIEW_64, &dll64)?;
            changes.dll64 = true;
        }
        if old.dll32.is_some() {
            changes.dll32 = true;
            set(VIEW_32, SERVER_KEY, None, dll32.as_os_str())?;
        } else {
            com_server(VIEW_32, &dll32)?;
            changes.dll32 = true;
        }
        changes.events = true;
        events::install_manifest(manifest, exe)?;
        if installed {
            if !events::detailed_enabled().unwrap_or(false) {
                events::enable_detailed()
                    .map_err(|error| format!("無法開啟 Oxide IME 詳細事件通道（{error}）"))?;
            }
            let mut command = OsString::from("\"");
            command.push(exe);
            command.push("\" --session");
            set(VIEW_64, RUN_KEY, Some(RUN_NAME), &command)?;
        }
        Ok(())
    })();
    result.map_err(|failure| {
        let rollback = changes.restore(old, manifest);
        if rollback.is_empty() {
            failure
        } else {
            format!("{failure} 回復登錄失敗。{}", rollback.join("。"))
        }
    })
}

pub(super) fn install(root: &Path, sources: Option<(&Path, &str)>) -> Result<(), String> {
    let (exe, bin, installed) = maintenance_paths(root)?;
    let old = Existing::read(&bin, installed)?;
    let manifest = windows::ManifestFile::create()?;
    let commit = || register(&bin, &exe, installed, manifest.path(), &old);
    if let Some((source, hash)) = sources {
        if !installed {
            return Err("只有正式安裝可發佈共用重建來源".into());
        }
        setup::with_templates(root, source, hash, commit)?;
    } else {
        commit()?;
    }
    if installed {
        match windows::clean_binaries(root, RELEASE) {
            Ok(true) => println!("OXIDE_IME_RESTART_REQUIRED"),
            Ok(false) => (),
            Err(error) => eprintln!("已提交新版本，無法清理部分舊版程式。{error}"),
        }
    }
    Ok(())
}

fn maintenance_paths(root: &Path) -> Result<(PathBuf, PathBuf, bool), String> {
    if !broker::is_elevated()? {
        return Err("這項操作需要管理員權限".into());
    }
    if !cfg!(target_arch = "x86_64") {
        return Err("輸入法登錄管理需要 x64 維護程式".into());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let installed = project_files::installed(root);
    if installed && !windows::same_path(root, &project_files::install_root()?) {
        return Err("找不到受保護的 Oxide IME 安裝目錄。".into());
    }
    let bin = project_files::binaries(root);
    ordinary(root, true)?;
    ordinary(&bin, true)?;
    ordinary(&exe, false)?;
    if !owned(&bin, &exe, Binary::Maintenance) {
        return Err("維護程式不在本安裝的程式目錄。".into());
    }

    Ok((exe, bin, installed))
}

pub(super) fn install_font(root: &Path, source: &Path, hash: &str) -> Result<(), String> {
    if !maintenance_paths(root)?.2 || !project_files::installation_in_progress()? {
        return Err("選用字體須由正式安裝程式安裝。".into());
    }
    fonts::install(source, hash)
}

pub(super) fn uninstall(root: &Path, delete_data: bool, remove_fonts: bool) -> Result<(), String> {
    let (_, bin, installed) = maintenance_paths(root)?;
    let mut errors = uninstall::Errors::default();
    if !installed {
        let old = Existing::read(&bin, false)?;
        for (view, server) in [(VIEW_32, old.dll32), (VIEW_64, old.dll64)] {
            if server.is_some() {
                errors.record(unregister_server(view));
            }
        }
        errors.record(stop_owned(&bin));
        if old.resource.is_some() {
            errors.record(remove_event_manifest());
        }
        return errors.finish();
    }
    let ours = |value: &OsStr| {
        value
            .to_str()
            .and_then(run_path)
            .is_some_and(|path| owned(&bin, path, Binary::Maintenance))
    };
    // 安裝閘門維持到卸載結束，先停止寫入資料的背景程序。
    for binary in [Binary::Maintenance, Binary::Broker] {
        errors.record(stop_binary(&bin, binary));
    }
    let owned_views = [(VIEW_64, Binary::Dll64), (VIEW_32, Binary::Dll32)].map(|(view, binary)| {
        match read(view, SERVER_KEY, None) {
            Ok(None) => true,
            Ok(Some(value)) if owned(&bin, Path::new(&value), binary) => true,
            Ok(Some(_)) => {
                errors.record(Err(format!(
                    "已保留由另一套 Oxide IME 使用的 COM 登錄（{view:#06x}）。"
                )));
                false
            }
            Err(error) => {
                errors.record(Err(error));
                false
            }
        }
    });
    let clean_tsf = owned_views == [true; 2];
    errors.record(uninstall::current_user(root, delete_data, clean_tsf, ours));
    for (view, key, cleanup) in [
        (VIEW_32, CLASS_KEY, owned_views[1]),
        (VIEW_64, TIP_KEY, clean_tsf),
    ] {
        if cleanup {
            errors.record(existing_key(view, key, QUERY).and_then(|entry| {
                if entry.is_some() {
                    unregister_server(view)
                } else {
                    Ok(())
                }
            }));
        }
    }
    if remove_fonts {
        errors.record(fonts::remove_owned());
    }
    uninstall::machine(&mut errors, owned_views, ours);
    match events::resource_path() {
        Ok(Some(path)) if !owned(&bin, &path, Binary::Maintenance) => {
            errors.record(Err("已保留由另一套 Oxide IME 使用的事件通道。".into()));
        }
        Ok(resource) => {
            if resource.is_some() {
                errors.record(remove_event_manifest());
            }
            uninstall::event_registrations(&mut errors);
        }
        Err(error) => {
            errors.record(Err(format!("未能查詢 Oxide IME 事件供應者（{error}）")));
            errors.record(remove_event_manifest());
            uninstall::event_registrations(&mut errors);
        }
    }
    errors.record(setup::unregister_templates(root));
    errors.finish()
}

fn remove_event_manifest() -> Result<(), String> {
    windows::ManifestFile::create().and_then(|manifest| events::remove_manifest(manifest.path()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ownership_checks_location_architecture_and_version() {
        let bin = Path::new(r"C:\Program Files\OxideIME\bin");
        assert!(owned(
            bin,
            Path::new(r"c:\PROGRAM FILES\OxideIME\BIN\oxide_ime_V3.0.dll"),
            Binary::Dll64
        ));
        assert!(!owned(
            bin,
            Path::new(r"C:\Program Files\OxideIME\bin\oxide_ime_v3.0_x86.dll"),
            Binary::Dll64
        ));
        assert!(!owned(
            bin,
            Path::new(r"C:\Program Files\OxideIME\bin\..\oxide_ime_v3.0.dll"),
            Binary::Dll64
        ));
        assert!(!owned(bin, Path::new(r"oxide_ime_v3.0.dll"), Binary::Dll64));
        assert!(run_path(
            r#""C:\Program Files\OxideIME\bin\oxide_ime_maintenance_v3.0.exe" --session"#
        )
        .is_some());
        assert!(run_path(
            r#""C:\Program Files\OxideIME\bin\oxide_ime_maintenance_v3.0.exe" --session --other"#
        )
        .is_none());
    }
}
