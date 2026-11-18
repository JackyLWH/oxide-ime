//! 每個登入工作階段的即時模式，以及下次登入使用的預設值。
use std::ffi::OsStr;
use std::ptr;

use super::pipe::{current_logon_sid, wide, Raw};

const HKCU: Raw = 0x8000_0001u32 as i32 as isize as Raw;
const ASCII: u32 = 1;
const SIMPLIFIED: u32 = 2;
const STARTUP_ASCII: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Modes {
    pub ascii: bool,
    pub simplified: bool,
    pub startup_ascii: bool,
}

impl Modes {
    pub(super) fn from_bits(bits: u32) -> Self {
        Self {
            ascii: bits & ASCII != 0,
            simplified: bits & SIMPLIFIED != 0,
            startup_ascii: bits & STARTUP_ASCII != 0,
        }
    }

    pub(super) fn bits(self) -> u32 {
        (u32::from(self.ascii) * ASCII)
            | (u32::from(self.simplified) * SIMPLIFIED)
            | (u32::from(self.startup_ascii) * STARTUP_ASCII)
    }
}

#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum ModeAction {
    Read = 0,
    ToggleAscii = 1,
    ToggleSimplification = 2,
    ToggleStartup = 3,
}

impl TryFrom<u8> for ModeAction {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Read),
            1 => Ok(Self::ToggleAscii),
            2 => Ok(Self::ToggleSimplification),
            3 => Ok(Self::ToggleStartup),
            _ => Err("輸入模式操作無效".into()),
        }
    }
}

#[link(name = "advapi32")]
extern "system" {
    fn RegCreateKeyExW(
        parent: Raw,
        path: *const u16,
        reserved: u32,
        class: *mut u16,
        options: u32,
        access: u32,
        security: Raw,
        key: *mut Raw,
        disposition: *mut u32,
    ) -> i32;
    fn RegCloseKey(key: Raw) -> i32;
    fn RegGetValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: Raw,
        size: *mut u32,
    ) -> i32;
    fn RegSetValueExW(
        key: Raw,
        name: *const u16,
        reserved: u32,
        kind: u32,
        data: *const u8,
        size: u32,
    ) -> i32;
}

struct Key(Raw);

// 登錄控制代碼由字庫服務的 Mutex 獨佔使用。
unsafe impl Send for Key {}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

impl Key {
    fn open(parent: Raw, path: &str, volatile: bool) -> Result<Self, String> {
        let path = wide(OsStr::new(path));
        let mut key = ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                parent,
                path.as_ptr(),
                0,
                ptr::null_mut(),
                u32::from(volatile),
                0x0007 | 0x0100, // QUERY_VALUE | SET_VALUE | CREATE_SUB_KEY | WOW64_64KEY
                ptr::null_mut(),
                &mut key,
                ptr::null_mut(),
            )
        };
        if rc == 0 {
            Ok(Self(key))
        } else {
            Err(format!("無法開啟輸入設定（{rc}）"))
        }
    }

    fn read(&self, name: &str) -> Option<u32> {
        let name = wide(OsStr::new(name));
        let mut value = 0u32;
        let mut size = 4;
        let rc = unsafe {
            RegGetValueW(
                self.0,
                ptr::null(),
                name.as_ptr(),
                0x10,
                ptr::null_mut(),
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        (rc == 0 && size == 4).then_some(value)
    }

    fn write(&self, name: &str, value: u32) -> Result<(), String> {
        let name = wide(OsStr::new(name));
        let rc = unsafe {
            RegSetValueExW(
                self.0,
                name.as_ptr(),
                0,
                4,
                (&value as *const u32).cast(),
                4,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("無法保存輸入設定（{rc}）"))
        }
    }
}

pub(super) struct ModeStore {
    settings: Key,
    login: Key,
    live: u32,
}

impl ModeStore {
    pub(super) fn new(project_id: u64) -> Result<Self, String> {
        let settings = Key::open(HKCU, &format!(r"Software\RustIme\{project_id:016x}"), false)?;
        let sessions = Key::open(settings.0, "Logons", true)?;
        let login = Key::open(sessions.0, &current_logon_sid()?, true)?;
        let startup = settings.read("StartupAscii").unwrap_or(1) & 1;
        let live = match login.read("Modes") {
            Some(live) => live & (ASCII | SIMPLIFIED),
            None => {
                login.write("Modes", startup)?;
                startup
            }
        };
        Ok(Self {
            settings,
            login,
            live,
        })
    }

    pub(super) fn apply(&mut self, action: ModeAction) -> Result<Modes, String> {
        let mut startup = self.settings.read("StartupAscii").unwrap_or(1) & 1;
        let live = match action {
            ModeAction::ToggleAscii => self.live ^ ASCII,
            ModeAction::ToggleSimplification => self.live ^ SIMPLIFIED,
            ModeAction::ToggleStartup => {
                startup ^= 1;
                self.settings.write("StartupAscii", startup)?;
                self.live
            }
            ModeAction::Read => self.live,
        };
        if live != self.live {
            self.login.write("Modes", live)?;
            self.live = live;
        }
        Ok(Modes::from_bits(live | (startup * STARTUP_ASCII)))
    }
}
