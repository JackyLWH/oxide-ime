//! 組字游標使用原碼位置，已揀片段保留文字同原碼範圍，直到最後上屏。
use std::{ops::Range, sync::Arc};

use crate::dictionary::{cangjie_roots, stroke_code_for_key, stroke_root, InputMode};
use crate::smart::{Candidate, CandidateContext, Segment};
use unicode_segmentation::UnicodeSegmentation;

use super::{preview, Edit, Match, Outcome, Session};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preedit {
    pub text: String,
    pub caret_from_end: usize,
}

impl<T: Into<String>> From<T> for Preedit {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            caret_from_end: 0,
        }
    }
}

#[derive(Clone)]
struct Confirmed {
    end: usize,
    text: String,
    display: Option<String>,
    readings: Vec<Option<Arc<str>>>,
    batch: bool,
    context: CandidateContext,
}

impl Confirmed {
    fn displayed(&self) -> &str {
        self.display.as_deref().unwrap_or(&self.text)
    }
}

#[derive(Clone, Default)]
pub(super) struct Composition {
    confirmed: Vec<Arc<Confirmed>>,
    /// None 代表原碼最尾。自動顯示嘅分隔符唔佔碼位。
    caret: Option<usize>,
    pub(super) recovery: Option<Arc<Candidate>>,
    // 全段未確認原碼嘅絕對碼位。游標移動後仍可用於右邊尚未查候選嘅位置。
    boundaries: Option<Arc<[usize]>>,
}

impl Composition {
    pub(super) fn start(&self) -> usize {
        self.confirmed.last().map_or(0, |part| part.end)
    }

    pub(super) fn caret(&self, raw: &str) -> usize {
        self.caret.unwrap_or(raw.len())
    }

    pub(super) fn has_suffix(&self) -> bool {
        self.caret.is_some()
    }

    pub(super) fn prefix(&self) -> String {
        self.displayed_parts().collect()
    }

    pub(super) fn displayed_parts(&self) -> impl Iterator<Item = &str> + '_ {
        self.confirmed.iter().map(|part| part.displayed())
    }

    pub(super) fn with_history(&self, mut history: CandidateContext) -> CandidateContext {
        match self.confirmed.as_slice() {
            [] => history,
            [part] => {
                history.record(&part.text);
                history
            }
            _ => self.context(),
        }
    }

    pub(super) fn context(&self) -> CandidateContext {
        self.confirmed
            .last()
            .map_or_else(CandidateContext::default, |part| part.context)
    }

    pub(super) fn needs_batch_commit(&self) -> bool {
        self.confirmed.iter().any(|part| part.batch)
    }

    pub(super) fn readings(&self) -> impl Iterator<Item = Option<Arc<str>>> + '_ {
        self.confirmed
            .iter()
            .flat_map(|part| part.readings.iter().cloned())
    }

    pub(super) fn invalidate_boundaries(&mut self) {
        self.boundaries = None;
    }

    fn set_caret(&mut self, index: usize, raw_len: usize) {
        self.caret = (index < raw_len).then_some(index);
    }
}

impl Session {
    pub(crate) fn can_move_caret(&self) -> bool {
        !self.ascii_mode && !self.menu_open && !self.raw.is_empty()
    }

    pub(super) fn left_code(&self) -> &str {
        let left = &self.raw[self.lookup_start()..self.composition.caret(&self.raw)];
        if self.smart_mode() {
            left.trim_end_matches('\'')
        } else {
            left
        }
    }

    fn lookup_start(&self) -> usize {
        let start = self.composition.start();
        let left = &self.raw[start..self.composition.caret(&self.raw)];
        // 刪碼後可能只剩分隔鍵。保留原碼供復原，查碼略過開首的分隔符。
        if self.smart_mode() || start != 0 {
            start + left.len() - left.trim_start_matches('\'').len()
        } else {
            start
        }
    }

    pub(super) fn move_caret(&mut self, left: bool) -> Outcome {
        let caret = self.composition.caret(&self.raw);
        let index = if left {
            if caret > self.composition.start() {
                caret - 1
            } else if self.composition.confirmed.pop().is_some() {
                self.composition.invalidate_boundaries();
                self.homophone_frames.clear();
                caret
            } else {
                return Outcome::handled(Edit::None);
            }
        } else if caret < self.raw.len() {
            caret + 1
        } else {
            return Outcome::handled(Edit::None);
        };
        self.move_to(index)
    }

