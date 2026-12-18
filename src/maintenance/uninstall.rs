//! 解除安裝只處理 Oxide IME 專屬登錄及經同意的資料項目。
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::ERROR_UNSUPPORTED_TYPE;
use windows_sys::Win32::Security::{
    ImpersonateLoggedOnUser, RevertToSelf, TOKEN_DUPLICATE, TOKEN_IMPERSONATE, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ,
    FILE_SHARE_WRITE,
};
use windows_sys::Win32::System::Registry::{
    KEY_ENUMERATE_SUB_KEYS, KEY_QUERY_VALUE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
    KEY_WOW64_64KEY,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

use super::data;
use crate::project_files::{self, DATA_KEY};
use crate::tsf::ffi::Raw;
use crate::tsf::registration::{CLASS_KEY, CLSID_TEXT, PROFILE_TEXT, TIP_KEY, USER_LANGUAGES};
use crate::win32::registry::{Key, HKLM};

const VIEWS: [u32; 2] = [KEY_WOW64_64KEY, KEY_WOW64_32KEY];
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "OxideIme";
const STARTUP_APPROVALS: [&str; 2] = [
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32",
];
const EVENTS: [&str; 3] = [
    r"Software\Microsoft\Windows\CurrentVersion\WINEVT\Publishers\{9D7644E6-4F13-49A1-91CF-2F64C80C24B7}",
    r"Software\Microsoft\Windows\CurrentVersion\WINEVT\Channels\OxideIme/Operational",
    r"Software\Microsoft\Windows\CurrentVersion\WINEVT\Channels\OxideIme/Diagnostic",
];
const USER_PROFILE_FLAGS: &str = r"Control Panel\International\User Profile System Backup";
const CTF_CACHES: [&str; 3] = [
    r"Software\Microsoft\CTF\Assemblies",
    r"Software\Microsoft\CTF\InputSession",
    r"Software\Microsoft\CTF\SortOrder\AssemblyItem",
];
const USER_DATA: [&str; 5] = [".initialized", "assets", "dictionaries", "setting", "logs"];

#[derive(Default)]
pub(super) struct Errors(Vec<String>);

impl Errors {
    pub(super) fn record(&mut self, result: Result<(), String>) {
        if let Err(message) = result {
            self.0.push(message);
        }
    }

    pub(super) fn finish(self) -> Result<(), String> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(self.0.join("\n"))
        }
    }

    fn registry<T>(&mut self, path: &str, result: Result<T, i32>) -> Option<T> {
        match result {
            Ok(value) => Some(value),
            Err(code) => {
                self.0.push(format!(
                    "未能清理登錄 {path}（{}）",
                    io::Error::from_raw_os_error(code)
                ));
                None
            }
        }
    }
}

struct Impersonation(OwnedHandle);

impl Impersonation {
    fn desktop_user() -> Result<Self, String> {
        let mut pid = 0;
        // SAFETY: HWND 只用作查詢，PID 指向本地 DWORD。
        unsafe { GetWindowThreadProcessId(GetShellWindow(), &mut pid) };
        if pid == 0 {
            return Err("找不到桌面登入帳戶，未能清理該帳戶的登錄或資料。".into());
        }
        // SAFETY: 以剛取得嘅 PID 開啟程序，檢查返回值後先接管。
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        let error = || format!("未能使用桌面登入帳戶（{}）", io::Error::last_os_error());
        if process.is_null() {
            return Err(error());
        }
        // SAFETY: 已排除空值，程序控制代碼只由 OwnedHandle 關閉。
        let process = unsafe { OwnedHandle::from_raw_handle(process) };
        let mut token = ptr::null_mut();
        // SAFETY: 程序仍開啟，token 輸出槽可寫。
        if unsafe {
            OpenProcessToken(
                process.as_raw_handle(),
                TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_IMPERSONATE,
                &mut token,
            )
        } == 0
        {
            return Err(error());
        }
        // SAFETY: 成功取得嘅權杖控制代碼未有其他擁有者。
        let token = unsafe { OwnedHandle::from_raw_handle(token) };
        // SAFETY: 權杖喺模擬期間保持有效，由本執行緒還原身分。
        if unsafe { ImpersonateLoggedOnUser(token.as_raw_handle()) } == 0 {
            return Err(error());
        }
        Ok(Self(token))
    }
}

impl Drop for Impersonation {
    fn drop(&mut self) {
        // SAFETY: 同一執行緒配對還原先前成功嘅身分模擬。
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
    }
}

