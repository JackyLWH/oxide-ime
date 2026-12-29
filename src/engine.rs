//! 組字狀態、按鍵及候選，供原生 TSF 與隔離測試共用。
mod composition;
mod homophones;
mod lookup;
mod options;
mod smart;

use composition::Composition;
pub(crate) use composition::Preedit;
use homophones::HomophoneFrame;
use options::Switch;
pub(crate) use options::{SwitchView, SWITCH_ROWS};

use crate::broker::Prediction;
use crate::commands::{self, Command, CommandProvider};
use crate::dictionary::{
    stroke_code_for_key, Dictionaries, Dictionary, DictionaryMatch, InputMode,
};
use crate::punctuation::{self, Mapping};
use crate::smart::CandidateContext;
use std::sync::Arc;
use unicode_segmentation::UnicodeSegmentation;

const PREVIEW_LIMIT: usize = 20;

/// 候選框只取得縮略文字；實際提交仍使用未截斷的字串。
pub(crate) fn preview(text: &str, mode: InputMode) -> String {
    let suffix = match mode {
        InputMode::Cangjie | InputMode::Jyutping => "…",
        InputMode::Quick | InputMode::Stroke => "...",
    };
    let mut graphemes = text.graphemes(true);
    let mut result = String::new();
    for grapheme in graphemes.by_ref().take(PREVIEW_LIMIT) {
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
    FinalizeCandidate(usize),
    MoveCaret(bool),
    MoveBoundary(bool),
    MovePage(bool),
    Previous,
    Next,
    Block,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    None,
    CandidatesRefreshed(Option<Preedit>),
    Inspect,
    Preedit(Preedit),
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
    /// 有讀音時按顯示文字逐字對齊，僅供候選視窗繪製。
    pub readings: Vec<Option<Arc<str>>>,
}

#[derive(Clone)]
struct PunctuationState {
    raw: String,
    choices: &'static [&'static str],
    selected: usize,
}

enum Match {
    Local(DictionaryMatch),
    Smart(crate::smart::Candidate),
    Jyutping(crate::homophone::JyutpingCandidate),
    Remote {
        preview: Arc<str>,
        snapshot: u64,
        index: u32,
    },
    Homophone {
        original: Arc<str>,
        text: Arc<str>,
        comment: Arc<str>,
        reading: Arc<str>,
    },
    Generated {
        text: Arc<str>,
        comment: &'static str,
        command: Command,
    },
}

#[derive(Clone, Copy)]
enum LookupFailure {
    Unavailable,
    SearchLimit,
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
    pub prediction: Prediction,
    candidate_context: CandidateContext,
    word_scores: Option<(CandidateContext, Arc<crate::smart::ContextScores>)>,
    fuzzy: Option<Arc<crate::homophone::Fuzzy>>,
    punctuation: Option<PunctuationState>,
    single_quote_close: bool,
    double_quote_close: bool,
    raw: String,
    matches: Arc<[Match]>,
    remote_strokes: Option<Arc<crate::broker::RemoteStrokePages>>,
    lookup_failure: Option<LookupFailure>,
    selected: usize,
    homophone_frames: Vec<HomophoneFrame>,
    command_provider: Arc<dyn CommandProvider>,
    clipboard_snapshot: Option<Option<Arc<commands::ClipboardSnapshot>>>,
    composition: Composition,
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
            prediction: Prediction::default(),
            candidate_context: CandidateContext::default(),
            word_scores: None,
            fuzzy: None,
            punctuation: None,
            single_quote_close: false,
            double_quote_close: false,
            raw: String::new(),
            matches: Arc::default(),
            remote_strokes: None,
            lookup_failure: None,
            selected: 0,
            homophone_frames: Vec::new(),
            command_provider: Arc::new(commands::WindowsCommands { sandboxed }),
            clipboard_snapshot: None,
            composition: Composition::default(),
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
        if changed && !self.raw.is_empty() {
            self.composition.invalidate_boundaries();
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

    pub(crate) fn has_candidate_context(&self) -> bool {
        !self.candidate_context.is_empty()
    }

    pub(crate) fn clear_candidate_context(&mut self) {
        self.candidate_context = CandidateContext::default();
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
            self.menu_selected = self.menu_selected.min(self.switches().len() - 1);
        }
        let changed = self.simplification != modes.simplified
            || self.fuzzy_enabled != modes.fuzzy_enabled
            || self.prediction.enabled(self.input_mode)
                != modes.prediction.enabled(self.input_mode)
            || self.prediction.context_enabled(self.input_mode)
                != modes.prediction.context_enabled(self.input_mode);
        self.simplification = modes.simplified;
        self.fuzzy_enabled = modes.fuzzy_enabled;
        self.prediction = modes.prediction;
        if !self.prediction.uses_context() {
            self.clear_candidate_context();
        }
        if changed && self.is_composing() {
            self.composition.invalidate_boundaries();
            self.refresh();
        }
    }

