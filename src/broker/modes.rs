//! 登入工作階段的即時模式，以及跨工作階段儲存的設定。
use crate::{
    dictionary::InputMode,
    project_files,
    win32::registry::{Key, HKCU},
};
use std::path::{Path, PathBuf};

use super::pipe::{current_logon_sid, project_id, Raw};

const ASCII: u32 = 1;
const SIMPLIFIED: u32 = 2;
const STARTUP_ASCII: u32 = 4;
const LEGACY_SMART_DISABLED: u32 = 0x08;
const INPUT_MODE_SHIFT: u32 = 5;
const INPUT_MODE: u32 = 3 << INPUT_MODE_SHIFT;
const FUZZY_DISABLED: u32 = 0x80;
const CANGJIE_SMART: u32 = 0x100;
const QUICK_SMART_DISABLED: u32 = 0x200;
const JYUTPING_SMART_DISABLED: u32 = 0x400;
const STROKE_PREDICTION: u32 = 0x800;
const QUICK_PREDICTION: u32 = 0x1000;
const DEFAULT_PREFERENCES: u32 = STROKE_PREDICTION | QUICK_PREDICTION;
const PREDICTION_FLAGS: u32 = CANGJIE_SMART
    | QUICK_SMART_DISABLED
    | JYUTPING_SMART_DISABLED
    | STROKE_PREDICTION
    | QUICK_PREDICTION;
const LIVE: u32 = ASCII | SIMPLIFIED;
const PREFERENCES: u32 = INPUT_MODE | FUZZY_DISABLED | PREDICTION_FLAGS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Prediction(u32);

impl Default for Prediction {
    fn default() -> Self {
        Self(DEFAULT_PREFERENCES)
    }
}

impl Prediction {
    const fn flag(mode: InputMode) -> u32 {
        match mode {
            InputMode::Cangjie => CANGJIE_SMART,
            InputMode::Quick => QUICK_SMART_DISABLED,
            InputMode::Stroke => STROKE_PREDICTION,
            InputMode::Jyutping => JYUTPING_SMART_DISABLED,
        }
    }

    pub(crate) fn enabled(self, mode: InputMode) -> bool {
        let is_set = self.0 & Self::flag(mode) != 0;
        is_set != matches!(mode, InputMode::Quick | InputMode::Jyutping)
    }

    pub(crate) fn toggle(&mut self, mode: InputMode) {
        self.0 ^= Self::flag(mode);
    }

    pub(crate) fn quick_candidates(self) -> bool {
        self.0 & QUICK_PREDICTION != 0
    }

    pub(crate) fn toggle_quick_candidates(&mut self) {
        self.0 ^= QUICK_PREDICTION;
    }

    pub(crate) fn uses_context(self) -> bool {
        self.0 & (STROKE_PREDICTION | QUICK_PREDICTION) != 0
    }

