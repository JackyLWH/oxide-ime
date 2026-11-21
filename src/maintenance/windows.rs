//! 維護程序會用到的 Windows 資源與視窗操作。
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::{ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, WAIT_OBJECT_0};
use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;
use windows_sys::Win32::System::{
    Environment::ExpandEnvironmentStringsW, Threading::GetExitCodeProcess,
};
use windows_sys::Win32::UI::Shell::{
    ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS,
    SHELLEXECUTEINFOW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

use crate::{
    tsf::ffi::Raw,
    win32::{wide, wide_os},
};

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    fn CreateMutexW(attributes: Raw, initial_owner: i32, name: *const u16) -> Raw;
    fn WaitForSingleObject(handle: Raw, milliseconds: u32) -> u32;
    fn ReleaseMutex(handle: Raw) -> i32;
    fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(owner: Raw, text: *const u16, caption: *const u16, flags: u32) -> i32;
}

pub(super) fn system_directory() -> Result<PathBuf, String> {
    let mut buffer = [0; 1024];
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
    const MB_TOPMOST: u32 = 0x40000;
    unsafe {
        MessageBoxW(
            owner,
            wide(message).as_ptr(),
            wide(crate::PRODUCT_NAME).as_ptr(),
            flags | MB_TOPMOST,
        )
    }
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
    let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
    let mut code = 0;
    if unsafe { WaitForSingleObject(process.as_raw_handle(), u32::MAX) } != WAIT_OBJECT_0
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
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), ptr::null_mut(), 0) };
    if length == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut target = vec![0; length as usize];
    let length = unsafe { ExpandEnvironmentStringsW(source.as_ptr(), target.as_mut_ptr(), length) };
    if length == 0 || length as usize > target.len() {
        return Err(io::Error::last_os_error());
    }
    Ok(OsString::from_wide(&target[..length as usize - 1]))
}

pub(super) fn equal(left: &OsStr, right: &OsStr) -> bool {
    let left = wide_os(left);
    let right = wide_os(right);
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
        let raw = unsafe { CreateMutexW(ptr::null_mut(), 0, wide(&name).as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error().to_string());
        }
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        match unsafe { WaitForSingleObject(handle.as_raw_handle(), timeout_ms) } {
            0 | 0x80 => Ok(Some(Self { handle })),
            0x102 => Ok(None),
            _ => Err(io::Error::last_os_error().to_string()),
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.handle.as_raw_handle()) };
    }
}

pub(super) fn publish_initial(stage: &Path, destination: &Path) -> io::Result<()> {
    let from = wide_os(stage.as_os_str());
    let to = wide_os(destination.as_os_str());
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 8) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(super) fn replace_setting(stage: &Path, destination: &Path) -> io::Result<()> {
    let replacement = wide_os(stage.as_os_str());
    let existing = wide_os(destination.as_os_str());
    // ReplaceFileW 保留既有設定檔的 ACL。新檔案從同一目錄發佈。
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
        publish_initial(stage, destination)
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

fn binary_release(name: &str) -> Option<&str> {
    let release = name
        .strip_prefix("oxide_ime_broker_")
        .and_then(|name| name.strip_suffix(".exe"))
        .or_else(|| {
            name.strip_prefix("oxide_ime_maintenance_")
                .and_then(|name| name.strip_suffix(".exe"))
        })
        .or_else(|| {
            let version = name.strip_prefix("oxide_ime_")?.strip_suffix(".dll")?;
            Some(version.strip_suffix("_x86").unwrap_or(version))
        })?;
    valid_release(release).then_some(release)
}

pub(super) use crate::project_files::valid_release;

pub(super) fn clean_binaries(root: &Path, current: &str) -> Result<bool, String> {
    clean_binary_group(root, current, |path| {
        let path = wide_os(path.as_os_str());
        const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 4;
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
    let mut old_files = Vec::new();
    for entry in fs::read_dir(root.join("bin")).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_file()
            || binary_release(&name).is_none_or(|release| release == current)
        {
            continue;
        }
        old_files.push(entry.path());
    }
    // 任一舊元件仍在使用時，保留整組程式，以便登入工作仍可重新啟動舊字庫服務。
    let in_use = old_files.iter().any(|path| {
        OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(path)
            .is_err_and(|error| error.kind() != io::ErrorKind::NotFound)
    });
    let mut reboot = false;
    for path in old_files {
        if !in_use {
            match fs::remove_file(&path) {
                Ok(()) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(_) => (),
            }
        }
        defer(&path).map_err(|error| format!("無法清理舊版程式 {}（{error}）", path.display()))?;
        reboot = true;
    }
    Ok(reboot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_removes_only_superseded_product_binaries() {
        let root = crate::tests::fixture_dir("upgrade-binaries");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        for file in [
            "oxide_ime_v1.0.dll",
            "oxide_ime_v1.0_x86.dll",
            "oxide_ime_broker_v1.0.exe",
            "oxide_ime_maintenance_v1.0.exe",
            "oxide_ime_v1.1.dll",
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
        assert_eq!(files, ["oxide_ime_v1.1.dll", "unrelated_v1.0.dll"]);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn one_in_use_old_binary_retains_the_entire_runtime() {
        let root = crate::tests::fixture_dir("upgrade-locked-binary");
        let bin = root.join("bin");
        fs::create_dir(&bin).unwrap();
        let binary = bin.join("oxide_ime_maintenance_v1.0.exe");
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
        assert!(binary.is_file() && broker.is_file());
        assert!(pending.contains(&binary) && pending.contains(&broker));
        drop(locked);
        crate::tests::remove_fixture(&root);
    }
}