    pub(crate) fn is_composing(&self) -> bool {
        !self.raw.is_empty() || self.punctuation.is_some()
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
        if self.punctuation_candidates().is_none()
            && (self.input_mode != InputMode::Cangjie || self.homophone_anchor().is_some())
        {
            9
        } else {
            2
        }
    }

    pub(crate) fn ui_count(&self) -> usize {
        if self.menu_open {
            self.switches().len()
        } else if self.shows_lookup_message() {
            1
        } else {
            self.current_count()
        }
    }

    pub(crate) fn ui_selection(&self) -> Option<usize> {
        if self.menu_open {
            Some(self.menu_selected)
        } else if self.current_count() > 0 {
            Some(self.current_selection())
        } else {
            None
        }
    }

    pub(crate) fn ui_text(&self, index: usize) -> Option<String> {
        if self.menu_open {
            let (name, state) = self.switch_labels(*self.switches().get(index)?);
            return Some(format!("{name}　{state}"));
        }
        if index == 0 && self.shows_lookup_message() {
            return Some(self.lookup_message());
        }
        if let Some(strokes) = &self.remote_strokes {
            return strokes
                .ui_preview(index)
                .map(|text| self.with_confirmed(text));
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
            return self.switches() == other.switches()
                && self
                    .switches()
                    .iter()
                    .all(|&switch| self.switch_labels(switch) == other.switch_labels(switch));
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
            if index >= self.switches().len() {
                return None;
            }
            self.menu_selected = index;
            return Some(Edit::None);
        }
        if index >= self.current_count() {
            return None;
        }
        Some(self.change_selection(index).edit)
    }