    pub(crate) fn context_enabled(self, mode: InputMode) -> bool {
        match mode {
            InputMode::Quick => self.quick_candidates(),
            InputMode::Stroke => self.enabled(mode),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Modes {
    pub ascii: bool,
    pub simplified: bool,
    pub startup_ascii: bool,
    pub input_mode: InputMode,
    pub fuzzy_enabled: bool,
    pub prediction: Prediction,
}

impl Modes {
    pub(super) fn from_bits(bits: u32) -> Self {
        Self {
            ascii: bits & ASCII != 0,
            simplified: bits & SIMPLIFIED != 0,
            startup_ascii: bits & STARTUP_ASCII != 0,
            input_mode: InputMode::from_id(((bits & INPUT_MODE) >> INPUT_MODE_SHIFT) as u8)
                .unwrap_or_default(),
            fuzzy_enabled: bits & FUZZY_DISABLED == 0,
            prediction: Prediction(bits & PREDICTION_FLAGS),
        }
    }

    pub(super) fn bits(self) -> u32 {
        (u32::from(self.ascii) * ASCII)
            | (u32::from(self.simplified) * SIMPLIFIED)
            | (u32::from(self.startup_ascii) * STARTUP_ASCII)
            | ((self.input_mode as u32) << INPUT_MODE_SHIFT)
            | (u32::from(!self.fuzzy_enabled) * FUZZY_DISABLED)
            | self.prediction.0
    }

    pub(super) fn from_modern_byte(bits: u8) -> Self {
        let bits = u32::from(bits);
        Self::from_bits((bits & (LIVE | STARTUP_ASCII)) | saved_preferences(bits))
    }

    pub(super) fn modern_bits(self, with_smart: bool) -> u8 {
        (self.bits()
            | (u32::from(
                with_smart
                    && self.input_mode.supports_smart()
                    && !self.prediction.enabled(self.input_mode),
            ) * LEGACY_SMART_DISABLED)) as u8
    }

    pub(super) fn legacy_bits(self, extended: bool) -> u8 {
        let mask = if extended && self.input_mode != InputMode::Jyutping {
            LIVE | STARTUP_ASCII | INPUT_MODE
        } else {
            LIVE | STARTUP_ASCII
        };
        (self.bits() & mask) as u8
    }
}

fn saved_preferences(bits: u32) -> u32 {
    let inherited = if bits & LEGACY_SMART_DISABLED != 0 {
        QUICK_SMART_DISABLED | JYUTPING_SMART_DISABLED
    } else {
        0
    };
    (bits | inherited) & PREFERENCES
}

fn preferences_or_default(saved: Option<u32>, live: u32) -> u32 {
    saved.map_or(DEFAULT_PREFERENCES | (live & INPUT_MODE), saved_preferences)
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ModeAction {
    Read = 0,
    ToggleAscii = 1,
    ToggleSimplification = 2,
    ToggleStartup = 3,
    SetCangjie = 7,
    SetQuick = 8,
    SetStroke = 9,
    SetJyutping = 10,
    ToggleFuzzy = 11,
    ToggleCangjieSmart = 12,
    ToggleQuickSmart = 13,
    ToggleStrokePrediction = 14,
    ToggleJyutpingSmart = 15,
    ToggleQuickPrediction = 16,
}

impl ModeAction {
    pub(crate) fn for_input_mode(mode: InputMode) -> Self {
        match mode {
            InputMode::Cangjie => Self::SetCangjie,
            InputMode::Quick => Self::SetQuick,
            InputMode::Stroke => Self::SetStroke,
            InputMode::Jyutping => Self::SetJyutping,
        }
    }

    pub(crate) fn for_prediction(mode: InputMode) -> Self {
        match mode {
            InputMode::Cangjie => Self::ToggleCangjieSmart,
            InputMode::Quick => Self::ToggleQuickSmart,
            InputMode::Stroke => Self::ToggleStrokePrediction,
            InputMode::Jyutping => Self::ToggleJyutpingSmart,
        }
    }

    pub(super) fn prediction_flag(self) -> Option<u32> {
        match self {
            Self::ToggleCangjieSmart => Some(CANGJIE_SMART),
            Self::ToggleQuickSmart => Some(QUICK_SMART_DISABLED),
            Self::ToggleStrokePrediction => Some(STROKE_PREDICTION),
            Self::ToggleJyutpingSmart => Some(JYUTPING_SMART_DISABLED),
            Self::ToggleQuickPrediction => Some(QUICK_PREDICTION),
            _ => None,
        }
    }

    fn update_live(self, current: u32) -> u32 {
        match self {
            Self::ToggleAscii => current ^ ASCII,
            Self::ToggleSimplification => current ^ SIMPLIFIED,
            Self::ToggleFuzzy => current ^ FUZZY_DISABLED,
            Self::SetCangjie | Self::SetQuick | Self::SetStroke | Self::SetJyutping => {
                let index = u32::from((self as u8) - (Self::SetCangjie as u8));
                (current & !INPUT_MODE) | (index << INPUT_MODE_SHIFT)
            }
            _ => self
                .prediction_flag()
                .map_or(current, |flag| current ^ flag),
        }
    }
}

impl TryFrom<u8> for ModeAction {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Read),
            1 => Ok(Self::ToggleAscii),
            2 => Ok(Self::ToggleSimplification),
            3 => Ok(Self::ToggleStartup),
            // 已載入的舊版宿主仍可讀取模式，臨時反查不再是共用狀態。
            4..=6 => Ok(Self::Read),
            7 => Ok(Self::SetCangjie),
            8 => Ok(Self::SetQuick),
            9 => Ok(Self::SetStroke),
            10 => Ok(Self::SetJyutping),
            11 => Ok(Self::ToggleFuzzy),
            12 => Ok(Self::ToggleCangjieSmart),
            13 => Ok(Self::ToggleQuickSmart),
            14 => Ok(Self::ToggleStrokePrediction),
            15 => Ok(Self::ToggleJyutpingSmart),
            16 => Ok(Self::ToggleQuickPrediction),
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

fn settings_path(root: &Path, id: u64) -> String {
    let namespace = if project_files::installed(root) {
        r"Software\OxideIME\Runtime"
    } else {
        r"Software\RustIme"
    };
    format!(r"{namespace}\{id:016x}")
}

fn startup_file(root: &Path) -> Result<Option<PathBuf>, String> {
    let path = project_files::user_data(root)?.join("setting/startup-mode.txt");
    Ok((project_files::installed(root) || path.is_file()).then_some(path))
}

fn configured_startup(settings: Option<&Key>, file: Option<&Path>) -> u32 {
    match file {
        Some(path) => u32::from(
            !project_files::read_text_bounded(path, 64).is_ok_and(|value| value.trim() == "zh"),
        ),
        None => {
            settings
                .and_then(|key| key.dword("StartupAscii"))
                .unwrap_or(1)
                & 1
        }
    }
}

pub(crate) fn startup_modes(root: &Path) -> Result<Modes, String> {
    const QUERY_VIEW: u32 = 0x0101;
    let path = settings_path(root, project_id(root));
    let settings = unsafe { Key::open(HKCU, &path, QUERY_VIEW).ok() };
    let file = startup_file(root)?;
    let startup = configured_startup(settings.as_ref(), file.as_deref());
    let live = settings.as_ref().and_then(|settings| {
        let path = format!(r"Logons\{}", current_logon_sid().ok()?);
        unsafe { Key::open(settings.0, &path, QUERY_VIEW).ok()? }.dword("Modes")
    });
    let preferences = preferences_or_default(
        settings
            .as_ref()
            .and_then(|settings| settings.dword("Preferences")),
        live.unwrap_or_default(),
    );
    Ok(Modes::from_bits(
        (live.unwrap_or(startup) & LIVE) | preferences | (startup * STARTUP_ASCII),
    ))
}

pub(super) struct ModeStore {
    settings: Key,
    startup_file: Option<PathBuf>,
    startup: u32,
    login: Key,
    live: u32,
}

impl ModeStore {
    pub(super) fn new(project_id: u64, root: &Path) -> Result<Self, String> {
        let startup_file = startup_file(root)?;
        let settings = mode_key(HKCU, &settings_path(root, project_id), false)?;
        let sessions = mode_key(settings.0, "Logons", true)?;
        let login = mode_key(sessions.0, &current_logon_sid()?, true)?;
        let startup = configured_startup(Some(&settings), startup_file.as_deref());
        let live = match login.dword("Modes") {
            Some(live) => live,
            None => {
                login.set_dword("Modes", startup)?;
                startup
            }
        };
        let saved = settings.dword("Preferences");
        let preferences = preferences_or_default(saved, live);
        if saved.is_none() {
            settings.set_dword("Preferences", preferences)?;
        }
        Ok(Self {
            settings,
            startup_file,
            startup,
            login,
            live: (live & LIVE) | preferences,
        })
    }

    pub(super) fn apply(&mut self, action: ModeAction, independent: bool) -> Result<Modes, String> {
        let action = if !independent && action == ModeAction::ToggleCangjieSmart {
            let mode = Modes::from_bits(self.live).input_mode;
            if mode.supports_smart() {
                ModeAction::for_prediction(mode)
            } else {
                ModeAction::Read
            }
        } else {
            action
        };
        if matches!(action, ModeAction::ToggleStartup) {
            let startup =
                configured_startup(Some(&self.settings), self.startup_file.as_deref()) ^ 1;
            if let Some(path) = &self.startup_file {
                let contents = if startup == 1 { b"en\n" } else { b"zh\n" };
                project_files::replace_file(path, contents)
                    .map_err(|error| format!("無法儲存預設輸入模式（{error}）"))?;
            } else {
                self.settings.set_dword("StartupAscii", startup)?;
            }
            self.startup = startup;
        }
        let live = action.update_live(self.live);
        if live != self.live {
            let changed = live ^ self.live;
            if changed & PREFERENCES != 0 {
                self.settings.set_dword("Preferences", live & PREFERENCES)?;
            }
            if changed & LIVE != 0 {
                self.login.set_dword("Modes", live & LIVE)?;
            }
            self.live = live;
        }
        Ok(Modes::from_bits(live | (self.startup * STARTUP_ASCII)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prediction_defaults_and_saved_preferences_are_independent_of_active_scheme() {
        let preferences = preferences_or_default(None, 1 << INPUT_MODE_SHIFT);
        let bits = SIMPLIFIED | FUZZY_DISABLED | preferences;
        let state = Modes::from_bits(bits).prediction;
        assert_eq!(state, Prediction::default());
        assert!(!state.enabled(InputMode::Cangjie));
        assert!(state.enabled(InputMode::Quick));
        assert!(state.enabled(InputMode::Jyutping));
        assert!(state.enabled(InputMode::Stroke));
        assert!(state.quick_candidates());
        let disabled = ModeAction::ToggleQuickSmart.update_live(bits);
        let mixed = ModeAction::ToggleStrokePrediction
            .update_live(ModeAction::ToggleCangjieSmart.update_live(disabled));
        let mixed = ModeAction::ToggleQuickPrediction.update_live(mixed);
        let reloaded = Modes::from_bits(preferences_or_default(Some(mixed), 0));
        assert!(reloaded.prediction.enabled(InputMode::Cangjie));
        assert!(!reloaded.prediction.enabled(InputMode::Quick));
        assert!(reloaded.prediction.enabled(InputMode::Jyutping));
        assert!(!reloaded.prediction.enabled(InputMode::Stroke));
        assert!(!reloaded.prediction.quick_candidates());
        let quick_only = preferences_or_default(Some(QUICK_PREDICTION), 0);
        assert!(Modes::from_bits(quick_only).prediction.quick_candidates());
        assert!(!Modes::from_bits(quick_only)
            .prediction
            .enabled(InputMode::Stroke));
        assert_eq!(preferences_or_default(Some(0), 0), 0);
        assert_eq!(Modes::from_bits(mixed).bits(), mixed);
        assert_eq!(Modes::from_bits(disabled).legacy_bits(true), 0x22);
        assert_eq!(Modes::from_bits(disabled).modern_bits(false), 0xa2);
        assert_eq!(Modes::from_bits(disabled).modern_bits(true), 0xaa);
    }

    #[test]
    fn an_existing_disabled_shared_setting_applies_to_the_two_previously_enabled_defaults() {
        let state = Modes::from_modern_byte(0x08).prediction;
        for mode in [
            InputMode::Cangjie,
            InputMode::Quick,
            InputMode::Jyutping,
            InputMode::Stroke,
        ] {
            assert!(!state.enabled(mode), "{mode:?}");
        }
    }

    #[test]
    fn mode_bits_keep_the_fourth_scheme_across_ascii_toggles() {
        let jyutping = 3 << INPUT_MODE_SHIFT;
        assert_eq!(Modes::from_bits(jyutping).input_mode as u8, 3);
        assert_eq!(Modes::from_bits(jyutping).bits(), jyutping);
        assert_eq!(
            ModeAction::ToggleAscii.update_live(jyutping),
            jyutping | ASCII
        );
    }

    #[test]
    fn fuzzy_defaults_on_and_round_trips_independently_of_scheme_and_ascii() {
        let jyutping = ModeAction::SetJyutping.update_live(SIMPLIFIED);
        assert!(Modes::from_bits(jyutping).fuzzy_enabled);
        let disabled = ModeAction::ToggleFuzzy.update_live(jyutping);
        let ascii = ModeAction::ToggleAscii.update_live(disabled);
        assert_eq!(Modes::from_bits(ascii).input_mode, InputMode::Jyutping);
        assert!(!Modes::from_bits(ascii).fuzzy_enabled);
        assert_eq!(Modes::from_bits(ascii).bits(), disabled | ASCII);
        assert_eq!(
            Modes::from_bits(ascii).legacy_bits(true),
            (ASCII | SIMPLIFIED) as u8
        );
    }

    #[test]
    fn chinese_input_scheme_changes_preserve_other_modes() {
        let stroke = ModeAction::SetStroke.update_live(SIMPLIFIED);
        let ascii = ModeAction::ToggleAscii.update_live(stroke);
        assert_eq!(Modes::from_bits(ascii).input_mode, InputMode::Stroke);
        assert_eq!(ModeAction::ToggleAscii.update_live(ascii), stroke);
        let quick = ModeAction::SetQuick.update_live(stroke);
        assert_eq!(Modes::from_bits(quick).input_mode, InputMode::Quick);
        assert_eq!(ModeAction::SetCangjie.update_live(quick), SIMPLIFIED);
    }
}
