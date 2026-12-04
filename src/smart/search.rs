//! 有界詞格搜尋。原碼位置、詞頻和模型分數分開保存。
use std::cmp::Ordering;
use std::collections::HashSet;
use std::time::Instant;

use crate::dictionary::InputMode;
use crate::simplify::Converter;

use super::lexicon::{Lexicon, Term, MAX_WORD};
use super::model::{Scoring, BEGIN};
use super::spelling::{Hit, Spellings};
use super::{
    after_separator, Candidate, Decoded, Decoder, Request, SearchLimit, Segment, MAX_RESULTS,
};

const BEAM: usize = 24;
const WORD_BEAM: usize = 64;
const WORK_LIMIT: usize = 110_000;

pub(super) struct Budget {
    deadline: Instant,
    remaining: usize,
}

impl Budget {
    fn check_time(&self) -> Result<(), SearchLimit> {
        if Instant::now() >= self.deadline {
            return Err(SearchLimit::Time);
        }
        Ok(())
    }

    pub(super) fn spend(&mut self, work: usize) -> Result<(), SearchLimit> {
        let before = self.remaining;
        self.remaining = before.saturating_sub(work);
        if self.remaining == 0 {
            return Err(SearchLimit::Work);
        }
        if before / 128 != self.remaining / 128 {
            self.check_time()?;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct WordPath {
    node: usize,
    ends: [u32; MAX_WORD],
    length: u8,
    penalty: f32,
    prediction: bool,
}

impl WordPath {
    fn end(self) -> usize {
        self.ends[usize::from(self.length) - 1] as usize
    }

    fn extend(mut self, node: usize, hit: Hit) -> Self {
        self.node = node;
        self.ends[usize::from(self.length)] = hit.end;
        self.length += 1;
        self.penalty += hit.penalty;
        self.prediction |= hit.prediction;
        self
    }
}

#[derive(Clone, Copy)]
struct Word {
    start: usize,
    term: usize,
    path: WordPath,
}

impl Word {
    fn parts(self, code: &str, term: &Term, readings: &[&str]) -> Vec<Segment> {
        if self.path.length == 1 {
            return vec![Segment {
                start: self.start,
                end: self.path.end(),
                original: term.text.to_string(),
                reading: readings.first().map(|value| (*value).to_owned()),
            }];
        }
        let mut start = self.start;
        term.text
            .chars()
            .zip(&self.path.ends[..usize::from(self.path.length)])
            .enumerate()
            .map(|(index, (character, &end))| {
                let end = end as usize;
                let part = Segment {
                    start,
                    end,
                    original: character.to_string(),
                    reading: readings.get(index).map(|value| (*value).to_owned()),
                };
                start = after_separator(code, end);
                part
            })
            .collect()
    }
}

#[derive(Clone, Default)]
struct Sentence {
    words: Vec<Word>,
    score: f32,
    prediction: bool,
    history: u64,
}

struct Search<'a> {
    decoder: &'a Decoder,
    lexicon: &'a Lexicon,
    request: &'a Request,
    hits: Vec<Vec<Hit>>,
    limit: bool,
    annotate: bool,
    budget: Budget,
}

impl Decoder {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn decode_with(
        &self,
        mode: InputMode,
        request: &Request,
        use_fuzzy: bool,
        limit: bool,
        converter: Option<&Converter>,
        deadline: Instant,
        model: Option<Scoring<'_>>,
    ) -> Decoded {
        if !request.valid(mode) {
            return Decoded::default();
        }
        let code = &request.code;
        let (lexicon, spellings) = match mode {
            InputMode::Cangjie => (&self.shapes, &self.cangjie_codes),
            InputMode::Quick => (&self.shapes, &self.quick_codes),
            InputMode::Jyutping => (&self.jyutping, &self.jyutping_codes),
            InputMode::Stroke => return Decoded::default(),
        };
        if code.ends_with('\'')
            || (mode == InputMode::Jyutping
                && request.position.is_none()
                && request.locked.is_empty()
                && spellings.is_full(code, use_fuzzy))
        {
            return Decoded::default();
        }
        let mut search = Search {
            decoder: self,
            lexicon,
            request,
            hits: Vec::new(),
            limit,
            annotate: mode == InputMode::Jyutping && request.include_readings,
            budget: Budget {
                deadline,
                remaining: WORK_LIMIT,
            },
        };
        let prefer_full =
            mode == InputMode::Jyutping && request.position.is_none() && request.locked.is_empty();
        let decoded = match search.run(spellings, use_fuzzy, prefer_full, converter, model) {
            Ok(candidates) => Decoded::Complete(candidates),
            Err(limit) => Decoded::Exhausted(limit),
        };
        crate::diagnostics::event(
            crate::diagnostics::Level::Detail,
            "smart",
            "decode",
            &[
                ("mode", mode as i64),
                ("positions", request.code.len() as i64),
                ("work", (WORK_LIMIT - search.budget.remaining) as i64),
                ("choices", decoded.candidates().len() as i64),
                (
                    "limit",
                    match &decoded {
                        Decoded::Complete(_) => 0,
                        Decoded::Exhausted(limit) => *limit as i64,
                    },
                ),
            ],
        );
        decoded
    }
}

impl Search<'_> {
    fn run(
        &mut self,
        spellings: &Spellings,
        use_fuzzy: bool,
        prefer_full_syllables: bool,
        converter: Option<&Converter>,
        model: Option<Scoring<'_>>,
    ) -> Result<Vec<Candidate>, SearchLimit> {
        let request = self.request;
        let code = &request.code;
        self.budget.check_time()?;
        // 用同一工作預算涵蓋原碼及其索引。可接受的碼位置也一定放得入 u32。
        self.budget.spend(code.len())?;
        self.hits.reserve_exact(code.len());
        for (start, ch) in code.bytes().enumerate() {
            self.budget.check_time()?;
            let hits = if ch == b'\'' {
                Vec::new()
            } else {
                spellings.hits(code, start, use_fuzzy, &mut self.budget)?
            };
            self.hits.push(hits);
        }
        if prefer_full_syllables {
            prefer_complete_syllables(code, &mut self.hits, &self.budget)?;
        }
        let sentences = if let Some(start) = request.position {
            self.local(start)?
        } else {
            self.sentences(model)?
        };
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        for item in sentences {
            self.budget.check_time()?;
            self.budget.spend(item.words.len())?;
            let original: String = item
                .words
                .iter()
                .map(|&word| &*self.term(word).text)
                .collect();
            let text = match converter {
                Some(converter) => converter.convert(&original).into_owned(),
                None => original,
            };
            if !seen.insert(text.clone()) {
                continue;
            }
            let direct = request.position.is_none()
                && request.locked.is_empty()
                && !item.prediction
                && item.words.len() == 1;
            let candidate = Candidate {
                text,
                parts: item
                    .words
                    .into_iter()
                    .flat_map(|word| self.parts(word))
                    .collect(),
                direct,
                prediction: item.prediction,
            };
            if candidate.valid(request) {
                candidates.push(candidate);
                if candidates.len() == MAX_RESULTS {
                    break;
                }
            }
        }
        self.budget.check_time()?;
        Ok(candidates)
    }
}

fn prefer_complete_syllables(
    code: &str,
    hits: &mut [Vec<Hit>],
    budget: &Budget,
) -> Result<(), SearchLimit> {
    let mut cheapest = vec![f32::INFINITY; code.len() + 1];
    cheapest[code.len()] = 0.0;
    for start in (0..hits.len()).rev() {
        budget.check_time()?;
        let cost = |hit: &Hit| hit.penalty + cheapest[after_separator(code, hit.end as usize)];
        let best = hits[start].iter().map(cost).fold(f32::INFINITY, f32::min);
        // 留下有競爭力的歧義。全拼已可覆蓋輸入時，不展開大量多餘的簡拼組合。
        hits[start].retain(|hit| hit.prediction || cost(hit) <= best + 1.25);
        cheapest[start] = best;
    }
    Ok(())
}

impl Search<'_> {
    fn term(&self, word: Word) -> &Term {
        &self.decoder.terms[word.term]
    }

