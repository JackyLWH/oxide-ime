//! 登入工作階段的即時模式，以及跨工作階段儲存的設定。
use crate::{
    dictionary::InputMode,
    project_files,
    win32::registry::{Key, HKCU},
};
use std::path::{Path, PathBuf};

use super::pipe::{current_logon_sid, project_id};

const ASCII: u32 = 1;
const SIMPLIFIED: u32 = 2;
const STARTUP_ASCII: u32 = 4;
const INPUT_MODE_SHIFT: u32 = 5;
const INPUT_MODE: u32 = 3 << INPUT_MODE_SHIFT;
const FUZZY_DISABLED: u32 = 0x80;
const CANGJIE_SMART: u32 = 0x100;
const QUICK_SMART_DISABLED: u32 = 0x200;
const JYUTPING_SMART_DISABLED: u32 = 0x400;
const STROKE_PREDICTION: u32 = 0x800;
const QUICK_PREDICTION: u32 = 0x1000;
const JYUTPING_PREDICTION_DISABLED: u32 = 0x2000;
const DEFAULT_PREFERENCES: u32 = STROKE_PREDICTION | QUICK_PREDICTION;
const PREDICTION_FLAGS: u32 = CANGJIE_SMART
    | QUICK_SMART_DISABLED
    | JYUTPING_SMART_DISABLED
    | STROKE_PREDICTION
    | QUICK_PREDICTION
    | JYUTPING_PREDICTION_DISABLED;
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

    pub(crate) fn toggle_candidates(&mut self, mode: InputMode) {
        self.0 ^= match mode {
            InputMode::Jyutping => JYUTPING_PREDICTION_DISABLED,
            InputMode::Quick => QUICK_PREDICTION,
            _ => return,
        };
    }

    pub(crate) fn uses_context(self) -> bool {
        self.0 & (STROKE_PREDICTION | QUICK_PREDICTION) != 0
            || self.context_enabled(InputMode::Jyutping)
    }

    pub(crate) fn context_enabled(self, mode: InputMode) -> bool {
        match mode {
            InputMode::Quick => self.quick_candidates(),
            InputMode::Jyutping => self.0 & JYUTPING_PREDICTION_DISABLED == 0,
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
}

fn preferences_or_default(saved: Option<u32>) -> u32 {
    saved.unwrap_or(DEFAULT_PREFERENCES) & PREFERENCES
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
    ToggleJyutpingPrediction = 17,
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

    fn prediction_flag(self) -> Option<u32> {
        match self {
            Self::ToggleCangjieSmart => Some(CANGJIE_SMART),
            Self::ToggleQuickSmart => Some(QUICK_SMART_DISABLED),
            Self::ToggleStrokePrediction => Some(STROKE_PREDICTION),
            Self::ToggleJyutpingSmart => Some(JYUTPING_SMART_DISABLED),
            Self::ToggleQuickPrediction => Some(QUICK_PREDICTION),
            Self::ToggleJyutpingPrediction => Some(JYUTPING_PREDICTION_DISABLED),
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
            17 => Ok(Self::ToggleJyutpingPrediction),
            _ => Err("輸入模式操作無效".into()),
        }
    }
}

fn mode_key(
    parent: crate::win32::registry::Parent<'_>,
    path: &str,
    volatile: bool,
) -> Result<Key, String> {
    // QUERY_VALUE | SET_VALUE | CREATE_SUB_KEY | WOW64_64KEY
    Key::create(parent, path, u32::from(volatile), 0x0007 | 0x0100)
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

fn startup_file(root: &Path) -> Result<PathBuf, String> {
    Ok(project_files::user_data(root)?.join("setting/startup-mode.txt"))
}

fn configured_startup(path: &Path) -> u32 {
    u32::from(!project_files::read_text_bounded(path, 64).is_ok_and(|value| value.trim() == "zh"))
}

pub(crate) fn startup_modes(root: &Path) -> Result<Modes, String> {
    const QUERY_VIEW: u32 = 0x0101;
    let path = settings_path(root, project_id(root));
    let settings = Key::open(HKCU, &path, QUERY_VIEW).ok();
    let startup = configured_startup(&startup_file(root)?);
    let live = settings.as_ref().and_then(|settings| {
        let path = format!(r"Logons\{}", current_logon_sid().ok()?);
        Key::open(settings.parent(), &path, QUERY_VIEW)
            .ok()?
            .dword("Modes")
    });
    let preferences = preferences_or_default(
        settings
            .as_ref()
            .and_then(|settings| settings.dword("Preferences")),
    );
    Ok(Modes::from_bits(
        (live.unwrap_or(startup) & LIVE) | preferences | (startup * STARTUP_ASCII),
    ))
}

pub(super) struct ModeStore {
    settings: Key,
    startup_file: PathBuf,
    startup: u32,
    login: Key,
    live: u32,
}

impl ModeStore {
    pub(super) fn new(project_id: u64, root: &Path) -> Result<Self, String> {
        let startup_file = startup_file(root)?;
        let settings = mode_key(HKCU, &settings_path(root, project_id), false)?;
        let sessions = mode_key(settings.parent(), "Logons", true)?;
        let login = mode_key(sessions.parent(), &current_logon_sid()?, true)?;
        let startup = configured_startup(&startup_file);
        let live = match login.dword("Modes") {
            Some(live) => live,
            None => {
                login.set_dword("Modes", startup)?;
                startup
            }
        };
        let saved = settings.dword("Preferences");
        let preferences = preferences_or_default(saved);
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

    pub(super) fn apply(&mut self, action: ModeAction) -> Result<Modes, String> {
        if matches!(action, ModeAction::ToggleStartup) {
            let startup = configured_startup(&self.startup_file) ^ 1;
            let contents = if startup == 1 { b"en\n" } else { b"zh\n" };
            project_files::replace_file(&self.startup_file, contents)
                .map_err(|error| format!("無法儲存預設輸入模式（{error}）"))?;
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
    fn invalid_actions_cannot_read_or_change_modes() {
        for action in [4, 5, 6, 18, u8::MAX] {
            assert!(ModeAction::try_from(action).is_err());
        }
    }

    #[test]
    fn prediction_defaults_and_saved_preferences_are_independent_of_active_scheme() {
        let preferences = preferences_or_default(None);
        let bits = SIMPLIFIED | FUZZY_DISABLED | preferences | (1 << INPUT_MODE_SHIFT);
        let state = Modes::from_bits(bits).prediction;
        assert_eq!(state, Prediction::default());
        assert!(!state.enabled(InputMode::Cangjie));
        assert!(state.enabled(InputMode::Quick));
        assert!(state.enabled(InputMode::Jyutping));
        assert!(state.enabled(InputMode::Stroke));
        assert!(state.quick_candidates());
        assert!(state.context_enabled(InputMode::Jyutping));
        let off = ModeAction::ToggleJyutpingPrediction.update_live(bits);
        let saved = Modes::from_bits(preferences_or_default(Some(off))).prediction;
        assert!(!saved.context_enabled(InputMode::Jyutping));
        assert!(saved.quick_candidates() && saved.enabled(InputMode::Jyutping));
        let disabled = ModeAction::ToggleQuickSmart.update_live(bits);
        let mixed = ModeAction::ToggleStrokePrediction
            .update_live(ModeAction::ToggleCangjieSmart.update_live(disabled));
        let mixed = ModeAction::ToggleQuickPrediction.update_live(mixed);
        let reloaded = Modes::from_bits(preferences_or_default(Some(mixed)));
        assert!(reloaded.prediction.enabled(InputMode::Cangjie));
        assert!(!reloaded.prediction.enabled(InputMode::Quick));
        assert!(reloaded.prediction.enabled(InputMode::Jyutping));
        assert!(!reloaded.prediction.enabled(InputMode::Stroke));
        assert!(!reloaded.prediction.quick_candidates());
        let quick_only = preferences_or_default(Some(QUICK_PREDICTION));
        assert!(Modes::from_bits(quick_only).prediction.quick_candidates());
        assert!(!Modes::from_bits(quick_only)
            .prediction
            .enabled(InputMode::Stroke));
        assert_eq!(preferences_or_default(Some(0)), 0);
        assert_eq!(Modes::from_bits(mixed).bits(), mixed);
        assert_eq!(preferences_or_default(Some(0x08)), 0);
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