    pub(super) fn move_boundary(&mut self, left: bool) -> Outcome {
        if !self.can_move_caret() || !self.smart_mode() {
            return Outcome::handled(Edit::None);
        }
        let caret = self.composition.caret(&self.raw);
        let end = self.raw.len();
        let position = if left {
            let start = self.lookup_start();
            self.preedit_parts()
                .iter()
                .skip(1)
                .rev()
                .map(|part| start + part.start)
                .find(|&point| point < caret)
                .unwrap_or_else(|| self.composition.start())
        } else if caret == end {
            end
        } else {
            if self.composition.boundaries.is_none() {
                let span = self.unconfirmed_span();
                self.composition.boundaries = self
                    .decode_boundaries(&self.raw[span.clone()])
                    .map(|points| points.into_iter().map(|point| span.start + point).collect());
            }
            self.composition
                .boundaries
                .as_deref()
                .and_then(|points| points.get(points.partition_point(|&point| point <= caret)))
                .copied()
                .unwrap_or(end)
        };
        if position == caret {
            Outcome::handled(Edit::None)
        } else {
            self.move_to(position)
        }
    }

    fn move_to(&mut self, position: usize) -> Outcome {
        // 離開原碼末尾時可用已揀中嘅全段候選，避免下次右跳再查成段。
        if !self.composition.has_suffix()
            && position < self.raw.len()
            && self.composition.boundaries.is_none()
            && self.smart_mode()
        {
            let span = self.unconfirmed_span();
            if let Some(Match::Smart(candidate)) = self.matches.get(self.selected) {
                if candidate
                    .parts
                    .last()
                    .is_some_and(|part| part.end == span.len())
                {
                    self.composition.boundaries = Some(
                        candidate
                            .parts
                            .iter()
                            .skip(1)
                            .map(|part| span.start + part.start)
                            .collect(),
                    );
                }
            }
        }
        self.composition.set_caret(position, self.raw.len());
        self.refresh();
        self.update_preedit()
    }

    fn unconfirmed_span(&self) -> Range<usize> {
        let start = self.composition.start();
        let raw = &self.raw[start..];
        let trimmed = raw.trim_start_matches('\'');
        let start = start + raw.len() - trimmed.len();
        start..start + trimmed.trim_end_matches('\'').len()
    }

    fn preedit_parts(&self) -> &[Segment] {
        match self.matches.get(self.selected) {
            Some(Match::Smart(candidate)) => &candidate.parts,
            _ => self
                .composition
                .recovery
                .as_ref()
                .map_or(&[], |item| &item.parts),
        }
    }

    pub(super) fn insert_code(&mut self, ch: char) {
        let caret = self.composition.caret(&self.raw);
        self.raw.insert(caret, ch);
        self.composition.invalidate_boundaries();
        self.composition.set_caret(caret + 1, self.raw.len());
    }

    pub(super) fn backspace(&mut self) -> Outcome {
        if self.raw.is_empty() {
            return self.cancel_composition(Edit::Cancel);
        }
        let caret = self.composition.caret(&self.raw);
        if caret == self.composition.start() && self.composition.confirmed.pop().is_none() {
            return Outcome::handled(Edit::None);
        }
        let tail = !self.composition.has_suffix();
        self.raw.remove(caret - 1);
        self.composition.invalidate_boundaries();
        self.composition.set_caret(caret - 1, self.raw.len());
        if tail {
            self.homophone_frames.pop();
        } else {
            self.homophone_frames.clear();
        }
        self.refresh();
        if tail {
            self.restore_homophone_selection();
        }
        if self.is_composing() {
            self.update_preedit()
        } else {
            Outcome::handled(Edit::Cancel)
        }
    }

