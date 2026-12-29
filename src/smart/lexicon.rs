//! 將公共詞條、倉頡全碼、速成首尾及粵拼詞音連接到共用詞號。
use std::collections::{hash_map::Entry, HashMap};

use crate::dictionary::{allowed_text, is_han_ideograph, Dictionary, Ranking};
use crate::homophone::Fuzzy;
use crate::public_data::Ordered;

use super::model::CharModel;
use super::spelling::{JyutpingCodes, SpellingBuilder, Spellings};
use super::Decoder;

pub(super) const MAX_WORD: usize = 12;

pub(crate) fn word_length(text: &str) -> Option<usize> {
    let length = text.chars().count();
    ((2..=MAX_WORD).contains(&length) && text.chars().all(|ch| ch == '〇' || is_han_ideograph(ch)))
        .then_some(length)
}

#[derive(Debug)]
pub(super) struct Term {
    text_start: u32,
    symbol_start: u32,
    bytes: u8,
    length: u8,
    pub prior: f32,
    pub allowed: bool,
}

// 16 MiB 詞庫即使逐個位元組分成節點，索引仍可用 u32 表示。
// 建表時共用一張雜湊表，完成後只保留連續排列嘅分支及詞號。
#[derive(Default)]
pub(super) struct Lexicon {
    pub nodes: Vec<Node>,
    edges: Vec<(u32, u32)>,
    terms: Vec<Ending>,
}

#[derive(Default)]
pub(super) struct Node {
    edge_start: u32,
    term_start: u32,
    pub best: f32,
    pub parent: u32,
    pub symbol: u32,
}

// 字庫大小限制令詞號遠少於 2^30。低兩位存匹配讀音成本，形碼及整詞為零。
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Ending(u32);

impl Ending {
    fn new(id: usize, cost: u8) -> Self {
        assert!(id < 1 << 30 && cost <= 2);
        Self(((id as u32) << 2) | u32::from(cost))
    }
    fn id(self) -> usize {
        (self.0 >> 2) as usize
    }
    fn cost(self) -> u8 {
        (self.0 & 3) as u8
    }
}

impl Lexicon {
    pub fn children(&self, node: usize) -> &[(u32, u32)] {
        let here = &self.nodes[node];
        let next = &self.nodes[node + 1];
        &self.edges[here.edge_start as usize..next.edge_start as usize]
    }

    pub fn terms(&self, node: usize) -> impl Iterator<Item = (usize, u8)> + '_ {
        let here = &self.nodes[node];
        let next = &self.nodes[node + 1];
        self.terms[here.term_start as usize..next.term_start as usize]
            .iter()
            .map(|e| (e.id(), e.cost()))
    }
}

struct Builder {
    nodes: Vec<Node>,
    links: HashMap<(u32, u32), u32>,
    endings: Vec<(u32, Ending)>,
}

impl Builder {
    fn new() -> Self {
        Self {
            nodes: vec![Node::default()],
            links: HashMap::new(),
            endings: Vec::new(),
        }
    }

