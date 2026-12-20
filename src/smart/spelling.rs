//! 倉頡全碼、速成首尾碼及粵拼音節的切分。碼段不跨越明示分隔符。
use std::collections::HashMap;

use crate::homophone::{self, Fuzzy};

use super::{search::Budget, SearchLimit};

pub(crate) fn valid_word_syllable(reading: &str) -> bool {
    reading.len() <= 9 && homophone::valid_syllable(reading)
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    symbol: u32,
    fuzzy: bool,
    abbreviated: bool,
    prediction: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Hit {
    pub symbol: u32,
    pub end: u32,
    pub penalty: f32,
    pub prediction: bool,
}

#[derive(Default)]
pub(super) struct Spellings {
    ranges: HashMap<Box<str>, [u32; 3]>,
    entries: Vec<Entry>,
    longest: usize,
}

#[derive(Default)]
pub(super) struct SpellingBuilder {
    options: HashMap<Box<str>, Vec<Entry>>,
    longest: usize,
}

impl SpellingBuilder {
    pub(super) fn insert_shape(&mut self, code: &str, character: char) {
        self.insert(code, character as u32, false, false, Some(1));
    }

    fn insert(
        &mut self,
        code: &str,
        symbol: u32,
        fuzzy: bool,
        abbreviated: bool,
        prefix_start: Option<usize>,
    ) {
        let entry = Entry {
            symbol,
            fuzzy,
            abbreviated,
            prediction: false,
        };
        self.longest = self.longest.max(code.len());
        self.push(code, entry);
        if let Some(start) = prefix_start {
            for end in start..code.len() {
                self.push(
                    &code[..end],
                    Entry {
                        prediction: true,
                        ..entry
                    },
                );
            }
        }
    }

    fn push(&mut self, code: &str, entry: Entry) {
        if let Some(options) = self.options.get_mut(code) {
            options.push(entry);
        } else {
            self.options.insert(code.into(), vec![entry]);
        }
    }

    pub(super) fn finish(self) -> Spellings {
        let mut ranges = HashMap::with_capacity(self.options.len());
        let mut entries = Vec::with_capacity(self.options.values().map(Vec::len).sum());
        // 完整碼及前綴共用鍵，按原有次序分段。模糊同精確只喺各自段內去重。
        for (code, mut options) in self.options {
            options.sort_unstable_by_key(|e| (e.prediction, e.symbol, e.fuzzy, e.abbreviated));
            options.dedup_by_key(|e| (e.prediction, e.symbol, e.fuzzy));
            let start = entries.len();
            let split = start + options.partition_point(|e| !e.prediction);
            entries.extend(options);
            ranges.insert(code, [start as u32, split as u32, entries.len() as u32]);
        }
        entries.shrink_to_fit();
        Spellings {
            ranges,
            entries,
            longest: self.longest,
        }
    }
}

impl Spellings {
    fn options(&self, code: &str, predict: bool) -> &[Entry] {
        let Some(&[start, split, end]) = self.ranges.get(code) else {
            return &[];
        };
        let stop = if predict { end } else { split };
        &self.entries[start as usize..stop as usize]
    }

    pub(super) fn is_full(&self, code: &str, use_fuzzy: bool) -> bool {
        self.options(code, false)
            .iter()
            .any(|entry| !entry.abbreviated && (use_fuzzy || !entry.fuzzy))
    }

    pub(super) fn hits(
        &self,
        code: &str,
        start: usize,
        use_fuzzy: bool,
        budget: &Budget,
    ) -> Result<Vec<Hit>, SearchLimit> {
        let mut hits = Vec::new();
        for end in start + 1..=code.len().min(start + self.longest) {
            if code.as_bytes()[end - 1] == b'\'' {
                break;
            }
            let query = &code[start..end];
            let items = self.options(query, end == code.len());
            budget.check_time()?;
            hits.extend(
                items
                    .iter()
                    .filter(|e| use_fuzzy || !e.fuzzy)
                    .map(|item| Hit {
                        symbol: item.symbol,
                        end: end as u32,
                        penalty: if item.abbreviated { 0.9 } else { 0.0 }
                            + if item.fuzzy { 0.55 } else { 0.0 }
                            + if item.prediction { 1.25 } else { 0.0 },
                        prediction: item.prediction,
                    }),
            );
        }
        hits.sort_unstable_by(|left, right| {
            left.symbol
                .cmp(&right.symbol)
                .then(left.end.cmp(&right.end))
                .then(left.prediction.cmp(&right.prediction))
                .then(left.penalty.total_cmp(&right.penalty))
        });
        hits.dedup_by_key(|hit| (hit.symbol, hit.end));
        budget.check_time()?;
        Ok(hits)
    }
}

#[derive(Default)]
pub(super) struct JyutpingCodes {
    symbols: HashMap<String, u32>,
    pub spellings: SpellingBuilder,
    pub readings: Vec<String>,
}

impl JyutpingCodes {
    pub(super) fn add(&mut self, reading: &str, fuzzy: &Fuzzy) -> Option<u32> {
        if !valid_word_syllable(reading) {
            return None;
        }
        if let Some(&symbol) = self.symbols.get(reading) {
            return Some(symbol);
        }
        let symbol = self.symbols.len() as u32;
        self.symbols.insert(reading.into(), symbol);
        self.readings.push(reading.into());
        let (tone, bytes) = reading.as_bytes().split_last()?;
        let correct = &reading[..bytes.len()];
        let suffix = homophone::TONE_KEYS[usize::from(tone - b'1')];
        self.add_stem(correct, symbol, suffix, false);
        for alias in fuzzy
            .codes(reading)
            .iter()
            .filter(|alias| alias.as_str() != correct)
        {
            if alias.len() <= 12 && alias.bytes().all(|byte| byte.is_ascii_lowercase()) {
                self.add_stem(alias, symbol, suffix, true);
            }
        }
        Some(symbol)
    }

    fn add_stem(&mut self, stem: &str, symbol: u32, suffix: &str, fuzzy: bool) {
        self.add_forms(stem, symbol, suffix, fuzzy, false);
        if stem.len() >= 2 {
            self.add_forms(&stem[..1], symbol, suffix, fuzzy, true);
        }
        if stem.len() > 2
            && ["gw", "kw", "ng"]
                .iter()
                .any(|onset| stem.starts_with(onset))
        {
            self.add_forms(&stem[..2], symbol, suffix, fuzzy, true);
        }
    }

    fn add_forms(&mut self, stem: &str, symbol: u32, suffix: &str, fuzzy: bool, short: bool) {
        self.spellings
            .insert(stem, symbol, fuzzy, short, (!short).then_some(1));
        // 雙鍵聲調嘅第一鍵可以係尾音節嘅未完成碼。
        self.spellings.insert(
            &format!("{stem}{suffix}"),
            symbol,
            fuzzy,
            short,
            Some(stem.len() + 1),
        );
    }
}
