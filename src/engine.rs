//! 倉頡碼表及輸入狀態；不依賴 Windows UI，方便驗證查字與長詞條。
use crate::punctuation::{self, Mapping};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

const PAGE_SIZE: usize = 2;
const PREVIEW_LIMIT: usize = 20;
const RADICALS: [char; 26] = [
    '日', '月', '金', '木', '水', '火', '土', '竹', '戈', '十', '大', '中', '一', '弓', '人', '心',
    '手', '口', '尸', '廿', '山', '女', '田', '難', '卜', '重',
];

#[derive(Debug)]
struct Entry {
    code: String,
    text: String,
}

#[derive(Debug)]
pub(crate) struct Dictionary {
    entries: Vec<Entry>,
    by_initial: [Vec<usize>; 26],
}

impl Dictionary {
    /// 讀取獨立專案中的兩份 RIME 格式字庫，保持來源次序。
    pub(crate) fn load(data_dir: &Path) -> Result<Self, String> {
        let mut tables = Vec::new();
        for name in ["cangjie3.dict.yaml", "cangjie3_custom.dict.yaml"] {
            let path = data_dir.join(name);
            let content = std::fs::read_to_string(&path)
                .map_err(|err| format!("無法讀取 {}：{err}", path.display()))?;
            tables.push((name.to_owned(), content));
        }
        Self::parse(
            tables
                .iter()
                .map(|(name, text)| (name.as_str(), text.as_str())),
        )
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
        })
    }

    fn lookup(&self, prefix: &str, limit_chars: bool, simplification: bool) -> Vec<usize> {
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
            if entry.code.starts_with(prefix)
                && (!limit_chars || allowed_text(&entry.text))
                && seen.insert(self.render(index, simplification))
            {
                result.push(index);
            }
        }
        result
    }

    fn render(&self, index: usize, simplification: bool) -> String {
        let text = &self.entries[index].text;
        if simplification {
            crate::simplify::to_simplified(text)
        } else {
            text.clone()
        }
    }

    fn text(&self, index: usize, simplification: bool) -> String {
        decode_dictionary_text(&self.render(index, simplification))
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
pub(crate) enum Key {
    Menu,
    ToggleMode,
    ToggleOption(usize),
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
pub(crate) struct Session {
    dictionary: Arc<Dictionary>,
    pub ascii_mode: bool,
    pub homophone_lookup_enabled: bool,
    pub limit_chars: bool,
    pub simplification: bool,
    pub full_shape: bool,
    pub ascii_punct: bool,
    pub menu_open: bool,
    menu_selected: usize,
    punctuation: Option<PunctuationState>,
    single_quote_close: bool,
    double_quote_close: bool,
    raw: String,
    matches: Vec<usize>,
    selected: usize,
}

impl Session {
    pub(crate) fn new(dictionary: Arc<Dictionary>) -> Self {
        Self {
            dictionary,
            ascii_mode: true,
            homophone_lookup_enabled: true,
            limit_chars: true,
            simplification: false,
            full_shape: false,
            ascii_punct: true,
            menu_open: false,
            menu_selected: 0,
            punctuation: None,
            single_quote_close: false,
            double_quote_close: false,
            raw: String::new(),
            matches: Vec::new(),
            selected: 0,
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
            6
        } else if self.current_count() == 0 {
            usize::from(self.is_composing() && self.raw.len() <= 6)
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
            return (index == 0 && self.ui_count() == 1).then(|| "「輸入錯誤」".into());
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
            .map(|entry| preview(&self.dictionary.text(*entry, self.simplification)))
    }

    pub(crate) fn ui_set_selection(&mut self, index: usize) -> Option<Edit> {
        if self.menu_open {
            if index >= 6 {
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
            return if self.raw.len() <= 6 {
                vec![CandidateView {
                    text: "「輸入錯誤」".to_owned(),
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
            .map(|(position, &index)| CandidateView {
                text: preview(&self.dictionary.text(index, self.simplification)),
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
        [
            (
                "同音搜尋",
                if self.homophone_lookup_enabled {
                    "開啟同音"
                } else {
                    "關閉同音"
                },
            ),
            (
                "字集",
                if self.limit_chars {
                    "香港字"
                } else {
                    "全字"
                },
            ),
            ("繁簡", if self.simplification { "簡" } else { "繁" }),
            ("中英", if self.ascii_mode { "英文" } else { "中文" }),
            ("字形", if self.full_shape { "全角" } else { "半角" }),
            ("標點", if self.ascii_punct { "．，" } else { "。，" }),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, state))| SwitchView {
            name,
            state,
            selected: index == self.menu_selected,
        })
        .collect()
    }

    pub(crate) fn accepts(&self, key: Key) -> bool {
        if matches!(key, Key::ToggleMode | Key::ToggleOption(_) | Key::Menu) || self.menu_open {
            return true;
        }
        if self.is_composing() {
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
            return Outcome::handled(Edit::None);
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
                    self.menu_selected = (self.menu_selected + 1).min(5);
                    Outcome::handled(Edit::None)
                }
                Key::Select(index) if index < 6 => {
                    self.menu_selected = index;
                    self.toggle_option(index)
                }
                Key::Space | Key::Enter => self.toggle_option(self.menu_selected),
                Key::ToggleMode => self.toggle_ascii(),
                _ => Outcome::handled(Edit::None),
            };
        }
        match key {
            Key::ToggleMode => self.toggle_ascii(),
            Key::ToggleOption(_) => unreachable!(),
            Key::Menu => unreachable!(),
            Key::Letter(ch) => {
                if self.ascii_mode {
                    return self.insert_symbol(ch);
                }
                self.raw.push(ch);
                self.refresh();
                Outcome::handled(Edit::Preedit(self.preedit()))
            }
            Key::Backspace => {
                if self.raw.is_empty() {
                    self.clear();
                    return Outcome::handled(Edit::Cancel);
                }
                self.raw.pop();
                self.refresh();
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
                self.clear();
                Outcome::handled(Edit::Cancel)
            }
            Key::Enter => {
                let raw = self.raw_text();
                self.clear();
                Outcome::handled(Edit::Commit(raw))
            }
            Key::Space => {
                if !self.is_composing() {
                    self.insert_symbol(' ')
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
                if self.is_composing() {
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

    fn toggle_option(&mut self, index: usize) -> Outcome {
        match index {
            0 => self.homophone_lookup_enabled = !self.homophone_lookup_enabled,
            1 => self.limit_chars = !self.limit_chars,
            2 => self.simplification = !self.simplification,
            3 => return self.toggle_ascii(),
            4 => self.full_shape = !self.full_shape,
            5 => self.ascii_punct = !self.ascii_punct,
            _ => return Outcome::handled(Edit::None),
        }
        if self.is_composing() && matches!(index, 1 | 2) {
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
            text.push_str(
                &self
                    .dictionary
                    .text(self.matches[index], self.simplification),
            );
        }
        self.clear();
        Outcome::handled(Edit::Commit(text))
    }

    fn refresh(&mut self) {
        self.matches = self.dictionary.lookup(
            &self.raw.to_ascii_lowercase(),
            self.limit_chars,
            self.simplification,
        );
        self.selected = 0;
    }

    fn clear(&mut self) {
        self.raw.clear();
        self.punctuation = None;
        self.matches.clear();
        self.selected = 0;
    }

    fn preedit(&self) -> String {
        let prefix = self.selected_punctuation();
        if self.raw.is_empty() {
            return prefix.to_owned();
        }
        if self.matches.is_empty() && self.raw.len() > 6 {
            return format!("{prefix}{}", self.raw);
        }
        let radicals: String = self
            .raw
            .bytes()
            .map(|ch| RADICALS[(ch.to_ascii_lowercase() - b'a') as usize])
            .collect();
        format!("{prefix}{radicals}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn dictionary() -> Arc<Dictionary> {
        let base = "---\n...\n日\ta\n曰\ta\n昌\taa\n昍\taa\n明\tab\n𠀀\tac\n";
        let custom = "---\n...\n第一行\\n第二行\taz\n第二個詞\taz\n";
        Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap())
    }

    fn chinese() -> Session {
        let mut session = Session::new(dictionary());
        assert_eq!(session.handle(Key::ToggleMode).edit, Edit::None);
        session
    }

    #[test]
    fn original_order_completion_filter_and_paging() {
        let mut session = chinese();
        assert_eq!(
            session.handle(Key::Letter('a')).edit,
            Edit::Preedit("日".into())
        );
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["日", "曰"]
        );
        assert!(session.has_next_page());
        session.handle(Key::NextPage);
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["昌", "昍"]
        );
        assert_eq!(
            session.handle(Key::Select(1)).edit,
            Edit::Commit("昍".into())
        );
        assert!(!session.is_composing());
        assert!(!session
            .dictionary
            .lookup("ac", true, false)
            .iter()
            .any(|&i| session.dictionary.text(i, false) == "𠀀"));
    }

    #[test]
    fn backspace_escape_and_ascii_transition_preserve_raw_case() {
        let mut session = chinese();
        session.handle(Key::Letter('A'));
        session.handle(Key::Letter('b'));
        assert_eq!(
            session.handle(Key::Backspace).edit,
            Edit::Preedit("日".into())
        );
        assert_eq!(
            session.handle(Key::ToggleMode).edit,
            Edit::Commit("A".into())
        );
        assert!(session.ascii_mode);
        assert!(!session.handle(Key::Letter('x')).handled);
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        assert_eq!(session.handle(Key::Escape).edit, Edit::Cancel);
        assert!(!session.is_composing());
    }

    #[test]
    fn multiline_is_not_truncated_when_selected() {
        let long = format!("{}\\n第二行", "長".repeat(2000));
        let table = format!("---\n...\n{long}\tzz\n");
        let dictionary = Arc::new(Dictionary::parse([("custom", table.as_str())]).unwrap());
        let mut session = Session::new(dictionary);
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('z'));
        session.handle(Key::Letter('z'));
        let view = session.candidates();
        assert_eq!(view[0].text.chars().count(), PREVIEW_LIMIT + 1);
        assert!(view[0].text.ends_with('…'));
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::Commit(format!("{}\n第二行", "長".repeat(2000)))
        );
        assert_eq!(decode_dictionary_text(r"a\\nb\nc"), "a\\nb\nc");
    }

    #[test]
    fn real_dictionary_matches_observed_rime_candidates() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
        let dictionary = Dictionary::load(&path).unwrap();
        let expected: HashMap<&str, [&str; 2]> = HashMap::from([
            ("a", ["日", "曰"]),
            ("aa", ["昌", "昍"]),
            ("ab", ["明", "冐"]),
            ("b", ["月", "㸓"]),
        ]);
        for (code, texts) in expected {
            let found = dictionary
                .lookup(code, true, false)
                .iter()
                .take(2)
                .map(|&i| dictionary.text(i, false))
                .collect::<Vec<_>>();
            assert_eq!(found, texts);
        }
    }

    #[test]
    fn f4_switches_filter_and_only_converts_in_simplified_mode() {
        let table = "---\n...\n髮\ta\n发\ta\n𠀀\ta\n";
        let dictionary = Arc::new(Dictionary::parse([("test", table)]).unwrap());
        let mut session = Session::new(dictionary);
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["髮", "发"]
        );
        session.handle(Key::Menu);
        assert!(session.menu_open);
        assert_eq!(session.switch_items().len(), 6);
        session.handle(Key::Select(2)); // 繁 → 簡；重複的「发」合併。
        assert_eq!(session.candidates()[0].text, "发");
        assert!(!session.has_next_page());
        session.handle(Key::Select(1)); // 香港字 → 全字。
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["发", "𠀀"]
        );
        session.handle(Key::Select(2)); // 回到繁體時原文直出，無簡轉繁。
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["髮", "发"]
        );
        session.handle(Key::Escape);
        assert!(!session.menu_open);
        assert_eq!(
            session.handle(Key::Select(1)).edit,
            Edit::Commit("发".into())
        );
    }

    #[test]
    fn punctuation_candidates_and_full_width_follow_switches() {
        let mut session = chinese();
        assert!(!session.handle(Key::Symbol('.')).handled);
        session.handle(Key::ToggleOption(5));
        assert_eq!(
            session.handle(Key::Symbol('.')).edit,
            Edit::Insert("。".into())
        );
        assert_eq!(
            session.handle(Key::Symbol('\'')).edit,
            Edit::Insert("‘".into())
        );
        assert_eq!(
            session.handle(Key::Symbol('\'')).edit,
            Edit::Insert("’".into())
        );
        assert_eq!(
            session.handle(Key::Symbol('[')).edit,
            Edit::Preedit("「".into())
        );
        assert_eq!(
            session
                .candidates()
                .iter()
                .map(|c| c.text.as_str())
                .collect::<Vec<_>>(),
            ["「", "【"]
        );
        assert_eq!(session.handle(Key::Next).edit, Edit::Preedit("【".into()));
        assert_eq!(
            session.handle(Key::Letter('a')).edit,
            Edit::Preedit("【日".into())
        );
        assert_eq!(
            session.handle(Key::Backspace).edit,
            Edit::Preedit("【".into())
        );
        assert_eq!(session.handle(Key::Space).edit, Edit::Commit("【".into()));
        session.handle(Key::ToggleOption(4));
        assert_eq!(
            session.handle(Key::Symbol('1')).edit,
            Edit::Insert("１".into())
        );
        session.handle(Key::ToggleMode);
        assert_eq!(
            session.handle(Key::Letter('A')).edit,
            Edit::Insert("Ａ".into())
        );
        assert_eq!(
            session.handle(Key::Symbol('.')).edit,
            Edit::Insert("．".into())
        );
    }
}