    fn insert(&mut self, symbols: impl IntoIterator<Item = u32>, id: usize, prior: f32, cost: u8) {
        let mut parent = 0;
        for symbol in symbols {
            let child = *self.links.entry((parent, symbol)).or_insert_with(|| {
                let child = self.nodes.len() as u32;
                self.nodes[parent as usize].edge_start += 1;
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
        self.nodes[parent as usize].term_start += 1;
        self.endings.push((parent, Ending::new(id, cost)));
    }

    fn finish(self, terms: &[Term]) -> Lexicon {
        let Self {
            mut nodes,
            links,
            endings,
        } = self;
        // 建表時已記低父節點同符號，唔需要再遍歷雜湊表。
        drop(links);
        let mut edges = vec![(0, 0); nodes.len() - 1];
        let mut ids = vec![Ending::default(); endings.len()];
        // 每個節點只存起點，下一個節點嘅起點就係終點。末項只作界線。
        nodes.push(Node::default());
        // 將分支數、詞數累加到各段終點，倒序填入後就係起點。
        let (mut edge_end, mut term_end) = (0, 0);
        for node in &mut nodes {
            edge_end += node.edge_start;
            term_end += node.term_start;
            node.edge_start = edge_end;
            node.term_start = term_end;
        }
        for child in 1..nodes.len() - 1 {
            let parent = nodes[child].parent as usize;
            nodes[parent].edge_start -= 1;
            edges[nodes[parent].edge_start as usize] = (nodes[child].symbol, child as u32);
        }
        for (node, id) in endings {
            let offset = &mut nodes[node as usize].term_start;
            *offset -= 1;
            ids[*offset as usize] = id;
        }
        // 只喺同一節點內排序，避免整張詞表逐對比較。
        let mut used = 0;
        for i in 0..nodes.len() - 1 {
            let start = nodes[i].edge_start as usize;
            let end = nodes[i + 1].edge_start as usize;
            edges[start..end].sort_unstable();
            let start = nodes[i].term_start as usize;
            let end = nodes[i + 1].term_start as usize;
            nodes[i].term_start = used as u32;
            ids[start..end].sort_unstable_by(|&left, &right| {
                terms[right.id()]
                    .prior
                    .total_cmp(&terms[left.id()].prior)
                    .then(left.cmp(&right))
            });
            for j in start..end {
                if j == start || ids[j].id() != ids[used - 1].id() {
                    ids[used] = ids[j];
                    used += 1;
                }
            }
        }
        nodes.last_mut().unwrap().term_start = used as u32;
        ids.truncate(used);
        nodes.shrink_to_fit();
        Lexicon {
            nodes,
            edges,
            terms: ids,
        }
    }
}

impl Decoder {
    // 只查字庫本身已有嘅二字、三字詞，唔將較長詞嘅前綴當成完整詞。
    pub(crate) fn next_letters(&self, context: super::CandidateContext) -> [String; 2] {
        let mut result = [String::new(), String::new()];
        let mut prefix = String::new();
        for (i, ch) in context
            .0
            .into_iter()
            .rev()
            .take_while(|&c| c != '\0')
            .enumerate()
        {
            prefix.insert(0, ch);
            let text = |id: &u32| self.terms[*id as usize].text(&self.text);
            let start = self
                .by_text
                .partition_point(|id| text(id) < prefix.as_str());
            for id in &self.by_text[start..] {
                let Some(rest) = text(id).strip_prefix(&prefix) else {
                    break;
                };
                let mut chars = rest.chars();
                if let (Some(last), None) = (chars.next(), chars.next()) {
                    result[i].push(last);
                }
            }
        }
        result
    }

    pub(super) fn build(
        words: &str,
        model: Option<std::sync::Arc<CharModel>>,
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
            text: String::new(),
            symbols: Vec::new(),
            by_text: Vec::new(),
            model,
        };
        let mut cangjie = SpellingBuilder::default();
        let mut quick = SpellingBuilder::default();
        let mut characters = HashMap::new();
        for (character, full_code, bytes) in dictionary.shape_characters() {
            let length = if bytes[1] == 0 { 1 } else { 2 };
            let Ok(code) = std::str::from_utf8(&bytes[..length]) else {
                continue;
            };
            cangjie.insert_shape(full_code, character);
            quick.insert_shape(code, character);
            if let Entry::Vacant(slot) = characters.entry(character) {
                let id = *slot.insert(result.register_character(character, ranking));
                shapes.insert([character as u32], id, result.terms[id].prior, 0);
            }
        }
        // 倉頡單字最先登記，詞號可直接判斷有冇形碼，毋須另一張集合。
        let shape_count = result.terms.len();
        result.cangjie_codes = cangjie.finish();
        result.quick_codes = quick.finish();
        let mut codes = JyutpingCodes::default();
        for (character, reading, cost) in fuzzy.canonical_characters() {
            if let Some(symbol) = codes.add(reading, fuzzy) {
                let id = *characters
                    .entry(character)
                    .or_insert_with(|| result.register_character(character, ranking));
                jyutping.insert([symbol], id, result.terms[id].prior, cost);
            }
        }
        let Ordered(words): Ordered<Ordered<u32>> =
            serde_json::from_str(words.trim_start_matches('\u{feff}'))
                .map_err(|error| format!("組句詞表 JSON 無效（{error}）"))?;
        if words.is_empty() {
            return Err("組句詞表沒有可用詞條".into());
        }
        // Ordered 已拒絕重複詞條，詞長至少為二，唔會同單字重複。
        for builder in [&mut shapes, &mut jyutping] {
            builder.links.reserve(words.len());
            builder.endings.reserve(words.len());
        }
        result.terms.reserve_exact(words.len());
        result
            .text
            .reserve_exact(words.iter().map(|(word, _)| word.len()).sum());
        for (index, (word, Ordered(readings))) in words.into_iter().enumerate() {
            let length = word_length(&word)
                .filter(|_| !readings.is_empty())
                .ok_or_else(|| format!("組句詞表第 {} 項字詞或讀音無效", index + 1))?;
            let prior = (readings[0].1 as f32 + 1.0).log10().min(6.0) - 6.2;
            let id = result.terms.len();
            for (reading, _) in readings {
                let invalid = || format!("組句詞表第 {} 項讀音無效", index + 1);
                let mut symbols = [0; MAX_WORD];
                let mut parts = reading.split(' ');
                for symbol in &mut symbols[..length] {
                    *symbol = parts
                        .next()
                        .and_then(|part| codes.add(part, fuzzy))
                        .ok_or_else(invalid)?;
                }
                if parts.next().is_some() {
                    return Err(invalid());
                }
                jyutping.insert(symbols[..length].iter().copied(), id, prior, 0);
            }
            if word.chars().all(|character| {
                characters
                    .get(&character)
                    .is_some_and(|&id| id < shape_count)
            }) {
                shapes.insert(word.chars().map(u32::from), id, prior, 0);
            }
            result.register(&word, prior);
        }
        drop(characters);
        result.jyutping_codes = codes.spellings.finish();
        result.jyutping_readings = codes.readings;
        // 只喺還原已選片段時反查，按文字排序詞號，唔改原有同分次序。
        result.by_text = (0..result.terms.len() as u32).collect();
        result
            .by_text
            .sort_unstable_by_key(|&id| result.terms[id as usize].text(&result.text));
        result.shapes = shapes.finish(&result.terms);
        result.jyutping = jyutping.finish(&result.terms);
        Ok(result)
    }

    fn register_character(&mut self, character: char, ranking: &Ranking) -> usize {
        let mut utf8 = [0; 4];
        let text = character.encode_utf8(&mut utf8);
        let rank = ranking.rank(text).min(12_000);
        self.register(text, -1.15 - (rank as f32 + 4.0).log10())
    }

    fn register(&mut self, text: &str, prior: f32) -> usize {
        // 單字或已驗證最多 MAX_WORD 個漢字，UTF-8 長度最多 48。
        let id = self.terms.len();
        let symbol_start = self.symbols.len();
        if let Some(model) = &self.model {
            self.symbols.extend(model.symbols(text));
        }
        self.terms.push(Term {
            text_start: self.text.len() as u32,
            bytes: text.len() as u8,
            symbol_start: symbol_start as u32,
            length: (self.symbols.len() - symbol_start) as u8,
            allowed: allowed_text(text),
            prior,
        });
        self.text.push_str(text);
        id
    }
}

impl Term {
    pub fn text<'a>(&self, pool: &'a str) -> &'a str {
        let start = self.text_start as usize;
        &pool[start..start + self.bytes as usize]
    }

