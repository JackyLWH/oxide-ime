//! 輸入服務及字庫服務共用的 Windows API。
pub(crate) mod registry;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::process::Command;
use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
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

#[repr(C)]
#[derive(Default)]
pub(crate) struct LocalTime {
    pub(crate) year: u16,
    pub(crate) month: u16,
    day_of_week: u16,
    pub(crate) day: u16,
    pub(crate) hour: u16,
    pub(crate) minute: u16,
    pub(crate) second: u16,
    milliseconds: u16,
}

impl LocalTime {
    pub(crate) fn now() -> Self {
        let mut time = Self::default();
        unsafe { GetLocalTime(&mut time) };
        time
    }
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

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(time: *mut LocalTime);
}
