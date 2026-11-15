//! 倉頡碼表及輸入狀態；不依賴 Windows UI，方便驗證查字與長詞條。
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

    fn lookup(&self, prefix: &str) -> Vec<usize> {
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
                && allowed_text(&entry.text)
                && seen.insert(entry.text.as_str())
            {
                result.push(index);
            }
        }
        result
    }

    fn text(&self, index: usize) -> String {
        decode_dictionary_text(&self.entries[index].text)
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
    ToggleMode,
    Letter(char),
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
    Preedit(String),
    Commit(String),
    Cancel,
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

#[derive(Clone)]
pub(crate) struct Session {
    dictionary: Arc<Dictionary>,
    pub ascii_mode: bool,
    raw: String,
    matches: Vec<usize>,
    selected: usize,
}

impl Session {
    pub(crate) fn new(dictionary: Arc<Dictionary>) -> Self {
        Self {
            dictionary,
            ascii_mode: true,
            raw: String::new(),
            matches: Vec::new(),
            selected: 0,
        }
    }

    pub(crate) fn is_composing(&self) -> bool {
        !self.raw.is_empty()
    }
    pub(crate) fn raw(&self) -> &str {
        &self.raw
    }

    pub(crate) fn reset_composition(&mut self) {
        self.clear();
    }
    pub(crate) fn page(&self) -> usize {
        self.selected / PAGE_SIZE
    }
    pub(crate) fn has_next_page(&self) -> bool {
        (self.page() + 1) * PAGE_SIZE < self.matches.len()
    }

    pub(crate) fn candidates(&self) -> Vec<CandidateView> {
        if !self.is_composing() {
            return Vec::new();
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
                text: preview(&self.dictionary.text(index)),
                selected: first + position == self.selected,
            })
            .collect()
    }

    pub(crate) fn accepts(&self, key: Key) -> bool {
        if key == Key::ToggleMode {
            return true;
        }
        if self.ascii_mode {
            return false;
        }
        match key {
            Key::Letter(ch) => ch.is_ascii_alphabetic(),
            _ => self.is_composing(),
        }
    }

    pub(crate) fn handle(&mut self, key: Key) -> Outcome {
        if !self.accepts(key) {
            return Outcome::pass();
        }
        match key {
            Key::ToggleMode => {
                self.ascii_mode = !self.ascii_mode;
                if self.ascii_mode && self.is_composing() {
                    let raw = self.raw.clone();
                    self.clear();
                    Outcome::handled(Edit::Commit(raw))
                } else {
                    Outcome::handled(Edit::None)
                }
            }
            Key::Letter(ch) => {
                self.raw.push(ch);
                self.refresh();
                Outcome::handled(Edit::Preedit(self.preedit()))
            }
            Key::Backspace => {
                self.raw.pop();
                self.refresh();
                if self.raw.is_empty() {
                    Outcome::handled(Edit::Cancel)
                } else {
                    Outcome::handled(Edit::Preedit(self.preedit()))
                }
            }
            Key::Escape => {
                self.clear();
                Outcome::handled(Edit::Cancel)
            }
            Key::Enter => {
                let raw = self.raw.clone();
                self.clear();
                Outcome::handled(Edit::Commit(raw))
            }
            Key::Space => {
                if self.matches.is_empty() {
                    self.clear();
                    Outcome::handled(Edit::Cancel)
                } else {
                    self.commit_index(self.selected)
                }
            }
            Key::Select(position) => {
                let index = self.page() * PAGE_SIZE + position;
                if position < PAGE_SIZE && index < self.matches.len() {
                    self.commit_index(index)
                } else {
                    Outcome::handled(Edit::None)
                }
            }
            Key::Previous => {
                self.selected = self.selected.saturating_sub(1);
                Outcome::handled(Edit::None)
            }
            Key::Next => {
                self.selected = (self.selected + 1).min(self.matches.len().saturating_sub(1));
                Outcome::handled(Edit::None)
            }
            Key::PreviousPage => {
                self.selected = self.page().saturating_sub(1) * PAGE_SIZE;
                Outcome::handled(Edit::None)
            }
            Key::NextPage => {
                if self.has_next_page() {
                    self.selected = (self.page() + 1) * PAGE_SIZE;
                }
                Outcome::handled(Edit::None)
            }
            Key::Block => Outcome::handled(Edit::None),
        }
    }

    fn commit_index(&mut self, index: usize) -> Outcome {
        let text = self.dictionary.text(self.matches[index]);
        self.clear();
        Outcome::handled(Edit::Commit(text))
    }

    fn refresh(&mut self) {
        self.matches = self.dictionary.lookup(&self.raw.to_ascii_lowercase());
        self.selected = 0;
    }

    fn clear(&mut self) {
        self.raw.clear();
        self.matches.clear();
        self.selected = 0;
    }

    fn preedit(&self) -> String {
        if self.matches.is_empty() && self.raw.len() > 6 {
            return self.raw.clone();
        }
        self.raw
            .bytes()
            .map(|ch| RADICALS[(ch.to_ascii_lowercase() - b'a') as usize])
            .collect()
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
            .lookup("ac")
            .iter()
            .any(|&i| session.dictionary.text(i) == "𠀀"));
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
                .lookup(code)
                .iter()
                .take(2)
                .map(|&i| dictionary.text(i))
                .collect::<Vec<_>>();
            assert_eq!(found, texts);
        }
    }
}
