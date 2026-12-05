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
    exact: HashMap<String, Vec<Entry>>,
    prefixes: HashMap<String, Vec<Entry>>,
    longest: usize,
}

impl Spellings {
    pub(super) fn insert_shape(&mut self, code: &str, character: char) {
        self.insert(code, character as u32, false, false, true);
    }

    fn insert(&mut self, code: &str, symbol: u32, fuzzy: bool, abbreviated: bool, prefixes: bool) {
        let entry = Entry {
            symbol,
            fuzzy,
            abbreviated,
        };
        self.longest = self.longest.max(code.len());
        self.exact.entry(code.into()).or_default().push(entry);
        if prefixes {
            for end in 1..code.len() {
                self.prefixes
                    .entry(code[..end].into())
                    .or_default()
                    .push(entry);
            }
        }
    }

    pub(super) fn finish(&mut self) {
        for options in self.exact.values_mut().chain(self.prefixes.values_mut()) {
            options.sort_unstable_by_key(|item| (item.symbol, item.fuzzy, item.abbreviated));
            // 模糊與精確可同時命中同一音節。各自保留最佳品質，供 F4 切換。
            options.dedup_by_key(|item| (item.symbol, item.fuzzy));
        }
    }

    pub(super) fn is_full(&self, code: &str, use_fuzzy: bool) -> bool {
        self.exact.get(code).is_some_and(|options| {
            options
                .iter()
                .any(|entry| !entry.abbreviated && (use_fuzzy || !entry.fuzzy))
        })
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
            let exact = self.exact.get(query).map_or(&[][..], Vec::as_slice);
            let predicted = self
                .prefixes
                .get(query)
                .filter(|_| end == code.len())
                .map_or(&[][..], Vec::as_slice);
            for (items, prediction) in [(exact, false), (predicted, true)] {
                budget.check_time()?;
                hits.extend(
                    items
                        .iter()
                        .filter(|item| use_fuzzy || !item.fuzzy)
                        .map(|item| Hit {
                            symbol: item.symbol,
                            end: end as u32,
                            penalty: if item.abbreviated { 0.9 } else { 0.0 }
                                + if item.fuzzy { 0.55 } else { 0.0 }
                                + if prediction { 1.25 } else { 0.0 },
                            prediction,
                        }),
                );
            }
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
    pub spellings: Spellings,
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
        let suffix = ["v", "x", "q", "vv", "xx", "qq"][usize::from(tone - b'1')];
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
        self.spellings.insert(stem, symbol, fuzzy, short, !short);
        self.spellings
            .insert(&format!("{stem}{suffix}"), symbol, fuzzy, short, false);
    }
}