    fn parts(&self, word: Word) -> Vec<Segment> {
        let mut node = word.path.node;
        if node == 0 {
            // 已選片段保留原本命中的音節。合併的片段也可能包含多個字。
            let locks = &self.request.locked;
            let index = locks.partition_point(|part| part.start < word.start);
            return vec![locks[index].clone()];
        }
        let code = &self.request.code;
        let term = self.term(word);
        if !self.annotate {
            return word.parts(code, term, &[]);
        }
        let mut readings = [""; MAX_WORD];
        let readings = &mut readings[..usize::from(word.path.length)];
        for reading in readings.iter_mut().rev() {
            let entry = &self.lexicon.nodes[node];
            *reading = &self.decoder.jyutping_readings[entry.symbol as usize];
            node = entry.parent as usize;
        }
        word.parts(code, term, readings)
    }

    fn word_score(&self, word: Word) -> f32 {
        self.term(word).prior - word.path.penalty
    }

    fn word_order(&self, left: &Word, right: &Word) -> Ordering {
        left.path
            .prediction
            .cmp(&right.path.prediction)
            .then_with(|| self.word_score(*right).total_cmp(&self.word_score(*left)))
            .then(left.term.cmp(&right.term))
    }

    fn next(&self, end: usize) -> usize {
        after_separator(&self.request.code, end)
    }

