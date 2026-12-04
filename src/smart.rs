//! 倉頡、速成及粵拼共用的本機組句。TSF 以原碼及候選範圍保存未上屏狀態。
#[cfg(test)]
mod bench;
mod lexicon;
mod model;
mod search;
mod spelling;

use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::dictionary::{Dictionary, InputMode, Ranking};
use crate::homophone::Fuzzy;
use crate::simplify::Converter;
use crate::{project_files, public_data};

use lexicon::{Lexicon, Term};
use model::{Bigram, LanguageModel, Mixed};
use spelling::Spellings;

pub(crate) const MAX_KEYS: usize = 72;
pub(crate) const MAX_RESULTS: usize = 27;
pub(crate) const CANGJIE_SINGLE_MAX: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Request {
    pub code: String,
    pub locked: Vec<Segment>,
    pub position: Option<usize>,
    pub include_base: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Segment {
    pub start: usize,
    pub end: usize,
    pub original: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Candidate {
    pub text: String,
    pub parts: Vec<Segment>,
    pub direct: bool,
    pub prediction: bool,
}

pub(crate) fn eligible(mode: InputMode, code: &str) -> bool {
    let minimum = match mode {
        InputMode::Quick => 3,
        InputMode::Cangjie | InputMode::Jyutping => 2,
        _ => return false,
    };
    (minimum..=MAX_KEYS).contains(&code.len())
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'\'')
        && !code.starts_with('\'')
        && !code.contains("''")
}

fn after_separator(code: &str, end: usize) -> usize {
    end + usize::from(code.as_bytes().get(end) == Some(&b'\''))
}

impl Segment {
    fn valid(&self, code: &str) -> bool {
        self.start < self.end
            && code
                .get(self.start..self.end)
                .is_some_and(|keys| !keys.starts_with('\'') && !keys.ends_with('\''))
            && !self.original.is_empty()
            && self.original.len() <= 48
            && self.original.chars().count() <= 12
            && !self.original.chars().any(char::is_control)
    }
}

impl Request {
    pub(crate) fn valid(&self, mode: InputMode) -> bool {
        eligible(mode, &self.code)
            && self.position.is_none_or(|position| {
                self.code
                    .as_bytes()
                    .get(position)
                    .is_some_and(u8::is_ascii_lowercase)
            })
            && self.locked.len() <= self.code.len()
            && self.locked.iter().all(|part| part.valid(&self.code))
            && self
                .locked
                .windows(2)
                .all(|pair| pair[0].end <= pair[1].start)
    }
}

impl Candidate {
    pub(crate) fn valid(&self, request: &Request) -> bool {
        let code = &request.code;
        let Some(first) = self.parts.first() else {
            return false;
        };
        self.parts.len() <= code.len()
            && !self.text.is_empty()
            && self.text.len() <= MAX_KEYS * 16
            && !self.text.chars().any(char::is_control)
            && first.start == request.position.unwrap_or(0)
            && self.parts.iter().all(|part| part.valid(code))
            && self
                .parts
                .windows(2)
                .all(|pair| after_separator(code, pair[0].end) == pair[1].start)
            && (request.position.is_some()
                || self.parts.last().is_some_and(|part| part.end == code.len()))
    }
}

pub(crate) struct Decoder {
    shapes: Lexicon,
    cangjie_codes: Spellings,
    quick_codes: Spellings,
    jyutping: Lexicon,
    jyutping_codes: Spellings,
    terms: Vec<Term>,
    ids: std::collections::HashMap<std::sync::Arc<str>, usize>,
    model: Option<Bigram>,
}

impl Decoder {
    pub(crate) fn open(
        root: &Path,
        dictionary: &Dictionary,
        fuzzy: &Fuzzy,
        ranking: &Ranking,
    ) -> Result<Self, String> {
        let protected = if project_files::installed(root) {
            root.join("templates")
        } else {
            root.join("assets/templates")
        };
        let directory = protected.join("smart");
        let words =
            project_files::read_text_bounded(&directory.join("words.tsv"), public_data::MAX_BYTES)
                .map_err(|error| format!("無法讀取組句詞表（{error}）"))?;
        let model =
            project_files::read_bounded(&directory.join("hk-bigram.bin"), public_data::MAX_BYTES)
                .ok()
                .and_then(|data| Bigram::parse(data).ok());
        Self::build(&words, model, dictionary, fuzzy, ranking)
    }

    pub(crate) fn decode(
        &self,
        mode: InputMode,
        request: &Request,
        use_fuzzy: bool,
        limit: bool,
        converter: Option<&Converter>,
        deadline: Instant,
    ) -> Vec<Candidate> {
        let scoring = self.model.as_ref().map(|data| Mixed {
            data,
            weight: if mode == InputMode::Jyutping {
                0.5
            } else {
                0.25
            },
        });
        self.decode_with(
            mode,
            request,
            use_fuzzy,
            limit,
            converter,
            deadline,
            scoring.as_ref().map(|model| model as &dyn LanguageModel),
        )
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::time::Duration;

    const ROOT: &str = env!("CARGO_MANIFEST_DIR");

    pub(crate) fn decoder() -> &'static Decoder {
        static DECODER: std::sync::OnceLock<Decoder> = std::sync::OnceLock::new();
        DECODER.get_or_init(|| {
            let root = Path::new(ROOT);
            let dictionary =
                Dictionary::load(&root.join("assets/templates/cangjie3.dict.yaml"), None)
                    .unwrap_or_else(|_| panic!("缺少公用倉頡資料"));
            let ranking = Ranking::parse(public_data::INITIAL_RANKING).unwrap();
            Decoder::open(root, &dictionary, &Fuzzy::standard(), &ranking).unwrap()
        })
    }

    fn lookup(mode: InputMode, code: &str, fuzzy: bool) -> Vec<Candidate> {
        decoder().decode(
            mode,
            &Request {
                code: code.into(),
                locked: Vec::new(),
                position: None,
                include_base: false,
            },
            fuzzy,
            false,
            None,
            Instant::now() + Duration::from_secs(2),
        )
    }

    #[test]
    fn public_data_decodes_quick_and_mixed_jyutping() {
        for (mode, code, expected) in [
            (InputMode::Quick, "ofvd", "你好"),
            (InputMode::Quick, "a'b", "日月"),
            (InputMode::Quick, "ofv", "你好"),
            (InputMode::Jyutping, "sikfaan", "食飯"),
            (InputMode::Jyutping, "ghfc", "恭喜發財"),
            (InputMode::Jyutping, "gungheifc", "恭喜發財"),
            (InputMode::Jyutping, "neixxhoux", "你好"),
            (InputMode::Jyutping, "neixx'houx", "你好"),
        ] {
            let result = lookup(mode, code, false);
            let count = if code == "ofv" { MAX_RESULTS } else { 9 };
            let top: Vec<_> = result
                .iter()
                .take(count)
                .map(|item| item.text.as_str())
                .collect();
            assert!(top.contains(&expected), "{mode:?} {code}: {top:?}");
        }
    }

    #[test]
    fn complete_single_codes_and_explicit_tones_remain_authoritative() {
        for (mode, code) in [
            (InputMode::Quick, "ab"),
            (InputMode::Jyutping, "sik"),
            (InputMode::Jyutping, "ng"),
        ] {
            assert!(lookup(mode, code, false).is_empty(), "{mode:?} {code}");
        }
        assert!(!lookup(InputMode::Jyutping, "neivhoux", false)
            .iter()
            .any(|candidate| candidate.text == "你好"));
        assert!(lookup(InputMode::Jyutping, "leixxhoux", true)
            .iter()
            .any(|candidate| candidate.text == "你好"));
        assert!(!lookup(InputMode::Jyutping, "leixxhoux", false)
            .iter()
            .any(|candidate| candidate.text == "你好"));
    }

    #[test]
    fn pretrained_bigram_preserves_context_evidence() {
        let model = decoder().model.as_ref().expect("缺少已驗證的預訓練模型");
        let left = model.word_id("返").unwrap();
        let work = model.word_id("工").unwrap();
        let credit = model.word_id("功").unwrap();
        assert!(model.evidence(left, work).unwrap() > 0.5);
        assert_eq!(model.evidence(left, credit), None);
        assert!(Bigram::parse(b"OXNGRAM1".to_vec()).is_err());
    }

    #[test]
    fn a_long_valid_code_can_reach_the_end_despite_ambiguous_segments() {
        let code = "ofvd".repeat(18);
        let candidates = lookup(InputMode::Quick, &code, false);
        assert!(
            candidates.iter().any(|candidate| {
                candidate
                    .parts
                    .last()
                    .is_some_and(|part| part.end == code.len())
            }),
            "已輸入完整速成字碼的長句應有可提交項目"
        );
    }

    #[test]
    fn local_jyutping_does_not_leave_an_unattached_tone_key() {
        let request = Request {
            code: "sikqqfaanqq".into(),
            locked: Vec::new(),
            position: Some(0),
            include_base: false,
        };
        let result = decoder().decode(
            InputMode::Jyutping,
            &request,
            false,
            false,
            None,
            Instant::now() + Duration::from_secs(2),
        );
        assert!(result.iter().any(|candidate| candidate.text == "食"));
        assert!(!result.iter().any(|candidate| candidate.text == "刺"));
    }
}
