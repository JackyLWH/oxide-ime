//! 將公共詞條、倉頡全碼、速成首尾及粵拼詞音連接到共用詞號。
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::dictionary::{allowed_text, Dictionary, Ranking};
use crate::homophone::Fuzzy;

use super::model::CharModel;
use super::spelling::{JyutpingCodes, Spellings};
use super::Decoder;

pub(super) const MAX_WORD: usize = 12;

#[derive(Debug)]
pub(super) struct Term {
    pub text: Arc<str>,
    pub prior: f32,
    pub symbols: [u16; MAX_WORD],
    pub allowed: bool,
}

pub(super) struct Lexicon {
    pub nodes: Vec<Node>,
}

#[derive(Default)]
pub(super) struct Node {
    pub children: HashMap<u32, usize>,
    pub terms: Vec<usize>,
    pub best: Option<f32>,
    pub parent: u32,
    pub symbol: u32,
}

impl Lexicon {
    fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
        }
    }

    fn insert(&mut self, symbols: impl IntoIterator<Item = u32>, id: usize, prior: f32) {
        let mut node = 0;
        for symbol in symbols {
            node = match self.nodes[node].children.get(&symbol) {
                Some(&child) => child,
                None => {
                    let child = self.nodes.len();
                    self.nodes.push(Node {
                        parent: node as u32,
                        symbol,
                        ..Node::default()
                    });
                    self.nodes[node].children.insert(symbol, child);
                    child
                }
            };
            let best = &mut self.nodes[node].best;
            *best = Some(best.map_or(prior, |current| current.max(prior)));
        }
        self.nodes[node].terms.push(id);
    }

    fn finish(&mut self, terms: &[Term]) {
        for node in &mut self.nodes {
            node.terms.sort_unstable_by(|&left, &right| {
                terms[right]
                    .prior
                    .total_cmp(&terms[left].prior)
                    .then(left.cmp(&right))
            });
            node.terms.dedup();
        }
    }
}

impl Decoder {
    pub(super) fn build(
        words: &str,
        model: Option<CharModel>,
        dictionary: &Dictionary,
        fuzzy: &Fuzzy,
        ranking: &Ranking,
    ) -> Result<Self, String> {
        let mut result = Self {
            shapes: Lexicon::new(),
            cangjie_codes: Spellings::default(),
            quick_codes: Spellings::default(),
            jyutping: Lexicon::new(),
            jyutping_codes: Spellings::default(),
            jyutping_readings: Vec::new(),
            terms: Vec::new(),
            ids: HashMap::new(),
            model,
        };
        let mut shape_characters = HashSet::new();
        for (character, full_code, bytes) in dictionary.shape_characters() {
            let length = if bytes[1] == 0 { 1 } else { 2 };
            let Ok(code) = std::str::from_utf8(&bytes[..length]) else {
                continue;
            };
            result.cangjie_codes.insert_shape(full_code, character);
            result.quick_codes.insert_shape(code, character);
            if shape_characters.insert(character) {
                let id = result.register_character(character, ranking);
                result
                    .shapes
                    .insert([character as u32], id, result.terms[id].prior);
            }
        }
        let mut codes = JyutpingCodes::default();
        for (character, reading) in fuzzy.canonical_characters() {
            if let Some(symbol) = codes.add(reading, fuzzy) {
                let id = result.register_character(character, ranking);
                result.jyutping.insert([symbol], id, result.terms[id].prior);
            }
        }
        let mut shape_words = HashSet::new();
        for (line_number, line) in words.lines().enumerate() {
            let Some((word, fields)) = line.split_once('\t') else {
                return Err(format!("組句詞表第 {} 行缺少字詞", line_number + 1));
            };
            let Some((readings, frequency)) = fields.split_once('\t') else {
                return Err(format!("組句詞表第 {} 行缺少詞頻", line_number + 1));
            };
            let frequency = frequency
                .parse::<u32>()
                .map_err(|_| format!("組句詞表第 {} 行詞頻無效", line_number + 1))?;
            let length = word.chars().count();
            if !(2..=MAX_WORD).contains(&length) || word.chars().any(char::is_control) {
                return Err(format!("組句詞表第 {} 行字詞無效", line_number + 1));
            }
            let symbols = readings
                .split(' ')
                .map(|reading| codes.add(reading, fuzzy))
                .collect::<Option<Vec<_>>>()
                .filter(|symbols| symbols.len() == length)
                .ok_or_else(|| format!("組句詞表第 {} 行讀音無效", line_number + 1))?;
            let prior = (frequency as f32 + 1.0).log10().min(6.0) - 6.2;
            let id = result.register(word, prior);
            result.jyutping.insert(symbols, id, prior);
            if shape_words.insert(id)
                && word
                    .chars()
                    .all(|character| shape_characters.contains(&character))
            {
                result.shapes.insert(word.chars().map(u32::from), id, prior);
            }
        }
        if shape_words.is_empty() {
            return Err("組句詞表沒有可用詞條".into());
        }
        result.jyutping_codes = codes.spellings;
        result.jyutping_readings = codes.readings;
        result.cangjie_codes.finish();
        result.quick_codes.finish();
        result.jyutping_codes.finish();
        result.shapes.finish(&result.terms);
        result.jyutping.finish(&result.terms);
        Ok(result)
    }

    fn register_character(&mut self, character: char, ranking: &Ranking) -> usize {
        let mut utf8 = [0; 4];
        let text = character.encode_utf8(&mut utf8);
        let rank = ranking.rank(text).min(12_000);
        self.register(text, -1.15 - (rank as f32 + 4.0).log10())
    }

    fn register(&mut self, text: &str, prior: f32) -> usize {
        if let Some(&id) = self.ids.get(text) {
            return id;
        }
        let text: Arc<str> = Arc::from(text);
        let id = self.terms.len();
        self.terms.push(Term {
            symbols: self
                .model
                .as_ref()
                .map_or([0; MAX_WORD], |model| model.encode(&text)),
            allowed: allowed_text(&text),
            prior,
            text: text.clone(),
        });
        self.ids.insert(text, id);
        id
    }
}