    fn word_paths(&mut self, start: usize, stop: usize) -> Result<Vec<Word>, SearchLimit> {
        let mut paths = vec![(start, WordPath::default())];
        let mut words = Vec::new();
        let mut next = Vec::new();
        for _ in 0..MAX_WORD {
            next.clear();
            for (position, path) in paths.drain(..) {
                let hits = &self.hits[position];
                let children = &self.lexicon.nodes[path.node].children;
                let mut ranges = std::array::from_fn::<_, 4, _>(|_| 0..0);
                let count = if children.len() <= ranges.len() && hits.len() > children.len() * 4 {
                    for (range, &symbol) in ranges.iter_mut().zip(children.keys()) {
                        *range = hits.partition_point(|hit| hit.symbol < symbol)
                            ..hits.partition_point(|hit| hit.symbol <= symbol);
                    }
                    ranges[..children.len()].sort_unstable_by_key(|range| range.start);
                    children.len()
                } else {
                    ranges[0] = 0..hits.len();
                    1
                };
                for index in ranges[..count].iter().cloned().flatten() {
                    self.budget.spend(1)?;
                    let hit = hits[index];
                    if hit.end as usize > stop {
                        continue;
                    }
                    let Some(&child) = self.lexicon.nodes[path.node].children.get(&hit.symbol)
                    else {
                        continue;
                    };
                    let extended = path.extend(child, hit);
                    let node = &self.lexicon.nodes[child];
                    words.extend(
                        node.terms
                            .iter()
                            .copied()
                            .filter(|&term| !self.limit || self.decoder.terms[term].allowed)
                            .take(32)
                            .map(|term| Word {
                                start,
                                term,
                                path: extended,
                            }),
                    );
                    let after = self.next(extended.end());
                    if after < stop && !node.children.is_empty() {
                        next.push((after, extended));
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            if next.len() > WORD_BEAM {
                let key = |path: WordPath| {
                    self.lexicon.nodes[path.node].best.unwrap_or(-10.0) - path.penalty
                };
                next.select_nth_unstable_by(WORD_BEAM, |left, right| {
                    right
                        .0
                        .cmp(&left.0)
                        .then_with(|| key(right.1).total_cmp(&key(left.1)))
                        .then(left.1.node.cmp(&right.1.node))
                });
                next.truncate(WORD_BEAM);
            }
            std::mem::swap(&mut paths, &mut next);
        }
        self.budget.check_time()?;
        Ok(self.rank_words(words))
    }

    fn rank_words(&self, mut words: Vec<Word>) -> Vec<Word> {
        words.sort_unstable_by(|left, right| {
            left.path
                .end()
                .cmp(&right.path.end())
                .then_with(|| self.word_order(left, right))
        });
        let mut seen = HashSet::new();
        let mut previous_end = 0;
        let mut count = 0;
        words.retain(|word| {
            let end = word.path.end();
            if end != previous_end {
                previous_end = end;
                count = 0;
            }
            if count >= BEAM || !seen.insert((end, word.term)) {
                return false;
            }
            count += 1;
            true
        });
        words
    }

    fn local(&mut self, start: usize) -> Result<Vec<Sentence>, SearchLimit> {
        let end = if let Some(locked) = self.request.locked.iter().find(|part| part.start == start)
        {
            locked.end
        } else {
            self.request
                .locked
                .iter()
                .find(|part| part.start > start)
                .map_or(self.request.code.len(), |part| part.start)
        };
        if self
            .request
            .locked
            .iter()
            .any(|part| part.start < start && start < part.end)
        {
            return Ok(Vec::new());
        }
        let exact_span = self.request.locked.iter().any(|part| part.start == start);
        let mut choices = self.word_paths(start, end)?;
        let suffix = self.complete_suffixes()?;
        choices.retain(|word| {
            (!exact_span || word.path.end() == end) && suffix[self.next(word.path.end())]
        });
        choices.sort_unstable_by(|left, right| self.word_order(left, right));
        Ok(choices
            .into_iter()
            .map(|word| Sentence {
                words: vec![word],
                score: self.word_score(word),
                prediction: word.path.prediction,
                history: 0,
            })
            .collect())
    }

    fn complete_suffixes(&mut self) -> Result<Vec<bool>, SearchLimit> {
        let length = self.request.code.len();
        let mut reachable = vec![false; length + 1];
        reachable[length] = true;
        for start in (0..length).rev() {
            self.budget.check_time()?;
            let next_lock = self.request.locked.iter().find(|part| part.end > start);
            reachable[start] = match next_lock {
                Some(part) if part.start == start => reachable[self.next(part.end)],
                Some(part) if part.start < start => false,
                _ => {
                    let end = next_lock.map_or(length, |part| part.start);
                    self.budget.spend(self.hits[start].len())?;
                    self.hits[start].iter().any(|hit| {
                        hit.end as usize <= end && reachable[self.next(hit.end as usize)]
                    })
                }
            };
        }
        Ok(reachable)
    }

    fn sentences(&mut self, model: Option<Scoring<'_>>) -> Result<Vec<Sentence>, SearchLimit> {
        let length = self.request.code.len();
        let mut at = vec![[Vec::new(), Vec::new()]; length + 1];
        at[0][0].push(Sentence {
            history: BEGIN,
            ..Sentence::default()
        });
        for start in 0..length {
            self.budget.check_time()?;
            let incoming = std::mem::take(&mut at[start]);
            if incoming.iter().all(Vec::is_empty) {
                continue;
            }
            let next = self.request.locked.iter().find(|part| part.end > start);
            let edges = match next {
                Some(part) if part.start == start => self.locked_word(part).into_iter().collect(),
                Some(part) if part.start < start => continue,
                _ => self.word_paths(start, next.map_or(length, |part| part.start))?,
            };
            // 按抵達位置保留最好的歷史，整句確認只使用已覆蓋全碼的路徑。
            for word in edges {
                self.budget.check_time()?;
                self.budget.spend(1)?;
                let destination = self.next(word.path.end());
                let final_word = destination == length;
                for prefix in incoming.iter().flatten() {
                    let prediction = prefix.prediction || word.path.prediction;
                    let direct = final_word
                        && prefix.words.is_empty()
                        && word.path.length > 1
                        && !prediction;
                    let term = self.term(word);
                    let (history, language) = match &model {
                        Some(scorer) => scorer.word(prefix.history, &term.symbols, term.prior),
                        None => (0, term.prior),
                    };
                    let score = prefix.score + language - word.path.penalty;
                    let entries = &mut at[destination][usize::from(prediction)];
                    let order = |candidate: &Sentence| {
                        let candidate_direct = final_word
                            && candidate.words.len() == 1
                            && candidate.words[0].path.length > 1
                            && !candidate.prediction;
                        candidate
                            .prediction
                            .cmp(&prediction)
                            .then(direct.cmp(&candidate_direct))
                            .then_with(|| score.total_cmp(&candidate.score))
                    };
                    let index = entries.partition_point(|candidate| order(candidate).is_le());
                    if index < BEAM {
                        if entries.len() == BEAM {
                            entries.pop();
                        }
                        let mut words = prefix.words.clone();
                        words.push(word);
                        entries.insert(
                            index,
                            Sentence {
                                words,
                                score,
                                prediction,
                                history,
                            },
                        );
                    }
                }
            }
        }
        self.budget.check_time()?;
        let [exact, predictions] = std::mem::take(&mut at[length]);
        if exact.is_empty() && predictions.is_empty() {
            return Ok(self.single_path()?.into_iter().collect());
        }
        let exact_limit = if predictions.is_empty() {
            BEAM
        } else {
            MAX_RESULTS - 9
        };
        Ok(exact
            .into_iter()
            .take(exact_limit)
            .chain(predictions)
            .filter(|sentence| {
                sentence.words.len() > 1
                    || sentence
                        .words
                        .first()
                        .is_some_and(|&word| self.term(word).text.chars().count() > 1)
            })
            .collect())
    }

    fn locked_word(&self, part: &Segment) -> Option<Word> {
        let &term = self.decoder.ids.get(part.original.as_str())?;
        if self.limit && !self.decoder.terms[term].allowed {
            return None;
        }
        Some(Word {
            term,
            start: part.start,
            path: WordPath::default().extend(
                0,
                Hit {
                    symbol: 0,
                    end: part.end as u32,
                    penalty: 0.0,
                    prediction: false,
                },
            ),
        })
    }

    /// 完整搜尋因詞格裁剪沒有找到可用路徑時，再檢查逐字串接。
    fn single_path(&mut self) -> Result<Option<Sentence>, SearchLimit> {
        let length = self.request.code.len();
        let mut choice = vec![None::<(f32, bool, Option<Word>)>; length + 1];
        choice[length] = Some((0.0, false, None));
        for start in (0..length).rev() {
            self.budget.check_time()?;
            let lock = self.request.locked.iter().find(|part| part.end > start);
            let stop = lock.map_or(length, |part| part.start);
            if let Some(part) = lock.filter(|part| part.start == start) {
                if let Some(word) = self.locked_word(part) {
                    choice[start] =
                        choice[self.next(word.path.end())].map(|(score, prediction, _)| {
                            (score + self.word_score(word), prediction, Some(word))
                        });
                }
                continue;
            }
            let hits = &self.hits[start];
            self.budget.spend(hits.len())?;
            for &hit in hits.iter().filter(|hit| hit.end as usize <= stop) {
                let Some((suffix, prediction, _)) = choice[self.next(hit.end as usize)] else {
                    continue;
                };
                let Some(&node) = self.lexicon.nodes[0].children.get(&hit.symbol) else {
                    continue;
                };
                let Some(&term) = self.lexicon.nodes[node]
                    .terms
                    .iter()
                    .find(|&&term| !self.limit || self.decoder.terms[term].allowed)
                else {
                    continue;
                };
                let word = Word {
                    start,
                    term,
                    path: WordPath::default().extend(node, hit),
                };
                let prediction = prediction || hit.prediction;
                let score = suffix + self.word_score(word);
                if choice[start].is_none_or(|(before, approximate, _)| {
                    (approximate && !prediction) || (approximate == prediction && score > before)
                }) {
                    choice[start] = Some((score, prediction, Some(word)));
                }
            }
        }
        let Some((score, prediction, _)) = choice[0] else {
            return Ok(None);
        };
        let mut words = Vec::new();
        let mut position = 0;
        while let Some((_, _, Some(word))) = choice[position] {
            position = self.next(word.path.end());
            words.push(word);
        }
        Ok((words.len() > 1).then_some(Sentence {
            words,
            score,
            prediction,
            history: 0,
        }))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::dictionary::{Dictionary, Ranking};
    use crate::homophone::Fuzzy;

    #[test]
    fn exhausted_work_discards_a_complete_sentence_found_on_an_earlier_path() {
        let dictionary =
            Dictionary::parse([("fixture", "...\n日\ta\n月\tbc\n木\tb\n人\tc\n")]).unwrap();
        let decoder = Decoder::build(
            "日月\tjat6 jyut6\t10",
            None,
            &dictionary,
            &Fuzzy::standard(),
            &Ranking::default(),
        )
        .unwrap();
        let request = Request {
            code: "abc".into(),
            locked: Vec::new(),
            position: None,
            include_base: false,
            include_readings: false,
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut preparation = Budget {
            deadline,
            remaining: WORK_LIMIT,
        };
        let hits = (0..request.code.len())
            .map(|start| {
                decoder
                    .cangjie_codes
                    .hits(&request.code, start, false, &mut preparation)
                    .unwrap()
            })
            .collect();
        let mut search = Search {
            decoder: &decoder,
            lexicon: &decoder.shapes,
            request: &request,
            hits,
            limit: false,
            annotate: false,
            budget: Budget {
                deadline,
                remaining: 6,
            },
        };
        assert!(matches!(search.sentences(None), Err(SearchLimit::Work)));
        search.budget.remaining = WORK_LIMIT;
        let sentences = search.sentences(None).unwrap();
        assert!(sentences.iter().any(|sentence| {
            sentence.words.len() == 1 && search.term(sentence.words[0]).text.as_ref() == "日月"
        }));
    }
}
