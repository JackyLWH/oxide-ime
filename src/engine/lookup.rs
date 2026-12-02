//! 建立倉頡、粵拼、同音及動態候選，保留每次組字的查詢快照。
use super::{
    preview, Command, HomophoneAnchor, HomophoneFrame, HomophoneSelection, Match, Session,
};
use crate::dictionary::{
    allowed_text, decode_dictionary_text, stroke_key, DictionaryMatch, InputMode, JyutpingMatches,
};
use std::{borrow::Cow, collections::HashSet, sync::Arc};

impl Session {
    pub(super) fn homophone_anchor(&self) -> Option<&HomophoneAnchor> {
        self.homophone_frames.last()?.anchor.as_deref()
    }

    fn remember_homophone_selection(&mut self) {
        let selection = self.matches.get(self.selected).map(|item| match item {
            Match::Local(item) => {
                HomophoneSelection::Dictionary(self.local_dictionary().source(*item).clone())
            }
            Match::Remote { preview, .. } => HomophoneSelection::RemotePreview(preview.clone()),
            Match::Homophone { original, .. } | Match::Generated { text: original, .. } => {
                HomophoneSelection::Original(original.clone())
            }
        });
        if let Some(frame) = self.homophone_frames.last_mut() {
            frame.selected = self.selected;
            frame.selection = selection;
        }
    }

    pub(super) fn advance_homophone(&mut self, ch: char) {
        while self.homophone_frames.len() < self.raw.len() {
            self.homophone_frames.push(HomophoneFrame::default());
        }
        if !self.raw.is_empty() {
            self.remember_homophone_selection();
        }
        let previous = self.homophone_frames.last();
        let mut next = HomophoneFrame::default();
        if self.punctuation.is_none() {
            if let Some(previous) = previous {
                let key = ch.to_ascii_lowercase();
                // 單獨輸入 xz 時照倉頡碼查字。尾 z 與同音搜尋重疊時優先查同音。
                let ordinary_stroke = self.input_mode == InputMode::Stroke
                    && self.raw.chars().all(|key| stroke_key(key).is_some());
                let ordinary_code = !self.raw.eq_ignore_ascii_case("x")
                    && self
                        .raw
                        .bytes()
                        .all(|byte| (b'a'..=b'y').contains(&byte.to_ascii_lowercase()));
                if key == 'z' && (previous.anchor.is_some() || ordinary_stroke || ordinary_code) {
                    next.anchor = self.new_homophone_anchor(previous);
                } else if key == 'x' && previous.anchor.is_some() {
                    next.anchor = previous.anchor.clone();
                    next.tone_index = previous.tone_index.saturating_add(1);
                }
            }
        }
        self.homophone_frames.push(next);
    }

    fn new_homophone_anchor(&self, previous: &HomophoneFrame) -> Option<Arc<HomophoneAnchor>> {
        let from_snapshot = |snapshot, index| {
            let source = Arc::from(crate::broker::resolve_original(snapshot, index).ok()?);
            Some((source, Some((snapshot, index))))
        };
        let (source, snapshot) = if let Some(strokes) = &self.remote_strokes {
            from_snapshot(strokes.snapshot, self.selected as u32)?
        } else {
            match self.matches.get(self.selected)? {
                Match::Local(item) => {
                    let dictionary = self.local_dictionary();
                    let source = match dictionary.original(*item) {
                        Cow::Borrowed(_) => dictionary.source(*item).clone(),
                        Cow::Owned(text) => Arc::from(text),
                    };
                    (source, None)
                }
                Match::Remote {
                    snapshot, index, ..
                } => from_snapshot(*snapshot, *index)?,
                Match::Homophone { original, .. } | Match::Generated { text: original, .. } => {
                    (original.clone(), None)
                }
            }
        };
        if source.is_empty() || matches!(source.as_ref(), "「輸入錯誤」" | "「输入错误」")
        {
            return None;
        }
        let mode = self.input_mode;
        let reverse = if let Some(dictionaries) = &self.dictionaries {
            dictionaries
                .table(mode)
                .map(|dictionary| dictionary.reverse(&source, Some(mode)))
                .unwrap_or_default()
        } else if let Some((snapshot, index)) = snapshot {
            crate::broker::reverse_match(snapshot, index, mode).unwrap_or_default()
        } else {
            crate::broker::reverse(&source, mode).unwrap_or_default()
        };
        let roots = if mode == InputMode::Stroke {
            reverse
        } else {
            super::radicals(&reverse)
        };
        let anchor = previous.anchor.as_deref();
        Some(Arc::new(HomophoneAnchor {
            source,
            roots: Arc::from(roots),
            command_start: anchor.map_or(self.raw.len(), |anchor| anchor.command_start),
        }))
    }

