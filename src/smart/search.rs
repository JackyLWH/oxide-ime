//! 有界詞格搜尋。原碼位置、詞頻和模型分數分開保存。
use std::cmp::Ordering;
use std::collections::HashSet;
use std::time::{Duration, Instant};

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
const EXACT_WORD_BUDGET: Duration = Duration::from_millis(3);

fn child_for(children: &[(u32, u32)], symbol: u32) -> Option<usize> {
    children
        .binary_search_by_key(&symbol, |edge| edge.0)
        .ok()
        .map(|i| children[i].1 as usize)
}

fn matching_hits<'a>(hits: &'a [Hit], children: &[(u32, u32)]) -> impl Iterator<Item = Hit> + 'a {
    let mut ranges = std::array::from_fn::<_, 4, _>(|_| 0..0);
    let count = if children.len() <= ranges.len() && hits.len() > children.len() * 4 {
        for (range, &(symbol, _)) in ranges.iter_mut().zip(children) {
            *range = hits.partition_point(|hit| hit.symbol < symbol)
                ..hits.partition_point(|hit| hit.symbol <= symbol);
        }
        ranges[..children.len()].sort_unstable_by_key(|range| range.start);
        children.len()
    } else {
        ranges[0] = 0..hits.len();
        1
    };
    ranges
        .into_iter()
        .take(count)
        .flatten()
        .map(|index| hits[index])
}

#[cfg(test)]
thread_local! {
    // 只供離線配對實驗。bit 0 搜尋時扣分，bit 1 搜尋後重排。
    pub(crate) static READING_ARM: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    static OFFLINE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn offline_accuracy(run: impl FnOnce()) {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            OFFLINE.set(self.0);
        }
    }
    let _guard = Restore(OFFLINE.replace(true));
    run();
}

pub(super) struct Budget(Instant);

