//! 查詢字庫並展開動態指令，保留每次組字的候選快照。
use super::{preview, Command, LookupFailure, Match, Session};
use crate::dictionary::{stroke_code_for_key, DictionaryMatch, InputMode, JyutpingMatches};
use crate::homophone::JyutpingCandidate;
use crate::smart::{Candidate, CandidateContext};
use std::{borrow::Cow, sync::Arc};
use unicode_segmentation::UnicodeSegmentation;

impl Session {
    pub(super) fn match_display(&self, item: &Match) -> String {
        let comment = match item {
            Match::Remote { preview, .. } => return preview.to_string(),
            Match::Smart(candidate) => return candidate.text.clone(),
            Match::Homophone { comment, .. } => comment.as_ref(),
            Match::Generated { comment, .. } => comment,
            Match::Local(_) | Match::Jyutping(_) => "",
        };
        let mut text = preview(&self.match_text(item), self.input_mode);
        if !comment.is_empty() {
            text.push(' ');
            text.push_str(comment);
        }
        text
    }

    pub(super) fn candidate_readings(&self, index: usize, text: &str) -> Vec<Option<Arc<str>>> {
        if self.input_mode != InputMode::Jyutping && self.homophone_anchor().is_none() {
            return Vec::new();
        }
        let mut readings: Vec<_> = self.composition.readings().collect();
        if let Some(item) = self.matches.get(index) {
            if let Some(suffix) = self
                .composition
                .displayed_parts()
                .try_fold(text, |text, prefix| text.strip_prefix(prefix))
            {
                let suffix_readings = Self::readings_for_match(item, suffix);
                if suffix_readings.is_empty() && !readings.is_empty() {
                    readings.extend(suffix.graphemes(true).map(|_| None));
                } else {
                    readings.extend(suffix_readings);
                }
            }
        }
        if !readings.is_empty()
            && (readings.len() != text.graphemes(true).count()
                || readings.iter().all(Option::is_none))
        {
            readings.clear();
        }
        readings
    }

    pub(super) fn readings_for_match(item: &Match, text: &str) -> Vec<Option<Arc<str>>> {
        match item {
            Match::Jyutping(item) => align_readings(vec![Some(item.reading.clone())], text),
            Match::Smart(item) => smart_readings(item, text),
            Match::Homophone {
                reading,
                text: base,
                ..
            } if !reading.is_empty() => {
                // 來源字後面嘅讀音說明亦佔顯示格，但唔加注音。
                let Some(comment) = text.strip_prefix(&**base) else {
                    return Vec::new();
                };
                let mut cells = align_readings(vec![Some(reading.clone())], base);
                if !cells.is_empty() {
                    cells.extend(comment.graphemes(true).map(|_| None));
                }
                cells
            }
            _ => Vec::new(),
        }
    }

    pub(super) fn refresh(&mut self) {
        let code = self.left_code().to_ascii_lowercase();
        let raw = code.as_str();
        if !Command::ClipboardRaw.code(self.input_mode).starts_with(raw)
            || raw.is_empty()
            || self.punctuation.is_some()
        {
            self.clipboard_snapshot = None;
        }
        self.lookup_failure = None;
        self.composition.recovery = None;
        self.remote_strokes = None;
        self.matches = (if let Some(matches) = self.homophone_results() {
            matches
        } else if let Some(matches) = self.lookup_smart(raw) {
            matches
        } else if raw.contains('\'') {
            Vec::new()
        } else if self.input_mode == InputMode::Jyutping {
            self.lookup_jyutping_ordered(raw).0
        } else {
            self.lookup_dictionary(raw)
        })
        .into();
        self.selected = 0;
    }

