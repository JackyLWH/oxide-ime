//! 唯讀的詞級二元模型。讀入時先驗證界限，按鍵時只查詞號。
use std::ops::Range;

pub(super) trait LanguageModel: Sync {
    fn adjust(&self, previous: Option<u32>, word: Option<u32>, prior: f32) -> f32;
}

pub(super) struct Mixed<'a> {
    pub data: &'a Bigram,
    pub weight: f32,
}

pub(super) struct Bigram {
    bytes: Vec<u8>,
    words: usize,
    strings: Range<usize>,
    weights: usize,
    edge_offsets: usize,
    edges: usize,
}

const HEADER: usize = 20;
const EDGE: usize = 6;

impl Bigram {
    pub(super) fn parse(bytes: Vec<u8>) -> Result<Self, &'static str> {
        if bytes.len() < HEADER || &bytes[..8] != b"OXNGRAM1" {
            return Err("詞級模型標頭無效");
        }
        let words = number(&bytes, 8) as usize;
        let edges_count = number(&bytes, 12) as usize;
        let size = number(&bytes, 16) as usize;
        if words == 0 || words > 500_000 || edges_count > 2_000_000 || size > bytes.len() {
            return Err("詞級模型大小無效");
        }
        let strings_start = HEADER + 4 * (words + 1);
        let weights = strings_start + size;
        let edge_offsets = weights + 4 * words;
        let edges = edge_offsets + 4 * (words + 1);
        if edges + EDGE * edges_count != bytes.len() {
            return Err("詞級模型長度不符");
        }
        let model = Self {
            bytes,
            words,
            strings: strings_start..weights,
            weights,
            edge_offsets,
            edges,
        };
        if model.word_offset(0) != 0
            || model.word_offset(words) != size
            || model.edge_offset(0) != 0
            || model.edge_offset(words) != edges_count
        {
            return Err("詞級模型索引無效");
        }
        let strings = std::str::from_utf8(&model.bytes[model.strings.clone()])
            .map_err(|_| "詞級模型字串無效")?;
        let mut word_start = 0;
        let mut edge_start = 0;
        let mut previous_word = "";
        for index in 0..words {
            let word_end = model.word_offset(index + 1);
            let word = strings
                .get(word_start..word_end)
                .filter(|word| *word > previous_word)
                .ok_or("詞級模型詞表未排序")?;
            previous_word = word;
            word_start = word_end;
            let end = model.edge_offset(index + 1);
            if !(edge_start..=edges_count).contains(&end) {
                return Err("詞級模型搭配索引無效");
            }
            let mut previous_id = None;
            for edge in edge_start..end {
                let id = model.edge_word(edge);
                if id as usize >= words || previous_id.is_some_and(|last| id <= last) {
                    return Err("詞級模型搭配未排序");
                }
                previous_id = Some(id);
            }
            edge_start = end;
        }
        Ok(model)
    }

    fn word_offset(&self, index: usize) -> usize {
        number(&self.bytes, HEADER + 4 * index) as usize
    }

    fn edge_offset(&self, index: usize) -> usize {
        number(&self.bytes, self.edge_offsets + 4 * index) as usize
    }

    fn edge_word(&self, edge: usize) -> u32 {
        number(&self.bytes, self.edges + EDGE * edge)
    }

    fn word_bytes(&self, index: usize) -> &[u8] {
        let start = self.strings.start;
        &self.bytes[start + self.word_offset(index)..start + self.word_offset(index + 1)]
    }
}

impl Bigram {
    pub(super) fn word_id(&self, word: &str) -> Option<u32> {
        let index = search(0, self.words, |i| self.word_bytes(i) < word.as_bytes());
        (index < self.words && self.word_bytes(index) == word.as_bytes()).then_some(index as u32)
    }
}

impl LanguageModel for Mixed<'_> {
    fn adjust(&self, previous: Option<u32>, word: Option<u32>, _prior: f32) -> f32 {
        previous
            .and_then(|left| self.data.evidence(left, word?))
            .unwrap_or(0.0)
            .clamp(-2.0, 2.0)
            * self.weight
    }
}

impl Bigram {
    pub(super) fn evidence(&self, previous: u32, word: u32) -> Option<f32> {
        let left = previous as usize;
        let right = word as usize;
        if left >= self.words || right >= self.words {
            return None;
        }
        let end = self.edge_offset(left + 1);
        let edge = search(self.edge_offset(left), end, |i| self.edge_word(i) < word);
        if edge == end || self.edge_word(edge) != word {
            return None;
        }
        let conditional = weight(&self.bytes, self.edges + EDGE * edge + 4);
        let backoff = weight(&self.bytes, self.weights + 4 * left + 2);
        let unigram = weight(&self.bytes, self.weights + 4 * right);
        Some(conditional - backoff - unigram)
    }

    #[cfg(test)]
    pub(super) fn probability(&self, previous: Option<u32>, word: Option<u32>) -> f32 {
        let backoff = previous.map_or(0.0, |id| {
            weight(&self.bytes, self.weights + 4 * id as usize + 2)
        });
        let unigram = word.map_or(-6.35, |id| {
            weight(&self.bytes, self.weights + 4 * id as usize)
        });
        unigram
            + backoff
            + previous
                .and_then(|left| self.evidence(left, word?))
                .unwrap_or(0.0)
    }
}

fn search(mut first: usize, mut end: usize, before: impl Fn(usize) -> bool) -> usize {
    while first < end {
        let middle = first + (end - first) / 2;
        if before(middle) {
            first = middle + 1;
        } else {
            end = middle;
        }
    }
    first
}

fn number(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("模型欄位已驗證"),
    )
}

fn weight(bytes: &[u8], offset: usize) -> f32 {
    f32::from(i16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("模型權重已驗證"),
    )) / 1000.0
}