impl Budget {
    pub(super) fn check_time(&self) -> Result<(), SearchLimit> {
        #[cfg(test)]
        if OFFLINE.get() {
            return Ok(());
        }
        if Instant::now() >= self.0 {
            return Err(SearchLimit::Time);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Default)]
struct WordPath {
    node: usize,
    #[cfg(test)]
    reading_cost: u8,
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
    fn parts(self, code: &str, text: &str, readings: &[&str]) -> Vec<Segment> {
        if self.path.length == 1 {
            return vec![Segment {
                start: self.start,
                end: self.path.end(),
                original: text.to_owned(),
                reading: readings.first().map(|value| (*value).to_owned()),
            }];
        }
        let mut start = self.start;
        text.chars()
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
    #[cfg(test)]
    arm: u8,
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
        let prefer_full =
            mode == InputMode::Jyutping && request.position.is_none() && request.locked.is_empty();
        if code.ends_with('\'') || (prefer_full && spellings.is_full(code, use_fuzzy)) {
            return Decoded::default();
        }
        let mut search = Search {
            decoder: self,
            lexicon,
            request,
            hits: Vec::new(),
            limit,
            annotate: mode == InputMode::Jyutping && request.include_readings,
            #[cfg(test)]
            arm: if prefer_full { READING_ARM.get() } else { 0 },
            budget: Budget(deadline),
        };
        let decoded = match search.run(spellings, use_fuzzy, prefer_full, converter, model) {
            Ok(decoded) => decoded,
            Err(limit) => Decoded::Exhausted(limit),
        };
        crate::diagnostics::event(
            crate::diagnostics::Level::Detail,
            "smart",
            "decode",
            &[
                ("mode", mode as i64),
                ("positions", request.code.len() as i64),
                ("choices", decoded.candidates().len() as i64),
                (
                    "limit",
                    match &decoded {
                        Decoded::Complete(_) | Decoded::InvalidTail { .. } => 0,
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
    ) -> Result<Decoded, SearchLimit> {
        let request = self.request;
        let code = &request.code;
        self.budget.check_time()?;
        self.hits.reserve_exact(code.len());
        for (start, ch) in code.bytes().enumerate() {
            self.budget.check_time()?;
            let hits = if ch == b'\'' {
                Vec::new()
            } else {
                spellings.hits(code, start, use_fuzzy, &self.budget)?
            };
            self.hits.push(hits);
        }
        if prefer_full_syllables {
            prefer_complete_syllables(code, &mut self.hits, &self.budget)?;
        }
        let (sentences, recovered) = if let Some(start) = request.position {
            (self.local(start)?, false)
        } else {
            self.sentences(model, prefer_full_syllables)?
        };
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        #[cfg(test)]
        let mut costs = Vec::new();
        for item in sentences {
            self.budget.check_time()?;
            let original: String = item
                .words
                .iter()
                .map(|&word| self.term(word).text(&self.decoder.text))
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
            #[cfg(test)]
            let cost = if self.arm & 2 != 0 {
                item.words
                    .iter()
                    .map(|w| u32::from(w.path.reading_cost))
                    .sum::<u32>()
            } else {
                0
            };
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
            if recovered && candidate.valid_prefix(request) {
                self.budget.check_time()?;
                return Ok(Decoded::InvalidTail { prefix: candidate });
            }
            if candidate.valid(request) {
                #[cfg(test)]
                if self.arm & 2 != 0 {
                    costs.push(cost);
                }
                candidates.push(candidate);
                if candidates.len() == MAX_RESULTS {
                    break;
                }
            }
        }
        self.budget.check_time()?;
        #[cfg(test)]
        if self.arm & 2 != 0 {
            let mut offset = 0;
            for group in
                candidates.chunk_by_mut(|a, b| (a.direct, a.prediction) == (b.direct, b.prediction))
            {
                let mut order: Vec<_> = (0..group.len())
                    .map(|i| (((i + 1) as f64).ln() + f64::from(costs[offset + i]), i))
                    .collect();
                order.sort_by(|a, b| a.0.total_cmp(&b.0));
                let mut dest = vec![0; group.len()];
                for (new, &(_, old)) in order.iter().enumerate() {
                    dest[old] = new;
                }
                for i in 0..group.len() {
                    while dest[i] != i {
                        let j = dest[i];
                        group.swap(i, j);
                        dest.swap(i, j);
                    }
                }
                offset += group.len();
            }
        }
        Ok(Decoded::Complete(candidates))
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
            return word.parts(code, term.text(&self.decoder.text), &[]);
        }
        let mut readings = [""; MAX_WORD];
        let readings = &mut readings[..usize::from(word.path.length)];
        for reading in readings.iter_mut().rev() {
            let entry = &self.lexicon.nodes[node];
            *reading = &self.decoder.jyutping_readings[entry.symbol as usize];
            node = entry.parent as usize;
        }
        word.parts(code, term.text(&self.decoder.text), readings)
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

    fn matched_word(&self, start: usize, term: usize, path: WordPath) -> Word {
        #[cfg(test)]
        let path = {
            let mut path = path;
            if self.arm != 0 && path.length == 1 {
                let symbol = self.lexicon.nodes[path.node].symbol;
                path.reading_cost = self.decoder.reading_costs[&(term, symbol)];
                if self.arm & 1 != 0 {
                    path.penalty += f32::from(path.reading_cost);
                }
            }
            path
        };
        Word { start, term, path }
    }

    fn words_at(&self, start: usize, path: WordPath) -> impl Iterator<Item = Word> + '_ {
        self.lexicon
            .terms(path.node)
            .filter(|&term| !self.limit || self.decoder.terms[term].allowed)
            .take(32)
            .map(move |term| self.matched_word(start, term, path))
    }

    fn word_paths(&mut self, start: usize, stop: usize) -> Result<Vec<Word>, SearchLimit> {
        let mut paths = vec![(start, WordPath::default())];
        let mut words = Vec::new();
        let mut next = Vec::new();
        for _ in 0..MAX_WORD {
            next.clear();
            for (position, path) in paths.drain(..) {
                let children = self.lexicon.children(path.node);
                for (step, hit) in matching_hits(&self.hits[position], children).enumerate() {
                    if step % 128 == 0 {
                        self.budget.check_time()?;
                    }
                    if hit.end as usize > stop {
                        continue;
                    }
                    let Some(child) = child_for(children, hit.symbol) else {
                        continue;
                    };
                    let extended = path.extend(child, hit);

                    words.extend(self.words_at(start, extended));
                    let after = self.next(extended.end());
                    if after < stop && !self.lexicon.children(child).is_empty() {
                        next.push((after, extended));
                    }
                }
            }
            if next.is_empty() {
                break;
            }
            if next.len() > WORD_BEAM {
                let key = |path: WordPath| self.lexicon.nodes[path.node].best - path.penalty;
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
        let words = self.rank_words(words);
        self.budget.check_time()?;
        Ok(words)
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
        words.retain(|word| {
            let end = word.path.end();
            if end != previous_end {
                previous_end = end;
                seen.clear();
            }
            seen.len() < BEAM && seen.insert(word.term)
        });
        words
    }

    fn local(&mut self, start: usize) -> Result<Vec<Sentence>, SearchLimit> {
        let (end, exact_span) = match self.request.next_lock(start) {
            Some(part) if part.start < start => return Ok(Vec::new()),
            Some(part) if part.start == start => (part.end, true),
            Some(part) => (part.start, false),
            None => (self.request.code.len(), false),
        };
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
            let next_lock = self.request.next_lock(start);
            reachable[start] = match next_lock {
                Some(part) if part.start == start => reachable[self.next(part.end)],
                Some(part) if part.start < start => false,
                _ => {
                    let end = next_lock.map_or(length, |part| part.start);
                    self.hits[start].iter().any(|hit| {
                        hit.end as usize <= end && reachable[self.next(hit.end as usize)]
                    })
                }
            };
        }
        Ok(reachable)
    }

    fn exact_dictionary_words(&self) -> Vec<Word> {
        let length = self.request.code.len();
        let local = Instant::now() + EXACT_WORD_BUDGET;
        let deadline = local.min(self.budget.0);
        #[cfg(test)]
        let deadline = if OFFLINE.get() { local } else { deadline };
        let mut suffix = vec![MAX_WORD + 1; length + 1];
        suffix[length] = 0;
        for start in (0..length).rev() {
            if Instant::now() >= deadline {
                return Vec::new();
            }
            for hit in self.hits[start].iter().filter(|hit| !hit.prediction) {
                suffix[start] = suffix[start].min(1 + suffix[self.next(hit.end as usize)]);
            }
        }
        if suffix[0] > MAX_WORD {
            return Vec::new();
        }

        let mut words = Vec::new();
        let mut stack = vec![(0, WordPath::default())];
        'paths: while let Some((position, path)) = stack.pop() {
            let children = self.lexicon.children(path.node);
            for (step, hit) in matching_hits(&self.hits[position], children).enumerate() {
                if step % 128 == 0 && Instant::now() >= deadline {
                    break 'paths;
                }
                if hit.prediction {
                    continue;
                }
                let Some(child) = child_for(children, hit.symbol) else {
                    continue;
                };
                let extended = path.extend(child, hit);
                let after = self.next(extended.end());

                if after == length && extended.length > 1 {
                    words.extend(self.words_at(0, extended));
                } else if after < length
                    && usize::from(extended.length) + suffix[after] <= MAX_WORD
                    && !self.lexicon.children(child).is_empty()
                {
                    stack.push((after, extended));
                }
            }
        }
        words
    }

    fn sentences(
        &mut self,
        model: Option<Scoring<'_>>,
        exact_dictionary: bool,
    ) -> Result<(Vec<Sentence>, bool), SearchLimit> {
        let length = self.request.code.len();
        let mut at = vec![[Vec::new(), Vec::new()]; length + 1];
        at[0][0].push(Sentence {
            history: model
                .as_ref()
                .map_or(BEGIN, |scorer| scorer.initial_history(self.request.context)),
            ..Sentence::default()
        });
        // 完整詞條先走限時查找，免得全碼命中喺中途畀 64 條路徑嘅剪枝淘汰。
        let mut exact_words = if exact_dictionary {
            self.exact_dictionary_words()
        } else {
            Vec::new()
        };
        let mut recoverable = None;
        for start in 0..length {
            self.budget.check_time()?;
            let incoming = std::mem::take(&mut at[start]);
            if incoming.iter().all(Vec::is_empty) {
                continue;
            }
            let next = self.request.next_lock(start);
            let mut edges = match next {
                Some(part) if part.start == start => self.locked_word(part).into_iter().collect(),
                Some(part) if part.start < start => Vec::new(),
                _ => self.word_paths(start, next.map_or(length, |part| part.start))?,
            };
            if start == 0 && !exact_words.is_empty() {
                edges.append(&mut exact_words);
                edges = self.rank_words(edges);
            }
            // 按抵達位置保留最好的歷史，整句確認只使用已覆蓋全碼的路徑。
            for word in edges {
                self.budget.check_time()?;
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
                        Some(scorer) => scorer.word(
                            prefix.history,
                            term.symbols(&self.decoder.symbols),
                            term.prior,
                        ),
                        None => (0, term.prior),
                    };
                    let score = prefix.score + language - word.path.penalty;
                    let entries = &mut at[destination][usize::from(prediction)];
                    let order = |candidate: &Sentence| {
                        let candidate_direct = final_word
                            && candidate.words.len() == 1
                            && candidate.words[0].path.length > 1
                            && !candidate.prediction;
                        direct
                            .cmp(&candidate_direct)
                            .then_with(|| score.total_cmp(&candidate.score))
                    };
                    let index = entries.partition_point(|candidate| order(candidate).is_le());
                    if index < BEAM {
                        let mut words = if entries.len() == BEAM {
                            let mut recycled = entries.pop().expect("詞束已滿").words;
                            recycled.clear();
                            recycled.reserve(prefix.words.len() + 1);
                            recycled
                        } else {
                            Vec::with_capacity(prefix.words.len() + 1)
                        };
                        words.extend_from_slice(&prefix.words);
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
            if start != 0 && self.request.recover_tail {
                if let Some(best) = incoming
                    .into_iter()
                    .next()
                    .and_then(|exact| exact.into_iter().next())
                {
                    recoverable = Some(best);
                }
            }
        }
        self.budget.check_time()?;
        let [exact, predictions] = std::mem::take(&mut at[length]);
        if exact.is_empty() && predictions.is_empty() {
            if let Some(path) = self.single_path()? {
                return Ok((
                    vec![path]
                        .into_iter()
                        .filter(|path| path.words.len() > 1)
                        .collect(),
                    false,
                ));
            }
            return Ok((recoverable.into_iter().collect(), true));
        }
        let exact_limit = if predictions.is_empty() {
            BEAM
        } else {
            MAX_RESULTS - 9
        };
        let full = exact
            .into_iter()
            .take(exact_limit)
            .chain(predictions)
            .filter(|sentence| {
                sentence.words.len() > 1
                    || sentence.words.first().is_some_and(|&word| {
                        self.term(word).text(&self.decoder.text).chars().count() > 1
                    })
            })
            .collect();
        Ok((full, false))
    }

    fn locked_word(&self, part: &Segment) -> Option<Word> {
        let ids = &self.decoder.by_text;
        let index = ids
            .binary_search_by(|&id| {
                self.decoder.terms[id as usize]
                    .text(&self.decoder.text)
                    .cmp(&part.original)
            })
            .ok()?;
        let term = ids[index] as usize;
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
            let lock = self.request.next_lock(start);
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
            for &hit in hits.iter().filter(|hit| hit.end as usize <= stop) {
                let Some((suffix, prediction, _)) = choice[self.next(hit.end as usize)] else {
                    continue;
                };
                let Some(node) = child_for(self.lexicon.children(0), hit.symbol) else {
                    continue;
                };
                let Some(term) = self
                    .lexicon
                    .terms(node)
                    .find(|&term| !self.limit || self.decoder.terms[term].allowed)
                else {
                    continue;
                };
                let word = self.matched_word(start, term, WordPath::default().extend(node, hit));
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
        Ok((!words.is_empty()).then_some(Sentence {
            words,
            score,
            prediction,
            history: 0,
        }))
    }
}