    pub(super) fn lookup_jyutping_ordered(&mut self, raw: &str) -> (Vec<Match>, usize) {
        if raw.is_empty() {
            return (Vec::new(), 0);
        }
        let context = self.lookup_context();
        let scores = self.local_scores(context);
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
                scores.as_deref(),
            );
            ordered_jyutping(
                ordinary,
                ordinary_exact,
                custom_exact,
                custom.into_iter().map(|item| self.local_match(item, raw)),
            )
        } else {
            let Ok(base) = crate::broker::jyutping(
                raw,
                self.fuzzy_enabled,
                self.limit_chars,
                self.simplification,
                context,
            ) else {
                self.lookup_failure = Some(LookupFailure::Unavailable);
                return (Vec::new(), 0);
            };
            self.order_remote_matches(base, raw)
        }
    }

    pub(super) fn lookup_dictionary(&mut self, raw: &str) -> Vec<Match> {
        if raw.is_empty() {
            return Vec::new();
        }
        let mode = self.input_mode;
        let history = self.lookup_context();
        let scores = self.local_scores(history);
        if let Some(dictionaries) = &self.dictionaries {
            let Some(dictionary) = dictionaries.table(mode) else {
                self.lookup_failure = Some(LookupFailure::Unavailable);
                return Vec::new();
            };
            let entries = dictionary.lookup_with_prediction(
                mode,
                raw,
                self.limit_chars,
                self.converter(),
                &dictionaries.ranking,
                scores.as_deref(),
            );
            return self.local_matches(entries, raw);
        }
        if mode == InputMode::Stroke && raw.chars().all(|key| stroke_code_for_key(key).is_some()) {
            // 只有公開筆劃鍵的輸入不用展開動態指令。保留少量預覽，其餘逐頁取得。
            if let Ok(strokes) = crate::broker::lookup_stroke_pages(
                raw,
                self.limit_chars,
                self.simplification,
                history,
            ) {
                if strokes.count > 0 {
                    self.remote_strokes = Some(Arc::new(strokes));
                }
                return Vec::new();
            }
        }
        let Ok(entries) =
            crate::broker::lookup(mode, raw, self.limit_chars, self.simplification, history)
        else {
            self.lookup_failure = Some(LookupFailure::Unavailable);
            return Vec::new();
        };
        self.remote_matches(entries, raw)
    }

    pub(super) fn local_scores(
        &mut self,
        context: CandidateContext,
    ) -> Option<Arc<crate::smart::ContextScores>> {
        if self.dictionaries.is_none() || context.is_empty() {
            return None;
        }
        let enabled = self.prediction.context_enabled(self.input_mode);
        if enabled {
            if let Some((saved, scores)) = &self.word_scores {
                if *saved == context {
                    return Some(scores.clone());
                }
            }
        }
        // 每段只向 Broker 查一次原文尾字，唔喺宿主重載詞庫。未就緒時沿用模型。
        #[cfg(not(test))]
        let words = enabled
            .then(|| crate::broker::word_matches(context))
            .flatten();
        #[cfg(test)]
        let words = enabled
            .then(|| super::smart::fixture_words(context))
            .flatten();
        let scores = Arc::new(crate::smart::ContextScores::current(
            context,
            words.unwrap_or_default(),
        )?);
        if enabled {
            self.word_scores = Some((context, scores.clone()));
        }
        Some(scores)
    }

    pub(super) fn lookup_context(&self) -> CandidateContext {
        let context_enabled = self.prediction.context_enabled(self.input_mode);
        if self.input_mode == InputMode::Jyutping && context_enabled {
            self.composition.with_history(self.candidate_context)
        } else if self.composition.start() != 0 && (self.smart_mode() || context_enabled) {
            self.composition.context()
        } else if context_enabled {
            self.candidate_context
        } else {
            CandidateContext::default()
        }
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

    pub(super) fn local_match(&mut self, item: DictionaryMatch, raw: &str) -> Option<Match> {
        match self.local_dictionary().command(item) {
            Some(command) => self.generated_command(command, raw),
            None => Some(Match::Local(item)),
        }
    }

    pub(super) fn remote_match(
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
                let sandboxed = self.is_sandboxed();
                let snapshot = self
                    .clipboard_snapshot
                    .get_or_insert_with(|| self.command_provider.clipboard().map(Arc::new))
                    .as_ref()?;
                let text = match command {
                    Command::ClipboardRaw if self.simplification => {
                        snapshot.simplified(&self.converter, sandboxed)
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
            Match::Smart(candidate) => Cow::Borrowed(&candidate.text),
            Match::Jyutping(candidate) => Cow::Borrowed(&candidate.text),
            Match::Remote { preview: text, .. }
            | Match::Homophone { text, .. }
            | Match::Generated { text, .. } => Cow::Borrowed(text),
        }
    }
}

pub(super) fn smart_readings(candidate: &Candidate, text: &str) -> Vec<Option<Arc<str>>> {
    let readings = candidate
        .parts
        .iter()
        .flat_map(|part| {
            let mut syllables = part
                .reading
                .as_deref()
                .unwrap_or_default()
                .split_whitespace();
            part.original
                .chars()
                .map(move |_| syllables.next().map(Arc::from))
        })
        .collect();
    align_readings(readings, text)
}

fn align_readings(mut readings: Vec<Option<Arc<str>>>, text: &str) -> Vec<Option<Arc<str>>> {
    // 繁簡轉換後只有仍能逐字對齊時，才畫原詞的讀音。
    let mut displayed = text.graphemes(true);
    for reading in &mut readings {
        let Some(grapheme) = displayed.next() else {
            return Vec::new();
        };
        if !grapheme.starts_with(|ch| ch == '〇' || crate::dictionary::is_han_ideograph(ch)) {
            *reading = None;
        }
    }
    if displayed.next().is_some() || readings.iter().all(Option::is_none) {
        readings.clear();
    }
    readings
}

pub(super) fn ordered_jyutping(
    ordinary: Vec<JyutpingCandidate>,
    ordinary_exact: usize,
    custom_exact: usize,
    mut custom: impl Iterator<Item = Option<Match>>,
) -> (Vec<Match>, usize) {
    let mut result = Vec::with_capacity(ordinary.len() + custom.size_hint().0);
    let mut ordinary = ordinary.into_iter().map(Match::Jyutping);
    result.extend(ordinary.by_ref().take(ordinary_exact));
    result.extend(custom.by_ref().take(custom_exact).flatten());
    let exact = result.len();
    result.extend(ordinary);
    result.extend(custom.flatten());
    (result, exact)
}
