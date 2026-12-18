//! 維護程序會用到的 Windows 資源與視窗操作。
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{
    ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, ReplaceFileW, FILE_ATTRIBUTE_REPARSE_POINT, MOVEFILE_DELAY_UNTIL_REBOOT,
};
use windows_sys::Win32::System::{
    Environment::ExpandEnvironmentStringsW,
    SystemInformation::GetSystemDirectoryW,
    Threading::{
        CreateMutexW, GetExitCodeProcess, OpenProcess, QueryFullProcessImageNameW, ReleaseMutex,
        WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
    },
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::{
    project_files::{publish_new, Binary},
    tsf::ffi::Raw,
    win32::{wide, wide_os},
};

pub(super) fn open_process(pid: u32, extra_access: u32) -> io::Result<OwnedHandle> {
    // SAFETY: 只以 PID 開啟不可繼承嘅程序控制代碼，失敗時唔接管空值。
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | extra_access, 0, pid) };
    if raw.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: 成功開啟嘅程序控制代碼只轉移一次，由 OwnedHandle 關閉。
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

pub(super) fn process_image(process: &OwnedHandle) -> Option<PathBuf> {
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    // SAFETY: 借用嘅程序控制代碼保持有效，路徑容量以 UTF-16 單元計算。
    let ok = unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
    };
    (ok != 0).then(|| PathBuf::from(OsString::from_wide(&path[..length as usize])))
}

pub(super) fn system_directory() -> Result<PathBuf, String> {
    let mut buffer = [0; 1024];
    // SAFETY: 提供可寫 UTF-16 陣列同實際單元數，按返回長度檢查容量。
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err("找不到 Windows 系統目錄".into());
    }
    Ok(PathBuf::from(OsString::from_wide(&buffer[..length])))
}

pub(super) fn error_dialog(message: &str) {
    message_dialog(message, 0x10); // MB_ICONERROR
}

pub(super) fn warning_dialog(message: &str) {
    message_dialog(message, 0x30); // MB_ICONWARNING
}

pub(super) fn info_dialog(message: &str) {
    message_dialog(message, 0x40); // MB_ICONINFORMATION
}

pub(super) fn confirm_dialog(message: &str) -> bool {
    show_message(ptr::null_mut(), message, 0x4 | 0x30 | 0x100) == 6
}

pub(super) fn show_message(owner: Raw, message: &str, flags: u32) -> i32 {
    super::dialogs::native::message(owner, message, flags)
}

fn message_dialog(message: &str, icon: u32) {
    show_message(ptr::null_mut(), message, icon);
}

pub(super) fn run_elevated(program: &Path, arguments: &str) -> Result<(), String> {
    let executable = wide_os(program.as_os_str());
    let verb = wide("runas");
    let arguments = wide(arguments);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verb.as_ptr(),
        lpFile: executable.as_ptr(),
        lpParameters: arguments.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    // SAFETY: SHELLEXECUTEINFO 已設定尺寸，所引用嘅字串保持至呼叫返回。
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let error = io::Error::last_os_error();
        return Err(if error.raw_os_error() == Some(ERROR_CANCELLED as i32) {
            "已取消管理員操作".into()
        } else {
            format!("無法啟動管理員操作（{error}）")
        });
    }
    if info.hProcess.is_null() {
        return Err("無法取得管理員程序的執行結果".into());
    }
    // SAFETY: 已檢查啟動成功同程序控制代碼非空，只接管一次。
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 0;
    // SAFETY: 等候期間保留子程序控制代碼。
    if unsafe { WaitForSingleObject(process.as_raw_handle(), u32::MAX) } != WAIT_OBJECT_0
        // SAFETY: 子程序控制代碼仍然開啟，結束碼槽可寫。
        || unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } == 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    if code == 0 {
        Ok(())
    } else {
        Err(format!("管理員操作未完成（結束碼 {code}）"))
    }
}

pub(super) fn expand_environment(path: &OsStr) -> io::Result<OsString> {
    let source = wide_os(path);
    // SAFETY: 輸入係 NUL 結尾字串，空輸出配零容量只查詢長度。
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), ptr::null_mut(), 0) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut target = vec![0; length as usize];
    // SAFETY: 第二次傳入實際 UTF-16 容量，返回後檢查長度。
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), target.as_mut_ptr(), length) };
    if length == 0 || length as usize > target.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&target[..length as usize - 1]))
}

pub(super) fn equal(left: &OsStr, right: &OsStr) -> bool {
    let left = wide_os(left);
    let right = wide_os(right);
    // SAFETY: 兩組 UTF-16 切片喺比較期間有效，長度同指標相符。
    unsafe { CompareStringOrdinal(left.as_ptr(), -1, right.as_ptr(), -1, 1) == CSTR_EQUAL }
}

pub(super) fn same_path(left: &Path, right: &Path) -> bool {
    equal(left.as_os_str(), right.as_os_str())
}

pub(super) struct Lock {
    handle: OwnedHandle,
}

impl Lock {
    pub(super) fn acquire(operation: &str) -> Result<Option<Self>, String> {
        Self::acquire_for(operation, 0)
    }

