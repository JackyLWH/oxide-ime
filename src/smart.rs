//! 倉頡、速成及粵拼共用的本機組句。TSF 以原碼及候選範圍保存未上屏狀態。
#[cfg(test)]
mod bench;
mod lexicon;
mod model;
mod search;
mod spelling;

use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::dictionary::{is_han_ideograph, Dictionary, InputMode, Ranking};
use crate::homophone::Fuzzy;
use crate::simplify::Converter;
use crate::{project_files, public_data};

pub(crate) use lexicon::word_length;
use lexicon::{Lexicon, Term};
pub(crate) use model::ContextScores;
use model::{CharModel, Scoring};
pub(crate) use spelling::valid_word_syllable;
use spelling::Spellings;

pub(crate) const MAX_RESULTS: usize = 27;
pub(crate) const CANGJIE_SINGLE_MAX: usize = 5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CandidateContext([char; 2]);

impl CandidateContext {
    pub(crate) const MAX_BYTES: usize = 8;

    pub(crate) fn is_empty(&self) -> bool {
        self.0[1] == '\0'
    }

    pub(crate) fn chars(self) -> impl Iterator<Item = char> {
        self.0.into_iter().filter(|&ch| ch != '\0')
    }

    pub(crate) fn record(&mut self, text: &str) {
        let mut trailing = text.chars().rev();
        let Some(last) = trailing.next().filter(|&ch| is_han_ideograph(ch)) else {
            *self = Self::default();
            return;
        };
        let previous =
            trailing
                .next()
                .map_or(self.0[1], |ch| if is_han_ideograph(ch) { ch } else { '\0' });
        self.0 = [previous, last];
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        let first = chars.next().filter(|&ch| is_han_ideograph(ch))?;
        match chars.next() {
            None => Some(Self(['\0', first])),
            Some(second) if is_han_ideograph(second) && chars.next().is_none() => {
                Some(Self([first, second]))
            }
            _ => None,
        }
    }

    fn valid(self) -> bool {
        (self.0[0] == '\0' && self.0[1] == '\0')
            || ((self.0[0] == '\0' || is_han_ideograph(self.0[0])) && is_han_ideograph(self.0[1]))
    }
}

