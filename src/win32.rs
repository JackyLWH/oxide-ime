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

pub(crate) use windows_sys::Win32::Foundation::GetLastError;
pub(crate) use windows_sys::Win32::System::Threading::GetCurrentThreadId;
pub(crate) use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
pub(crate) use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetForegroundWindow};

/// Windows API 傳回、須以 LocalFree 釋放的記憶體。
pub(crate) struct LocalMemory(pub(crate) HLOCAL);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

pub(crate) fn local_time() -> SYSTEMTIME {
    let mut time = SYSTEMTIME::default();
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
    unsafe { AllowSetForegroundWindow(process) };
}

pub(crate) fn hidden_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}