pub(super) fn legacy_user_data(install: &Path) -> Result<(), String> {
    let desktop = Impersonation::desktop_user()?;
    let user =
        Key::current_user(KEY_READ).map_err(|code| format!("無法開啟桌面帳戶的登錄（{code}）"))?;
    let directory = data_directory(user.parent(), desktop.0.as_raw_handle())?;
    // 清理失敗時保留 DataDirectory，重試仍可找到原本的自訂目錄。
    remove_data(install, &directory)
}

pub(super) fn current_user(
    install: &Path,
    delete_data: bool,
    clean_tsf: bool,
    owns_run: impl Fn(&OsStr) -> bool,
) -> Result<(), String> {
    let desktop = Impersonation::desktop_user()?;
    // HKCU 是程序級快取，必須透過明確的使用者控制代碼存取。
    let user =
        Key::current_user(KEY_READ).map_err(|code| format!("無法開啟桌面帳戶的登錄（{code}）"))?;
    let mut errors = Errors::default();
    if delete_data {
        let result = data_directory(user.parent(), desktop.0.as_raw_handle())
            .and_then(|directory| remove_data(install, &directory));
        errors.record(result);
    }
    cleanup_startup(user.parent(), &owns_run, &mut errors);
    for view in VIEWS {
        remove_tree(user.parent(), DATA_KEY, view, &mut errors);
        if clean_tsf {
            for path in [CLASS_KEY, TIP_KEY] {
                remove_tree(user.parent(), path, view, &mut errors);
            }
            for path in [USER_LANGUAGES, USER_PROFILE_FLAGS] {
                cleanup_references(user.parent(), view, path, 1, &mut errors);
            }
            for path in CTF_CACHES {
                cleanup_references(user.parent(), view, path, 4, &mut errors);
            }
        }
    }
    errors.finish()
}

fn data_directory(
    parent: crate::win32::registry::Parent<'_>,
    token: Raw,
) -> Result<PathBuf, String> {
    let read_error = |code| format!("無法讀取 DataDirectory（{code}）");
    for view in VIEWS {
        let key =
            Key::open_optional(parent, DATA_KEY, view | KEY_QUERY_VALUE).map_err(read_error)?;
        if let Some(key) = key {
            if let Some(value) = key.string(Some("DataDirectory")).map_err(read_error)? {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    return Err("DataDirectory 並非有效的完整路徑。".into());
                }
                return Ok(path);
            }
        }
    }
    project_files::user_root_for(token)
}

fn remove_data(install: &Path, directory: &Path) -> Result<(), String> {
    let io_error = |error| format!("未能清理使用者資料 {}（{error}）", directory.display());
    let directory = std::path::absolute(directory).map_err(io_error)?;
    // 先鎖定原路徑的各層，再確認範圍。任何一層為 junction 都跳過資料清理。
    let mut ancestors: Vec<_> = directory.ancestors().collect();
    ancestors.reverse();
    let mut guards = Vec::new();
    for ancestor in ancestors {
        match hold_directory(ancestor) {
            Ok(handle) => guards.push(handle),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(io_error(error)),
        }
    }
    data::validate_directory(install, &directory)?;
    let mut errors = Errors::default();
    for name in USER_DATA {
        let target = directory.join(name);
        errors.record(
            remove_managed_item(&target)
                .map_err(|error| format!("未能移除使用者資料 {name}（{error}）")),
        );
    }
    // 仍在卸載範圍的目錄鎖內驗證。自訂目錄可以保留其他檔案。
    for name in USER_DATA {
        match fs::symlink_metadata(directory.join(name)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => errors.record(Err(io_error(error))),
            Ok(_) => errors.record(Err(format!("使用者資料 {name} 仍未清除。"))),
        }
    }
    drop(guards.pop());
    // RemoveDirectory 本身會檢查有沒有其他檔案。根目錄若是磁碟機根則保留。
    if directory.parent().is_some() {
        match fs::remove_dir(&directory) {
            Ok(()) => (),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
                ) => {}
            Err(error) => errors.record(Err(io_error(error))),
        }
    }
    errors.finish()
}

fn hold_directory(directory: &Path) -> io::Result<File> {
    let item = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(directory)?;
    let metadata = item.metadata()?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "資料路徑已變更",
        ));
    }
    Ok(item)
}

fn remove_managed_item(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let attributes = metadata.file_attributes();
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 {
        fs::remove_file(path)
    } else if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        fs::remove_dir(path)
    } else {
        fs::remove_dir_all(path)
    }
}

