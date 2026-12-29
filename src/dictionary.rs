//! 倉頡、速成與筆劃的碼表索引，及各方案共用的自訂詞條。
mod mode;
mod store;

use crate::commands::Command;
use crate::diagnostics::{self, Level};
use crate::public_data::{CANGJIE, CUSTOM, MAX_BYTES};
use crate::simplify::Converter;
use crate::smart::ContextScores;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, OnceLock};

pub(crate) use mode::{cangjie_roots, stroke_code_for_key, stroke_root, InputMode};
pub(crate) use store::{Dictionaries, DictionaryStore, JyutpingMatches};

pub(crate) const DICTIONARY_FILES: [&str; 2] = [CANGJIE, CUSTOM];
pub(crate) const MAX_CODE_LEN: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    code: Box<str>,
    text: Arc<str>,
    // 重用結構內嘅對齊空間，查排名同去重毋須再解碼每個單字。
    single: Option<char>,
    command: Option<Command>,
    allowed_in_hong_kong: bool,
    custom: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LookupKind {
    Cangjie,
    Quick,
    Stroke,
    Shortcut,
    JyutpingShortcut,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum CandidatePriority {
    Ordinary,
    Private,
}

fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

impl Entry {
    fn quick(&self) -> [u8; 2] {
        let code = self.code.as_bytes();
        [
            code[0],
            if code.len() == 1 {
                0
            } else {
                code[code.len() - 1]
            },
        ]
    }

    fn jyutping_shortcut(&self) -> &str {
        // 粵拼以 v 輸入聲調。共用字庫的剪貼簿標記只在粵拼換碼，私人詞條照用原碼。
        if self.code.as_ref() == Command::ClipboardRaw.code(InputMode::Cangjie)
            && matches!(
                self.command,
                Some(Command::ClipboardRaw | Command::ClipboardConverted)
            )
        {
            Command::ClipboardRaw.code(InputMode::Jyutping)
        } else {
            &self.code
        }
    }
}

#[derive(Default)]
pub(crate) struct Ranking(HashMap<char, u32>);

impl Ranking {
    pub(crate) fn parse(source: &str) -> Result<Self, String> {
        // Unicode 純量值數目遠低於 u32::MAX，重複字會拒絕載入。
        let mut ranks = HashMap::new();
        for (rank, line) in source.trim_start_matches('\u{feff}').lines().enumerate() {
            let mut chars = line.chars();
            let ch = chars.next().ok_or("排名有空白列")?;
            if chars.next().is_some() || ch.is_control() || ranks.insert(ch, rank as u32).is_some()
            {
                return Err("排名有無效或重複的字".into());
            }
        }
        if ranks.is_empty() {
            return Err("排名沒有字條".into());
        }
        Ok(Self(ranks))
    }

    pub(crate) fn rank(&self, text: &str) -> u32 {
        self.rank_char(single_char(text))
    }

    fn rank_char(&self, ch: Option<char>) -> u32 {
        ch.and_then(|c| self.0.get(&c).copied()).unwrap_or(u32::MAX)
    }

    fn standard() -> Arc<Self> {
        static STANDARD: OnceLock<Arc<Ranking>> = OnceLock::new();
        STANDARD
            .get_or_init(|| {
                Arc::new(
                    crate::public_data::load_template(
                        [crate::public_data::RANKING],
                        "ranking",
                        |[text]| Self::parse(text),
                    )
                    .unwrap_or_default(),
                )
            })
            .clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DictionaryMatch {
    // 每份碼表同轉換表上限 16 MiB，詞條同轉換結果索引均可用 u32。
    entry: u32,
    form: u32,
}

#[derive(Debug)]
pub(crate) struct LoadError {
    message: String,
    retry: bool,
}

#[derive(Debug)]
pub(crate) struct Dictionary {
    entries: Box<[Entry]>,
    by_code: Vec<usize>,
    by_shortcut: Vec<usize>,
    by_jyutping_shortcut: OnceLock<Vec<usize>>,
    by_quick: OnceLock<Vec<usize>>,
    max_code_len: usize,
}

impl Dictionary {
    pub(crate) fn load(base: &Path, custom: Option<&Path>) -> Result<Self, LoadError> {
        let mut tables = Vec::new();
        for (table, path) in std::iter::once(base).chain(custom).enumerate() {
            let content =
                crate::project_files::read_text_bounded(path, MAX_BYTES).map_err(|err| {
                    diagnostics::event(
                        Level::Warning,
                        "dictionary",
                        "read_error",
                        &[
                            ("table", table as i64),
                            ("win32", i64::from(err.raw_os_error().unwrap_or(0))),
                        ],
                    );
                    LoadError {
                        message: format!("無法讀取 {}：{err}", path.display()),
                        retry: matches!(err.raw_os_error(), Some(32 | 33)), // 共享或鎖定衝突
                    }
                })?;
            tables.push((path.to_string_lossy(), content));
        }
        Self::parse(
            tables
                .iter()
                .map(|(name, text)| (name.as_ref(), text.as_str())),
        )
        .map_err(|message| LoadError {
            message,
            retry: false,
        })
    }

    pub(crate) fn parse<'a>(
        tables: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, String> {
        Self::parse_tables(tables, InputMode::Cangjie, &[])
    }

    pub(crate) fn shape_characters(&self) -> impl Iterator<Item = (char, &str, [u8; 2])> + '_ {
        self.entries.iter().filter_map(|entry| {
            if entry.custom || entry.command.is_some() {
                return None;
            }
            Some((entry.single?, entry.code.as_ref(), entry.quick()))
        })
    }

    /// 已排序的結果以完整匹配開頭，後面才是預測匹配。
    pub(crate) fn exact_match_count(
        &self,
        mode: InputMode,
        matches: &[DictionaryMatch],
        code: &str,
    ) -> usize {
        matches.partition_point(|&item| self.is_exact_code(mode, item, code))
    }

    fn is_exact_code(&self, mode: InputMode, item: DictionaryMatch, code: &str) -> bool {
        let entry = &self.entries[item.entry as usize];
        match mode {
            InputMode::Jyutping => entry.jyutping_shortcut() == code,
            InputMode::Quick if !entry.custom && entry.command.is_none() => {
                let keys = entry.quick();
                code.as_bytes() == &keys[..if keys[1] == 0 { 1 } else { 2 }]
            }
            _ => entry.code.as_ref() == code,
        }
    }

    pub(crate) fn parse_stroke(source: &str, cangjie: &Self) -> Result<Self, String> {
        Self::parse_tables(
            [(crate::public_data::STROKE, source)],
            InputMode::Stroke,
            cangjie.custom_entries(),
        )
    }

    fn custom_entries(&self) -> &[Entry] {
        &self.entries[self.entries.partition_point(|entry| !entry.custom)..]
    }

    fn parse_tables<'a>(
        tables: impl IntoIterator<Item = (&'a str, &'a str)>,
        mode: InputMode,
        shortcuts: &[Entry],
    ) -> Result<Self, String> {
        let mut entries = Vec::new();
        for (table, (name, source)) in tables.into_iter().enumerate() {
            let mut in_body = false;
            let mut escape_leading_hash = false;
            for (line_number, line) in source.lines().enumerate() {
                if !in_body {
                    let line = line.trim_start_matches('\u{feff}');
                    if line == "..." {
                        in_body = true;
                    } else if table > 0 && line == "escape_leading_hash: true" {
                        escape_leading_hash = true;
                    }
                    continue;
                }
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if table > 0
                    && (crate::commands::is_clipboard_setting(line)
                        || line
                            .trim_start()
                            .strip_prefix('#')
                            .is_some_and(crate::commands::is_clipboard_setting))
                {
                    continue;
                }
                let Some((text, code)) = line.split_once('\t') else {
                    invalid_row(table, line_number + 1, 1);
                    return Err(format!("{name} 第 {} 行缺少編碼欄位", line_number + 1));
                };
                let text = text
                    .strip_prefix('\\')
                    .filter(|rest| {
                        escape_leading_hash && rest.trim_start_matches('\\').starts_with('#')
                    })
                    .unwrap_or(text);
                if text.is_empty() || !mode.accepts_code(code.as_bytes()) || code.contains('*') {
                    invalid_row(table, line_number + 1, 2);
                    return Err(format!("{name} 第 {} 行的詞條或編碼無效", line_number + 1));
                }
                if code.len() > MAX_CODE_LEN {
                    invalid_row(table, line_number + 1, 4);
                    if table == 0 {
                        return Err(format!(
                            "{name} 第 {} 行的編碼超過 {MAX_CODE_LEN} 鍵",
                            line_number + 1
                        ));
                    }
                    // 跳過無法輸入的私人碼，保留同一檔案內的其他快捷碼。
                    continue;
                }
                entries.push(Entry {
                    code: code.into(),
                    text: Arc::from(text),
                    single: single_char(text),
                    command: Command::from_marker(text),
                    allowed_in_hong_kong: allowed_text(text),
                    custom: table > 0,
                });
            }
            if !in_body {
                invalid_row(table, 0, 3);
                return Err(format!("{name} 缺少字庫表頭結束標記"));
            }
            if table == 0 && entries.is_empty() {
                return Err(format!("{name} 沒有有效詞條"));
            }
        }
        entries.extend_from_slice(shortcuts);
        Ok(Self::index(entries))
    }

    fn index(entries: Vec<Entry>) -> Self {
        let mut by_code: Vec<_> = (0..entries.len()).collect();
        by_code.sort_unstable_by(|&left, &right| entries[left].code.cmp(&entries[right].code));
        let by_shortcut = by_code
            .iter()
            .copied()
            .filter(|&index| entries[index].custom)
            .collect();
        let max_code_len = entries
            .iter()
            .map(|entry| entry.code.len())
            .max()
            .unwrap_or(0);
        Self {
            entries: entries.into_boxed_slice(),
            by_code,
            by_shortcut,
            by_jyutping_shortcut: OnceLock::new(),
            by_quick: OnceLock::new(),
            max_code_len,
        }
    }

    pub(crate) fn lookup(
        &self,
        mode: InputMode,
        prefix: &str,
        limit_chars: bool,
        converter: Option<&Converter>,
        ranking: &Ranking,
    ) -> Vec<DictionaryMatch> {
        self.lookup_with_prediction(mode, prefix, limit_chars, converter, ranking, None)
    }

    pub(crate) fn lookup_with_prediction(
        &self,
        mode: InputMode,
        prefix: &str,
        limit_chars: bool,
        converter: Option<&Converter>,
        ranking: &Ranking,
        scores: Option<&ContextScores>,
    ) -> Vec<DictionaryMatch> {
        if !mode.accepts_lookup(prefix.as_bytes()) || prefix.len() > self.max_code_len {
            return Vec::new();
        }
        let mut ordered = Vec::new();
        match mode {
            InputMode::Cangjie => {
                self.append_ordered(
                    &mut ordered,
                    LookupKind::Cangjie,
                    prefix,
                    limit_chars,
                    ranking,
                );
            }
            InputMode::Quick => {
                if prefix.len() <= 2 {
                    self.append_ordered(
                        &mut ordered,
                        LookupKind::Quick,
                        prefix,
                        limit_chars,
                        ranking,
                    );
                }
                self.append_ordered(
                    &mut ordered,
                    LookupKind::Shortcut,
                    prefix,
                    limit_chars,
                    ranking,
                );
            }
            InputMode::Stroke => {
                let strokes: Option<String> = prefix.chars().map(stroke_code_for_key).collect();
                if let Some(strokes) = strokes {
                    self.append_ordered(
                        &mut ordered,
                        LookupKind::Stroke,
                        &strokes,
                        limit_chars,
                        ranking,
                    );
                }
                if prefix.bytes().all(|byte| byte.is_ascii_lowercase()) {
                    self.append_ordered(
                        &mut ordered,
                        LookupKind::Shortcut,
                        prefix,
                        limit_chars,
                        ranking,
                    );
                }
            }
            InputMode::Jyutping => {
                self.append_ordered(
                    &mut ordered,
                    LookupKind::JyutpingShortcut,
                    prefix,
                    limit_chars,
                    ranking,
                );
            }
        }
        if let Some(scores) = scores {
            // 原地更新排序鍵，唔另建同樣長度嘅分數向量。
            for (_, priority, score, rank, index) in &mut ordered {
                if *priority == CandidatePriority::Ordinary {
                    *score = scores.weighted_rank(*rank, &self.entries[*index as usize].text);
                }
            }
        }
        ordered.sort_unstable();
        self.render_matches(
            ordered
                .into_iter()
                .map(|(_, _, _, _, index)| index as usize),
            converter,
        )
    }

    fn quick_index(&self) -> Vec<usize> {
        // 首碼 26 種，尾碼 26 種加單碼。計數排序避免第一次查速成時反覆比較整張碼表。
        let mut offsets = [0usize; 26 * 27];
        let keys = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !entry.custom && entry.command.is_none())
            .map(|(index, entry)| {
                let [head, tail] = entry.quick();
                let column = if tail == 0 { 0 } else { tail - b'a' + 1 };
                (index, usize::from(head - b'a') * 27 + usize::from(column))
            });
        for (_, key) in keys.clone() {
            offsets[key] += 1;
        }
        let mut size = 0;
        for count in &mut offsets {
            let start = size;
            size += *count;
            *count = start;
        }
        let mut ordered = vec![0; size];
        for (index, key) in keys {
            ordered[offsets[key]] = index;
            offsets[key] += 1;
        }
        ordered
    }

    fn append_ordered(
        &self,
        ordered: &mut Vec<(bool, CandidatePriority, i32, u32, u32)>,
        kind: LookupKind,
        prefix: &str,
        limit_chars: bool,
        ranking: &Ranking,
    ) {
        let by_table = kind == LookupKind::Stroke && prefix.starts_with('*');
        let indices = if by_table {
            &[][..]
        } else if kind == LookupKind::Quick {
            let quick = self.by_quick.get_or_init(|| self.quick_index());
            prefix_indices(quick, prefix.as_bytes(), |index| {
                self.entries[index].quick()
            })
        } else if kind == LookupKind::JyutpingShortcut {
            let index = self.by_jyutping_shortcut.get_or_init(|| {
                let mut index = self.by_shortcut.clone();
                index.sort_unstable_by_key(|&index| self.entries[index].jyutping_shortcut());
                index
            });
            prefix_indices(index, prefix.as_bytes(), |index| {
                self.entries[index].jyutping_shortcut().as_bytes()
            })
        } else {
            let literal = prefix.split_once('*').map_or(prefix, |(start, _)| start);
            let index = if kind == LookupKind::Shortcut {
                &self.by_shortcut
            } else {
                &self.by_code
            };
            prefix_indices(index, literal.as_bytes(), |index| {
                self.entries[index].code.as_bytes()
            })
        };
        if !by_table {
            ordered.reserve(indices.len());
        }
        let wildcard = kind == LookupKind::Stroke && prefix.contains('*');
        let mut append = |index: usize| {
            let entry = &self.entries[index];
            if limit_chars && !entry.allowed_in_hong_kong {
                return;
            }
            if kind == LookupKind::Stroke && entry.custom {
                return;
            }
            let code_len = match kind {
                LookupKind::Quick => entry.code.len().min(2),
                LookupKind::JyutpingShortcut => entry.jyutping_shortcut().len(),
                _ => entry.code.len(),
            };
            if wildcard
                && (code_len < prefix.len()
                    || !prefix
                        .bytes()
                        .zip(entry.code.bytes())
                        .all(|(input, stroke)| input == b'*' || input == stroke))
            {
                return;
            }
            let prediction = code_len != prefix.len();
            let priority = if entry.custom || entry.command.is_some() {
                CandidatePriority::Private
            } else {
                CandidatePriority::Ordinary
            };
            let rank = if priority == CandidatePriority::Ordinary {
                ranking.rank_char(entry.single)
            } else {
                0
            };
            ordered.push((prediction, priority, 0, rank, index as u32));
        };
        if by_table {
            (0..self.entries.len()).for_each(append);
        } else {
            indices.iter().copied().for_each(&mut append);
        }
    }

    fn render_matches(
        &self,
        ordered: impl IntoIterator<Item = usize>,
        converter: Option<&Converter>,
    ) -> Vec<DictionaryMatch> {
        // 排序後去重，確保完整匹配優先。
        let ordered = ordered.into_iter();
        let count = ordered.size_hint().0;
        let mut result = Vec::with_capacity(count);
        let mut seen = HashSet::new();
        // 大量單字用位圖去重，短列表及多字詞沿用完整文字比對。
        let mut bits = if count >= 2048 {
            vec![0u64; 0x110000 / 64]
        } else {
            Vec::new()
        };
        let mut insert = |text, single: Option<char>| {
            let text = if single.is_some() {
                text
            } else {
                decode_dictionary_text(text)
            };
            if !bits.is_empty() {
                if let Some(ch) = single.or_else(|| single_char(&text)) {
                    let slot = &mut bits[ch as usize / 64];
                    let mask = 1 << (ch as usize % 64);
                    let fresh = *slot & mask == 0;
                    *slot |= mask;
                    return fresh;
                }
            }
            seen.insert(text)
        };
        for index in ordered {
            let entry = &self.entries[index];
            if let Some(converter) = converter {
                for (form, text) in converter.candidate_forms(&entry.text).enumerate() {
                    if insert(text, None) {
                        result.push(DictionaryMatch {
                            entry: index as u32,
                            form: form as u32,
                        });
                    }
                }
            } else if insert(Cow::Borrowed(entry.text.as_ref()), entry.single) {
                result.push(DictionaryMatch {
                    entry: index as u32,
                    form: 0,
                });
            }
        }
        result
    }

    pub(crate) fn text<'a>(
        &'a self,
        item: DictionaryMatch,
        converter: Option<&'a Converter>,
    ) -> Cow<'a, str> {
        let text = self.source(item).as_ref();
        let rendered = if let Some(converter) = converter {
            converter
                .candidate_forms(text)
                .nth(item.form as usize)
                .expect("候選轉換索引無效")
        } else {
            Cow::Borrowed(text)
        };
        decode_dictionary_text(rendered)
    }

    pub(crate) fn original(&self, item: DictionaryMatch) -> Cow<'_, str> {
        decode_dictionary_text(Cow::Borrowed(self.source(item)))
    }

    pub(crate) fn source(&self, item: DictionaryMatch) -> &Arc<str> {
        &self.entries[item.entry as usize].text
    }

    pub(crate) fn command(&self, item: DictionaryMatch) -> Option<Command> {
        self.entries[item.entry as usize].command
    }

    pub(crate) fn is_custom(&self, item: DictionaryMatch) -> bool {
        self.entries[item.entry as usize].custom
    }

    pub(crate) fn reverse(&self, text: &str, mode: InputMode) -> String {
        let mut entries = self
            .entries
            .iter()
            .filter(|entry| {
                entry.text.as_ref() == text
                    || (entry.text.contains("\\n")
                        && decode_dictionary_text(Cow::Borrowed(&entry.text)) == text)
            })
            .peekable();
        // 筆劃字庫把私人快捷碼排在公開筆劃碼後面。缺少筆劃碼時保留快捷鍵原文。
        let show_strokes =
            mode == InputMode::Stroke && entries.peek().is_some_and(|entry| !entry.custom);
        let mut seen = HashSet::new();
        let mut result = String::new();
        for entry in entries.take_while(|entry| !show_strokes || !entry.custom) {
            let code = if mode == InputMode::Quick && !entry.custom && entry.command.is_none() {
                Cow::Owned(
                    entry
                        .quick()
                        .into_iter()
                        .filter(|&key| key != 0)
                        .map(char::from)
                        .collect(),
                )
            } else {
                Cow::Borrowed(entry.code.as_ref())
            };
            if seen.insert(code.clone()) {
                if !result.is_empty() {
                    result.push(' ');
                }
                if show_strokes {
                    result.extend(code.chars().map(stroke_root));
                } else {
                    result.push_str(&code);
                }
            }
        }
        result
    }
}

