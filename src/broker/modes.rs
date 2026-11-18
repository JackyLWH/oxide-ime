//! 每個登入工作階段的即時模式，以及下次登入使用的預設值。
use crate::win32::registry::{Key, HKCU};

use super::pipe::{current_logon_sid, Raw};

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

fn mode_key(parent: Raw, path: &str, volatile: bool) -> Result<Key, String> {
    // QUERY_VALUE | SET_VALUE | CREATE_SUB_KEY | WOW64_64KEY
    unsafe { Key::create(parent, path, u32::from(volatile), 0x0007 | 0x0100) }
        .map(|(key, _)| key)
        .map_err(|rc| format!("無法開啟輸入設定（{rc}）"))
}

pub(super) struct ModeStore {
    settings: Key,
    login: Key,
    live: u32,
}

impl ModeStore {
    pub(super) fn new(project_id: u64) -> Result<Self, String> {
        let settings = mode_key(HKCU, &format!(r"Software\RustIme\{project_id:016x}"), false)?;
        let sessions = mode_key(settings.0, "Logons", true)?;
        let login = mode_key(sessions.0, &current_logon_sid()?, true)?;
        let startup = settings.dword("StartupAscii").unwrap_or(1) & 1;
        let live = match login.dword("Modes") {
            Some(live) => live & (ASCII | SIMPLIFIED),
            None => {
                login.set_dword("Modes", startup)?;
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
        let mut startup = self.settings.dword("StartupAscii").unwrap_or(1) & 1;
        let live = match action {
            ModeAction::ToggleAscii => self.live ^ ASCII,
            ModeAction::ToggleSimplification => self.live ^ SIMPLIFIED,
            ModeAction::ToggleStartup => {
                startup ^= 1;
                self.settings.set_dword("StartupAscii", startup)?;
                self.live
            }
            ModeAction::Read => self.live,
        };
        if live != self.live {
            self.login.set_dword("Modes", live)?;
            self.live = live;
        }
        Ok(Modes::from_bits(live | (startup * STARTUP_ASCII)))
    }
}
