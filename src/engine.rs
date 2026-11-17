//! 倉頡碼表及輸入狀態；不依賴 Windows UI，方便驗證查字與長詞條。
use crate::commands::{self, Command, CommandProvider};
use crate::punctuation::{self, Mapping};
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

const PAGE_SIZE: usize = 2;
const PREVIEW_LIMIT: usize = 20;
const SWITCHES: [Switch; 5] = [
    Switch::LimitChars,
    Switch::Simplification,
    Switch::AsciiMode,
    Switch::FullShape,
    Switch::AsciiPunct,
];
pub(crate) const DICTIONARY_FILES: [&str; 2] = ["cangjie3.dict.yaml", "cangjie3_custom.dict.yaml"];
const RADICALS: [char; 26] = [
    '日', '月', '金', '木', '水', '火', '土', '竹', '戈', '十', '大', '中', '一', '弓', '人', '心',
    '手', '口', '尸', '廿', '山', '女', '田', '難', '卜', '重',
];

#[derive(Debug)]
struct Entry {
    code: String,
    text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DictionaryMatch {
    entry: usize,
    form: usize,
}

#[derive(Debug)]
pub(crate) struct Dictionary {
    entries: Vec<Entry>,
    by_initial: [Vec<usize>; 26],
    remote: bool,
}

impl Dictionary {
    /// 讀取獨立專案中的兩份 RIME 格式字庫，保持來源次序。
    pub(crate) fn load(data_dir: &Path) -> Result<Self, String> {
        Self::load_tables(data_dir, true)
    }

    pub(crate) fn load_tables(data_dir: &Path, include_custom: bool) -> Result<Self, String> {
        let mut tables = Vec::new();
        for name in DICTIONARY_FILES
            .into_iter()
            .take(if include_custom { 2 } else { 1 })
        {
            let path = data_dir.join(name);
            let content = std::fs::read_to_string(&path)
                .map_err(|err| format!("無法讀取 {}：{err}", path.display()))?;
            tables.push((name, content));
        }
        // 沙盒的基本字庫不含私人自訂表；只加入公開的內建命令標記。
        const SANDBOX_COMMANDS: &str = "---\n...\n__rime_clipboard_raw__\tzv\n__rime_clipboard_s2t__\tzv\n__rime_time__\tztime\n__rime_date__\tzdate\n";
        if !include_custom {
            tables.push(("sandbox-commands", SANDBOX_COMMANDS.to_owned()));
        }
        Self::parse(tables.iter().map(|(name, text)| (*name, text.as_str())))
    }

    fn parse<'a>(tables: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, String> {
        let mut entries = Vec::new();
        for (name, source) in tables {
            let mut in_body = false;
            for (line_number, line) in source.lines().enumerate() {
                if !in_body {
                    if line.trim_start_matches('\u{feff}') == "..." {
                        in_body = true;
                    }
                    continue;
                }
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let Some((text, code)) = line.split_once('\t') else {
                    return Err(format!("{name} 第 {} 行缺少編碼欄位", line_number + 1));
                };
                if text.is_empty()
                    || code.is_empty()
                    || !code.bytes().all(|b| b.is_ascii_lowercase())
                {
                    return Err(format!("{name} 第 {} 行的詞條或編碼無效", line_number + 1));
                }
                entries.push(Entry {
                    code: code.to_owned(),
                    text: text.to_owned(),
                });
            }
            if !in_body {
                return Err(format!("{name} 缺少字庫表頭結束標記"));
            }
        }
        let mut by_initial: [Vec<usize>; 26] = std::array::from_fn(|_| Vec::new());
        for (index, entry) in entries.iter().enumerate() {
            by_initial[(entry.code.as_bytes()[0] - b'a') as usize].push(index);
        }
        for indices in &mut by_initial {
            indices.sort_by(|&left, &right| {
                let a = &entries[left].code;
                let b = &entries[right].code;
                a.len()
                    .cmp(&b.len())
                    .then_with(|| a.cmp(b))
                    .then_with(|| left.cmp(&right))
            });
        }
        Ok(Self {
            entries,
            by_initial,
            remote: false,
        })
    }

    pub(crate) fn remote() -> Self {
        Self {
            entries: Vec::new(),
            by_initial: std::array::from_fn(|_| Vec::new()),
            remote: true,
        }
    }

