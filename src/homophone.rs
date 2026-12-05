//! 從單一粵拼 JSON 查讀音、同音字和反查候選。
mod fuzzy;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Bound::{Included, Unbounded};
use std::sync::{Arc, Mutex, OnceLock};

use serde::de::{self, MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::dictionary::{allowed_text, Ranking};
use crate::public_data::{self, Cache};
use crate::simplify::Converter;

pub(crate) use fuzzy::Fuzzy;

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub(crate) enum Status {
    #[serde(rename = "預設")]
    Default,
    #[serde(rename = "常用")]
    Common,
    #[serde(rename = "罕見")]
    Rare,
    #[serde(rename = "棄用")]
    Obsolete,
}

impl Status {
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        match label {
            "預設" => Some(Self::Default),
            "常用" => Some(Self::Common),
            "罕見" => Some(Self::Rare),
            "棄用" => Some(Self::Obsolete),
            _ => None,
        }
    }

    fn tier(self) -> u8 {
        match self {
            Self::Default | Self::Common => 1,
            Self::Rare => 2,
            Self::Obsolete => 3,
        }
    }
}

// JSON 物件嘅欄位次序就係同級候選嘅次序。
pub(crate) struct Ordered<T>(pub Vec<(String, T)>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Ordered<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Object<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Object<T> {
            type Value = Ordered<T>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("字庫 JSON 物件")
            }

            fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
                let mut rows = Vec::new();
                let mut keys = HashSet::new();
                while let Some((key, value)) = map.next_entry::<String, T>()? {
                    if !keys.insert(key.clone()) {
                        return Err(de::Error::custom("字庫 JSON 有重複欄位"));
                    }
                    rows.push((key, value));
                }
                Ok(Ordered(rows))
            }
        }
        deserializer.deserialize_map(Object(std::marker::PhantomData))
    }
}

impl<T: Serialize> Serialize for Ordered<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

struct Reading {
    text: Arc<str>,
    reading: Arc<str>,
    status: Status,
    order: usize,
}

pub(crate) struct JyutpingCandidate {
    pub text: Arc<str>,
    pub reading: Option<Arc<str>>,
}

impl Reading {
    fn stem(&self) -> &str {
        &self.reading[..self.reading.len() - 1]
    }
}

#[derive(Default)]
pub(crate) struct Data {
    readings: HashMap<Arc<str>, Vec<Arc<Reading>>>,
    multisyllable: Vec<Arc<Reading>>,
    canonical: Vec<Arc<Reading>>,
}

fn template() -> Arc<Data> {
    static DATA: OnceLock<Arc<Data>> = OnceLock::new();
    DATA.get_or_init(|| {
        Arc::new(
            public_data::load_template([public_data::JYUTPING], "jyutping", |[text]| {
                Data::from_public_json(text)
            })
            .unwrap_or_default(),
        )
    })
    .clone()
}

pub(crate) fn current() -> Arc<Data> {
    static CACHE: Mutex<Cache<Data>> = Mutex::new(Cache::empty());
    public_data::current_directory()
        .and_then(|path| {
            CACHE.lock().unwrap_or_else(|error| error.into_inner()).get(
                path,
                [public_data::JYUTPING],
                "jyutping",
                |[source]| Data::from_json(source),
            )
        })
        .unwrap_or_else(template)
}

pub(crate) fn valid_reading(code: &str) -> bool {
    code.split(' ').all(valid_syllable)
}

pub(crate) fn valid_syllable(code: &str) -> bool {
    code.as_bytes().split_last().is_some_and(|(tone, stem)| {
        (b'1'..=b'6').contains(tone) && !stem.is_empty() && stem.iter().all(u8::is_ascii_lowercase)
    })
}

impl Data {
    pub(crate) fn from_public_json(source: &str) -> Result<Self, String> {
        let data = Self::from_json(source)?;
        if data.readings.len() < 20_000 {
            return Err("粵拼字庫不完整".into());
        }
        Ok(data)
    }