pub(super) fn machine(
    errors: &mut Errors,
    owned_views: [bool; 2],
    owns_run: impl Fn(&OsStr) -> bool,
) {
    cleanup_startup(HKLM, &owns_run, errors);
    for (view, owned) in VIEWS.into_iter().zip(owned_views) {
        remove_tree(HKLM, DATA_KEY, view, errors);
        if owned {
            remove_tree(HKLM, CLASS_KEY, view, errors);
        }
        if owned_views == [true; 2] {
            remove_tree(HKLM, TIP_KEY, view, errors);
        }
    }
}

pub(super) fn event_registrations(errors: &mut Errors) {
    for view in VIEWS {
        for path in EVENTS {
            remove_tree(HKLM, path, view, errors);
        }
    }
}

fn remove_tree(
    parent: crate::win32::registry::Parent<'_>,
    path: &str,
    view: u32,
    errors: &mut Errors,
) {
    errors.registry(path, Key::remove_tree(parent, path, view));
}

fn cleanup_startup(
    parent: crate::win32::registry::Parent<'_>,
    owns_run: &impl Fn(&OsStr) -> bool,
    errors: &mut Errors,
) {
    // StartupApproved 可能共用登錄檢視，須先確認兩邊的同名指令歸屬。
    let mut foreign = false;
    for view in VIEWS {
        match open(parent, RUN, view | KEY_QUERY_VALUE, errors) {
            Some(Some(run)) => match errors.registry(RUN, run.string(Some(RUN_NAME))) {
                Some(Some(value)) if owns_run(&value) => {
                    remove_value(parent, RUN, view, RUN_NAME, errors);
                }
                Some(None) => (),
                _ => foreign = true,
            },
            Some(None) => (),
            None => foreign = true,
        }
    }
    if !foreign {
        for view in VIEWS {
            for path in STARTUP_APPROVALS {
                remove_value(parent, path, view, RUN_NAME, errors);
            }
        }
    }
}

fn open(
    parent: crate::win32::registry::Parent<'_>,
    path: &str,
    access: u32,
    errors: &mut Errors,
) -> Option<Option<Key>> {
    errors.registry(path, Key::open_optional(parent, path, access))
}

fn remove_value(
    parent: crate::win32::registry::Parent<'_>,
    path: &str,
    view: u32,
    name: &str,
    errors: &mut Errors,
) {
    if let Some(Some(key)) = open(parent, path, view | KEY_SET_VALUE, errors) {
        errors.registry(&format!(r"{path}\{name}"), key.remove_value(name));
    }
}

fn read_string(
    key: &Key,
    path: &str,
    name: &str,
    errors: &mut Errors,
) -> Option<Option<std::ffi::OsString>> {
    let result = key.string(Some(name));
    if result == Err(ERROR_UNSUPPORTED_TYPE as i32) {
        return Some(None);
    }
    errors.registry(path, result)
}

fn owned_id(value: &str) -> bool {
    value.eq_ignore_ascii_case(CLSID_TEXT) || value.eq_ignore_ascii_case(PROFILE_TEXT)
}

fn owned_tip(value: &str) -> bool {
    value.split_once(':').is_some_and(|(lang, tip)| {
        let lang = lang.strip_prefix("0x").unwrap_or(lang);
        lang.len() == 4
            && lang.bytes().all(|c| c.is_ascii_hexdigit())
            && tip
                .get(..CLSID_TEXT.len())
                .is_some_and(|id| id.eq_ignore_ascii_case(CLSID_TEXT))
            && tip
                .get(CLSID_TEXT.len()..)
                .is_some_and(|id| id.eq_ignore_ascii_case(PROFILE_TEXT))
    })
}