    pub(super) fn restore_homophone_selection(&mut self) {
        let Some(frame) = self.homophone_frames.last() else {
            return;
        };
        let selected = frame.selected;
        if let Some(strokes) = &self.remote_strokes {
            self.selected = selected.min(strokes.count.saturating_sub(1));
            return;
        }
        let Some(selection) = &frame.selection else {
            self.selected = selected.min(self.matches.len().saturating_sub(1));
            return;
        };
        let matches_source = |item: &Match| match (item, selection) {
            (Match::Remote { preview, .. }, HomophoneSelection::RemotePreview(previous)) => {
                preview == previous
            }
            (Match::Local(item), HomophoneSelection::Dictionary(source)) => {
                self.local_dictionary().source(*item) == source
            }
            (Match::Local(item), HomophoneSelection::Original(source)) => {
                self.local_dictionary().original(*item) == source.as_ref()
            }
            (
                Match::Homophone { original, .. } | Match::Generated { text: original, .. },
                HomophoneSelection::Original(source),
            ) => original == source,
            (
                Match::Homophone { original, .. } | Match::Generated { text: original, .. },
                HomophoneSelection::Dictionary(source),
            ) => original.as_ref() == decode_dictionary_text(Cow::Borrowed(source)).as_ref(),
            (Match::Remote { preview: value, .. }, HomophoneSelection::Original(source)) => {
                if let Some(converter) = self.converter() {
                    converter
                        .candidate_forms(source)
                        .any(|form| preview(&form, self.input_mode) == value.as_ref())
                } else {
                    preview(source, self.input_mode) == value.as_ref()
                }
            }
            _ => false,
        };
        self.selected = if self.matches.get(selected).is_some_and(matches_source) {
            selected
        } else {
            self.matches.iter().position(matches_source).unwrap_or(0)
        };
    }

    fn homophone_matches(&self, anchor: &HomophoneAnchor, tone_index: usize) -> Vec<Match> {
        let entries = if let Some(dictionaries) = &self.dictionaries {
            let fuzzy = self
                .fuzzy
                .clone()
                .unwrap_or_else(crate::homophone::Fuzzy::standard);
            crate::homophone::lookup(
                &fuzzy,
                &anchor.source,
                tone_index,
                self.fuzzy_enabled,
                &dictionaries.ranking,
            )
        } else {
            crate::broker::homophones(&anchor.source, tone_index, self.fuzzy_enabled)
                .unwrap_or_default()
        };
        self.phonetic_matches(entries)
    }

    fn phonetic_matches(&self, entries: Vec<(String, String)>) -> Vec<Match> {
        let mut seen = HashSet::<Arc<str>>::new();
        let mut result = Vec::new();
        let converter = self.converter();
        for (original, comment) in entries {
            if original == "「輸入錯誤」" && comment.is_empty() {
                continue;
            }
            if self.limit_chars && !allowed_text(&original) {
                continue;
            }
            let original: Arc<str> = Arc::from(original);
            let comment: Arc<str> = Arc::from(comment);
            let forms = converter
                .into_iter()
                .flat_map(|converter| converter.candidate_forms(&original))
                .chain(
                    converter
                        .is_none()
                        .then_some(Cow::Borrowed(original.as_ref())),
                );
            for text in forms {
                if seen.contains(text.as_ref()) {
                    continue;
                }
                let text = if converter.is_some() {
                    Arc::from(text.as_ref())
                } else {
                    original.clone()
                };
                seen.insert(text.clone());
                result.push(Match::Homophone {
                    original: original.clone(),
                    text,
                    comment: comment.clone(),
                });
            }
        }
        result
    }