    pub(super) fn confirm_part(
        &mut self,
        text: String,
        mut readings: Vec<Option<Arc<str>>>,
        batch: bool,
        preview_only: bool,
    ) -> Outcome {
        let mut context = self.composition.context();
        context.record(&text);
        // 預編輯只顯示單行縮略，長詞同剪貼簿內容留待正式上屏。
        let display = (preview_only || batch || text.contains(['\r', '\n']))
            .then(|| preview(&text, self.input_mode));
        if self.input_mode == InputMode::Jyutping && readings.is_empty() {
            let visible = display.as_deref().unwrap_or(&text);
            readings.resize(visible.graphemes(true).count(), None);
        }
        let caret = self.composition.caret(&self.raw);
        let end = crate::smart::after_separator(&self.raw, caret);
        self.composition.confirmed.push(Arc::new(Confirmed {
            end,
            text,
            display,
            readings,
            batch,
            context,
        }));
        self.composition.caret = None;
        self.composition.invalidate_boundaries();
        self.homophone_frames.clear();
        self.refresh();
        self.update_preedit()
    }

    pub(super) fn finish_candidate(&mut self, suffix: &str, batch: bool) -> Outcome {
        let mut text = self.selected_punctuation().to_owned();
        for part in &self.composition.confirmed {
            text.push_str(&part.text);
        }
        text.push_str(suffix);
        let batch = batch || self.composition.needs_batch_commit();
        self.reset_preedit();
        Outcome::handled(if text.is_empty() {
            Edit::Cancel
        } else if batch {
            Edit::CommitCandidate(text)
        } else {
            Edit::Commit(text)
        })
    }

    pub(super) fn space_on_message(&mut self) -> Outcome {
        if self.lookup_failure.is_some() {
            // 超時及未連線時，只提交已由用戶揀定嘅片段。
            return if self.composition.start() == 0 {
                self.cancel_composition(Edit::Cancel)
            } else {
                self.finish_candidate("", false)
            };
        }
        let recovery = self.composition.recovery.clone();
        if self.composition.has_suffix() {
            let caret = self.composition.caret(&self.raw);
            let start = self.composition.start();
            let end = recovery.as_ref().map_or(start, |prefix| {
                // 候選範圍相對於查碼字串，確認邊界前嘅分隔符仍然係原碼。
                self.lookup_start() + prefix.parts.last().expect("前段必有碼").end
            });
            self.raw.drain(end..caret);
            self.composition.invalidate_boundaries();
            self.composition.set_caret(end, self.raw.len());
            if let Some(prefix) = recovery {
                let readings = super::lookup::smart_readings(&prefix, &prefix.text);
                self.confirm_part(prefix.text.clone(), readings, false, false)
            } else {
                self.composition.caret = None;
                self.homophone_frames.clear();
                self.refresh();
                self.update_preedit()
            }
        } else if recovery.is_some() || self.composition.start() != 0 {
            self.finish_candidate(recovery.as_ref().map_or("", |prefix| &prefix.text), false)
        } else {
            self.cancel_composition(Edit::Cancel)
        }
    }

    pub(super) fn update_preedit(&self) -> Outcome {
        Outcome::handled(Edit::Preedit(self.preedit_view()))
    }

    pub(super) fn preedit_view(&self) -> Preedit {
        let punctuation = self.selected_punctuation();
        let mut text = punctuation.to_owned();
        text.extend(self.composition.displayed_parts());
        if let Some(text) = self.homophone_preedit(&text) {
            return text.into();
        }
        let start = self.composition.start();
        let caret = self.composition.caret(&self.raw);
        let code_start = self.lookup_start();
        let show_raw = self.matches.is_empty()
            && self.long_shape_code()
            && !matches!(self.input_mode, InputMode::Jyutping | InputMode::Stroke);
        let display = |code: &str| match self.input_mode {
            InputMode::Jyutping => code.to_ascii_lowercase(),
            InputMode::Stroke => code
                .chars()
                .map(|key| stroke_code_for_key(key).map(stroke_root))
                .collect::<Option<String>>()
                .unwrap_or_else(|| code.to_owned()),
            _ if show_raw => code.to_owned(),
            _ => cangjie_roots(code),
        };
        let parts = self.preedit_parts();
        let mut last = start;
        for part in parts.iter().skip(1) {
            let index = code_start + part.start;
            if index > last && index < caret {
                text.push_str(&display(&self.raw[last..index]));
                if !self.raw[..index].ends_with('\'') && !self.raw[index..].starts_with('\'') {
                    text.push('\'');
                }
                last = index;
            }
        }
        text.push_str(&display(&self.raw[last..caret]));
        let right = display(&self.raw[caret..]);
        let caret_from_end = right.encode_utf16().count();
        text.push_str(&right);
        Preedit {
            text,
            caret_from_end,
        }
    }
}