pub(crate) fn words_path(root: &Path) -> Result<PathBuf, String> {
    Ok(project_files::user_data(root)?
        .join("dictionaries")
        .join(public_data::JYUTPING_WORDS))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Request {
    pub code: String,
    pub locked: Vec<Segment>,
    pub position: Option<usize>,
    pub include_base: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub include_readings: bool,
    #[serde(default, skip_serializing_if = "CandidateContext::is_empty")]
    pub context: CandidateContext,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recover_tail: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Segment {
    pub start: usize,
    pub end: usize,
    pub original: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reading: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Candidate {
    pub text: String,
    pub parts: Vec<Segment>,
    pub direct: bool,
    pub prediction: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SearchLimit {
    Time = 1,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum Decoded {
    Complete(Vec<Candidate>),
    Exhausted(SearchLimit),
    InvalidTail { prefix: Candidate },
}

impl Default for Decoded {
    fn default() -> Self {
        Self::Complete(Vec::new())
    }
}

impl Decoded {
    pub(crate) fn candidates(&self) -> &[Candidate] {
        match self {
            Self::Complete(candidates) => candidates,
            Self::Exhausted(_) | Self::InvalidTail { .. } => &[],
        }
    }
}

pub(crate) fn eligible(mode: InputMode, code: &str) -> bool {
    let minimum = match mode {
        InputMode::Quick => 3,
        InputMode::Cangjie | InputMode::Jyutping => 2,
        _ => return false,
    };
    code.len() >= minimum
        && code
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'\'')
        && !code.starts_with('\'')
}

pub(crate) fn after_separator(code: &str, end: usize) -> usize {
    end + code.as_bytes()[end..]
        .iter()
        .take_while(|&&byte| byte == b'\'')
        .count()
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
            && self.reading.as_ref().is_none_or(|reading| {
                reading.split(' ').count() == self.original.chars().count()
                    && reading.split(' ').all(valid_word_syllable)
            })
    }
}

impl Request {
    pub(crate) fn valid(&self, mode: InputMode) -> bool {
        eligible(mode, &self.code)
            && self.context.valid()
            && (!self.recover_tail || (self.position.is_none() && self.locked.is_empty()))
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

    fn next_lock(&self, position: usize) -> Option<&Segment> {
        // 已驗證嘅鎖定片段按碼位排列，互不重疊。
        let index = self.locked.partition_point(|part| part.end <= position);
        self.locked.get(index)
    }
}

impl Candidate {
    pub(crate) fn valid(&self, request: &Request) -> bool {
        self.valid_path(request)
            && (request.position.is_some()
                || self
                    .parts
                    .last()
                    .is_some_and(|part| part.end == request.code.len()))
    }

    pub(crate) fn valid_prefix(&self, request: &Request) -> bool {
        request.recover_tail
            && !self.prediction
            && self.valid_path(request)
            && self
                .parts
                .last()
                .is_some_and(|part| part.end < request.code.len())
    }

    fn valid_path(&self, request: &Request) -> bool {
        let code = &request.code;
        let Some(first) = self.parts.first() else {
            return false;
        };
        self.parts.len() <= code.len()
            && !self.text.is_empty()
            && self.text.len() <= code.len().saturating_mul(16)
            && !self.text.chars().any(char::is_control)
            && first.start == request.position.unwrap_or(0)
            && self.parts.iter().all(|part| part.valid(code))
            && self
                .parts
                .windows(2)
                .all(|pair| after_separator(code, pair[0].end) == pair[1].start)
    }
}

pub(crate) struct Decoder {
    shapes: Lexicon,
    cangjie_codes: Spellings,
    quick_codes: Spellings,
    jyutping: Lexicon,
    jyutping_codes: Spellings,
    jyutping_readings: Vec<String>,
    terms: Vec<Term>,
    ids: std::collections::HashMap<std::sync::Arc<str>, usize>,
    model: Option<CharModel>,
}

impl Decoder {
    pub(crate) fn open(
        root: &Path,
        dictionary: &Dictionary,
        fuzzy: &Fuzzy,
        ranking: &Ranking,
    ) -> Result<Self, String> {
        let path = words_path(root)?;
        let directory = path.parent().ok_or("無法定位組句詞表目錄")?;
        let guard = crate::update::publication_reader(directory)?;
        let before = project_files::FileStamp::read(&path).map_err(|error| error.to_string())?;
        let words = project_files::read_text_bounded(&path, public_data::MAX_BYTES)
            .map_err(|error| format!("無法讀取組句詞表（{error}）"))?;
        let guard = match guard {
            Some(guard) => Some(guard),
            None => crate::update::publication_reader(directory)?,
        };
        if project_files::FileStamp::read(&path).ok().as_ref() != Some(&before) {
            return Err("讀取期間組句詞表已更改".into());
        }
        drop(guard);
        let model = CharModel::load(root);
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
    ) -> Decoded {
        self.decode_with(
            mode,
            request,
            use_fuzzy,
            limit,
            converter,
            deadline,
            self.scoring(mode),
        )
    }

    fn scoring(&self, mode: InputMode) -> Option<Scoring<'_>> {
        // 倉頡優先保留首兩項命中率，速成與粵拼使用驗證集的整句首選分數。
        let (language_weight, prior_weight) = match mode {
            InputMode::Cangjie => (0.25, 1.0),
            InputMode::Quick => (0.75, 0.6),
            InputMode::Jyutping => (0.9, 0.3),
            InputMode::Stroke => return None,
        };
        Some(Scoring {
            data: self.model.as_ref()?,
            language_weight,
            prior_weight,
        })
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
            let ranking =
                Ranking::parse(&public_data::test_template(public_data::RANKING)).unwrap();
            Decoder::open(root, &dictionary, &Fuzzy::standard(), &ranking).unwrap()
        })
    }

    fn lookup(mode: InputMode, code: &str, fuzzy: bool) -> Vec<Candidate> {
        let Decoded::Complete(candidates) = decoder().decode(
            mode,
            &Request {
                code: code.into(),
                locked: Vec::new(),
                position: None,
                include_base: false,
                include_readings: false,
                ..Request::default()
            },
            fuzzy,
            false,
            None,
            Instant::now() + Duration::from_secs(2),
        ) else {
            panic!("測試輸入超出搜尋預算：{mode:?} {code}");
        };
        candidates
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
    fn jyutping_words_retain_the_syllables_of_the_winning_path() {
        for (code, fuzzy, text, readings) in [
            ("nganvv'hongvv", false, "銀行", &["ngan4", "hong4"][..]),
            ("haangvv'louqq", false, "行路", &["haang4", "lou6"][..]),
            ("anvv'hongvv", true, "銀行", &["ngan4", "hong4"][..]),
            (
                "ghfc",
                false,
                "恭喜發財",
                &["gung1", "hei2", "faat3", "coi4"][..],
            ),
        ] {
            let request: Request = serde_json::from_value(serde_json::json!({
                "code": code, "locked": [], "position": null, "include_base": false, "include_readings": true,
            }))
            .unwrap();
            let result = decoder().decode(
                InputMode::Jyutping,
                &request,
                fuzzy,
                false,
                None,
                Instant::now() + Duration::from_secs(2),
            );
            let hit = result
                .candidates()
                .iter()
                .find(|item| item.text == text)
                .unwrap_or_else(|| panic!("{code} 缺少 {text}"));
            let parts = serde_json::to_value(&hit.parts).unwrap();
            let actual: Vec<_> = parts
                .as_array()
                .unwrap()
                .iter()
                .map(|part| part["reading"].as_str())
                .collect();
            assert_eq!(
                actual,
                readings.iter().copied().map(Some).collect::<Vec<_>>(),
                "{text} {code}"
            );
        }
    }

    #[test]
    fn separated_jyutping_locks_keep_their_readings() {
        let request = Request {
            code: "nganvv'hongvv'sinq'wuixx".into(),
            locked: vec![
                Segment {
                    start: 0,
                    end: 13,
                    original: "銀行".into(),
                    reading: Some("ngan4 hong4".into()),
                },
                Segment {
                    start: 19,
                    end: 24,
                    original: "會".into(),
                    reading: Some("wui5".into()),
                },
            ],
            position: None,
            include_base: false,
            include_readings: true,
            ..Request::default()
        };
        let result = decoder().decode(
            InputMode::Jyutping,
            &request,
            false,
            false,
            None,
            Instant::now() + Duration::from_secs(2),
        );
        let first = result
            .candidates()
            .first()
            .expect("鎖定片段可與後續讀音組合");
        assert!(first.text.starts_with("銀行"));
        assert_eq!(first.parts[0].reading.as_deref(), Some("ngan4 hong4"));
        assert_eq!(first.parts[1].reading.as_deref(), Some("sin3"));
        assert_eq!(first.parts[2], request.locked[1]);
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
    fn packaged_model_prefers_a_common_cantonese_collocation() {
        let model = decoder()
            .scoring(InputMode::Jyutping)
            .expect("缺少打包模型");
        let (_, work) = model.word(model::BEGIN, &model.data.encode("返工"), 0.0);
        let (_, credit) = model.word(model::BEGIN, &model.data.encode("返功"), 0.0);
        assert!(work > credit);
    }

    #[test]
    fn quick_qgh_finishes_the_search_with_candidates() {
        assert!(!lookup(InputMode::Quick, "qgh", false).is_empty());
    }

    #[test]
    fn an_expired_deadline_reports_the_same_limit_for_each_smart_scheme() {
        for (mode, code) in [
            (InputMode::Cangjie, "onfvnd"),
            (InputMode::Quick, "ofvd"),
            (InputMode::Jyutping, "neixxhoux"),
        ] {
            let request = Request {
                code: code.into(),
                locked: Vec::new(),
                position: None,
                include_base: false,
                include_readings: false,
                ..Request::default()
            };
            let result = decoder().decode(mode, &request, false, false, None, Instant::now());
            assert!(
                matches!(result, Decoded::Exhausted(SearchLimit::Time)),
                "{mode:?}"
            );
        }
    }

    #[test]
    fn candidate_context_combines_only_the_last_two_consecutive_committed_ideographs() {
        let mut history = CandidateContext::default();
        for (text, expected) in [
            ("模", "模"),
            ("擬", "模擬"),
            ("器", "擬器"),
            ("。界", "界"),
            ("線", "界線"),
            (" ", ""),
            ("新", "新"),
            ("🧪", ""),
        ] {
            history.record(text);
            assert_eq!(history.chars().collect::<String>(), expected);
        }
    }

    #[test]
    fn a_separated_sentence_can_use_positions_beyond_a_single_byte() {
        let dictionary = Dictionary::parse([("fixture", "...\n日\ta\n月\tb\n")]).unwrap();
        let decoder = Decoder::build(
            r#"{"日月":{"jat6 jyut6":10}}"#,
            None,
            &dictionary,
            &Fuzzy::standard(),
            &Ranking::default(),
        )
        .unwrap();
        let code = vec!["a'b"; 66].join("'");
        let request = Request {
            code,
            locked: Vec::new(),
            position: None,
            include_base: false,
            include_readings: false,
            ..Request::default()
        };
        for mode in [InputMode::Cangjie, InputMode::Quick] {
            let result = decoder.decode(
                mode,
                &request,
                false,
                false,
                None,
                Instant::now() + Duration::from_secs(2),
            );
            assert_eq!(
                result.candidates().first().map(|item| &item.text),
                Some(&"日月".repeat(66)),
                "{mode:?}: {result:?}",
            );
        }
    }

    #[test]
    fn exact_combinations_can_outrank_whole_terms_in_all_schemes() {
        let dictionary =
            Dictionary::parse([("fixture", "...\n日\taaa\n月\tbbb\n逸\taaa\n越\tbbb\n")]).unwrap();
        let decoder = Decoder::build(
            r#"{"逸越":{"jat6 jyut6":0}}"#,
            None,
            &dictionary,
            &Fuzzy::standard(),
            &Ranking::parse("日\n月\n").unwrap(),
        )
        .unwrap();
        for (mode, code) in [
            (InputMode::Cangjie, "aaabbb"),
            (InputMode::Quick, "aabb"),
            (InputMode::Jyutping, "jatjyut"),
        ] {
            let request = Request {
                code: code.into(),
                ..Request::default()
            };
            let result = decoder.decode(
                mode,
                &request,
                false,
                false,
                None,
                Instant::now() + Duration::from_secs(2),
            );
            let candidates = result.candidates();
            assert_eq!(candidates[0].text, "日月", "{mode:?}");
            assert!(!candidates[0].direct);
            assert!(
                candidates.iter().any(|c| c.direct && c.text == "逸越"),
                "{mode:?}"
            );
            assert!(candidates
                .windows(2)
                .all(|pair| !pair[0].prediction || pair[1].prediction));
        }
    }

    #[test]
    fn jyutping_exact_dictionary_word_survives_abbreviated_search() {
        let decoder = decoder();
        for code in ["dnlm", "diuneiloumou"] {
            let request = Request {
                code: code.into(),
                include_readings: true,
                ..Request::default()
            };
            let result = decoder.decode(
                InputMode::Jyutping,
                &request,
                false,
                false,
                None,
                Instant::now() + Duration::from_secs(2),
            );
            assert_eq!(
                result
                    .candidates()
                    .first()
                    .map(|candidate| candidate.text.as_str()),
                Some("\u{5c4c}\u{4f60}\u{8001}\u{6bcd}"),
                "{code}"
            );
        }
    }

    #[test]
    fn local_jyutping_does_not_leave_an_unattached_tone_key() {
        let request = Request {
            code: "sikqqfaanqq".into(),
            locked: Vec::new(),
            position: Some(0),
            include_base: false,
            include_readings: false,
            ..Request::default()
        };
        let result = decoder().decode(
            InputMode::Jyutping,
            &request,
            false,
            false,
            None,
            Instant::now() + Duration::from_secs(2),
        );
        assert!(result
            .candidates()
            .iter()
            .any(|candidate| candidate.text == "食"));
        assert!(!result
            .candidates()
            .iter()
            .any(|candidate| candidate.text == "刺"));
    }
}