    pub(super) fn match_display(&self, item: &Match) -> String {
        if let Match::Remote { preview, .. } = item {
            return preview.to_string();
        }
        let mut text = preview(&self.match_text(item), self.input_mode);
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

    pub(super) fn refresh(&mut self) {
        let raw = self.raw.to_ascii_lowercase();
        if !Command::ClipboardRaw
            .code(self.input_mode)
            .starts_with(&raw)
            || raw.is_empty()
            || self.punctuation.is_some()
        {
            self.clipboard_snapshot = None;
        }
        self.lookup_failed = false;
        self.remote_strokes = None;
        self.matches = (if self.input_mode == InputMode::Jyutping {
            self.lookup_jyutping(&raw)
        } else if let Some((anchor, tone)) = self.homophone_frames.last().and_then(|frame| {
            frame
                .anchor
                .as_deref()
                .map(|anchor| (anchor, frame.tone_index))
        }) {
            self.homophone_matches(anchor, tone)
        } else {
            self.lookup_dictionary(&raw)
        })
        .into();
        self.selected = 0;
    }

    fn lookup_jyutping(&mut self, raw: &str) -> Vec<Match> {
        if raw.is_empty() {
            return Vec::new();
        }
        if let Some(dictionaries) = &self.dictionaries {
            let fuzzy = self
                .fuzzy
                .clone()
                .unwrap_or_else(crate::homophone::Fuzzy::standard);
            let JyutpingMatches {
                ordinary,
                custom,
                ordinary_exact,
                custom_exact,
            } = dictionaries.jyutping(
                &fuzzy,
                raw,
                self.fuzzy_enabled,
                self.limit_chars,
                self.converter(),
            );
            ordered_jyutping(
                ordinary,
                ordinary_exact,
                custom_exact,
                custom.into_iter().map(|item| self.local_match(item, raw)),
            )
        } else {
            let Ok(JyutpingMatches {
                ordinary,
                custom,
                ordinary_exact,
                custom_exact,
            }) = crate::broker::jyutping(
                raw,
                self.fuzzy_enabled,
                self.limit_chars,
                self.simplification,
            )
            else {
                self.lookup_failed = true;
                return Vec::new();
            };
            let snapshot = custom.snapshot;
            ordered_jyutping(
                ordinary,
                ordinary_exact,
                custom_exact,
                custom
                    .entries
                    .into_iter()
                    .enumerate()
                    .map(|(index, preview)| self.remote_match(snapshot, index, preview, raw)),
            )
        }
    }

    fn lookup_dictionary(&mut self, raw: &str) -> Vec<Match> {
        if raw.is_empty() {
            return Vec::new();
        }
        let mode = self.input_mode;
        if let Some(dictionaries) = &self.dictionaries {
            let Some(dictionary) = dictionaries.table(mode) else {
                self.lookup_failed = true;
                return Vec::new();
            };
            let entries = dictionary.lookup(
                mode,
                raw,
                self.limit_chars,
                self.converter(),
                &dictionaries.ranking,
            );
            return self.local_matches(entries, raw);
        }
        if mode == InputMode::Stroke
            && raw
                .chars()
                .all(|key| crate::dictionary::stroke_key(key).is_some())
        {
            // 只有公開筆劃鍵的輸入不用展開動態指令。保留少量預覽，其餘逐頁取得。
            if let Ok(strokes) =
                crate::broker::lookup_stroke_pages(raw, self.limit_chars, self.simplification)
            {
                if strokes.count > 0 {
                    self.remote_strokes = Some(Arc::new(strokes));
                }
                return Vec::new();
            }
        }
        let Ok(entries) = crate::broker::lookup(mode, raw, self.limit_chars, self.simplification)
        else {
            self.lookup_failed = true;
            return Vec::new();
        };
        self.remote_matches(entries, raw)
    }

    fn local_matches(&mut self, entries: Vec<DictionaryMatch>, raw: &str) -> Vec<Match> {
        entries
            .into_iter()
            .filter_map(|item| self.local_match(item, raw))
            .collect()
    }

    fn remote_matches(
        &mut self,
        entries: crate::broker::RemoteCandidates,
        raw: &str,
    ) -> Vec<Match> {
        entries
            .entries
            .into_iter()
            .enumerate()
            .filter_map(|(index, preview)| self.remote_match(entries.snapshot, index, preview, raw))
            .collect()
    }

    fn local_match(&mut self, item: DictionaryMatch, raw: &str) -> Option<Match> {
        match self.local_dictionary().command(item) {
            Some(command) => self.generated_command(command, raw),
            None => Some(Match::Local(item)),
        }
    }

    fn remote_match(
        &mut self,
        snapshot: u64,
        index: usize,
        preview: Arc<str>,
        raw: &str,
    ) -> Option<Match> {
        match Command::from_marker(&preview) {
            Some(command) => self.generated_command(command, raw),
            None => Some(Match::Remote {
                preview,
                snapshot,
                index: index as u32,
            }),
        }
    }

    fn generated_command(&mut self, command: Command, raw: &str) -> Option<Match> {
        if raw.is_empty() || !command.code(self.input_mode).starts_with(raw) {
            return None;
        }
        let (text, comment) = match command {
            Command::Time => (Arc::from(self.command_provider.time()), "時間"),
            Command::Date => (Arc::from(self.command_provider.date()), "日期"),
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
                        snapshot.simplified(&self.converter)
                    }
                    Command::ClipboardRaw => snapshot.raw.clone(),
                    Command::ClipboardConverted => snapshot.converted.clone()?,
                    _ => unreachable!(),
                };
                (text, "")
            }
        };
        Some(Match::Generated {
            text,
            comment,
            command,
        })
    }

    pub(super) fn match_text<'a>(&'a self, entry: &'a Match) -> Cow<'a, str> {
        match entry {
            Match::Local(index) => self.local_dictionary().text(*index, self.converter()),
            Match::Remote { preview, .. } => Cow::Borrowed(preview),
            Match::Homophone { text, .. } => Cow::Borrowed(text),
            Match::Generated { text, .. } => Cow::Borrowed(text),
        }
    }
}

fn ordered_jyutping(
    ordinary: Vec<Arc<str>>,
    ordinary_exact: usize,
    custom_exact: usize,
    mut custom: impl Iterator<Item = Option<Match>>,
) -> Vec<Match> {
    let mut result = Vec::with_capacity(ordinary.len() + custom.size_hint().0);
    let empty_comment: Arc<str> = Arc::from("");
    let mut ordinary = ordinary.into_iter().map(|text| Match::Homophone {
        original: text.clone(),
        text,
        comment: empty_comment.clone(),
    });
    result.extend(ordinary.by_ref().take(ordinary_exact));
    result.extend(custom.by_ref().take(custom_exact).flatten());
    result.extend(ordinary);
    result.extend(custom.flatten());
    result
}