fn prefix_indices<'a, Code: AsRef<[u8]>>(
    indices: &'a [usize],
    prefix: &[u8],
    code: impl Fn(usize) -> Code,
) -> &'a [usize] {
    let compare = |index| {
        let code = code(index);
        let code = code.as_ref();
        code[..code.len().min(prefix.len())].cmp(prefix)
    };
    let start = indices.partition_point(|&index| compare(index).is_lt());
    let count = indices[start..].partition_point(|&index| compare(index).is_eq());
    &indices[start..start + count]
}

fn invalid_row(table: usize, line: usize, reason: i64) {
    diagnostics::event(
        Level::Warning,
        "dictionary",
        "invalid_table",
        &[
            ("table", table as i64),
            ("line", line as i64),
            ("reason", reason),
        ],
    );
}

/// 與現有 `limit_chars` 預設值相同：保留 BMP 與指定 emoji 範圍。
pub(crate) fn allowed_text(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| (ch as u32) <= 0xffff || (0x1f000..=0x1ffff).contains(&(ch as u32)))
}

pub(crate) fn is_han_ideograph(ch: char) -> bool {
    // Unicode 17.0 的 CJK Unified Ideograph 與 CJK Compatibility Ideograph 字名範圍。
    matches!(ch as u32,
        0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFA6D | 0xFA70..=0xFAD9
        | 0x20000..=0x2A6DF | 0x2A700..=0x2B81D | 0x2B820..=0x2CEAD
        | 0x2CEB0..=0x2EBE0 | 0x2EBF0..=0x2EE5D | 0x2F800..=0x2FA1D
        | 0x30000..=0x3134A | 0x31350..=0x33479)
}

