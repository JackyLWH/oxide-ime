//! 驗證沙盒身分，並沿用已保存的私人剪貼簿轉換權限。
use super::pipe::{last_error, sid_string, token_information, wide, Handle, Raw};
use std::ffi::OsStr;
use std::ptr;

const HKCU: Raw = 0x8000_0001u32 as i32 as isize as Raw;

#[link(name = "advapi32")]
extern "system" {
    fn ImpersonateNamedPipeClient(pipe: Raw) -> i32;
    fn OpenThreadToken(thread: Raw, access: u32, open_as_self: i32, token: *mut Raw) -> i32;
    fn RevertToSelf() -> i32;
    fn RegGetValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: Raw,
        size: *mut u32,
    ) -> i32;
    #[cfg(feature = "integration-fixtures")]
    fn RegSetKeyValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        kind: u32,
        data: *const u32,
        size: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> Raw;
}

struct Impersonation;

impl Drop for Impersonation {
    fn drop(&mut self) {
        // 此執行緒若不能還原，不得再以錯誤身分存取資料。
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
    }
}

pub(super) fn client_sid(pipe: &Handle) -> Result<Option<String>, String> {
    if unsafe { ImpersonateNamedPipeClient(pipe.0) } == 0 {
        return Err(last_error());
    }
    let identity = Impersonation;
    let mut raw = ptr::null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), 8, 1, &mut raw) } == 0 {
        return Err(last_error());
    }
    let token = Handle::new(raw)?;
    drop(identity);
    let info = token_information(&token, 31)?; // TokenAppContainerSid
    match info[0] as Raw {
        sid if sid.is_null() => Ok(None),
        sid => sid_string(sid).map(Some),
    }
}

pub(super) struct Permissions {
    key: Vec<u16>,
}

impl Permissions {
    pub(super) fn new(project_id: u64) -> Self {
        Self {
            key: wide(OsStr::new(&format!(
                r"Software\RustIme\{project_id:016x}\SandboxDictionaries"
            ))),
        }
    }

    pub(super) fn enabled(&self, sid: &str) -> bool {
        let value = wide(OsStr::new(sid));
        let mut data = 0u32;
        let mut size = 4;
        let rc = unsafe {
            RegGetValueW(
                HKCU,
                self.key.as_ptr(),
                value.as_ptr(),
                0x10,
                ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        rc == 0 && size == 4 && data == 1
    }

    #[cfg(feature = "integration-fixtures")]
    pub(super) fn write(&self, sid: &str, enabled: bool) -> Result<(), String> {
        let value = wide(OsStr::new(sid));
        let data = u32::from(enabled);
        let rc = unsafe { RegSetKeyValueW(HKCU, self.key.as_ptr(), value.as_ptr(), 4, &data, 4) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("無法保存私人詞典授權（{rc}）"))
        }
    }
}