    pub(crate) fn from_json(source: &str) -> Result<Self, String> {
        let Ordered(rows): Ordered<Ordered<Status>> =
            serde_json::from_str(source.trim_start_matches('\u{feff}'))
                .map_err(|error| error.to_string())?;
        let mut data = Self {
            readings: HashMap::with_capacity(rows.len()),
            multisyllable: Vec::new(),
            canonical: Vec::new(),
        };
        let mut order = 0;
        for (text, Ordered(values)) in rows {
            if text.chars().count() != 1 || text.chars().any(char::is_control) || values.is_empty()
            {
                return Err("粵拼字庫有無效字或空白讀音".into());
            }
            let text: Arc<str> = Arc::from(text);
            let mut entries = Vec::with_capacity(values.len());
            for (reading, status) in values {
                if !valid_reading(&reading) {
                    return Err(format!("粵拼字庫有無效讀音：{text} {reading}"));
                }
                let multisyllable = reading.contains(' ');
                let entry = Arc::new(Reading {
                    text: text.clone(),
                    reading: Arc::from(reading),
                    status,
                    order,
                });
                order += 1;
                entries.push(entry.clone());
                if multisyllable {
                    data.multisyllable.push(entry);
                } else {
                    data.canonical.push(entry);
                }
            }
            entries.sort_by_key(|entry| entry.status);
            data.readings.insert(text, entries);
        }
        if data.readings.is_empty() {
            return Err("粵拼字庫沒有字音".into());
        }
        Ok(data)
    }

    fn group<'a>(
        &'a self,
        fuzzy: &'a Fuzzy,
        reading: &str,
        use_fuzzy: bool,
        same_tone: bool,
        out: &mut Vec<&'a Reading>,
    ) {
        if reading.contains(' ') {
            let stem = strip_tone(reading);
            let parts: Vec<_> = reading.split(' ').map(|part| fuzzy.codes(part)).collect();
            out.extend(self.multisyllable.iter().map(Arc::as_ref).filter(|entry| {
                if same_tone {
                    entry.reading.as_ref() == reading
                } else if use_fuzzy {
                    multisyllable_matches(fuzzy, &parts, &entry.reading)
                } else {
                    strip_tone(&entry.reading) == stem
                }
            }));
            return;
        }
        let stem = &reading[..reading.len() - 1];
        let codes = if use_fuzzy {
            fuzzy.codes(reading)
        } else {
            Cow::Owned(vec![stem.to_owned()])
        };
        out.extend(
            codes
                .iter()
                .filter_map(|code| fuzzy.aliases.get(code))
                .flatten()
                .map(Arc::as_ref)
                .filter(|entry| {
                    if same_tone {
                        entry.reading.as_ref() == reading
                    } else {
                        use_fuzzy || entry.stem() == stem
                    }
                }),
        );
    }
}

fn strip_tone(reading: &str) -> String {
    reading
        .chars()
        .filter(|ch| !matches!(ch, '1'..='6'))
        .collect()
}