pub(crate) fn decode_dictionary_text(text: Cow<'_, str>) -> Cow<'_, str> {
    if !text.contains("\\n") {
        return text;
    }
    let mut result = String::with_capacity(text.len());
    let mut rest = text.as_ref();
    while let Some(index) = rest.find("\\n") {
        let before = &rest[..index];
        let text_before = before.trim_end_matches('\\');
        let slashes = before.len() - text_before.len() + 1;
        result.push_str(text_before);
        result.extend(std::iter::repeat_n('\\', slashes / 2));
        result.push(if slashes % 2 == 0 { 'n' } else { '\n' });
        rest = &rest[index + 2..];
    }
    result.push_str(rest);
    Cow::Owned(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Edit, Key, Session};

    fn select_shortcut(dictionary: Arc<Dictionary>, code: &str) -> String {
        let mut session = Session::new(dictionary);
        session.handle(Key::ToggleMode);
        for key in code.chars() {
            assert!(session.handle(Key::Letter(key)).handled);
        }
        match session.handle(Key::Space).edit {
            Edit::Commit(text) | Edit::CommitCandidate(text) => text,
            edit => panic!("私人詞條未上屏：{edit:?}"),
        }
    }

    #[test]
    fn wide_candidates_preserve_first_form_and_unicode_after_deduplication() {
        let mut table = String::from("...\n");
        for _ in 0..600 {
            table.push_str("日\ta\n𠮷\ta\n甲\\n乙\ta\n🧑🏽‍💻\ta\n");
        }
        let dict = Dictionary::parse([("base", table.as_str())]).unwrap();
        let items = dict.render_matches(0..dict.entries.len(), None);
        assert_eq!(
            items.iter().map(|m| m.entry).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
        assert_eq!(dict.original(items[2]), "甲\n乙");
    }

    #[test]
    fn compact_matches_preserve_converted_forms_and_escaped_single_chars() {
        assert_eq!(std::mem::size_of::<DictionaryMatch>(), 8);
        let table = format!("...\n钁\ta\n镢\ta\n\\n\ta\n{}", "钁\ta\n".repeat(2048));
        let dict = Dictionary::parse([("base", table.as_str())]).unwrap();
        let converter = crate::simplify::current();
        let items = dict.render_matches(0..dict.entries.len(), Some(&converter));
        let values: Vec<_> = items
            .iter()
            .map(|&item| dict.text(item, Some(&converter)))
            .collect();
        assert_eq!(values, ["镢", "䦆", "\n"]);
        assert_eq!(dict.original(items[0]), "钁");
    }

    #[test]
    fn quick_index_matches_sorted_codes_including_single_letters_and_ties() {
        let mut table = String::from("...\n");
        for first in 'a'..='z' {
            for last in ('a'..='z').rev() {
                table.push_str(&format!("甲\t{first}b{last}\n乙\t{first}{last}\n"));
            }
            table.push_str(&format!("丙\t{first}\n"));
        }
        let dictionary =
            Dictionary::parse([("base", table.as_str()), ("custom", "...\n丁\tab\n")]).unwrap();
        let mut expected: Vec<_> = (0..dictionary.entries.len() - 1).collect();
        expected.sort_by_key(|&i| dictionary.entries[i].quick());
        assert_eq!(dictionary.quick_index(), expected);
    }

    #[test]
    fn clipboard_hotkey_is_never_a_candidate_or_a_dictionary_error() {
        for setting in [
            "__oxide_send_input_clipboard_raw__\tAlt+V",
            "__oxide_send_input_clipboard_raw__\tabc",
            "__oxide_send_input_clipboard_raw__ Ctrl+1",
            "__oxide_send_input_clipboard_raw__Alt+V",
            "__oxide_send_input_clipboard_raw__",
            "  # __oxide_send_input_clipboard_raw__\tAlt+V",
        ] {
            let custom = format!("---\n...\n{setting}\n掌\tabc\n");
            let dict = Dictionary::parse([("base", "...\n日\ta\n"), ("custom", &custom)]).unwrap();
            assert_eq!(dict.custom_entries().len(), 1);
            assert_eq!(&*dict.custom_entries()[0].text, "掌");
        }
    }

    #[test]
    fn clipboard_and_clock_commands_require_the_exact_oxide_names() {
        for (suffix, command) in [
            ("clipboard_raw", Command::ClipboardRaw),
            ("clipboard_s2t", Command::ClipboardConverted),
            ("time", Command::Time),
            ("date", Command::Date),
        ] {
            assert_eq!(
                Command::from_marker(&format!("__oxide_{suffix}__")),
                Some(command)
            );
            assert_eq!(Command::from_marker(&format!("__rime_{suffix}__")), None);
        }
    }

    #[test]
    fn private_dictionary_can_commit_a_literal_leading_hash() {
        let base = "...\n日\ta\n";
        let custom = concat!(
            "---\r\n",
            "escape_leading_hash: true\r\n",
            "...\r\n",
            "# 註解\theading\r\n",
            "\\# 審查筆記\\n第二行\theading\r\n",
            "\\\\#archive\tpath\r\n",
            "\\\\server\\share\tunc\r\n",
        );
        let dictionary = Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap());

        assert_eq!(
            select_shortcut(dictionary.clone(), "heading"),
            "# 審查筆記\n第二行"
        );
        assert_eq!(select_shortcut(dictionary.clone(), "path"), r"\#archive");
        assert_eq!(select_shortcut(dictionary, "unc"), r"\\server\share");
    }

    #[test]
    fn default_hash_behavior_preserves_comments_and_literal_backslashes() {
        let base = "...\n日\ta\n";
        let custom = "...\n# 註解\tpath\n\\#archive\tpath\n";
        let dictionary = Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap());

        assert_eq!(select_shortcut(dictionary, "path"), r"\#archive");
    }
}