    pub(super) fn acquire_for(operation: &str, timeout_ms: u32) -> Result<Option<Self>, String> {
        let name = format!(
            r"Local\OxideIme.{operation}.{}",
            crate::broker::current_logon_sid()?
        );
        // SAFETY: 名稱以 NUL 結尾，建立結果經檢查先接管。
        let raw = unsafe { CreateMutexW(ptr::null(), 0, wide(&name).as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        // SAFETY: 成功建立嘅 mutex 控制代碼只轉移一次。
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        // SAFETY: 取得鎖期間 mutex 控制代碼保持有效。
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), timeout_ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(Self { handle })),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error().to_string()),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // SAFETY: 只由取得 mutex 嘅執行緒釋放該次擁有權。
        unsafe { ReleaseMutex(self.handle.as_raw_handle()) };
    }
}

pub(super) fn replace_setting(stage: &Path, destination: &Path) -> io::Result<()> {
    let replacement = wide_os(stage.as_os_str());
    let existing = wide_os(destination.as_os_str());
    // ReplaceFileW 保留既有設定檔的 ACL。新檔案從同一目錄發佈。
    // SAFETY: 路徑均以 NUL 結尾，選用嘅保留參數為空。
    if unsafe {
        ReplaceFileW(
            existing.as_ptr(),
            replacement.as_ptr(),
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
        )
    } != 0
    {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_FILE_NOT_FOUND as i32) {
        publish_new(stage, destination)
    } else {
        Err(error)
    }
}

pub(super) struct ManifestFile {
    path: PathBuf,
}

impl ManifestFile {
    pub(super) fn create() -> Result<Self, String> {
        // 管理員的暫存資源留在受保護的 Windows 安裝目錄。
        let path = std::env::current_exe()
            .map_err(|error| error.to_string())?
            .with_file_name(format!(".oxide-ime-events-{}.man", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|error| error.to_string())?;
        let manifest = Self { path };
        file.write_all(include_bytes!("../../assets/oxide-ime-events.man"))
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        Ok(manifest)
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for ManifestFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

pub(super) fn clean_binaries(root: &Path, current: &str) -> Result<bool, String> {
    clean_binary_group(root, current, |path| {
        let path = wide_os(path.as_os_str());
        // SAFETY: 來源路徑保持有效，空目的地配延後至重新開機嘅刪除旗標。
        if unsafe { MoveFileExW(path.as_ptr(), ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) } != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    })
}

fn clean_binary_group(
    root: &Path,
    current: &str,
    mut defer: impl FnMut(&Path) -> io::Result<()>,
) -> Result<bool, String> {
    let mut reboot = false;
    for entry in fs::read_dir(root.join("bin")).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let release = Binary::ALL
            .into_iter()
            .find_map(|binary| binary.release(&name));
        if release.is_none_or(|release| release == current) {
            continue;
        }
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.to_string()),
        };
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            continue;
        }
        match fs::remove_file(&path) {
            Ok(()) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => (),
        }
        defer(&path).map_err(|error| format!("無法清理舊版程式 {}（{error}）", path.display()))?;
        reboot = true;
    }
    Ok(reboot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn upgrade_removes_only_superseded_product_binaries() {
        let root = crate::tests::fixture_dir("upgrade-binaries");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        for file in [
            "oxide_ime_v1.0.dll",
            "oxide_ime_v1.0_x86.dll",
            "oxide_ime_broker_v1.0.exe",
            "OXIDE_IME_MAINTENANCE_V1.0.EXE",
            "oxide_ime_v1.1.dll",
            "oxide_ime_v01.0.dll",
            "oxide_ime_v1.0_x86.dll.bak",
            "unrelated_v1.0.dll",
        ] {
            fs::write(bin.join(file), b"fixture").unwrap();
        }
        assert!(!clean_binaries(&root, "v1.1").unwrap());
        let mut files = fs::read_dir(bin)
            .unwrap()
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        files.sort();
        assert_eq!(
            files,
            [
                "oxide_ime_v01.0.dll",
                "oxide_ime_v1.0_x86.dll.bak",
                "oxide_ime_v1.1.dll",
                "unrelated_v1.0.dll",
            ]
        );
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn only_a_locked_superseded_binary_is_scheduled_for_removal() {
        let root = crate::tests::fixture_dir("upgrade-locked-binary");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        let binary = bin.join("oxide_ime_v1.0.dll");
        let broker = bin.join("oxide_ime_broker_v1.0.exe");
        fs::write(&binary, b"fixture").unwrap();
        fs::write(&broker, b"fixture").unwrap();
        let locked = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&binary)
            .unwrap();
        let mut pending = Vec::new();
        assert!(clean_binary_group(&root, "v1.1", |path| {
            pending.push(path.to_path_buf());
            Ok(())
        })
        .unwrap());
        assert!(binary.is_file());
        assert!(!broker.exists());
        assert_eq!(pending, [binary]);
        drop(locked);
        crate::tests::remove_fixture(&root);
    }
}
