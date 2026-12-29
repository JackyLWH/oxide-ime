//! Z／X 同音搜尋、回查字根及退格時的候選回溯。
use std::{borrow::Cow, collections::HashSet, sync::Arc};

use super::{preview, Match, Session};
use crate::dictionary::{
    allowed_text, cangjie_roots, decode_dictionary_text, stroke_code_for_key, InputMode,
};

pub(super) struct HomophoneAnchor {
    pub(super) source: Arc<str>,
    roots: Arc<str>,
    command_start: usize,
}

#[derive(Clone)]
enum HomophoneSelection {
    Dictionary(Arc<str>),
    Original(Arc<str>),
    RemotePreview(Arc<str>),
}

#[derive(Clone, Default)]
pub(super) struct HomophoneFrame {
    anchor: Option<Arc<HomophoneAnchor>>,
    tone_index: usize,
    selected: usize,
    selection: Option<HomophoneSelection>,
}

impl Session {
    pub(super) fn homophone_preedit(&self, prefix: &str) -> Option<String> {
        let anchor = self.homophone_anchor()?;
        if self.matches.is_empty() && self.left_code().len() <= 6 {
            return None;
        }
        let suffix = self.raw[anchor.command_start..].to_ascii_lowercase();
        Some(format!("{prefix}{}{suffix}", anchor.roots))
    }

    pub(super) fn homophone_anchor(&self) -> Option<&HomophoneAnchor> {
        if self.composition.has_suffix() {
            return None;
        }
        self.homophone_frames.last()?.anchor.as_deref()
    }

    fn remember_homophone_selection(&mut self) {
        let selection = self.matches.get(self.selected).and_then(|item| {
            Some(match item {
                Match::Local(item) => {
                    HomophoneSelection::Dictionary(self.local_dictionary().source(*item).clone())
                }
                Match::Remote { preview, .. } => HomophoneSelection::RemotePreview(preview.clone()),
                Match::Homophone { original, .. } | Match::Generated { text: original, .. } => {
                    HomophoneSelection::Original(original.clone())
                }
                Match::Smart(_) | Match::Jyutping(_) => return None,
            })
        });
        if let Some(frame) = self.homophone_frames.last_mut() {
            frame.selected = self.selected;
            frame.selection = selection;
        }
    }

    pub(super) fn advance_homophone(&mut self, ch: char) {
        let start = self.composition.start();
        while self.homophone_frames.len() < self.raw.len() - start {
            self.homophone_frames.push(HomophoneFrame::default());
        }
        if self.raw.len() > start {
            self.remember_homophone_selection();
        }
        let previous = self.homophone_frames.last();
        let mut next = HomophoneFrame::default();
        let raw = &self.raw[start..];
        if self.punctuation.is_none() {
            if let Some(previous) = previous {
                let key = ch.to_ascii_lowercase();
                // 單獨輸入 xz 時照倉頡碼查字。尾 z 與同音搜尋重疊時優先查同音。
                if key == 'z' && (previous.anchor.is_some() || self.can_start_homophone(raw)) {
                    next.anchor = self.new_homophone_anchor(previous);
                } else if key == 'x' && previous.anchor.is_some() {
                    next.anchor = previous.anchor.clone();
                    next.tone_index = previous.tone_index.saturating_add(1);
                }
            }
        }
        self.homophone_frames.push(next);
    }

    fn can_start_homophone(&self, raw: &str) -> bool {
        (self.input_mode == InputMode::Stroke
            && raw.chars().all(|key| stroke_code_for_key(key).is_some()))
            || (!raw.eq_ignore_ascii_case("x")
                && raw
                    .bytes()
                    .all(|byte| (b'a'..=b'y').contains(&byte.to_ascii_lowercase())))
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
                Match::Smart(_) | Match::Jyutping(_) => return None,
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
                .map(|dictionary| dictionary.reverse(&source, mode))
                .unwrap_or_default()
        } else if let Some((snapshot, index)) = snapshot {
            crate::broker::reverse_match(snapshot, index).unwrap_or_default()
        } else {
            crate::broker::reverse(&source, mode).unwrap_or_default()
        };
        let roots = if mode == InputMode::Stroke {
            reverse
        } else {
            cangjie_roots(&reverse)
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

    pub(super) fn homophone_results(&self) -> Option<Vec<Match>> {
        let anchor = self.homophone_anchor()?;
        let frame = self.homophone_frames.last()?;
        let tone_index = frame.tone_index;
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
        Some(self.phonetic_matches(entries))
    }

    fn phonetic_matches(&self, entries: Vec<crate::homophone::Homophone>) -> Vec<Match> {
        let mut seen = HashSet::<Arc<str>>::new();
        let mut result = Vec::new();
        let converter = self.converter();
        for (original, comment, reading) in entries {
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
                    reading: reading.clone(),
                });
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::Dictionary;
    use crate::engine::{Edit, Key};

    #[test]
    fn audit_homophone_history_shares_long_candidate_text() {
        let text = "長".repeat(20_000) + r"\n末行";
        let code = "reviewmessage";
        let table = format!("...\n{text}\t{code}\n");
        let mut session = Session::new(Arc::new(
            Dictionary::parse([("test", table.as_str())]).unwrap(),
        ));
        session.ascii_mode = false;
        for key in code.chars() {
            session.handle(Key::Letter(key));
        }
        let stored: Vec<_> = session
            .homophone_frames
            .iter()
            .filter_map(|frame| match &frame.selection {
                Some(HomophoneSelection::Dictionary(source)) => Some(source),
                _ => None,
            })
            .collect();
        assert_eq!(stored.len(), code.len() - 1);
        assert!(stored.iter().all(|source| Arc::ptr_eq(stored[0], source)));
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::Commit(format!("{}\n末行", "長".repeat(20_000)))
        );
    }
}
