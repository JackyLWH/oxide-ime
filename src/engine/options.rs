//! F4 設定的選項、標籤和操作。
use super::{Edit, Key, Outcome, Session};
use crate::dictionary::InputMode;

pub(crate) const SWITCH_ROWS: usize = 9;
const SWITCHES: [Switch; SWITCH_ROWS] = [
    Switch::Simplification,
    Switch::LimitChars,
    Switch::FullShape,
    Switch::AsciiPunct,
    Switch::Fuzzy,
    Switch::StartupMode,
    Switch::InputMode,
    Switch::Prediction,
    Switch::CandidatePrediction,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    LimitChars,
    Simplification,
    StartupMode,
    FullShape,
    AsciiPunct,
    Fuzzy,
    InputMode,
    Prediction,
    CandidatePrediction,
}

impl InputMode {
    fn label(self) -> &'static str {
        match self {
            Self::Cangjie => "倉頡",
            Self::Quick => "速成",
            Self::Stroke => "筆劃",
            Self::Jyutping => "粵拼",
        }
    }

    pub(crate) fn toast(self) -> &'static str {
        match self {
            Self::Cangjie => "倉頡模式",
            Self::Quick => "速成模式",
            Self::Stroke => "筆劃模式",
            Self::Jyutping => "粵拼模式",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SwitchView {
    pub name: &'static str,
    pub state: &'static str,
    pub selected: bool,
}

impl Session {
    pub(super) fn switches(&self) -> &'static [Switch] {
        if matches!(self.input_mode, InputMode::Quick | InputMode::Jyutping) {
            &SWITCHES
        } else {
            &SWITCHES[..SWITCH_ROWS - 1]
        }
    }

    pub(crate) fn switch_items(&self) -> Vec<SwitchView> {
        self.switches()
            .iter()
            .copied()
            .enumerate()
            .map(|(index, option)| {
                let (name, state) = self.switch_labels(option);
                SwitchView {
                    name,
                    state,
                    selected: index == self.menu_selected,
                }
            })
            .collect()
    }

    pub(super) fn switch_labels(&self, option: Switch) -> (&'static str, &'static str) {
        match option {
            Switch::LimitChars => (
                "字集",
                if self.limit_chars {
                    "香港字"
                } else {
                    "全字"
                },
            ),
            Switch::Simplification => ("繁簡", if self.simplification { "簡" } else { "繁" }),
            Switch::StartupMode => ("預設模式", if self.startup_ascii { "英" } else { "中" }),
            Switch::FullShape => ("字形", if self.full_shape { "全形" } else { "半形" }),
            Switch::AsciiPunct => ("標點", if self.ascii_punct { ".," } else { "。，" }),
            Switch::Fuzzy => ("模糊音", if self.fuzzy_enabled { "開" } else { "關" }),
            Switch::InputMode => ("輸入方案", self.input_mode.label()),
            Switch::Prediction => (
                if self.input_mode == InputMode::Stroke {
                    "候選預測"
                } else {
                    "智能組句"
                },
                if self.prediction.enabled(self.input_mode) {
                    "開"
                } else {
                    "關"
                },
            ),
            Switch::CandidatePrediction => (
                "候選預測",
                if self.prediction.context_enabled(self.input_mode) {
                    "開"
                } else {
                    "關"
                },
            ),
        }
    }

    pub(super) fn handle_menu(&mut self, key: Key) -> Outcome {
        match key {
            Key::Escape => {
                self.menu_open = false;
                Outcome::handled(Edit::None)
            }
            Key::Previous => {
                self.menu_selected = self.menu_selected.saturating_sub(1);
                Outcome::handled(Edit::None)
            }
            Key::Next => {
                self.menu_selected = (self.menu_selected + 1).min(self.switches().len() - 1);
                Outcome::handled(Edit::None)
            }
            Key::Select(index) | Key::SelectCandidate(index) | Key::FinalizeCandidate(index)
                if index < self.switches().len() =>
            {
                self.menu_selected = index;
                self.toggle_option(self.switches()[index])
            }
            Key::Space | Key::Enter => self.toggle_option(self.switches()[self.menu_selected]),
            Key::ToggleMode => self.toggle_ascii(),
            _ => Outcome::handled(Edit::None),
        }
    }

    pub(super) fn toggle_option(&mut self, option: Switch) -> Outcome {
        match option {
            Switch::LimitChars => self.limit_chars = !self.limit_chars,
            Switch::Simplification => self.simplification = !self.simplification,
            Switch::StartupMode => self.startup_ascii = !self.startup_ascii,
            Switch::FullShape => self.full_shape = !self.full_shape,
            Switch::AsciiPunct => self.ascii_punct = !self.ascii_punct,
            Switch::Fuzzy => self.fuzzy_enabled = !self.fuzzy_enabled,
            Switch::Prediction => {
                self.prediction.toggle(self.input_mode);
            }
            Switch::CandidatePrediction => self.prediction.toggle_candidates(self.input_mode),
            Switch::InputMode => {
                self.input_mode = match self.input_mode {
                    InputMode::Cangjie => InputMode::Quick,
                    InputMode::Quick => InputMode::Stroke,
                    InputMode::Stroke => InputMode::Jyutping,
                    InputMode::Jyutping => InputMode::Cangjie,
                };
                return self.cancel_composition(Edit::Cancel);
            }
        }
        if !self.prediction.uses_context() {
            self.clear_candidate_context();
        }
        if self.is_composing()
            && matches!(
                option,
                Switch::LimitChars
                    | Switch::Simplification
                    | Switch::Fuzzy
                    | Switch::Prediction
                    | Switch::CandidatePrediction
            )
        {
            self.composition.invalidate_boundaries();
            self.refresh();
            self.update_preedit()
        } else {
            Outcome::handled(Edit::None)
        }
    }
}
