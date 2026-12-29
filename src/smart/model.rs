//! 從香港口語及繁體書面語訓練的定點字級模型。
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::CandidateContext;
use crate::{project_files, public_data};

const HEADER: usize = 24;
const ROW: usize = 16;
const EDGE: usize = 4;
const MAGIC: &[u8; 8] = b"OXCHLM01";
const UNKNOWN: u16 = 1;
pub(super) const BEGIN: u64 = 2;

const FILE_NAME: &str = "hk-candidate.bin";

#[derive(Clone, Copy)]
struct Context {
    start: u32,
    end: u32,
    backoff: f32,
}

struct Edge {
    symbol: u16,
    score: i16,
}

pub(super) struct CharModel {
    alphabet: Vec<char>,
    unigrams: Vec<f32>,
    single: Vec<Option<Context>>,
    contexts: HashMap<u64, Context>,
    edges: Vec<Edge>,
    history_mask: u64,
}

pub(crate) struct ContextScores {
    model: &'static CharModel,
    matches: HashMap<char, u8>,
    history: u64,
}

impl ContextScores {
    pub(crate) fn current(text: CandidateContext, words: [String; 2]) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        static MODEL: OnceLock<Option<Arc<CharModel>>> = OnceLock::new();
        let model = MODEL
            .get_or_init(|| {
                #[cfg(test)]
                let root = Some(Path::new(env!("CARGO_MANIFEST_DIR")));
                #[cfg(not(test))]
                let root = project_files::runtime_root();
                CharModel::load(root?)
            })
            .as_ref()?;
        let history = text.chars().fold(0, |history, ch| {
            model.symbol(ch).map_or(0, |symbol| {
                (history << 16 | u64::from(symbol)) & model.history_mask
            })
        });
        let mut matches = HashMap::new();
        for (i, letters) in words.into_iter().enumerate() {
            matches.extend(letters.chars().map(|ch| (ch, (i + 1) as u8)));
        }
        (!matches.is_empty()
            || model.context(history).is_some()
            || model.context(history & u64::from(u16::MAX)).is_some())
        .then_some(Self {
            model,
            history,
            matches,
        })
    }

    pub(crate) fn weighted_rank(&self, rank: u32, text: &str) -> i32 {
        let mut chars = text.chars();
        let first = chars.next();
        let bonus = match (first, chars.next()) {
            (Some(ch), None) => self.matches.get(&ch).copied().unwrap_or(0),
            _ => 0,
        };
        // 未列入常用字表嘅候選只喺同類之間加權。
        if rank == u32::MAX {
            return i32::MAX - i32::from(bonus);
        }
        let symbol = first
            .and_then(|ch| self.model.symbol(ch))
            .unwrap_or(UNKNOWN);
        let gain =
            self.model.score(self.history, symbol) - self.model.unigrams[usize::from(symbol)];
        // 二字詞約等同字頻排名提升兩倍，三字詞約四倍。唔重複累加。
        let cost = (rank as f32 + 4.0).log10()
            - 0.55 * gain
            - f32::from(bonus) * std::f32::consts::LOG10_2;
        (cost * 1000.0).round() as i32
    }
}

pub(super) struct Scoring<'a> {
    pub data: &'a CharModel,
    pub language_weight: f32,
    pub prior_weight: f32,
}

impl Scoring<'_> {
    pub fn initial_history(&self, context: CandidateContext) -> u64 {
        context.chars().fold(BEGIN, |history, ch| {
            let symbol = self.data.symbol(ch).unwrap_or(UNKNOWN);
            (history << 16 | u64::from(symbol)) & self.data.history_mask
        })
    }

    pub fn word(&self, history: u64, symbols: &[u16], prior: f32) -> (u64, f32) {
        let (history, probability) = self.data.score_word(history, symbols);
        (
            history,
            probability * self.language_weight + prior * self.prior_weight,
        )
    }
}

// 組句器同前文預測用同一份唯讀模型。弱參照唔會令已棄用嘅模型常駐。
struct CachedModel {
    path: std::path::PathBuf,
    stamp: project_files::FileStamp,
    model: Weak<CharModel>,
}

impl CharModel {
    pub(super) fn load(root: &Path) -> Option<Arc<Self>> {
        static SHARED: Mutex<Option<CachedModel>> = Mutex::new(None);
        let directory = root.join(if project_files::installed(root) {
            "bin"
        } else {
            "assets/models"
        });
        let path = directory.join(FILE_NAME);
        let mut slot = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        Self::load_shared(&path, &mut slot)
    }

    fn load_shared(path: &Path, slot: &mut Option<CachedModel>) -> Option<Arc<Self>> {
        let stamp = project_files::FileStamp::read(path).ok()?;
        if let Some(entry) = slot {
            if entry.path == path && entry.stamp == stamp {
                if let Some(model) = entry.model.upgrade() {
                    return Some(model);
                }
            }
        }
        let bytes = project_files::read_bounded(path, public_data::MAX_BYTES).ok()?;
        let model = Arc::new(Self::parse(bytes).ok()?);
        if project_files::FileStamp::read(path).ok()? != stamp {
            return None;
        }
        *slot = Some(CachedModel {
            path: path.to_owned(),
            stamp,
            model: Arc::downgrade(&model),
        });
        Some(model)
    }

