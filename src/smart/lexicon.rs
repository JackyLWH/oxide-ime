//! 將公共詞條、倉頡全碼、速成首尾及粵拼詞音連接到共用詞號。
use std::collections::{HashMap, HashSet};

use crate::dictionary::{allowed_text, is_han_ideograph, Dictionary, Ranking};
use crate::homophone::Fuzzy;
use crate::public_data::Ordered;

use super::model::CharModel;
use super::spelling::{JyutpingCodes, Spellings};
use super::Decoder;

pub(super) const MAX_WORD: usize = 12;

pub(crate) fn word_length(text: &str) -> Option<usize> {
    let length = text.chars().count();
    ((2..=MAX_WORD).contains(&length) && text.chars().all(|ch| ch == '〇' || is_han_ideograph(ch)))
        .then_some(length)
}

#[derive(Debug)]
pub(super) struct Term {
    pub text: Box<str>,
    pub prior: f32,
    pub symbols: [u16; MAX_WORD],
    pub allowed: bool,
}

// 16 MiB 詞庫即使逐個位元組分成節點，索引仍可用 u32 表示。
// 建表時共用一張雜湊表，完成後只保留連續排列嘅分支及詞號。
#[derive(Default)]
pub(super) struct Lexicon {
    pub nodes: Vec<Node>,
    edges: Vec<(u32, u32)>,
    terms: Vec<u32>,
}

#[derive(Default)]
pub(super) struct Node {
    edges: std::ops::Range<u32>,
    terms: std::ops::Range<u32>,
    pub best: f32,
    pub parent: u32,
    pub symbol: u32,
}

impl Lexicon {
    pub fn children(&self, node: usize) -> &[(u32, u32)] {
        let range = &self.nodes[node].edges;
        &self.edges[range.start as usize..range.end as usize]
    }

    pub fn terms(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        let range = &self.nodes[node].terms;
        self.terms[range.start as usize..range.end as usize]
            .iter()
            .map(|&id| id as usize)
    }
}

struct Builder {
    nodes: Vec<Node>,
    links: HashMap<(u32, u32), u32>,
    endings: Vec<(u32, u32)>,
}