    pub(crate) fn candidates(&self) -> Vec<CandidateView> {
        if !self.is_composing() {
            return Vec::new();
        }
        if self.shows_lookup_message() {
            return vec![CandidateView {
                text: self.lookup_message(),
                selected: true,
                readings: Vec::new(),
            }];
        }
        let size = self.page_size();
        let first = self.page() * size;
        let selected = self.current_selection();
        (first..(first + size).min(self.current_count()))
            .filter_map(|index| {
                self.candidate_text(index).map(|text| CandidateView {
                    readings: self.candidate_readings(index, &text),
                    text,
                    selected: index == selected,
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
        if let Some(punctuation) = self.punctuation_candidates() {
            punctuation
                .choices
                .get(index)
                .map(|text| (*text).to_owned())
        } else if let Some(strokes) = &self.remote_strokes {
            strokes.preview(index).map(|text| self.with_confirmed(text))
        } else if self.confirmed_only() {
            (index == 0).then(|| self.composition.prefix())
        } else {
            self.matches
                .get(index)
                .map(|entry| self.with_confirmed(self.match_display(entry)))
        }
    }

    fn with_confirmed(&self, text: String) -> String {
        if self.composition.start() == 0 {
            return text;
        }
        let mut prefix = self.composition.prefix();
        prefix.push_str(&text);
        prefix
    }

    fn confirmed_only(&self) -> bool {
        self.composition.start() != 0 && self.composition.start() == self.raw.len()
    }

    fn shows_lookup_message(&self) -> bool {
        self.current_count() == 0
            && !self.left_code().is_empty()
            && (self.lookup_failure.is_some()
                || !self.long_shape_code()
                || self.smart_mode()
                || self.composition.start() != 0
                || self.homophone_anchor().is_some()
                || matches!(self.input_mode, InputMode::Stroke | InputMode::Jyutping))
    }

    fn long_shape_code(&self) -> bool {
        let threshold = if self.input_mode == InputMode::Quick
            && !self.smart_mode()
            && self.homophone_anchor().is_none()
        {
            3
        } else {
            6
        };
        self.left_code().len() > threshold
    }

    fn current_selection(&self) -> usize {
        self.punctuation_candidates()
            .map_or(self.selected, |punctuation| punctuation.selected)
    }

    fn current_count(&self) -> usize {
        if let Some(punctuation) = self.punctuation_candidates() {
            punctuation.choices.len()
        } else if self.confirmed_only() {
            1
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
        if let Key::MoveCaret(_) = key {
            return self.can_move_caret();
        }
        if matches!(key, Key::ToggleMode | Key::ToggleSimplification | Key::Menu) || self.menu_open
        {
            return true;
        }
        if self.is_composing() {
            return true;
        }
        match key {
            Key::Numpad(ch) => self.stroke_input() && stroke_code_for_key(ch).is_some(),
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
        let outcome = self.handle_key(key);
        if self.prediction.uses_context() {
            match &outcome.edit {
                Edit::Commit(text) | Edit::CommitCandidate(text) | Edit::Insert(text) => {
                    self.candidate_context.record(text);
                }
                Edit::Cancel => self.clear_candidate_context(),
                _ if !outcome.handled || key == Key::ToggleMode => self.clear_candidate_context(),
                _ => {}
            }
        }
        outcome
    }

    fn handle_key(&mut self, key: Key) -> Outcome {
        if !self.accepts(key) {
            return Outcome::pass();
        }
        match key {
            Key::Menu => {
                self.menu_open = !self.menu_open;
                Outcome::handled(Edit::None)
            }
            Key::ToggleSimplification => self.toggle_option(Switch::Simplification),
            key if self.menu_open => self.handle_menu(key),
            Key::ToggleMode => self.toggle_ascii(),
            Key::Numpad(ch) if !self.stroke_input() || stroke_code_for_key(ch).is_none() => {
                Outcome::handled(Edit::None)
            }
            Key::Letter(ch) | Key::Numpad(ch) => self.append_key(ch),
            Key::MoveCaret(left) => self.move_caret(left),
            Key::MoveBoundary(left) => self.move_boundary(left),
            Key::MovePage(up) => self.move_candidate_page(up),
            Key::Backspace => self.backspace(),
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
                } else if self.current_count() > 0 {
                    self.commit_index(self.current_selection())
                } else if self.left_code().is_empty() && self.composition.has_suffix() {
                    Outcome::handled(Edit::None)
                } else {
                    self.space_on_message()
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
            Key::SelectCandidate(index) | Key::FinalizeCandidate(index)
                if index < self.current_count() =>
            {
                self.commit_index(index)
            }
            Key::SelectCandidate(_) | Key::FinalizeCandidate(_) => Outcome::handled(Edit::None),
            Key::Previous => self.change_selection(self.current_selection().saturating_sub(1)),
            Key::Next => self.change_selection(
                (self.current_selection() + 1).min(self.current_count().saturating_sub(1)),
            ),
            Key::Symbol(ch) => {
                if ch == '\'' && self.can_separate() {
                    self.append_key(ch)
                } else if self.is_composing() {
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
        if !self.smart_mode()
            && self.raw.len() - self.composition.start() >= crate::dictionary::MAX_CODE_LEN
        {
            return Outcome::handled(Edit::None);
        }
        // 末尾的分隔符等候下一個字，沿用目前候選及選取位置。
        let separator = ch == '\'';
        if self.composition.has_suffix() {
            self.homophone_frames.clear();
        } else if self.input_mode != InputMode::Jyutping {
            self.advance_homophone(ch);
        }
        self.insert_code(ch);
        if !separator || self.composition.has_suffix() {
            self.refresh();
        }
        self.update_preedit()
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
                self.update_preedit()
            }
            None => Outcome::pass(),
        }
    }

    fn move_candidate_page(&mut self, up: bool) -> Outcome {
        let page = self.page();
        let size = self.page_size();
        let last = self.current_count().saturating_sub(1) / size;
        let target = if up {
            page.saturating_sub(1)
        } else {
            (page + 1).min(last)
        };
        if target == page {
            Outcome::handled(Edit::None)
        } else {
            self.change_selection(target * size)
        }
    }

    fn change_selection(&mut self, index: usize) -> Outcome {
        if index != self.current_selection() {
            self.composition.invalidate_boundaries();
        }
        let previous = self.preedit_view();
        self.set_current_selection(index);
        let preedit = self.preedit_view();
        if previous != preedit {
            Outcome::handled(Edit::Preedit(preedit))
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
        if self.confirmed_only() {
            return self.finish_candidate("", false);
        }
        if let Some(punctuation) = self.punctuation_candidates() {
            let text = punctuation.choices[index].into();
            self.reset_preedit();
            return Outcome::handled(Edit::Commit(text));
        }
        let (text, batch) = if let Some(strokes) = &self.remote_strokes {
            match crate::broker::resolve(strokes.snapshot, index as u32) {
                Ok(selected) => (selected, false),
                Err(_) => return self.refresh_remote_selection(),
            }
        } else {
            let item = &self.matches[index];
            let batch = match item {
                Match::Local(item) => self.local_dictionary().is_custom(*item),
                Match::Remote { .. } => self.input_mode == InputMode::Jyutping,
                Match::Generated {
                    command: Command::ClipboardRaw | Command::ClipboardConverted,
                    ..
                } => true,
                _ => false,
            };
            let text = match item {
                Match::Remote {
                    snapshot, index, ..
                } => match crate::broker::resolve(*snapshot, *index) {
                    Ok(selected) => selected,
                    Err(_) => return self.refresh_remote_selection(),
                },
                _ => self.match_text(item).into_owned(),
            };
            (text, batch)
        };
        if self.composition.has_suffix() {
            let readings = self
                .matches
                .get(index)
                .map_or_else(Vec::new, |item| Self::readings_for_match(item, &text));
            let remote = matches!(self.matches.get(index), Some(Match::Remote { .. }));
            self.confirm_part(text, readings, batch, remote)
        } else {
            self.finish_candidate(&text, batch)
        }
    }

    fn refresh_remote_selection(&mut self) -> Outcome {
        // 服務重啟或快照淘汰後重新查碼。由使用者確認新版排序再選一次。
        let previous = self.preedit_view();
        self.refresh();
        let preedit = self.preedit_view();
        Outcome::handled(Edit::CandidatesRefreshed(
            (previous != preedit).then_some(preedit),
        ))
    }

    fn lookup_message(&self) -> String {
        let message = match self.lookup_failure {
            Some(LookupFailure::SearchLimit) => "「已達上限」",
            Some(LookupFailure::Unavailable) => "「字庫未連線」",
            None => "「輸入錯誤」",
        };
        let mut text = self.composition.prefix();
        if let Some(prefix) = &self.composition.recovery {
            text.push_str(&prefix.text);
        }
        if !text.is_empty() {
            text.push('　');
        }
        text.push_str(message);
        text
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
        self.word_scores = None;
        self.raw.clear();
        self.punctuation = None;
        self.matches = Arc::default();
        self.remote_strokes = None;
        self.lookup_failure = None;
        self.selected = 0;
        self.homophone_frames.clear();
        self.clipboard_snapshot = None;
        self.composition = Composition::default();
    }

    #[cfg(test)]
    fn preedit(&self) -> String {
        self.preedit_view().text
    }
}

#[cfg(test)]
mod tests;