    pub(super) fn parse(bytes: Vec<u8>) -> Result<Self, &'static str> {
        if bytes.len() < HEADER || &bytes[..8] != MAGIC {
            return Err("候選模型標頭無效");
        }
        let character_count = int(&bytes, 8) as usize;
        let row_count = int(&bytes, 12) as usize;
        let edge_count = int(&bytes, 16) as usize;
        let order = int(&bytes, 20);
        if !(1..=65_533).contains(&character_count)
            || !(2..=4).contains(&order)
            || row_count == 0
            || edge_count == 0
            || row_count > bytes.len() / ROW
            || edge_count > bytes.len() / EDGE
            || bytes.len() as u64 > crate::public_data::MAX_BYTES
        {
            return Err("候選模型大小無效");
        }
        let unigram_start = HEADER + character_count * 4;
        let row_start = unigram_start + (character_count + 3) * 2;
        let edge_start = row_start + row_count * ROW;
        if edge_start + edge_count * EDGE != bytes.len() {
            return Err("候選模型長度不符");
        }
        let alphabet: Vec<_> = (0..character_count)
            .map(|i| char::from_u32(int(&bytes, HEADER + i * 4)).ok_or("候選模型含無效字元"))
            .collect::<Result<_, _>>()?;
        if !alphabet.is_sorted_by(|first, next| first < next) {
            return Err("候選模型字表未排序");
        }
        let unigrams: Vec<_> = bytes[unigram_start..row_start]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(i16::from_le_bytes)
            .map(checked_score)
            .collect::<Result<_, _>>()?;
        let symbol_limit = character_count + 3;
        let history_mask = (1u64 << (16 * (order - 1))) - 1;
        // 每條搜尋路徑都可能退回單字前文。用緊密字號索引，避免重複雜湊。
        let mut single = vec![None; symbol_limit];
        let mut contexts = HashMap::with_capacity(row_count.saturating_sub(symbol_limit));
        let mut edges = Vec::with_capacity(edge_count);
        let mut previous_key = 0;
        for row in bytes[row_start..edge_start].as_chunks::<ROW>().0 {
            let key = u64::from_le_bytes(row[..8].try_into().expect("上下文長度已核對"));
            let start = int(row, 8) as usize;
            let count = usize::from(short(row, 12));
            let backoff = checked_score(signed(row, 14))?;
            if key <= previous_key || key > history_mask || !valid_history(key, symbol_limit) {
                return Err("候選模型上下文無效");
            }
            if start != edges.len() || count == 0 || start + count > edge_count {
                return Err("候選模型搭配索引無效");
            }
            let end = start + count;
            let mut previous = 0;
            for edge in bytes[edge_start + start * EDGE..edge_start + end * EDGE]
                .as_chunks::<EDGE>()
                .0
            {
                let symbol = short(edge, 0);
                let score = signed(edge, 2);
                if symbol <= previous
                    || symbol == BEGIN as u16
                    || usize::from(symbol) >= symbol_limit
                    || score > 0
                {
                    return Err("候選模型搭配無效");
                }
                previous = symbol;
                edges.push(Edge { symbol, score });
            }
            let context = Context {
                start: start as u32,
                end: end as u32,
                backoff,
            };
            if key < symbol_limit as u64 {
                single[key as usize] = Some(context);
            } else {
                contexts.insert(key, context);
            }
            previous_key = key;
        }
        if edges.len() != edge_count {
            return Err("候選模型搭配索引不完整");
        }
        Ok(Self {
            alphabet,
            unigrams,
            single,
            contexts,
            edges,
            history_mask,
        })
    }

    pub(super) fn symbols<'a>(&'a self, text: &'a str) -> impl Iterator<Item = u16> + 'a {
        text.chars().map(|ch| self.symbol(ch).unwrap_or(UNKNOWN))
    }

    #[cfg(test)]
    pub(super) fn encode(&self, text: &str) -> Vec<u16> {
        self.symbols(text).collect()
    }

    fn symbol(&self, character: char) -> Option<u16> {
        self.alphabet
            .binary_search(&character)
            .ok()
            .map(|i| i as u16 + 3)
    }

    fn score_word(&self, mut history: u64, symbols: &[u16]) -> (u64, f32) {
        let mut score = 0.0;
        for &symbol in symbols {
            score += self.score(history, symbol);
            history = (history << 16 | u64::from(symbol)) & self.history_mask;
        }
        (history, score)
    }

    fn context(&self, history: u64) -> Option<&Context> {
        if history < self.single.len() as u64 {
            self.single[history as usize].as_ref()
        } else {
            self.contexts.get(&history)
        }
    }

    fn score(&self, mut history: u64, symbol: u16) -> f32 {
        let mut backoff = 0.0;
        while history != 0 {
            if let Some(row) = self.context(history) {
                let edges = &self.edges[row.start as usize..row.end as usize];
                if let Ok(index) = edges.binary_search_by_key(&symbol, |edge| edge.symbol) {
                    return backoff + f32::from(edges[index].score) * 0.001;
                }
                backoff += row.backoff;
            }
            history = match history.leading_zeros() {
                0..=31 => history & u64::from(u32::MAX),
                32..=47 => history & u64::from(u16::MAX),
                _ => 0,
            };
        }
        backoff + self.unigrams[usize::from(symbol)]
    }
}

