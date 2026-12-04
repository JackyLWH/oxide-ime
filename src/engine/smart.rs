//! 工作階段的整句候選及局部選字，沿用現有 TSF 組字與提交。
use std::collections::HashSet;
use std::sync::Arc;

use crate::broker::SmartResponse;
use crate::dictionary::{cangjie_roots, InputMode, JyutpingMatches};
use crate::smart::{self, Decoded, Request, Segment};

use super::{Command, Edit, Match, Outcome, Session};

#[derive(Clone, Default)]
pub(super) struct SmartComposition {
    locked: Vec<Segment>,
    navigation: Vec<usize>,
    position: Option<usize>,
    last_lock: Option<usize>,
}

impl Session {
    pub(crate) fn smart_mode(&self) -> bool {
        !self.ascii_mode
            && self.input_mode.supports_smart()
            && self.prediction.enabled(self.input_mode)
    }

    pub(crate) fn can_adjust_segment(&self) -> bool {
        self.smart_mode()
            && !self.menu_open
            && (self.smart.position.is_some()
                || matches!(self.matches.get(self.selected), Some(Match::Smart(item))
                    if item.parts.len() > 1 || !self.smart.locked.is_empty()))
    }

    fn smart_reserved_command(&self, raw: &str) -> bool {
        [Command::ClipboardRaw, Command::Time, Command::Date]
            .into_iter()
            .any(|command| command.code(self.input_mode).starts_with(raw))
    }

    pub(super) fn can_separate(&self) -> bool {
        self.smart_mode()
            && !self.raw.is_empty()
            && !self.raw.ends_with('\'')
            && self.punctuation.is_none()
            && self.homophone_anchor().is_none()
            && !self.smart_reserved_command(&self.raw.to_ascii_lowercase())
            && self.current_count() > 0
    }

    pub(super) fn lookup_smart(&mut self, raw: &str) -> Option<Vec<Match>> {
        if !self.smart_mode()
            || self.punctuation.is_some()
            || !smart::eligible(self.input_mode, raw)
            || self.smart_reserved_command(raw)
        {
            return None;
        }
        if self.input_mode == InputMode::Jyutping
            && !self.is_sandboxed()
            && self.smart.locked.is_empty()
            && self.smart.position.is_none()
            && self
                .fuzzy
                .as_ref()
                .is_some_and(|fuzzy| fuzzy.is_full_code(raw, self.fuzzy_enabled))
        {
            return None;
        }
        let adjusted = self.smart.position.is_some() || !self.smart.locked.is_empty();
        let separated = raw.contains('\'');
        let short_cangjie = self.input_mode == InputMode::Cangjie
            && raw.len() <= smart::CANGJIE_SINGLE_MAX
            && !separated
            && !adjusted;
        if short_cangjie {
            let normal = self.lookup_dictionary(raw);
            if !normal.is_empty() || self.lookup_failed {
                return Some(normal);
            }
        }
        let request = Request {
            code: raw.to_owned(),
            locked: self.smart.locked.clone(),
            position: self.smart.position,
            include_base: self.is_sandboxed() && !adjusted && !short_cangjie,
            include_readings: self.input_mode == InputMode::Jyutping,
        };
        let response = request_smart(self, &request);
        let Ok(response) = response else {
            if short_cangjie {
                return Some(Vec::new());
            }
            // 舊 Broker 不支援倉頡組句。仍可走原有查碼，取回長自訂碼。
            let cangjie_base = self.input_mode == InputMode::Cangjie && !adjusted && !separated;
            if self.is_sandboxed() && !cangjie_base {
                self.lookup_failed = true;
                return Some(Vec::new());
            }
            return adjusted.then(Vec::new);
        };
        let Decoded::Complete(candidates) = response.decoded else {
            self.smart_exhausted = true;
            return Some(Vec::new());
        };
        let (normal, exact) = if adjusted || short_cangjie {
            (Vec::new(), 0)
        } else if let Some(base) = response.base {
            self.order_remote_matches(base, raw)
        } else if self.input_mode == InputMode::Cangjie && request.include_base && !separated {
            // 普通候選可能超過組句回應上限。保留原查碼的完整列表及次序。
            let normal = self.lookup_dictionary(raw);
            let count = normal.len();
            (normal, count)
        } else if self.is_sandboxed() || separated {
            (Vec::new(), 0)
        } else if self.input_mode == InputMode::Jyutping {
            self.lookup_jyutping_ordered(raw)
        } else {
            self.lookup_local_shape(raw)
        };
        if candidates.is_empty() {
            return Some(normal);
        }
        let mut whole = Vec::new();
        let mut predicted = Vec::new();
        for item in candidates {
            let group = if item.prediction {
                &mut predicted
            } else {
                &mut whole
            };
            group.push(Match::Smart(item));
        }
        let mut normal = normal.into_iter();
        let exact: Vec<_> = normal.by_ref().take(exact).collect();
        let mut seen = HashSet::new();
        Some(
            exact
                .into_iter()
                .chain(whole)
                .chain(normal)
                .chain(predicted)
                .filter(|item| {
                    let text = self.match_text(item);
                    matches!(item, Match::Remote { .. })
                        && (text.ends_with("...") || text.ends_with('…'))
                        || seen.insert(text.into_owned())
                })
                .collect(),
        )
    }