fn multisyllable_matches(fuzzy: &Fuzzy, left: &[Cow<'_, [String]>], right: &str) -> bool {
    let mut right = right.split(' ');
    left.iter().all(|expected| {
        right.next().is_some_and(|syllable| {
            let variants = fuzzy.codes(syllable);
            expected.iter().any(|value| variants.contains(value))
        })
    }) && right.next().is_none()
}

/// 音序為零時按來源音組查詢；其餘按來源字的讀音次序查同音同調。
pub(crate) fn lookup(
    fuzzy: &Fuzzy,
    source: &str,
    tone_index: usize,
    use_fuzzy: bool,
    ranking: &Ranking,
) -> Vec<(String, String)> {
    let data = &fuzzy.data;
    let readings = data.readings.get(source).map(Vec::as_slice).unwrap_or(&[]);
    if readings.is_empty() && tone_index == 0 {
        return vec![(source.to_owned(), "無拼音數據".to_owned())];
    }
    if tone_index > readings.len() {
        return vec![("「輸入錯誤」".to_owned(), String::new())];
    }
    let same_tone = tone_index != 0;
    let selected = if same_tone {
        &readings[tone_index - 1..tone_index]
    } else {
        readings
    };
    let label = selected
        .iter()
        .map(|entry| &*entry.reading)
        .collect::<Vec<_>>()
        .join(", ");
    let exact_label = if same_tone { "完全" } else { "" };
    let mut result = vec![(
        source.to_owned(),
        format!("\"{label}\" 嘅{exact_label}同音字"),
    )];
    let mut seen = HashSet::from([source]);
    let mut seen_stems = HashSet::new();
    for group in selected.chunk_by(|left, right| left.status.tier() == right.status.tier()) {
        let mut entries = Vec::new();
        for entry in group {
            if seen_stems.insert(strip_tone(&entry.reading)) {
                data.group(
                    fuzzy,
                    &entry.reading,
                    use_fuzzy && !same_tone,
                    same_tone,
                    &mut entries,
                );
            }
        }
        entries.sort_unstable_by_key(|entry| {
            (entry.status.tier(), ranking.rank(&entry.text), entry.order)
        });
        result.extend(
            entries
                .into_iter()
                .filter(|entry| seen.insert(entry.text.as_ref()))
                .map(|entry| (entry.text.to_string(), String::new())),
        );
    }
    result
}

pub(crate) fn reverse(
    fuzzy: &Fuzzy,
    code: &str,
    use_fuzzy: bool,
    ranking: &Ranking,
) -> Vec<(String, String)> {
    ranked_jyutping(fuzzy, code, use_fuzzy, ranking)
        .map(|(_, entry)| (entry.text.to_string(), String::new()))
        .collect()
}

fn typed_reading(code: &str) -> (&str, Option<u8>) {
    [
        ("vv", b'4'),
        ("xx", b'5'),
        ("qq", b'6'),
        ("v", b'1'),
        ("x", b'2'),
        ("q", b'3'),
    ]
    .into_iter()
    .find_map(|(suffix, tone)| code.strip_suffix(suffix).map(|stem| (stem, Some(tone))))
    .unwrap_or((code, None))
}

impl Fuzzy {
    pub(crate) fn is_full_code(&self, code: &str, use_fuzzy: bool) -> bool {
        let (stem, tone) = typed_reading(code);
        self.aliases.get(stem).is_some_and(|entries| {
            entries.iter().any(|entry| {
                (use_fuzzy || entry.stem() == stem)
                    && tone.is_none_or(|tone| entry.reading.as_bytes().last() == Some(&tone))
            })
        })
    }
}

fn ranked_jyutping<'a>(
    fuzzy: &'a Fuzzy,
    code: &str,
    use_fuzzy: bool,
    ranking: &Ranking,
) -> impl Iterator<Item = (bool, &'a Reading)> {
    let (stem, tone) = typed_reading(code);
    let mut entries = Vec::new();
    if !stem.is_empty() && stem.bytes().all(|byte| byte.is_ascii_lowercase()) {
        for (spelling, readings) in fuzzy
            .aliases
            .range::<str, _>((Included(stem), Unbounded))
            .take_while(|(spelling, _)| spelling.starts_with(stem))
        {
            for entry in readings {
                let last = entry.reading.as_bytes()[entry.reading.len() - 1];
                if (use_fuzzy || entry.stem() == spelling) && tone.is_none_or(|tone| tone == last) {
                    entries.push((
                        spelling != stem,
                        ranking.rank(&entry.text),
                        entry.order,
                        entry,
                    ));
                }
            }
        }
    }
    entries.sort_unstable_by_key(|&(prediction, rank, order, _)| (prediction, rank, order));
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter_map(move |(prediction, _, _, entry)| {
            seen.insert(entry.text.as_ref())
                .then_some((prediction, entry.as_ref()))
        })
}