impl Builder {
    fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
            links: HashMap::new(),
            endings: Vec::new(),
        }
    }

    fn insert(&mut self, symbols: impl IntoIterator<Item = u32>, id: usize, prior: f32) {
        let mut parent = 0;
        for symbol in symbols {
            let child = *self.links.entry((parent, symbol)).or_insert_with(|| {
                let child = self.nodes.len() as u32;
                self.nodes.push(Node {
                    parent,
                    symbol,
                    best: prior,
                    ..Node::default()
                });
                child
            });
            let best = &mut self.nodes[child as usize].best;
            *best = best.max(prior);
            parent = child;
        }
        self.endings.push((parent, id as u32));
    }

    fn finish(self, terms: &[Term]) -> Lexicon {
        let Self {
            mut nodes,
            links,
            mut endings,
        } = self;
        // 排序後按父節點分段，保留原本同分時嘅詞號次序。
        let mut links: Vec<_> = links
            .into_iter()
            .map(|((parent, symbol), child)| (parent, symbol, child))
            .collect();
        links.sort_unstable();
        endings.sort_unstable_by(|&(a, left), &(b, right)| {
            a.cmp(&b)
                .then_with(|| {
                    terms[right as usize]
                        .prior
                        .total_cmp(&terms[left as usize].prior)
                })
                .then(left.cmp(&right))
        });
        endings.dedup();
        let mut edges = Vec::with_capacity(links.len());
        for group in links.chunk_by(|a, b| a.0 == b.0) {
            let start = edges.len() as u32;
            edges.extend(group.iter().map(|&(_, symbol, child)| (symbol, child)));
            nodes[group[0].0 as usize].edges = start..edges.len() as u32;
        }
        let mut ids = Vec::with_capacity(endings.len());
        for group in endings.chunk_by(|a, b| a.0 == b.0) {
            let start = ids.len() as u32;
            ids.extend(group.iter().map(|&(_, id)| id));
            nodes[group[0].0 as usize].terms = start..ids.len() as u32;
        }
        nodes.shrink_to_fit();
        Lexicon {
            nodes,
            edges,
            terms: ids,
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
        let mut shapes = Builder::new();
        let mut jyutping = Builder::new();
        let mut result = Self {
            shapes: Lexicon::default(),
            cangjie_codes: Spellings::default(),
            quick_codes: Spellings::default(),
            jyutping: Lexicon::default(),
            jyutping_codes: Spellings::default(),
            jyutping_readings: Vec::new(),
            terms: Vec::new(),
            by_text: Vec::new(),
            model,
        };
        let mut shape_characters = HashSet::new();
        let mut characters = HashMap::new();
        for (character, full_code, bytes) in dictionary.shape_characters() {
            let length = if bytes[1] == 0 { 1 } else { 2 };
            let Ok(code) = std::str::from_utf8(&bytes[..length]) else {
                continue;
            };
            result.cangjie_codes.insert_shape(full_code, character);
            result.quick_codes.insert_shape(code, character);
            if shape_characters.insert(character) {
                let id = *characters
                    .entry(character)
                    .or_insert_with(|| result.register_character(character, ranking));
                shapes.insert([character as u32], id, result.terms[id].prior);
            }
        }
        let mut codes = JyutpingCodes::default();
        for (character, reading) in fuzzy.canonical_characters() {
            if let Some(symbol) = codes.add(reading, fuzzy) {
                let id = *characters
                    .entry(character)
                    .or_insert_with(|| result.register_character(character, ranking));
                jyutping.insert([symbol], id, result.terms[id].prior);
            }
        }
        drop(characters);
        let Ordered(words): Ordered<Ordered<u32>> =
            serde_json::from_str(words.trim_start_matches('\u{feff}'))
                .map_err(|error| format!("組句詞表 JSON 無效（{error}）"))?;
        if words.is_empty() {
            return Err("組句詞表沒有可用詞條".into());
        }
        // Ordered 已拒絕重複詞條，詞長至少為二，唔會同單字重複。
        result.terms.reserve_exact(words.len());
        for (index, (word, Ordered(readings))) in words.into_iter().enumerate() {
            let length = word_length(&word)
                .filter(|_| !readings.is_empty())
                .ok_or_else(|| format!("組句詞表第 {} 項字詞或讀音無效", index + 1))?;
            let prior = (readings[0].1 as f32 + 1.0).log10().min(6.0) - 6.2;
            let id = result.terms.len();
            for (reading, _) in readings {
                let symbols = reading
                    .split(' ')
                    .map(|part| codes.add(part, fuzzy))
                    .collect::<Option<Vec<_>>>()
                    .filter(|symbols| symbols.len() == length)
                    .ok_or_else(|| format!("組句詞表第 {} 項讀音無效", index + 1))?;
                jyutping.insert(symbols, id, prior);
            }
            if word
                .chars()
                .all(|character| shape_characters.contains(&character))
            {
                shapes.insert(word.chars().map(u32::from), id, prior);
            }
            result.register(word.into_boxed_str(), prior);
        }
        drop(shape_characters);
        result.jyutping_codes = codes.spellings;
        result.jyutping_readings = codes.readings;
        result.cangjie_codes.finish();
        result.quick_codes.finish();
        result.jyutping_codes.finish();
        // 只喺還原已選片段時反查，按文字排序詞號，唔改原有同分次序。
        result.by_text = (0..result.terms.len() as u32).collect();
        result
            .by_text
            .sort_unstable_by_key(|&id| result.terms[id as usize].text.as_ref());
        result.shapes = shapes.finish(&result.terms);
        result.jyutping = jyutping.finish(&result.terms);
        Ok(result)
    }

    fn register_character(&mut self, character: char, ranking: &Ranking) -> usize {
        let mut utf8 = [0; 4];
        let text = character.encode_utf8(&mut utf8);
        let rank = ranking.rank(text).min(12_000);
        self.register(Box::from(&*text), -1.15 - (rank as f32 + 4.0).log10())
    }

    fn register(&mut self, text: Box<str>, prior: f32) -> usize {
        let id = self.terms.len();
        self.terms.push(Term {
            symbols: self
                .model
                .as_ref()
                .map_or([0; MAX_WORD], |model| model.encode(&text)),
            allowed: allowed_text(&text),
            prior,
            text,
        });

        id
    }
}