    fn lookup_local_shape(&mut self, raw: &str) -> (Vec<Match>, usize) {
        let Some(dictionaries) = &self.dictionaries else {
            return (Vec::new(), 0);
        };
        let dictionary = &dictionaries.cangjie;
        let entries = dictionary.lookup(
            self.input_mode,
            raw,
            self.limit_chars,
            self.converter(),
            &dictionaries.ranking,
        );
        let exact =
            entries.partition_point(|&entry| dictionary.is_exact_code(self.input_mode, entry, raw));
        let mut entries = entries.into_iter();
        let mut candidates: Vec<_> = entries
            .by_ref()
            .take(exact)
            .filter_map(|entry| self.local_match(entry, raw))
            .collect();
        let exact = candidates.len();
        candidates.extend(entries.filter_map(|entry| self.local_match(entry, raw)));
        (candidates, exact)
    }

    pub(super) fn smart_preedit(&self) -> Option<String> {
        let parts = match self.matches.get(self.selected) {
            Some(Match::Smart(candidate)) => candidate.parts.as_slice(),
            _ => &[],
        };
        let focus = self.smart.position;
        if focus.is_none() && self.smart.locked.is_empty() && parts.len() < 2 {
            return None;
        }
        let active = focus.map(|start| start..parts.last().map_or(start + 1, |part| part.end));
        let mut boundaries = vec![false; self.raw.len() + 1];
        for part in parts {
            boundaries[part.start] = true;
        }
        if let Some(active) = &active {
            boundaries[active.end] = true;
            for &start in &self.smart.navigation {
                if !active.contains(&start) {
                    boundaries[start] = true;
                }
            }
        }
        for part in &self.smart.locked {
            boundaries[part.start] = true;
            boundaries[part.end] = true;
        }
        let raw = self.raw.as_bytes();
        let separate = |text: &mut String, index: usize| {
            if index > 0 && boundaries[index] && raw[index - 1] != b'\'' && raw[index] != b'\'' {
                text.push('\'');
            }
        };
        let displayed = if self.input_mode == InputMode::Jyutping {
            self.raw.to_ascii_lowercase()
        } else {
            cangjie_roots(&self.raw)
        };
        let code: Vec<_> = displayed.chars().collect();
        let mut text = String::new();
        let mut start = 0;
        while start < code.len() {
            separate(&mut text, start);
            if let Some(range) = active.as_ref().filter(|range| range.start == start) {
                text.push('〔');
                for (offset, &ch) in code[range.clone()].iter().enumerate() {
                    if offset != 0 {
                        separate(&mut text, start + offset);
                    }
                    text.push(ch);
                }
                text.push('〕');
                start = range.end;
            } else if let Some(part) = self.smart.locked.iter().find(|part| part.start == start) {
                match self.converter() {
                    Some(converter) => text.push_str(&converter.convert(&part.original)),
                    None => text.push_str(&part.original),
                }
                start = part.end;
            } else {
                text.push(code[start]);
                start += 1;
            }
        }
        Some(text)
    }

    pub(super) fn leave_local_choice(&mut self) {
        self.smart.position = None;
        self.smart.navigation.clear();
    }

    pub(super) fn clear_smart(&mut self) {
        self.smart = SmartComposition::default();
    }

    pub(super) fn has_locked_segments(&self) -> bool {
        !self.smart.locked.is_empty()
    }

    pub(super) fn undo_local_choice(&mut self) -> bool {
        self.leave_local_choice();
        if let Some(start) = self.smart.last_lock.take() {
            self.smart.locked.retain(|part| part.start != start);
            true
        } else {
            false
        }
    }

    pub(super) fn retain_valid_locks(&mut self) {
        self.smart.locked.retain(|part| part.end <= self.raw.len());
    }

    pub(super) fn extend_smart_composition(&mut self, separator: bool) {
        if !separator {
            self.leave_local_choice();
        }
        self.smart.last_lock = None;
    }