    pub(crate) fn lookup(
        &self,
        prefix: &str,
        limit_chars: bool,
        simplification: bool,
    ) -> Vec<DictionaryMatch> {
        let Some(first) = prefix.as_bytes().first().copied() else {
            return Vec::new();
        };
        if !first.is_ascii_lowercase() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for &index in &self.by_initial[(first - b'a') as usize] {
            let entry = &self.entries[index];
            if entry.code.starts_with(prefix) && (!limit_chars || allowed_text(&entry.text)) {
                let forms = if simplification {
                    crate::simplify::candidate_forms(&entry.text)
                } else {
                    vec![entry.text.clone()]
                };
                for (form, text) in forms.into_iter().enumerate() {
                    if seen.insert(text) {
                        result.push(DictionaryMatch { entry: index, form });
                    }
                }
            }
        }
        result
    }

    fn render(&self, item: DictionaryMatch, simplification: bool) -> Cow<'_, str> {
        let text = self.entries[item.entry].text.as_str();
        if simplification {
            Cow::Owned(
                crate::simplify::candidate_forms(text)
                    .into_iter()
                    .nth(item.form)
                    .expect("候選轉換索引無效"),
            )
        } else {
            Cow::Borrowed(text)
        }
    }

    pub(crate) fn text(&self, item: DictionaryMatch, simplification: bool) -> String {
        decode_dictionary_text(&self.render(item, simplification))
    }

    pub(crate) fn original(&self, item: DictionaryMatch) -> String {
        decode_dictionary_text(&self.entries[item.entry].text)
    }

    pub(crate) fn command(&self, item: DictionaryMatch) -> Option<Command> {
        Command::from_marker(&self.entries[item.entry].text)
    }

    pub(crate) fn reverse(&self, text: &str) -> String {
        let mut seen = HashSet::new();
        self.entries
            .iter()
            .filter(|entry| {
                entry.text == text
                    || (entry.text.contains("\\n") && decode_dictionary_text(&entry.text) == text)
            })
            .filter_map(|entry| {
                seen.insert(entry.code.as_str())
                    .then_some(entry.code.as_str())
            })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// 與現有 `limit_chars` 預設值相同：保留 BMP 與指定 emoji 範圍。
fn allowed_text(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| (ch as u32) <= 0xffff || (0x1f000..=0x1ffff).contains(&(ch as u32)))
}

fn decode_dictionary_text(text: &str) -> String {
    if !text.contains("\\n") {
        return text.to_owned();
    }
    let mut chars = text.chars().peekable();
    let mut result = String::with_capacity(text.len());
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.peek().copied() {
                Some('n') => {
                    chars.next();
                    result.push('\n');
                }
                Some('\\') => {
                    chars.next();
                    result.push('\\');
                }
                _ => result.push(ch),
            }
        } else {
            result.push(ch);
        }
    }
    result
}

/// 候選框只取得縮略文字；實際提交仍使用未截斷的字串。
pub(crate) fn preview(text: &str) -> String {
    let mut chars = text.chars();
    let mut result = String::new();
    for ch in chars.by_ref().take(PREVIEW_LIMIT) {
        result.push(match ch {
            '\n' | '\r' => '↵',
            _ => ch,
        });
    }
    if chars.next().is_some() {
        result.push('…');
    }
    result
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Switch {
    LimitChars,
    Simplification,
    AsciiMode,
    FullShape,
    AsciiPunct,
    SandboxPrivate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Menu,
    StartReverse,
    ToggleReverseExact,
    ToggleMode,
    ToggleSimplification,
    ToggleOption(Switch),
    Letter(char),
    Symbol(char),
    Backspace,
    Escape,
    Enter,
    Space,
    Select(usize),
    Previous,
    Next,
    PreviousPage,
    NextPage,
    Block,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    None,
    Inspect,
    Preedit(String),
    Commit(String),
    Insert(String),
    Cancel,
    CancelExternal,
}

#[derive(Clone, Debug, PartialEq, Eq)]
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SwitchView {
    pub name: &'static str,
    pub state: &'static str,
    pub selected: bool,
}

#[derive(Clone)]
struct PunctuationState {
    raw: String,
    choices: &'static [&'static str],
    selected: usize,
}

#[derive(Clone)]
enum Match {
    Local(DictionaryMatch),
    Remote {
        preview: Arc<str>,
        snapshot: u64,
        index: u32,
    },
    Homophone {
        original: Arc<str>,
        text: Arc<str>,
        comment: Arc<str>,
    },
    Generated {
        text: Arc<str>,
        comment: &'static str,
    },
}

