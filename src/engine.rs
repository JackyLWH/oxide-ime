//! 組字狀態、按鍵及候選，供原生 TSF 與隔離測試共用。
mod lookup;
mod options;

pub(crate) use options::SwitchView;
use options::{Switch, SWITCHES};

use crate::commands::{self, Command, CommandProvider};
use crate::dictionary::{stroke_key, Dictionaries, Dictionary, DictionaryMatch, InputMode};
use crate::punctuation::{self, Mapping};
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

const PREVIEW_LIMIT: usize = 20;
const RADICALS: [char; 26] = [
    '日', '月', '金', '木', '水', '火', '土', '竹', '戈', '十', '大', '中', '一', '弓', '人', '心',
    '手', '口', '尸', '廿', '山', '女', '田', '難', '卜', '重',
];

/// 候選框只取得縮略文字；實際提交仍使用未截斷的字串。
pub(crate) fn preview(text: &str, mode: InputMode) -> String {
    let (limit, suffix) = match mode {
        InputMode::Cangjie | InputMode::Jyutping => (PREVIEW_LIMIT, "…"),
        InputMode::Quick | InputMode::Stroke => (4, "..."),
    };
    let mut graphemes = text.graphemes(true);
    let mut result = String::new();
    for grapheme in graphemes.by_ref().take(limit) {
        result.push_str(match grapheme {
            "\n" | "\r" | "\r\n" => "↵",
            _ => grapheme,
        });
    }
    if graphemes.next().is_some() {
        result.push_str(suffix);
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Menu,
    ToggleMode,
    ToggleSimplification,
    Letter(char),
    Numpad(char),
    Symbol(char),
    Backspace,
    Escape,
    Enter,
    Space,
    Select(usize),
    SelectCandidate(usize),
    Previous,
    Next,
    Block,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    None,
    CandidatesRefreshed,
    Inspect,
    Preedit(String),
    Commit(String),
    CommitCandidate(String),
    /// TSF 在獨立編輯工作階段結束預編輯，供下一個工作階段插入多行文字。
    PrepareMultiline,
    InsertMultiline(String),
    ConfirmMultilineCaret,
    Insert(String),
    Cancel,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Outcome {
    pub handled: bool,
    pub edit: Edit,
}

impl Outcome {
    fn pass() -> Self {
        Self {
            handled: false,
            edit: Edit::None,
        }
    }
    fn handled(edit: Edit) -> Self {
        Self {
            handled: true,
            edit,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CandidateView {
    pub text: String,
    pub selected: bool,
}

#[derive(Clone)]
struct PunctuationState {
    raw: String,
    choices: &'static [&'static str],
    selected: usize,
}

#[derive(Clone)]
struct Confirmation {
    choices: Arc<[String; 2]>,
    selection: Option<usize>,
}

enum Match {
    Local(DictionaryMatch),
    Remote {
        preview: Arc<str>,
        snapshot: u64,
        index: u32,
        ordinary_complete: bool,
    },
    Homophone {
        original: Arc<str>,
        text: Arc<str>,
        comment: Arc<str>,
    },
    Generated {
        text: Arc<str>,
        comment: &'static str,
        command: Command,
    },
}

#[derive(Clone)]
struct HomophoneAnchor {
    source: Arc<str>,
    reverse: Arc<str>,
    command_start: usize,
}

#[derive(Clone)]
enum HomophoneSelection {
    Dictionary(Arc<str>),
    Original(Arc<str>),
    RemotePreview(Arc<str>),
}

#[derive(Clone, Default)]
struct HomophoneFrame {
    anchor: Option<Arc<HomophoneAnchor>>,
    tone_index: usize,
    selected: usize,
    selection: Option<HomophoneSelection>,
}

#[derive(Clone)]
pub(crate) struct Session {
    dictionaries: Option<Dictionaries>,
    pub input_mode: InputMode,
    converter: Arc<crate::simplify::Converter>,
    pub ascii_mode: bool,
    pub limit_chars: bool,
    pub simplification: bool,
    pub full_shape: bool,
    pub ascii_punct: bool,
    pub menu_open: bool,
    menu_selected: usize,
    pub startup_ascii: bool,
    pub fuzzy_enabled: bool,
    fuzzy: Option<Arc<crate::homophone::Fuzzy>>,
    punctuation: Option<PunctuationState>,
    confirmation: Option<Confirmation>,
    single_quote_close: bool,
    double_quote_close: bool,
    raw: String,
    matches: Arc<[Match]>,
    remote_strokes: Option<Arc<crate::broker::RemoteStrokePages>>,
    lookup_failed: bool,
    selected: usize,
    used_arrow: bool,
    homophone_frames: Vec<HomophoneFrame>,
    command_provider: Arc<dyn CommandProvider>,
    clipboard_snapshot: Option<Option<Arc<commands::ClipboardSnapshot>>>,
}

impl Session {
    #[cfg(test)]
    pub(crate) fn new(dictionary: Arc<Dictionary>) -> Self {
        Self::local(Dictionaries {
            cangjie: dictionary,
            stroke: None,
            ranking: Arc::default(),
        })
    }

    pub(crate) fn local(dictionaries: Dictionaries) -> Self {
        Self::with_dictionaries(Some(dictionaries))
    }

    pub(crate) fn sandboxed() -> Self {
        Self::with_dictionaries(None)
    }

    fn with_dictionaries(dictionaries: Option<Dictionaries>) -> Self {
        let sandboxed = dictionaries.is_none();
        Self {
            dictionaries,
            input_mode: InputMode::Cangjie,
            converter: crate::simplify::current(),
            ascii_mode: true,
            limit_chars: true,
            simplification: false,
            full_shape: false,
            ascii_punct: true,
            menu_open: false,
            menu_selected: 0,
            startup_ascii: true,
            fuzzy_enabled: true,
            fuzzy: None,
            punctuation: None,
            confirmation: None,
            single_quote_close: false,
            double_quote_close: false,
            raw: String::new(),
            matches: Arc::default(),
            remote_strokes: None,
            lookup_failed: false,
            selected: 0,
            used_arrow: false,
            homophone_frames: Vec::new(),
            command_provider: Arc::new(commands::WindowsCommands { sandboxed }),
            clipboard_snapshot: None,
        }
    }

    pub(crate) fn update_dictionaries(&mut self, dictionaries: Dictionaries) {
        let Some(current) = &mut self.dictionaries else {
            return;
        };
        let same_table = match (
            current.table(self.input_mode),
            dictionaries.table(self.input_mode),
        ) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (None, None) => true,
            _ => false,
        };
        let changed = !same_table || !Arc::ptr_eq(&current.ranking, &dictionaries.ranking);
        *current = dictionaries;
        if changed && !self.raw.is_empty() && !self.is_pending_confirmation() {
            self.refresh();
        }
    }

    pub(crate) fn is_sandboxed(&self) -> bool {
        self.dictionaries.is_none()
    }

    pub(crate) fn refresh_converter(&mut self) {
        self.converter = crate::simplify::current();
    }

    fn converter(&self) -> Option<&crate::simplify::Converter> {
        self.simplification.then_some(self.converter.as_ref())
    }

    fn local_dictionary(&self) -> &Dictionary {
        self.dictionaries
            .as_ref()
            .and_then(|dictionaries| dictionaries.table(self.input_mode))
            .map(Arc::as_ref)
            .expect("本機候選需要本機字庫")
    }

    pub(crate) fn stroke_input(&self) -> bool {
        !self.ascii_mode && self.input_mode == InputMode::Stroke
    }

    pub(crate) fn needs_local_phonetics(&self, key: Key) -> bool {
        !self.is_sandboxed()
            && !self.ascii_mode
            && (self.homophone_anchor().is_some()
                || (!self.raw.is_empty() && matches!(key, Key::Letter('z' | 'Z')))
                || (self.input_mode == InputMode::Jyutping
                    && (!self.raw.is_empty() || matches!(key, Key::Letter(_)))))
    }

    pub(crate) fn set_fuzzy(&mut self, fuzzy: Arc<crate::homophone::Fuzzy>) {
        self.fuzzy = Some(fuzzy);
    }

    pub(crate) fn set_modes(&mut self, modes: crate::broker::Modes) {
        self.ascii_mode = modes.ascii;
        self.startup_ascii = modes.startup_ascii;
        if !self.is_composing() {
            self.input_mode = modes.input_mode;
        }
        let changed =
            self.simplification != modes.simplified || self.fuzzy_enabled != modes.fuzzy_enabled;
        self.simplification = modes.simplified;
        self.fuzzy_enabled = modes.fuzzy_enabled;
        if changed && self.is_composing() && !self.is_pending_confirmation() {
            self.refresh();
        }
    }

    pub(crate) fn is_composing(&self) -> bool {
        !self.raw.is_empty() || self.punctuation.is_some()
    }

    pub(crate) fn is_pending_confirmation(&self) -> bool {
        self.confirmation.is_some()
    }

    pub(crate) fn confirmation_selection(&self) -> Option<usize> {
        self.confirmation.as_ref()?.selection
    }

    pub(crate) fn raw_text(&self) -> String {
        let mut text = self
            .punctuation
            .as_ref()
            .map_or_else(String::new, |p| p.raw.clone());
        text.push_str(&self.raw);
        text
    }

    pub(crate) fn close_menu(&mut self) -> bool {
        std::mem::take(&mut self.menu_open)
    }
    pub(crate) fn page(&self) -> usize {
        self.current_selection() / self.page_size()
    }

    pub(crate) fn page_size(&self) -> usize {
        if self.input_mode != InputMode::Cangjie && self.punctuation_candidates().is_none() {
            9
        } else {
            2
        }
    }

    pub(crate) fn ui_count(&self) -> usize {
        if self.menu_open {
            SWITCHES.len()
        } else if self.shows_lookup_message() {
            1
        } else {
            self.current_count()
        }
    }

    pub(crate) fn ui_selection(&self) -> Option<usize> {
        if self.menu_open {
            Some(self.menu_selected)
        } else if !self.is_pending_confirmation() && self.current_count() > 0 {
            Some(self.current_selection())
        } else {
            None
        }
    }

    pub(crate) fn ui_text(&self, index: usize) -> Option<String> {
        if self.menu_open {
            let (name, state) = self.switch_labels(*SWITCHES.get(index)?);
            return Some(format!("{name}　{state}"));
        }
        if index == 0 && self.shows_lookup_message() {
            return Some(self.lookup_message().to_owned());
        }
        if let Some(strokes) = &self.remote_strokes {
            return strokes.ui_preview(index);
        }
        self.candidate_text(index)
    }

    pub(crate) fn prepare_ui_candidates(&self) {
        if !self.menu_open {
            if let Some(strokes) = &self.remote_strokes {
                strokes.prepare_ui();
            }
        }
    }

    pub(crate) fn same_ui_strings(&self, other: &Self) -> bool {
        if self.menu_open != other.menu_open {
            return false;
        }
        if self.menu_open {
            return SWITCHES
                .iter()
                .all(|&switch| self.switch_labels(switch) == other.switch_labels(switch));
        }
        if self.is_pending_confirmation() || other.is_pending_confirmation() {
            return self
                .confirmation
                .as_ref()
                .map(|state| state.choices.as_ref())
                == other
                    .confirmation
                    .as_ref()
                    .map(|state| state.choices.as_ref());
        }
        let message = |session: &Self| {
            session
                .shows_lookup_message()
                .then(|| session.lookup_message())
        };
        if self.shows_lookup_message() || other.shows_lookup_message() {
            return message(self) == message(other);
        }
        if let (Some(left), Some(right)) = (&self.remote_strokes, &other.remote_strokes) {
            return Arc::ptr_eq(left, right);
        }
        self.remote_strokes.is_none()
            && other.remote_strokes.is_none()
            && self.punctuation_candidates().map(|p| p.choices)
                == other.punctuation_candidates().map(|p| p.choices)
            && Arc::ptr_eq(&self.matches, &other.matches)
            && self.simplification == other.simplification
            && (!self.simplification || Arc::ptr_eq(&self.converter, &other.converter))
            && self.input_mode == other.input_mode
    }

    pub(crate) fn ui_set_selection(&mut self, index: usize) -> Option<Edit> {
        if self.menu_open {
            if index >= SWITCHES.len() {
                return None;
            }
            self.menu_selected = index;
            return Some(Edit::None);
        }
        if index >= self.current_count() {
            return None;
        }
        if let Some(confirmation) = &mut self.confirmation {
            confirmation.selection = Some(index);
            return Some(Edit::None);
        }
        self.set_current_selection(index);
        Some(self.selection_changed().edit)
    }

    pub(crate) fn candidates(&self) -> Vec<CandidateView> {
        if !self.is_composing() {
            return Vec::new();
        }
        if self.shows_lookup_message() {
            return vec![CandidateView {
                text: self.lookup_message().to_owned(),
                selected: true,
            }];
        }
        let size = self.page_size();
        let first = self.page() * size;
        let selected = (!self.is_pending_confirmation()).then(|| self.current_selection());
        (first..(first + size).min(self.current_count()))
            .filter_map(|index| {
                self.candidate_text(index).map(|text| CandidateView {
                    text,
                    selected: Some(index) == selected,
                })
            })
            .collect()
    }

    fn punctuation_candidates(&self) -> Option<&PunctuationState> {
        if self.raw.is_empty() {
            self.punctuation.as_ref()
        } else {
            None
        }
    }

    fn candidate_text(&self, index: usize) -> Option<String> {
        if let Some(confirmation) = &self.confirmation {
            confirmation
                .choices
                .get(index)
                .map(|text| preview(text, self.input_mode))
        } else if let Some(punctuation) = self.punctuation_candidates() {
            punctuation
                .choices
                .get(index)
                .map(|text| (*text).to_owned())
        } else if let Some(strokes) = &self.remote_strokes {
            strokes.preview(index)
        } else {
            self.matches
                .get(index)
                .map(|entry| self.match_display(entry))
        }
    }

    fn shows_lookup_message(&self) -> bool {
        self.current_count() == 0
            && self.is_composing()
            && (self.lookup_failed
                || self.raw.len() <= 6
                || self.homophone_anchor().is_some()
                || matches!(self.input_mode, InputMode::Stroke | InputMode::Jyutping))
    }

    fn current_selection(&self) -> usize {
        self.punctuation_candidates()
            .map_or(self.selected, |punctuation| punctuation.selected)
    }

    fn current_count(&self) -> usize {
        if let Some(confirmation) = &self.confirmation {
            confirmation.choices.len()
        } else if let Some(punctuation) = self.punctuation_candidates() {
            punctuation.choices.len()
        } else {
            self.remote_strokes
                .as_ref()
                .map_or(self.matches.len(), |strokes| strokes.count)
        }
    }

    fn set_current_selection(&mut self, value: usize) {
        match &mut self.punctuation {
            Some(punctuation) if self.raw.is_empty() => punctuation.selected = value,
            _ => self.selected = value,
        }
    }

    fn selected_punctuation(&self) -> &str {
        self.punctuation
            .as_ref()
            .map_or("", |p| p.choices[p.selected])
    }

    pub(crate) fn accepts(&self, key: Key) -> bool {
        if self.is_pending_confirmation() {
            return matches!(key, Key::Select(0 | 1) | Key::SelectCandidate(0 | 1));
        }
        if matches!(key, Key::ToggleMode | Key::ToggleSimplification | Key::Menu) || self.menu_open
        {
            return true;
        }
        if self.is_composing() {
            return true;
        }
        match key {
            Key::Numpad(ch) => self.stroke_input() && stroke_key(ch).is_some(),
            Key::Letter(ch) => ch.is_ascii_alphabetic() && (!self.ascii_mode || self.full_shape),
            Key::Symbol(ch) => {
                punctuation::mapping(ch, self.ascii_mode, self.full_shape, self.ascii_punct)
                    .is_some()
            }
            Key::Space => {
                punctuation::mapping(' ', self.ascii_mode, self.full_shape, self.ascii_punct)
                    .is_some()
            }
            _ => false,
        }
    }

    pub(crate) fn handle(&mut self, key: Key) -> Outcome {
        if !self.accepts(key) {
            return Outcome::pass();
        }
        if self.is_pending_confirmation() {
            if let Key::Select(index) | Key::SelectCandidate(index) = key {
                return Outcome::handled(self.finish_confirmation(index).expect("候選等待確認"));
            }
        }
        if key == Key::Menu {
            self.menu_open = !self.menu_open;
            return Outcome::handled(Edit::None);
        }
        if key == Key::ToggleSimplification {
            return self.toggle_option(Switch::Simplification);
        }
        if self.menu_open {
            return self.handle_menu(key);
        }
        match key {
            Key::ToggleMode => self.toggle_ascii(),
            Key::ToggleSimplification => unreachable!(),
            Key::Menu => unreachable!(),
            Key::Numpad(ch) if !self.stroke_input() || stroke_key(ch).is_none() => {
                Outcome::handled(Edit::None)
            }
            Key::Letter(ch) | Key::Numpad(ch) => self.append_key(ch),
            Key::Backspace => {
                if self.raw.is_empty() {
                    return self.cancel_composition();
                }
                self.raw.pop();
                self.homophone_frames.pop();
                self.refresh();
                self.restore_homophone_selection();
                if self.is_composing() {
                    Outcome::handled(Edit::Preedit(self.preedit()))
                } else {
                    Outcome::handled(Edit::Cancel)
                }
            }
            Key::Escape => self.cancel_composition(),
            Key::Enter => {
                let raw = self.raw_text();
                self.reset_preedit();
                Outcome::handled(if raw.is_empty() {
                    Edit::None
                } else {
                    Edit::Commit(raw)
                })
            }
            Key::Space => {
                if !self.is_composing() {
                    self.insert_symbol(' ')
                } else if self.current_count() == 0 {
                    self.reset_preedit();
                    Outcome::handled(Edit::Cancel)
                } else if let Some(outcome) = self.begin_confirmation() {
                    outcome
                } else {
                    self.commit_index(self.current_selection())
                }
            }
            Key::Select(position) => {
                let size = self.page_size();
                let index = self.page() * size + position;
                if position < size && index < self.current_count() {
                    self.commit_index(index)
                } else {
                    Outcome::handled(Edit::None)
                }
            }
            Key::SelectCandidate(index) if index < self.current_count() => self.commit_index(index),
            Key::SelectCandidate(_) => Outcome::handled(Edit::None),
            Key::Previous => {
                self.used_arrow = true;
                self.set_current_selection(self.current_selection().saturating_sub(1));
                self.selection_changed()
            }
            Key::Next => {
                self.used_arrow = true;
                self.set_current_selection(
                    (self.current_selection() + 1).min(self.current_count().saturating_sub(1)),
                );
                self.selection_changed()
            }
            Key::Symbol(ch) => {
                if self.is_composing() {
                    Outcome::handled(Edit::None)
                } else {
                    self.insert_symbol(ch)
                }
            }
            Key::Block => Outcome::handled(Edit::None),
        }
    }

    fn append_key(&mut self, ch: char) -> Outcome {
        if self.ascii_mode {
            return self.insert_symbol(ch);
        }
        if self.raw.len() >= crate::dictionary::MAX_CODE_LEN {
            return Outcome::handled(Edit::None);
        }
        if self.input_mode != InputMode::Jyutping {
            self.advance_homophone(ch);
        }
        self.raw.push(ch);
        self.refresh();
        Outcome::handled(Edit::Preedit(self.preedit()))
    }

    fn toggle_ascii(&mut self) -> Outcome {
        self.ascii_mode = !self.ascii_mode;
        if self.ascii_mode && self.is_composing() {
            let raw = self.raw_text();
            self.reset_preedit();
            Outcome::handled(Edit::Commit(raw))
        } else {
            Outcome::handled(Edit::None)
        }
    }

    fn insert_symbol(&mut self, ch: char) -> Outcome {
        match punctuation::mapping(ch, self.ascii_mode, self.full_shape, self.ascii_punct) {
            Some(Mapping::Insert(text)) => Outcome::handled(Edit::Insert(text.to_owned())),
            Some(Mapping::FullWidth(ch)) => Outcome::handled(Edit::Insert(ch.to_string())),
            Some(Mapping::Quote(open, close, double)) => {
                let close_next = if double {
                    &mut self.double_quote_close
                } else {
                    &mut self.single_quote_close
                };
                let text = if *close_next { close } else { open };
                *close_next = !*close_next;
                Outcome::handled(Edit::Insert(text.to_owned()))
            }
            Some(Mapping::Choices(choices)) => {
                self.punctuation = Some(PunctuationState {
                    raw: ch.to_string(),
                    choices,
                    selected: 0,
                });
                Outcome::handled(Edit::Preedit(choices[0].to_owned()))
            }
            None => Outcome::pass(),
        }
    }

    fn selection_changed(&mut self) -> Outcome {
        if self.raw.is_empty() && self.punctuation.is_some() {
            Outcome::handled(Edit::Preedit(self.preedit()))
        } else if self
            .remote_strokes
            .as_ref()
            .is_some_and(|strokes| strokes.preview(self.selected).is_none())
        {
            self.refresh_remote_selection()
        } else {
            Outcome::handled(Edit::None)
        }
    }

    fn commit_index(&mut self, index: usize) -> Outcome {
        let mut text = self.selected_punctuation().to_owned();
        let mut batch_candidate = false;
        if let Some(punctuation) = self.punctuation_candidates() {
            text = punctuation.choices[index].to_owned();
        } else if let Some(strokes) = &self.remote_strokes {
            match crate::broker::resolve(strokes.snapshot, index as u32) {
                Ok(selected) => text.push_str(&selected),
                Err(_) => return self.refresh_remote_selection(),
            }
        } else {
            let item = &self.matches[index];
            batch_candidate = match item {
                Match::Local(item) => self.local_dictionary().is_custom(*item),
                Match::Remote { .. } => self.input_mode == InputMode::Jyutping,
                Match::Generated {
                    command: Command::ClipboardRaw | Command::ClipboardConverted,
                    ..
                } => true,
                _ => false,
            };
            match item {
                Match::Local(_) | Match::Homophone { .. } | Match::Generated { .. } => {
                    text.push_str(&self.match_text(item))
                }
                Match::Remote {
                    snapshot, index, ..
                } => match crate::broker::resolve(*snapshot, *index) {
                    Ok(selected) => text.push_str(&selected),
                    Err(_) => return self.refresh_remote_selection(),
                },
            }
        }
        self.reset_preedit();
        Outcome::handled(if batch_candidate {
            Edit::CommitCandidate(text)
        } else {
            Edit::Commit(text)
        })
    }

    fn begin_confirmation(&mut self) -> Option<Outcome> {
        if self.input_mode != InputMode::Cangjie
            || self.used_arrow
            || self.selected != 0
            || self.punctuation.is_some()
        {
            return None;
        }
        let ordinary_complete = |item: &Match| match item {
            Match::Local(item) => self.local_dictionary().is_ordinary_complete(*item),
            Match::Remote {
                ordinary_complete, ..
            } => *ordinary_complete,
            Match::Generated { .. } | Match::Homophone { .. } => false,
        };
        let first = self
            .matches
            .first()
            .filter(|item| ordinary_complete(item))?;
        let second = self
            .matches
            .iter()
            .skip(1)
            .find(|item| ordinary_complete(item))?;
        let text = |item: &Match| match item {
            Match::Remote {
                snapshot, index, ..
            } => crate::broker::resolve(*snapshot, *index),
            _ => Ok(self.match_text(item).into_owned()),
        };
        let (Ok(first), Ok(second)) = (text(first), text(second)) else {
            return Some(self.refresh_remote_selection());
        };
        let preedit = first.clone();
        self.confirmation = Some(Confirmation {
            choices: Arc::new([first, second]),
            selection: None,
        });
        Some(Outcome::handled(Edit::Preedit(preedit)))
    }

    fn finish_confirmation(&mut self, index: usize) -> Option<Edit> {
        let confirmation = self.confirmation.take()?;
        let text = confirmation.choices[index].clone();
        self.reset_preedit();
        Some(Edit::Commit(text))
    }

    fn refresh_remote_selection(&mut self) -> Outcome {
        // 服務重啟或快照淘汰後重新查碼。由使用者確認新版排序再選一次。
        self.refresh();
        Outcome::handled(Edit::CandidatesRefreshed)
    }

    fn lookup_message(&self) -> &'static str {
        if self.lookup_failed {
            "「字庫未連線」"
        } else {
            "「輸入錯誤」"
        }
    }

    fn cancel_composition(&mut self) -> Outcome {
        let edit = if self.is_composing() {
            Edit::Cancel
        } else {
            Edit::None
        };
        self.reset_preedit();
        Outcome::handled(edit)
    }

    pub(crate) fn reset_preedit(&mut self) {
        self.raw.clear();
        self.punctuation = None;
        self.confirmation = None;
        self.matches = Arc::default();
        self.remote_strokes = None;
        self.lookup_failed = false;
        self.selected = 0;
        self.used_arrow = false;
        self.homophone_frames.clear();
        self.clipboard_snapshot = None;
    }

    fn preedit(&self) -> String {
        if let Some(confirmation) = &self.confirmation {
            return confirmation.choices[0].clone();
        }
        let prefix = self.selected_punctuation();
        if self.input_mode == InputMode::Jyutping {
            return format!("{prefix}{}", self.raw.to_ascii_lowercase());
        }
        if self.raw.is_empty() {
            return prefix.to_owned();
        }
        if let Some(anchor) = self.homophone_anchor() {
            if !self.matches.is_empty() || self.raw.len() > 6 {
                let suffix = self.raw[anchor.command_start..].to_ascii_lowercase();
                return format!("{prefix}{}{suffix}", radicals(&anchor.reverse));
            }
        }
        if self.input_mode == InputMode::Stroke {
            let strokes: Option<String> = self
                .raw
                .chars()
                .map(|key| stroke_key(key).map(|(_, display)| display))
                .collect();
            return format!("{prefix}{}", strokes.as_deref().unwrap_or(&self.raw));
        }
        if self.matches.is_empty() && self.raw.len() > 6 {
            return format!("{prefix}{}", self.raw);
        }
        format!("{prefix}{}", radicals(&self.raw))
    }
}

fn radicals(code: &str) -> String {
    code.bytes()
        .map(|ch| {
            let ch = ch.to_ascii_lowercase();
            if ch.is_ascii_lowercase() {
                RADICALS[(ch - b'a') as usize]
            } else {
                ch as char
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