    pub(super) fn adjust_segment(&mut self, previous: bool) -> Outcome {
        if !self.can_adjust_segment() {
            return Outcome::pass();
        }
        let saved = self.smart.clone();
        if let Some(position) = self.smart.position {
            let selected = self.smart.navigation.binary_search(&position).unwrap_or(0);
            let next = if previous {
                selected.saturating_sub(1)
            } else {
                (selected + 1).min(self.smart.navigation.len() - 1)
            };
            if selected == next {
                return Outcome::handled(Edit::None);
            }
            self.smart.position = Some(self.smart.navigation[next]);
        } else if let Some(Match::Smart(candidate)) = self.matches.get(self.selected) {
            self.smart.navigation = candidate.parts.iter().map(|part| part.start).collect();
            self.smart.position = if previous {
                self.smart.navigation.last().copied()
            } else {
                self.smart.navigation.first().copied()
            };
        }
        let matches = Arc::clone(&self.matches);
        let selection = self.selected;
        self.refresh();
        if self.matches.is_empty() && !self.smart_exhausted {
            self.smart = saved;
            self.matches = matches;
            self.selected = selection;
        }
        Outcome::handled(Edit::Preedit(self.preedit()))
    }

    pub(super) fn pick_segment(&mut self, index: usize, finish: bool) -> Outcome {
        let Some(Match::Smart(candidate)) = self.matches.get(index) else {
            return Outcome::handled(Edit::None);
        };
        let Some(first) = candidate.parts.first() else {
            return Outcome::handled(Edit::None);
        };
        let part = Segment {
            start: first.start,
            end: candidate.parts.last().expect("局部候選範圍已核對").end,
            original: candidate
                .parts
                .iter()
                .map(|part| part.original.as_str())
                .collect(),
            reading: candidate
                .parts
                .iter()
                .map(|part| part.reading.as_deref())
                .collect::<Option<Vec<_>>>()
                .map(|readings| readings.join(" ")),
        };
        let saved = finish.then(|| self.clone());
        let insert_at = self
            .smart
            .locked
            .partition_point(|other| other.start < part.start);
        let overlapping = self.smart.locked.iter().any(|other| {
            other.start < part.end
                && part.start < other.end
                && (part.start, part.end) != (other.start, other.end)
        });
        if overlapping || part.original.chars().count() > 12 {
            return Outcome::handled(Edit::CandidatesRefreshed(None));
        }
        self.smart.last_lock = Some(part.start);
        if self
            .smart
            .locked
            .get(insert_at)
            .is_some_and(|other| other.start == part.start)
        {
            self.smart.locked[insert_at] = part;
        } else {
            self.smart.locked.insert(insert_at, part);
        }
        self.leave_local_choice();
        self.refresh();
        if let Some(saved) = saved {
            if self.smart_exhausted {
                return Outcome::handled(Edit::Preedit(self.preedit()));
            }
            if let Some(index) = self
                .matches
                .iter()
                .position(|item| matches!(item, Match::Smart(_)))
            {
                return self.commit_index(index);
            }
            *self = saved;
            Outcome::handled(Edit::CandidatesRefreshed(None))
        } else {
            Outcome::handled(Edit::Preedit(self.preedit()))
        }
    }

    pub(super) fn picking_segment(&self) -> bool {
        self.smart.position.is_some()
    }

    pub(super) fn order_remote_matches(
        &mut self,
        base: JyutpingMatches<crate::broker::RemoteCandidates>,
        raw: &str,
    ) -> (Vec<Match>, usize) {
        let snapshot = base.custom.snapshot;
        super::lookup::ordered_jyutping(
            base.ordinary,
            base.ordinary_exact,
            base.custom_exact,
            base.custom
                .entries
                .into_iter()
                .enumerate()
                .map(|(index, preview)| self.remote_match(snapshot, index, preview, raw)),
        )
    }
}

fn request_smart(session: &Session, request: &Request) -> Result<SmartResponse, String> {
    #[cfg(test)]
    if !session.is_sandboxed() || TEST_DECODER.get().is_some() {
        return request_smart_fixture(session, request);
    }
    crate::broker::smart_lookup(
        session.input_mode,
        request,
        session.fuzzy_enabled,
        session.limit_chars,
        session.simplification,
    )
}

#[cfg(test)]
thread_local! {
    static TEST_DECODER: std::cell::Cell<Option<&'static smart::Decoder>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn with_test_decoder<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static smart::Decoder>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_DECODER.set(self.0);
        }
    }
    let _previous = Restore(TEST_DECODER.replace(Some(crate::smart::tests::decoder())));
    run()
}

#[cfg(test)]
fn request_smart_fixture(session: &Session, request: &Request) -> Result<SmartResponse, String> {
    use std::time::{Duration, Instant};
    let Some(decoder) = TEST_DECODER.get() else {
        return Err("測試未啟用組句資料".into());
    };
    Ok(SmartResponse {
        base: None,
        decoded: decoder.decode(
            session.input_mode,
            request,
            session.fuzzy_enabled,
            session.limit_chars,
            session.converter(),
            Instant::now() + Duration::from_secs(2),
        ),
    })
}