    pub fn symbols<'a>(&self, pool: &'a [u16]) -> &'a [u16] {
        let start = self.symbol_start as usize;
        &pool[start..start + self.length as usize]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_ranges_keep_empty_nodes_ties_and_duplicate_endings_local() {
        let terms = [1.0, 3.0, 3.0].map(|prior| Term {
            text_start: 0,
            symbol_start: 0,
            bytes: 0,
            length: 0,
            allowed: true,
            prior,
        });
        let mut tree = Builder::new();
        for id in [2, 0, 1, 2] {
            tree.insert([9, 7], id, terms[id].prior, 0);
        }
        tree.insert([1], 2, 3.0, 2);
        tree.insert([9, 4], 0, 1.0, 1);
        let lexicon = tree.finish(&terms);
        assert_eq!(lexicon.children(0), &[(1, 3), (9, 1)]);
        assert_eq!(lexicon.children(1), &[(4, 4), (7, 2)]);
        assert_eq!(lexicon.terms(1).count(), 0);
        assert_eq!(
            lexicon.terms(2).collect::<Vec<_>>(),
            [(1, 0), (2, 0), (0, 0)]
        );
        assert_eq!(lexicon.terms(3).collect::<Vec<_>>(), [(2, 2)]);
        assert_eq!(lexicon.terms(4).collect::<Vec<_>>(), [(0, 1)]);
        assert!(lexicon.children(4).is_empty());
    }
}

#[cfg(test)]
mod prediction_tests {
    use crate::smart::tests::decoder;

    #[test]
    fn matches_only_complete_words_using_one_or_two_previous_characters() {
        let words = decoder().next_letters(super::super::CandidateContext::parse("模擬").unwrap());
        assert!(words[1].contains('器'));
        let words = decoder().next_letters(super::super::CandidateContext::parse("模").unwrap());
        assert!(words[0].contains('擬'));
        assert!(words[1].is_empty());
        assert!(!words[0].contains('在'));
    }
}
