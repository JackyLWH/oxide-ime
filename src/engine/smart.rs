//! 工作階段嘅整句候選，查碼同已確認前文分開傳送。
use std::collections::HashSet;
use std::sync::Arc;

use crate::broker::SmartResponse;
use crate::dictionary::{InputMode, JyutpingMatches};
use crate::smart::{self, Decoded, Request};

use super::{Command, LookupFailure, Match, Session};

impl Session {
    pub(crate) fn smart_mode(&self) -> bool {
        !self.ascii_mode
            && self.input_mode.supports_smart()
            && self.prediction.enabled(self.input_mode)
    }

    fn smart_reserved_command(&self, raw: &str) -> bool {
        [Command::ClipboardRaw, Command::Time, Command::Date]
            .into_iter()
            .any(|command| command.code(self.input_mode).starts_with(raw))
    }

    pub(super) fn can_separate(&self) -> bool {
        let end = self.composition.caret(&self.raw);
        let left = &self.raw[self.composition.start()..end];
        self.smart_mode()
            && !left.is_empty()
            && !left.ends_with('\'')
            && !self.raw[end..].starts_with('\'')
            && self.punctuation.is_none()
            && self.homophone_anchor().is_none()
            && !self.smart_reserved_command(&left.to_ascii_lowercase())
            && self.current_count() > 0
    }

    fn sentence_context(&self) -> crate::smart::CandidateContext {
        if self.input_mode == InputMode::Jyutping {
            self.lookup_context()
        } else {
            self.composition.context()
        }
    }

    pub(super) fn decode_boundaries(&self, raw: &str) -> Option<Vec<usize>> {
        let code = raw.to_ascii_lowercase();
        if !smart::eligible(self.input_mode, &code) || self.smart_reserved_command(&code) {
            return None;
        }
        let request = Request {
            code,
            context: self.sentence_context(),
            ..Request::default()
        };
        let response = request_smart(self, &request).ok()?;
        let candidate = response.decoded.candidates().first()?;
        Some(
            candidate
                .parts
                .iter()
                .skip(1)
                .map(|part| part.start)
                .collect(),
        )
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
            && self
                .fuzzy
                .as_ref()
                .is_some_and(|fuzzy| fuzzy.is_full_code(raw, self.fuzzy_enabled))
        {
            return None;
        }
        let separated = raw.contains('\'');
        let short_cangjie = self.input_mode == InputMode::Cangjie
            && raw.len() <= smart::CANGJIE_SINGLE_MAX
            && !separated;
        if short_cangjie {
            let normal = self.lookup_dictionary(raw);
            if !normal.is_empty() || self.lookup_failure.is_some() {
                return Some(normal);
            }
        }
        let request = Request {
            code: raw.to_owned(),
            include_base: self.is_sandboxed() && !short_cangjie,
            include_readings: self.input_mode == InputMode::Jyutping,
            context: self.sentence_context(),
            recover_tail: true,
            ..Request::default()
        };
        let response = request_smart(self, &request);
        let Ok(response) = response else {
            if self.composition.start() != 0 {
                self.lookup_failure = Some(LookupFailure::Unavailable);
                return Some(Vec::new());
            }
            let cangjie_base = self.input_mode == InputMode::Cangjie && !separated;
            if !self.is_sandboxed() {
                let normal = if separated || short_cangjie {
                    Vec::new()
                } else if self.input_mode == InputMode::Jyutping {
                    self.lookup_jyutping_ordered(raw).0
                } else {
                    self.lookup_dictionary(raw)
                };
                return Some(normal);
            }
            if !cangjie_base || self.composition.has_suffix() {
                self.lookup_failure = Some(LookupFailure::Unavailable);
                return Some(Vec::new());
            }
            return None;
        };
        if matches!(response.decoded, Decoded::Exhausted(_)) {
            self.lookup_failure = Some(LookupFailure::SearchLimit);
            return Some(Vec::new());
        }
        let (normal, exact) = if short_cangjie {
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
        let Decoded::Complete(candidates) = response.decoded else {
            if let Decoded::InvalidTail { prefix } = response.decoded {
                if normal.is_empty() {
                    self.composition.recovery = Some(Arc::new(prefix));
                }
            }
            return Some(normal);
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
        let scores = self.local_scores(self.lookup_context());
        let Some(dictionaries) = &self.dictionaries else {
            return (Vec::new(), 0);
        };
        let dictionary = &dictionaries.cangjie;
        let entries = dictionary.lookup_with_prediction(
            self.input_mode,
            raw,
            self.limit_chars,
            self.converter(),
            &dictionaries.ranking,
            scores.as_deref(),
        );
        let exact = dictionary.exact_match_count(self.input_mode, &entries, raw);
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
    static TEST_DECODER: std::cell::Cell<Option<(&'static smart::Decoder, std::time::Duration)>> = const { std::cell::Cell::new(None) };
    static TEST_QUERIES: std::cell::RefCell<Option<Vec<(String, bool)>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(super) fn fixture_words(context: smart::CandidateContext) -> Option<[String; 2]> {
    TEST_DECODER
        .get()
        .map(|(decoder, _)| decoder.next_letters(context))
}

#[cfg(test)]
pub(super) fn with_test_decoder<T>(run: impl FnOnce() -> T) -> T {
    with_test_decode_time(std::time::Duration::from_secs(2), run)
}

#[cfg(test)]
pub(super) fn with_test_decode_time<T>(budget: std::time::Duration, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<(&'static smart::Decoder, std::time::Duration)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEST_DECODER.set(self.0);
        }
    }
    let _previous = Restore(TEST_DECODER.replace(Some((crate::smart::tests::decoder(), budget))));
    run()
}

#[cfg(test)]
pub(super) fn with_test_queries(run: impl FnOnce()) -> Vec<(String, bool)> {
    let mut queries = Vec::new();
    TEST_QUERIES
        .with_borrow_mut(|slot| assert!(slot.replace(std::mem::take(&mut queries)).is_none()));
    run();
    TEST_QUERIES.with_borrow_mut(|slot| slot.take().unwrap())
}

#[cfg(test)]
fn request_smart_fixture(session: &Session, request: &Request) -> Result<SmartResponse, String> {
    use std::time::Instant;
    let Some((decoder, budget)) = TEST_DECODER.get() else {
        return Err("測試未啟用組句資料".into());
    };
    TEST_QUERIES.with_borrow_mut(|queries| {
        if let Some(queries) = queries {
            queries.push((request.code.clone(), request.include_readings));
        }
    });
    Ok(SmartResponse {
        base: None,
        decoded: decoder.decode(
            session.input_mode,
            request,
            session.fuzzy_enabled,
            session.limit_chars,
            session.converter(),
            Instant::now() + budget,
        ),
    })
}