pub(crate) fn jyutping_candidates(
    fuzzy: &Fuzzy,
    code: &str,
    use_fuzzy: bool,
    ranking: &Ranking,
    limit_chars: bool,
    converter: Option<&Converter>,
) -> (Vec<JyutpingCandidate>, usize) {
    let entries = ranked_jyutping(fuzzy, code, use_fuzzy, ranking)
        .filter(|(_, entry)| !limit_chars || allowed_text(&entry.text));
    let mut seen = HashSet::<Arc<str>>::new();
    let mut candidates = Vec::new();
    let mut exact = 0;
    for (prediction, entry) in entries {
        let matched = |text| JyutpingCandidate {
            text,
            reading: Some(entry.reading.clone()),
        };
        if let Some(converter) = converter {
            for text in converter.candidate_forms(&entry.text) {
                if !seen.contains(text.as_ref()) {
                    let text: Arc<str> = Arc::from(text.as_ref());
                    seen.insert(text.clone());
                    candidates.push(matched(text));
                }
            }
        } else {
            candidates.push(matched(entry.text.clone()));
        }
        if !prediction {
            exact = candidates.len();
        }
    }
    (candidates, exact)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(source: &str, tone: usize) -> Vec<(String, String)> {
        super::lookup(&Fuzzy::standard(), source, tone, true, &Ranking::default())
    }

    #[test]
    fn tone_and_fuzzy_aliases_follow_current_rules() {
        let fuzzy = Fuzzy::standard();
        assert_eq!(fuzzy.codes("ngo5").as_ref(), ["ngo", "o"]);
        assert_eq!(fuzzy.codes("nei5").as_ref(), ["nei", "lei"]);
        assert_eq!(fuzzy.codes("bat1").as_ref(), ["bat", "bak"]);
        let query = [fuzzy.codes("ngaa1"), fuzzy.codes("nei5")];
        assert!(multisyllable_matches(&fuzzy, &query, "aa6 lei1"));
        assert!(!multisyllable_matches(&fuzzy, &query[..1], "ngaa1 nei5"));
    }

    #[test]
    fn shared_replacement_and_exact_reverse() {
        let ordinary = Fuzzy::standard();
        let reverse_contains = |fuzzy: &Fuzzy, code, enabled, text| {
            reverse(fuzzy, code, enabled, &Ranking::default())
                .iter()
                .any(|(value, _)| value == text)
        };
        assert!(reverse_contains(&ordinary, "ngo", true, "我"));
        assert!(reverse_contains(&ordinary, "ngoxx", false, "我"));
        assert!(!reverse_contains(&ordinary, "ngov", false, "我"));
        let custom = Fuzzy::from_config("rules: ['derive/^ngo/xyz/']\n").unwrap();
        assert!(reverse_contains(&custom, "xyzxx", true, "我"));
        assert!(!reverse_contains(&custom, "xyzxx", false, "我"));
        assert!(super::lookup(&custom, "我", 0, true, &Ranking::default()).len() > 1);
        let plain = Fuzzy::from_config("rules: []\n").unwrap();
        assert!(!reverse_contains(&plain, "oxx", true, "我"));
    }

    #[test]
    fn lookup_keeps_source_tones_and_exact_candidates() {
        let normal = lookup("日", 0);
        assert_eq!(
            normal[0],
            ("日".into(), "\"jat6, jat2, mik6\" 嘅同音字".into())
        );
        assert!(normal.iter().any(|candidate| candidate.0 == "一"));
        let exact = lookup("日", 1);
        assert_eq!(exact[0], ("日".into(), "\"jat6\" 嘅完全同音字".into()));
        assert!(!exact.iter().any(|candidate| candidate.0 == "一"));
        assert_eq!(lookup("日", 4)[0].0, "「輸入錯誤」");
        assert_eq!(lookup("測試無讀音", 0)[0].1, "無拼音數據");
    }

    #[test]
    fn homophones_follow_source_groups_and_skip_repeated_toneless_readings() {
        let data = Data::from_json(
            r#"{
            "叮":{"mei1":"常用","mit2":"棄用","myu3":"罕見","mei4":"預設"},
            "末":{"mit2":"常用"},
            "米":{"mei5":"棄用"},
            "彌":{"mib5":"常用"},
            "喵":{"myu3":"預設"},
            "美":{"mei4":"常用","myu3":"預設"},
            "未":{"mei1":"常用"}
        }"#,
        )
        .unwrap();
        let fuzzy = Fuzzy::for_data("rules: ['derive/^mei1$/mib1/']\n", Arc::new(data)).unwrap();
        let ranking = Ranking::parse("未\n美\n米\n末\n").unwrap();
        let results = super::lookup(&fuzzy, "叮", 0, true, &ranking);
        assert_eq!(
            results[0],
            ("叮".into(), "\"mei4, mei1, myu3, mit2\" 嘅同音字".into())
        );
        assert_eq!(
            results
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>(),
            ["叮", "未", "美", "米", "喵", "末"]
        );
        assert_eq!(
            super::lookup(&fuzzy, "叮", 1, true, &ranking)[0].1,
            "\"mei4\" 嘅完全同音字"
        );
        assert_eq!(
            super::lookup(&fuzzy, "叮", 2, true, &ranking)[0].1,
            "\"mei1\" 嘅完全同音字"
        );
    }

    #[test]
    fn jyutping_prefix_predictions_follow_complete_spellings() {
        let data = Data::from_json(
            r#"{"安":{"aa1":"常用"},"愛":{"aai3":"預設"},"押":{"aap3":"預設"},"呀":{"ngaa1":"棄用"}}"#,
        )
        .unwrap();
        let fuzzy = Fuzzy::standard_for(Arc::new(data));
        let ranking = Ranking::parse("押\n呀\n").unwrap();
        let results = reverse(&fuzzy, "aa", true, &ranking);
        assert_eq!(
            results
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>(),
            ["呀", "安", "押", "愛"]
        );
        let results = reverse(&fuzzy, "aa", false, &ranking);
        assert_eq!(
            results
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<Vec<_>>(),
            ["安", "押", "愛"]
        );
    }

    #[test]
    fn jyutping_tone_suffixes_select_one_of_six_tones() {
        let data = Data::from_json(
            r#"{
            "一":{"baa1":"預設"},"二":{"baa2":"預設"},"三":{"baa3":"預設"},
            "四":{"baa4":"預設"},"五":{"baa5":"預設"},"六":{"baa6":"預設"}
        }"#,
        )
        .unwrap();
        let fuzzy = Fuzzy::standard_for(Arc::new(data));
        for (code, text) in [
            ("baav", "一"),
            ("baax", "二"),
            ("baaq", "三"),
            ("baavv", "四"),
            ("baaxx", "五"),
            ("baaqq", "六"),
        ] {
            assert_eq!(
                reverse(&fuzzy, code, true, &Ranking::default()),
                [(text.into(), String::new())]
            );
        }
    }

    #[test]
    fn reverse_uses_json_order_and_homophones_use_tier_then_json_order() {
        let data = Data::from_json(
            r#"{
            "罕":{"ngo5":"罕見"},
            "先":{"o5":"常用"},
            "次":{"ngo5":"預設"},
            "字":{"ngo5":"棄用","o5":"預設"},
            "末":{"ngo5":"棄用"},
            "多":{"aa1 ji1":"預設"},
            "音":{"aa6 ji4":"常用"}
        }"#,
        )
        .unwrap();
        let fuzzy = Fuzzy::standard_for(Arc::new(data));
        let ranking = Ranking::default();
        let texts = |results: Vec<(String, String)>| {
            results
                .into_iter()
                .map(|(text, _)| text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            texts(reverse(&fuzzy, "ngoxx", true, &ranking)),
            ["罕", "先", "次", "字", "末"]
        );
        assert_eq!(
            texts(reverse(&fuzzy, "ngoxx", false, &ranking)),
            ["罕", "次", "字", "末"]
        );
        assert_eq!(
            texts(super::lookup(&fuzzy, "次", 0, true, &ranking)),
            ["次", "先", "字", "罕", "末"]
        );
        assert_eq!(
            texts(super::lookup(&fuzzy, "多", 0, true, &ranking)),
            ["多", "音"]
        );
        assert!(Data::from_json(r#"{"甲":{"gaap3":"常用","gaap3":"棄用"}}"#).is_err());
    }
}