fn valid_history(mut history: u64, limit: usize) -> bool {
    while history != 0 {
        let symbol = history as u16;
        history >>= 16;
        if symbol == 0 || usize::from(symbol) >= limit || (symbol == BEGIN as u16 && history != 0) {
            return false;
        }
    }
    true
}

fn int(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("欄位長度已核對"),
    )
}

fn short(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("欄位長度已核對"),
    )
}

fn signed(bytes: &[u8], offset: usize) -> i16 {
    short(bytes, offset) as i16
}

fn checked_score(score: i16) -> Result<f32, &'static str> {
    if score > 0 {
        return Err("候選模型含正對數分數");
    }
    Ok(f32::from(score) * 0.001)
}

#[cfg(test)]
mod character_tests {
    use super::*;

    #[test]
    fn word_matches_only_boost_the_matched_character_once() {
        let context = CandidateContext::parse("模擬").unwrap();
        let base = ContextScores::current(context, Default::default()).unwrap();
        let words = ContextScores::current(context, ["擬器".into(), "器".into()]).unwrap();
        let gain = |text| base.weighted_rank(100, text) - words.weighted_rank(100, text);
        assert_eq!(gain("在"), 0);
        assert_eq!(gain("擬器"), 0);
        assert!(gain("擬") > 0 && (gain("器") - 2 * gain("擬")).abs() <= 2);
        assert!(words.weighted_rank(u32::MAX, "器") < words.weighted_rank(u32::MAX, "在"));
        assert!(
            ContextScores::current(CandidateContext::default(), ["器".into(), String::new()])
                .is_none()
        );
    }

    fn fixture() -> Vec<u8> {
        let mut data = b"OXCHLM01".to_vec();
        for field in [3u32, 2, 2, 3] {
            data.extend(field.to_le_bytes());
        }
        for character in ['功', '工', '返'] {
            data.extend((character as u32).to_le_bytes());
        }
        for score in [-32768i16, -7000, -32768, -1000, -2000, -3000] {
            data.extend(score.to_le_bytes());
        }
        for (key, start, backoff) in [(5u64, 0u32, -200i16), (2 << 16 | 5, 1, -250)] {
            data.extend(key.to_le_bytes());
            data.extend(start.to_le_bytes());
            data.extend(1u16.to_le_bytes());
            data.extend(backoff.to_le_bytes());
        }
        for score in [-90i16, -80] {
            data.extend(4u16.to_le_bytes());
            data.extend(score.to_le_bytes());
        }
        data
    }

    #[test]
    fn shares_only_the_same_live_model_and_revalidates_replacements() {
        let root = crate::tests::fixture_dir("shared-model");
        let path = root.join(FILE_NAME);
        let mut slot = None;
        std::fs::write(&path, fixture()).unwrap();
        let first = CharModel::load_shared(&path, &mut slot).unwrap();
        let second = CharModel::load_shared(&path, &mut slot).unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        std::fs::write(&path, b"bad").unwrap();
        assert!(CharModel::load_shared(&path, &mut slot).is_none());
        drop((first, second));
        assert!(slot.unwrap().model.upgrade().is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn higher_order_and_backoff_scores_cross_a_word_boundary() {
        let model = CharModel::parse(fixture()).unwrap();
        let (history, left) = model.score_word(BEGIN, &model.encode("返"));
        let (_, work) = model.score_word(history, &model.encode("工"));
        let (_, credit) = model.score_word(history, &model.encode("功"));
        let (_, concatenated) = model.score_word(BEGIN, &model.encode("返工"));
        assert!((concatenated - (-3.08)).abs() < 0.0001);
        assert!((left + work - concatenated).abs() < 0.0001);
        assert!((credit - (-1.45)).abs() < 0.0001);
        assert!(work > credit);
    }

    #[test]
    fn missing_symbols_use_finite_fallback_and_leave_valid_history() {
        let model = CharModel::parse(fixture()).unwrap();
        let (history, score) = model.score_word(BEGIN, &model.encode("龘"));
        assert!((score - (-7.0)).abs() < 0.0001);
        assert!((model.score_word(history, &model.encode("功")).1 - (-1.0)).abs() < 0.0001);
    }

    #[test]
    fn rejects_corrupt_ranges_symbols_and_contexts() {
        let correct = fixture();
        assert!(CharModel::parse(correct[..correct.len() - 1].to_vec()).is_err());
        for (offset, byte) in [(27, 0xff), (56, 7), (48, 99), (80, 0), (83, 1)] {
            let mut corrupt = correct.clone();
            corrupt[offset] = byte;
            assert!(CharModel::parse(corrupt).is_err(), "offset {offset}");
        }
    }
}