fn cleanup_references(
    parent: crate::win32::registry::Parent<'_>,
    view: u32,
    path: &str,
    depth: u8,
    errors: &mut Errors,
) {
    let Some(Some(key)) = open(
        parent,
        path,
        view | KEY_QUERY_VALUE | KEY_ENUMERATE_SUB_KEYS,
        errors,
    ) else {
        return;
    };
    if path.starts_with(CTF_CACHES[2])
        && read_string(&key, path, "CLSID", errors)
            .flatten()
            .as_deref()
            .and_then(OsStr::to_str)
            .is_some_and(|id| id.eq_ignore_ascii_case(CLSID_TEXT))
    {
        drop(key);
        remove_tree(parent, path, view, errors);
        return;
    }
    for name in errors.registry(path, key.value_names()).unwrap_or_default() {
        let value_owned = if ["Default", "InputMethodOverride"]
            .iter()
            .any(|known| name.eq_ignore_ascii_case(known))
        {
            read_string(&key, path, &name, errors)
                .flatten()
                .as_deref()
                .and_then(OsStr::to_str)
                .is_some_and(|id| owned_id(id) || owned_tip(id))
        } else {
            false
        };
        if value_owned || owned_id(&name) || owned_tip(&name) {
            remove_value(parent, path, view, &name, errors);
        }
    }
    if depth > 0 {
        for name in errors.registry(path, key.subkeys()).unwrap_or_default() {
            let child = format!(r"{path}\{name}");
            if owned_id(&name) {
                remove_tree(parent, &child, view, errors);
            } else {
                cleanup_references(parent, view, &child, depth - 1, errors);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_only_managed_names_from_custom_data_directory() {
        let fixture = crate::tests::fixture_dir("uninstall-data");
        let install = fixture.join("program");
        let data = fixture.join("custom");
        fs::create_dir(&install).unwrap();
        fs::create_dir_all(data.join("DICTIONARIES/build")).unwrap();
        fs::write(data.join("DICTIONARIES/build/old.csv"), b"obsolete").unwrap();
        fs::write(data.join("DICTIONARIES/custom.dict.yaml"), b"dictionary").unwrap();
        fs::create_dir(data.join("setting")).unwrap();
        fs::write(data.join("setting/old.txt"), b"settings").unwrap();
        fs::create_dir(data.join("build")).unwrap();
        fs::write(data.join("build/project"), b"unrelated").unwrap();
        fs::write(data.join("assets"), b"same name, different type").unwrap();
        fs::create_dir(data.join(".initialized")).unwrap();
        fs::create_dir(data.join("logs")).unwrap();
        fs::write(data.join("unknown.txt"), b"keep").unwrap();
        fs::create_dir(data.join("dictionaries-backup")).unwrap();
        remove_data(&install, &data).unwrap();
        let mut names: Vec<_> = fs::read_dir(&data)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["build", "dictionaries-backup", "unknown.txt"]);
        assert_eq!(fs::read(data.join("build/project")).unwrap(), b"unrelated");
        assert_eq!(fs::read(data.join("unknown.txt")).unwrap(), b"keep");
        let empty = fixture.join("empty");
        fs::create_dir_all(empty.join("setting")).unwrap();
        remove_data(&install, &empty).unwrap();
        assert!(!empty.exists());
        assert!(remove_data(&install, &install).is_err());
        crate::tests::remove_fixture(&fixture);
    }

    #[test]
    fn locked_managed_file_does_not_prevent_other_cleanup() {
        let fixture = crate::tests::fixture_dir("uninstall-locked");
        let install = fixture.join("program");
        let data = fixture.join("custom");
        fs::create_dir(&install).unwrap();
        fs::create_dir_all(data.join("setting")).unwrap();
        let locked = data.join("assets");
        fs::write(&locked, b"locked").unwrap();
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&locked)
            .unwrap();
        let result = remove_data(&install, &data);
        drop(file);
        assert!(result.unwrap_err().contains("assets"));
        assert!(!data.join("setting").exists());
        assert!(locked.is_file());
        crate::tests::remove_fixture(&fixture);
    }

    #[test]
    fn removes_own_tip_values_and_keeps_unrelated_language_entries() {
        use crate::win32::registry::HKCU;
        let path = format!(r"Software\OxideIME-UninstallTest-{}", std::process::id());
        let tip = format!("0C04:{CLSID_TEXT}{PROFILE_TEXT}");
        let (root, _) = Key::create(HKCU, &path, 0, KEY_READ | KEY_SET_VALUE).unwrap();
        let language = format!(r"{USER_LANGUAGES}\zh-Hant-HK");
        let (entry, _) =
            Key::create(root.parent(), &language, 0, KEY_READ | KEY_SET_VALUE).unwrap();
        entry.set_dword(&tip, 1).unwrap();
        entry.set_dword("0C04:00000409", 2).unwrap();
        let mut errors = Errors::default();
        for view in VIEWS {
            cleanup_references(root.parent(), view, USER_LANGUAGES, 1, &mut errors);
        }
        errors.finish().unwrap();
        assert!(entry.dword(&tip).is_none());
        assert_eq!(entry.dword("0C04:00000409"), Some(2));
        drop(entry);
        drop(root);
        Key::remove_tree(HKCU, &path, KEY_WOW64_64KEY).unwrap();
        assert!(owned_tip(&tip.to_lowercase()));
        assert!(!owned_tip(&format!("junk:{CLSID_TEXT}{PROFILE_TEXT}")));
        assert!(!owned_tip(&format!(
            "0C04:{CLSID_TEXT}{PROFILE_TEXT}suffix"
        )));
    }
}