#[derive(Clone)]
struct HomophoneAnchor {
    source: Arc<str>,
    reverse: Arc<str>,
    command_start: usize,
}

#[derive(Clone, Default)]
struct HomophoneFrame {
    anchor: Option<Arc<HomophoneAnchor>>,
    tone_index: usize,
    selected: usize,
    selected_original: Option<Arc<str>>,
}

#[derive(Clone)]
pub(crate) struct Session {
    dictionary: Arc<Dictionary>,
    pub ascii_mode: bool,
    pub limit_chars: bool,
    pub simplification: bool,
    pub full_shape: bool,
    pub ascii_punct: bool,
    pub menu_open: bool,
    menu_selected: usize,
    private_enabled: bool,
    reverse_exact: Option<bool>,
    fuzzy: Option<Arc<crate::homophone::Fuzzy>>,
    punctuation: Option<PunctuationState>,
    single_quote_close: bool,
    double_quote_close: bool,
    raw: String,
    matches: Vec<Match>,
    lookup_failed: bool,
    selected: usize,
    homophone_frames: Vec<HomophoneFrame>,
    command_provider: Arc<dyn CommandProvider>,
    clipboard_snapshot: Option<Option<Arc<commands::ClipboardSnapshot>>>,
}

impl Session {
    pub(crate) fn new(dictionary: Arc<Dictionary>) -> Self {
        Self {
            dictionary,
            ascii_mode: true,
            limit_chars: true,
            simplification: false,
            full_shape: false,
            ascii_punct: true,
            menu_open: false,
            menu_selected: 0,
            private_enabled: false,
            reverse_exact: None,
            fuzzy: None,
            punctuation: None,
            single_quote_close: false,
            double_quote_close: false,
            raw: String::new(),
            matches: Vec::new(),
            lookup_failed: false,
            selected: 0,
            homophone_frames: Vec::new(),
            command_provider: Arc::new(commands::WindowsCommands),
            clipboard_snapshot: None,
        }
    }

    pub(crate) fn update_dictionary(&mut self, dictionary: Arc<Dictionary>) {
        if Arc::ptr_eq(&self.dictionary, &dictionary) {
            return;
        }
        self.dictionary = dictionary;
        if !self.raw.is_empty() {
            self.refresh();
        }
    }

    pub(crate) fn is_sandboxed(&self) -> bool {
        self.dictionary.remote
    }

    pub(crate) fn reverse_exact(&self) -> Option<bool> {
        self.reverse_exact
    }

    pub(crate) fn needs_local_phonetics(&self, key: Key) -> bool {
        !self.is_sandboxed()
            && (self.reverse_exact.is_some()
                || self.homophone_anchor().is_some()
                || matches!(key, Key::StartReverse | Key::Letter('z' | 'Z')))
    }

    pub(crate) fn set_fuzzy(&mut self, fuzzy: Arc<crate::homophone::Fuzzy>) {
        self.fuzzy = Some(fuzzy);
    }

    fn switches(&self) -> impl Iterator<Item = Switch> {
        SWITCHES
            .into_iter()
            .chain(self.is_sandboxed().then_some(Switch::SandboxPrivate))
    }

