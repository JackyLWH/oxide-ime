//! 輸入服務及字庫服務共用的 Windows API。
pub(crate) mod registry;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows_sys::Win32::Foundation::{LocalFree, HLOCAL, SYSTEMTIME};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

pub(crate) fn last_error_code() -> u32 {
    // SAFETY: 只讀取目前執行緒嘅錯誤碼，唔傳入指標。
    unsafe { windows_sys::Win32::Foundation::GetLastError() }
}

/// # Safety
/// SAFETY: text 必須指向有效、以 NUL 結尾嘅 UTF-16，並保持可讀至複製完成。
pub(crate) unsafe fn copy_wide(text: *const u16) -> std::ffi::OsString {
    use std::os::windows::ffi::OsStringExt;
    std::ffi::OsString::from_wide(windows::core::PCWSTR(text).as_wide())
}

pub(crate) use windows_sys::Win32::System::Threading::GetCurrentThreadId;
pub(crate) use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
pub(crate) use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow};

/// Windows API 傳回、須以 LocalFree 釋放的記憶體。
pub(crate) struct LocalMemory(pub(crate) HLOCAL);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        // SAFETY: LocalMemory 接管以 LocalFree 釋放嘅配置，空值亦可交還。
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn local_time() -> SYSTEMTIME {
    let mut time = SYSTEMTIME::default();
    // SAFETY: time 係獨立可寫 SYSTEMTIME，系統唔保留指標。
    unsafe { GetLocalTime(&mut time) };
    time
}

pub(crate) fn wide(text: &str) -> Vec<u16> {
    wide_os(OsStr::new(text))
}

pub(crate) fn wide_os(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

pub(crate) fn allow_foreground(process: u32) {
    // SAFETY: 只傳入程序編號，授權是否成立由 Windows 判斷。
    unsafe { AllowSetForegroundWindow(process) };
}

pub(crate) fn hidden_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}