    fn switch_count(&self) -> usize {
        SWITCHES.len() + usize::from(self.is_sandboxed())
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

    pub(crate) fn reset_composition(&mut self) {
        self.clear();
    }
    pub(crate) fn close_menu(&mut self) {
        self.menu_open = false;
    }
    pub(crate) fn page(&self) -> usize {
        self.current_selection() / PAGE_SIZE
    }

    pub(crate) fn ui_count(&self) -> usize {
        if self.menu_open {
            self.switch_count()
        } else if self.current_count() == 0 {
            usize::from(
                self.is_composing()
                    && (self.raw.len() <= 6
                        || self.homophone_anchor().is_some()
                        || self.reverse_exact.is_some()),
            )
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
            return self
                .switch_items()
                .get(index)
                .map(|item| format!("{}　{}", item.name, item.state));
        }
        if self.current_count() == 0 {
            return (index == 0 && self.ui_count() == 1).then(|| self.lookup_message().into());
        }
        if self.raw.is_empty() {
            return self
                .punctuation
                .as_ref()?
                .choices
                .get(index)
                .map(|text| (*text).to_owned());
        }
        self.matches
            .get(index)
            .map(|entry| self.match_display(entry))
    }

    pub(crate) fn ui_set_selection(&mut self, index: usize) -> Option<Edit> {
        if self.menu_open {
            if index >= self.switch_count() {
                return None;
            }
            self.menu_selected = index;
            return Some(Edit::None);
        }
        if index >= self.current_count() {
            return None;
        }
        self.set_current_selection(index);
        Some(self.selection_changed().edit)
    }
    pub(crate) fn has_next_page(&self) -> bool {
        (self.page() + 1) * PAGE_SIZE < self.current_count()
    }

    pub(crate) fn candidates(&self) -> Vec<CandidateView> {
        if !self.is_composing() {
            return Vec::new();
        }
        if self.raw.is_empty() {
            if let Some(punctuation) = &self.punctuation {
                let first = self.page() * PAGE_SIZE;
                return punctuation
                    .choices
                    .iter()
                    .skip(first)
                    .take(PAGE_SIZE)
                    .enumerate()
                    .map(|(i, text)| CandidateView {
                        text: (*text).to_owned(),
                        selected: first + i == punctuation.selected,
                    })
                    .collect();
            }
        }
        if self.matches.is_empty() {
            return if self.raw.len() <= 6
                || self.homophone_anchor().is_some()
                || self.reverse_exact.is_some()
            {
                vec![CandidateView {
                    text: self.lookup_message().to_owned(),
                    selected: true,
                }]
            } else {
                Vec::new()
            };
        }
        let first = self.page() * PAGE_SIZE;
        self.matches
            .iter()
            .skip(first)
            .take(PAGE_SIZE)
            .enumerate()
            .map(|(position, entry)| CandidateView {
                text: self.match_display(entry),
                selected: first + position == self.selected,
            })
            .collect()
    }

    fn current_selection(&self) -> usize {
        if self.raw.is_empty() {
            if let Some(punctuation) = &self.punctuation {
                return punctuation.selected;
            }
        }
        self.selected
    }

    fn current_count(&self) -> usize {
        if self.raw.is_empty() {
            if let Some(punctuation) = &self.punctuation {
                return punctuation.choices.len();
            }
        }
        self.matches.len()
    }

    fn set_current_selection(&mut self, value: usize) {
        if self.raw.is_empty() {
            if let Some(punctuation) = &mut self.punctuation {
                punctuation.selected = value;
                return;
            }
        }
        self.selected = value;
    }

    fn selected_punctuation(&self) -> &str {
        self.punctuation
            .as_ref()
            .map_or("", |p| p.choices[p.selected])
    }

    pub(crate) fn switch_items(&self) -> Vec<SwitchView> {
        self.switches()
            .enumerate()
            .map(|(index, option)| {
                let (name, state) = match option {
                    Switch::LimitChars => (
                        "字集",
                        if self.limit_chars {
                            "香港字"
                        } else {
                            "全字"
                        },
                    ),
                    Switch::Simplification => {
                        ("繁簡", if self.simplification { "簡" } else { "繁" })
                    }
                    Switch::AsciiMode => ("中英", if self.ascii_mode { "英文" } else { "中文" }),
                    Switch::FullShape => ("字形", if self.full_shape { "全角" } else { "半角" }),
                    Switch::SandboxPrivate => {
                        ("私人詞典", if self.private_enabled { "開" } else { "關" })
                    }
                    Switch::AsciiPunct => ("標點", if self.ascii_punct { "．，" } else { "。，" }),
                };
                SwitchView {
                    name,
                    state,
                    selected: index == self.menu_selected,
                }
            })
            .collect()
    }

    pub(crate) fn accepts(&self, key: Key) -> bool {
        if matches!(
            key,
            Key::ToggleMode | Key::ToggleSimplification | Key::ToggleOption(_) | Key::Menu
        ) || self.menu_open
        {
            return true;
        }
        if key == Key::StartReverse {
            return !self.is_composing()
                && (!self.ascii_mode
                    || punctuation::mapping(
                        '`',
                        self.ascii_mode,
                        self.full_shape,
                        self.ascii_punct,
                    )
                    .is_some());
        }
        if key == Key::ToggleReverseExact {
            return self.reverse_exact.is_some() || self.is_composing();
        }
        if self.is_composing() || self.reverse_exact.is_some() {
            return true;
        }
        match key {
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
        if key == Key::Menu {
            self.menu_open = !self.menu_open;
            if self.menu_open && self.is_sandboxed() {
                self.private_enabled = crate::broker::private_enabled().unwrap_or(false);
            }
            return Outcome::handled(Edit::None);
        }
        if key == Key::ToggleSimplification {
            return self.toggle_option(Switch::Simplification);
        }
        if let Key::ToggleOption(index) = key {
            return self.toggle_option(index);
        }
        if self.menu_open {
            return match key {
                Key::Escape => {
                    self.menu_open = false;
                    Outcome::handled(Edit::None)
                }
                Key::Previous | Key::PreviousPage => {
                    self.menu_selected = self.menu_selected.saturating_sub(1);
                    Outcome::handled(Edit::None)
                }
                Key::Next | Key::NextPage => {
                    self.menu_selected = (self.menu_selected + 1).min(self.switch_count() - 1);
                    Outcome::handled(Edit::None)
                }
                Key::Select(index) if index < self.switch_count() => {
                    self.menu_selected = index;
                    self.toggle_menu(index)
                }
                Key::Space | Key::Enter => self.toggle_menu(self.menu_selected),
                Key::ToggleMode => self.toggle_ascii(),
                _ => Outcome::handled(Edit::None),
            };
        }
        match key {
            Key::ToggleMode => self.toggle_ascii(),
            Key::ToggleSimplification => unreachable!(),
            Key::ToggleOption(_) => unreachable!(),
            Key::Menu => unreachable!(),
            Key::StartReverse => {
                if self.ascii_mode {
                    return self.insert_symbol('`');
                }
                self.reverse_exact = Some(false);
                Outcome::handled(Edit::None)
            }
            Key::ToggleReverseExact => {
                if let Some(exact) = self.reverse_exact {
                    self.reverse_exact = Some(!exact);
                    self.refresh();
                }
                Outcome::handled(Edit::None)
            }
            Key::Letter(ch) => {
                if self.ascii_mode {
                    return self.insert_symbol(ch);
                }
                if self.reverse_exact.is_none() {
                    self.advance_homophone(ch);
                }
                self.raw.push(ch);
                self.refresh();
                Outcome::handled(Edit::Preedit(self.preedit()))
            }
            Key::Backspace => {
                if self.raw.is_empty() {
                    let edit = if self.is_composing() {
                        Edit::Cancel
                    } else {
                        Edit::None
                    };
                    self.clear();
                    return Outcome::handled(edit);
                }
                self.raw.pop();
                self.homophone_frames.pop();
                self.refresh();
                self.restore_homophone_selection();
                if self.raw.is_empty() {
                    if self.punctuation.is_some() {
                        Outcome::handled(Edit::Preedit(self.preedit()))
                    } else {
                        Outcome::handled(Edit::Cancel)
                    }
                } else {
                    Outcome::handled(Edit::Preedit(self.preedit()))
                }
            }
            Key::Escape => {
                let edit = if self.is_composing() {
                    Edit::Cancel
                } else {
                    Edit::None
                };
                self.clear();
                Outcome::handled(edit)
            }
            Key::Enter => {
                let raw = self.raw_text();
                self.clear();
                Outcome::handled(if raw.is_empty() {
                    Edit::None
                } else {
                    Edit::Commit(raw)
                })
            }
            Key::Space => {
                if !self.is_composing() {
                    if self.reverse_exact.take().is_some() {
                        Outcome::handled(Edit::None)
                    } else {
                        self.insert_symbol(' ')
                    }
                } else if self.current_count() == 0 {
                    self.clear();
                    Outcome::handled(Edit::Cancel)
                } else {
                    self.commit_index(self.current_selection())
                }
            }
            Key::Select(position) => {
                let index = self.page() * PAGE_SIZE + position;
                if position < PAGE_SIZE && index < self.current_count() {
                    self.commit_index(index)
                } else {
                    Outcome::handled(Edit::None)
                }
            }
            Key::Previous => {
                self.set_current_selection(self.current_selection().saturating_sub(1));
                self.selection_changed()
            }
            Key::Next => {
                self.set_current_selection(
                    (self.current_selection() + 1).min(self.current_count().saturating_sub(1)),
                );
                self.selection_changed()
            }
            Key::PreviousPage => {
                self.set_current_selection(self.page().saturating_sub(1) * PAGE_SIZE);
                self.selection_changed()
            }
            Key::NextPage => {
                if self.has_next_page() {
                    self.set_current_selection((self.page() + 1) * PAGE_SIZE);
                }
                self.selection_changed()
            }
            Key::Symbol(ch) => {
                if self.is_composing() || self.reverse_exact.is_some() {
                    Outcome::handled(Edit::None)
                } else {
                    self.insert_symbol(ch)
                }
            }
            Key::Block => Outcome::handled(Edit::None),
        }
    }

    fn toggle_ascii(&mut self) -> Outcome {
        self.ascii_mode = !self.ascii_mode;
        if self.ascii_mode && self.is_composing() {
            let raw = self.raw_text();
            self.clear();
            Outcome::handled(Edit::Commit(raw))
        } else {
            self.reverse_exact = None;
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

    fn selection_changed(&self) -> Outcome {
        if self.raw.is_empty() && self.punctuation.is_some() {
            Outcome::handled(Edit::Preedit(self.preedit()))
        } else {
            Outcome::handled(Edit::None)
        }
    }

    fn toggle_menu(&mut self, index: usize) -> Outcome {
        let option = self.switches().nth(index).expect("選單項目無效");
        self.toggle_option(option)
    }

    fn toggle_option(&mut self, option: Switch) -> Outcome {
        match option {
            Switch::LimitChars => self.limit_chars = !self.limit_chars,
            Switch::Simplification => self.simplification = !self.simplification,
            Switch::AsciiMode => return self.toggle_ascii(),
            Switch::FullShape => self.full_shape = !self.full_shape,
            Switch::AsciiPunct => self.ascii_punct = !self.ascii_punct,
            Switch::SandboxPrivate => {
                let _ = crate::broker::request_private_change();
                self.menu_open = false;
            }
        }
        if self.is_composing() && matches!(option, Switch::LimitChars | Switch::Simplification) {
            self.refresh();
            Outcome::handled(Edit::Preedit(self.preedit()))
        } else {
            Outcome::handled(Edit::None)
        }
    }

    fn commit_index(&mut self, index: usize) -> Outcome {
        let mut text = self.selected_punctuation().to_owned();
        if self.raw.is_empty() {
            if let Some(punctuation) = &self.punctuation {
                text = punctuation.choices[index].to_owned();
            }
        } else {
            match &self.matches[index] {
                Match::Local(_) | Match::Homophone { .. } | Match::Generated { .. } => {
                    text.push_str(&self.match_text(&self.matches[index]))
                }
                Match::Remote {
                    snapshot, index, ..
                } => match crate::broker::resolve(*snapshot, *index) {
                    Ok(selected) => text.push_str(&selected),
                    Err(_) => {
                        self.matches.clear();
                        self.lookup_failed = true;
                        return Outcome::handled(Edit::None);
                    }
                },
            }
        }
        self.clear();
        Outcome::handled(Edit::Commit(text))
    }

    fn homophone_anchor(&self) -> Option<&HomophoneAnchor> {
        self.homophone_frames.last()?.anchor.as_deref()
    }

    fn original_for_match(&self, item: &Match) -> Option<String> {
        match item {
            Match::Local(item) => Some(self.dictionary.original(*item)),
            Match::Remote {
                snapshot, index, ..
            } => crate::broker::resolve_original(*snapshot, *index).ok(),
            Match::Homophone { original, .. } => Some(original.to_string()),
            Match::Generated { text, .. } => Some(text.to_string()),
        }
    }

    fn remember_homophone_selection(&mut self) {
        let selected = self.selected;
        let original = self
            .matches
            .get(selected)
            .and_then(|item| self.original_for_match(item))
            .map(Arc::from);
        if let Some(frame) = self.homophone_frames.last_mut() {
            frame.selected = selected;
            frame.selected_original = original;
        }
    }

    fn advance_homophone(&mut self, ch: char) {
        while self.homophone_frames.len() < self.raw.len() {
            self.homophone_frames.push(HomophoneFrame::default());
        }
        if !self.raw.is_empty() {
            self.remember_homophone_selection();
        }
        let previous = self.homophone_frames.last().cloned();
        let mut next = HomophoneFrame::default();
        if self.punctuation.is_none() {
            if let Some(previous) = previous {
                let key = ch.to_ascii_lowercase();
                if key == 'z'
                    && (previous.anchor.is_some()
                        || self
                            .raw
                            .bytes()
                            .all(|byte| (b'a'..=b'y').contains(&byte.to_ascii_lowercase())))
                {
                    if let Some(source) = previous.selected_original.filter(|source| {
                        !source.is_empty()
                            && source.as_ref() != "「輸入錯誤」"
                            && source.as_ref() != "「输入错误」"
                    }) {
                        let reverse = if self.dictionary.remote {
                            match self.matches.get(self.selected) {
                                Some(Match::Remote {
                                    snapshot, index, ..
                                }) => crate::broker::reverse_match(*snapshot, *index)
                                    .unwrap_or_default(),
                                _ => crate::broker::reverse(&source).unwrap_or_default(),
                            }
                        } else {
                            self.dictionary.reverse(&source)
                        };
                        let command_start = previous
                            .anchor
                            .as_ref()
                            .map_or(self.raw.len(), |anchor| anchor.command_start);
                        next.anchor = Some(Arc::new(HomophoneAnchor {
                            source,
                            reverse: Arc::from(reverse),
                            command_start,
                        }));
                    }
                } else if key == 'x' {
                    if let Some(anchor) = previous.anchor {
                        next.anchor = Some(anchor);
                        next.tone_index = previous.tone_index.saturating_add(1);
                    }
                }
            }
        }
        self.homophone_frames.push(next);
    }

    fn restore_homophone_selection(&mut self) {
        let Some(frame) = self.homophone_frames.last() else {
            return;
        };
        let selected = frame.selected;
        let original = frame.selected_original.as_deref();
        let matches_source = |item: &Match| match (item, original) {
            (_, None) => false,
            (Match::Local(item), Some(source)) => self.dictionary.original(*item) == source,
            (Match::Homophone { original, .. }, Some(source)) => original.as_ref() == source,
            (Match::Generated { text, .. }, Some(source)) => text.as_ref() == source,
            (Match::Remote { preview: value, .. }, Some(source)) => {
                let forms = if self.simplification {
                    crate::simplify::candidate_forms(source)
                } else {
                    vec![source.to_owned()]
                };
                forms.iter().any(|form| preview(form) == value.as_ref())
            }
        };
        self.selected = if original.is_none() {
            selected.min(self.matches.len().saturating_sub(1))
        } else if self.matches.get(selected).is_some_and(matches_source) {
            selected
        } else {
            self.matches.iter().position(matches_source).unwrap_or(0)
        };
    }

    fn homophone_matches(&self, anchor: &HomophoneAnchor, tone_index: usize) -> Vec<Match> {
        let entries = if self.is_sandboxed() {
            crate::broker::homophones(&anchor.source, tone_index).unwrap_or_default()
        } else {
            let fuzzy = self
                .fuzzy
                .clone()
                .unwrap_or_else(crate::homophone::Fuzzy::standard);
            crate::homophone::lookup(&fuzzy, &anchor.source, tone_index)
        };
        self.phonetic_matches(entries)
    }

    fn phonetic_matches(&self, entries: Vec<(String, String)>) -> Vec<Match> {
        let mut seen = HashSet::new();
        let mut result = Vec::new();
        for (original, comment) in entries {
            if original == "「輸入錯誤」" && comment.is_empty() {
                continue;
            }
            if self.limit_chars && !allowed_text(&original) {
                continue;
            }
            let forms = if self.simplification {
                crate::simplify::candidate_forms(&original)
            } else {
                vec![original.clone()]
            };
            let original: Arc<str> = Arc::from(original);
            let comment: Arc<str> = Arc::from(comment);
            for text in forms {
                if seen.insert(text.clone()) {
                    result.push(Match::Homophone {
                        original: original.clone(),
                        text: Arc::from(text),
                        comment: comment.clone(),
                    });
                }
            }
        }
        result
    }

    fn match_display(&self, item: &Match) -> String {
        let mut text = preview(&self.match_text(item));
        let comment = match item {
            Match::Homophone { comment, .. } => comment.as_ref(),
            Match::Generated { comment, .. } => comment,
            _ => "",
        };
        if !comment.is_empty() {
            text.push(' ');
            text.push_str(comment);
        }
        text
    }

    fn refresh(&mut self) {
        let raw = self.raw.to_ascii_lowercase();
        if !"zv".starts_with(&raw) || raw.is_empty() || self.punctuation.is_some() {
            self.clipboard_snapshot = None;
        }
        self.lookup_failed = false;
        self.matches = if let Some(exact) = self.reverse_exact {
            let entries = if raw.is_empty() {
                Vec::new()
            } else if self.is_sandboxed() {
                match crate::broker::jyutping(&raw, exact) {
                    Ok(entries) => entries,
                    Err(_) => {
                        self.lookup_failed = true;
                        Vec::new()
                    }
                }
            } else {
                let fuzzy = self
                    .fuzzy
                    .clone()
                    .unwrap_or_else(crate::homophone::Fuzzy::standard);
                crate::homophone::reverse(&fuzzy, &raw, exact)
            };
            self.phonetic_matches(entries)
        } else if let Some(frame) = self.homophone_frames.last() {
            if let Some(anchor) = &frame.anchor {
                self.homophone_matches(anchor, frame.tone_index)
            } else {
                self.lookup_dictionary(&raw)
            }
        } else {
            self.lookup_dictionary(&raw)
        };
        self.selected = 0;
    }

    fn lookup_dictionary(&mut self, raw: &str) -> Vec<Match> {
        if self.dictionary.remote {
            if raw.is_empty() {
                Vec::new()
            } else {
                match crate::broker::lookup(raw, self.limit_chars, self.simplification) {
                    Ok(entries) => {
                        let mut result = Vec::new();
                        for (index, preview) in entries.previews.into_iter().enumerate() {
                            if let Some(command) = Command::from_marker(&preview) {
                                if let Some(candidate) = self.generated_command(command, raw) {
                                    result.push(candidate);
                                }
                            } else {
                                result.push(Match::Remote {
                                    preview,
                                    snapshot: entries.snapshot,
                                    index: index as u32,
                                });
                            }
                        }
                        result
                    }
                    Err(_) => {
                        self.lookup_failed = true;
                        Vec::new()
                    }
                }
            }
        } else {
            let entries = self
                .dictionary
                .lookup(raw, self.limit_chars, self.simplification);
            let mut result = Vec::new();
            for item in entries {
                if let Some(command) = self.dictionary.command(item) {
                    if let Some(candidate) = self.generated_command(command, raw) {
                        result.push(candidate);
                    }
                } else {
                    result.push(Match::Local(item));
                }
            }
            result
        }
    }

    fn generated_command(&mut self, command: Command, raw: &str) -> Option<Match> {
        if raw.is_empty() || !command.code().starts_with(raw) {
            return None;
        }
        let (text, comment) = match command {
            Command::Time => (self.command_provider.time(), "時間"),
            Command::Date => (self.command_provider.date(), "日期"),
            Command::ClipboardRaw | Command::ClipboardConverted => {
                if self.punctuation.is_some() {
                    return None;
                }
                let snapshot = self
                    .clipboard_snapshot
                    .get_or_insert_with(|| self.command_provider.clipboard().map(Arc::new))
                    .as_ref()?;
                let text = match command {
                    Command::ClipboardRaw if self.simplification => {
                        crate::simplify::to_simplified(&snapshot.raw)
                    }
                    Command::ClipboardRaw => snapshot.raw.clone(),
                    Command::ClipboardConverted => snapshot.converted.clone()?,
                    _ => unreachable!(),
                };
                (text, "")
            }
        };
        Some(Match::Generated {
            text: Arc::from(text),
            comment,
        })
    }

    fn match_text<'a>(&self, entry: &'a Match) -> Cow<'a, str> {
        match entry {
            Match::Local(index) => Cow::Owned(self.dictionary.text(*index, self.simplification)),
            Match::Remote { preview, .. } => Cow::Borrowed(preview),
            Match::Homophone { text, .. } => Cow::Borrowed(text),
            Match::Generated { text, .. } => Cow::Borrowed(text),
        }
    }

    fn lookup_message(&self) -> &'static str {
        if self.lookup_failed {
            "「字庫未連線」"
        } else {
            "「輸入錯誤」"
        }
    }

    fn clear(&mut self) {
        self.raw.clear();
        self.reverse_exact = None;
        self.punctuation = None;
        self.matches.clear();
        self.lookup_failed = false;
        self.selected = 0;
        self.homophone_frames.clear();
        self.clipboard_snapshot = None;
    }

    fn preedit(&self) -> String {
        let prefix = self.selected_punctuation();
        if self.reverse_exact.is_some() {
            return self.raw.to_ascii_lowercase();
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
