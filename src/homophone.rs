//! 根據現用粵拼字音、模糊音及香港用字次序查詢同音字。
use fancy_regex::Regex;
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use yaml_rust2::YamlLoader;

use crate::public_data::{self, Cache, Jyutping};
use std::sync::Mutex;

const EMBEDDED_DICTIONARY: &str = include_str!("../data/homophone/jyut6ping3.chars.dict.yaml");
const EMBEDDED_READINGS: &str = include_str!("../data/homophone/pronunciation.tsv");
const EMBEDDED_ORDER: &str = include_str!("../data/homophone/native-order.tsv");
const EMBEDDED_RANKING: &str = include_str!("../data/homophone/common_chars.lua");

struct Reading {
    text: Arc<str>,
    reading: Arc<str>,
    rank: u8,
    order: usize,
    weight: f64,
}

pub(crate) struct Data {
    readings: HashMap<Arc<str>, Vec<Arc<Reading>>>,
    multisyllable: Vec<Arc<Reading>>,
    canonical: Vec<Arc<Reading>>,
    native_order: HashMap<String, Vec<Arc<Reading>>>,
}

fn embedded() -> Arc<Data> {
    static DATA: OnceLock<Arc<Data>> = OnceLock::new();
    DATA.get_or_init(|| {
        Arc::new(
            Data::from_sources(EMBEDDED_DICTIONARY, EMBEDDED_READINGS)
                .expect("內建粵拼讀音資料無效"),
        )
    })
    .clone()
}

pub(crate) fn current() -> Arc<Data> {
    static CACHE: Mutex<Cache<Data>> = Mutex::new(Cache::empty());
    public_data::current_directory()
        .and_then(|path| {
            CACHE.lock().unwrap_or_else(|error| error.into_inner()).get(
                &path.join(public_data::JYUTPING),
                |source| {
                    let data: Jyutping =
                        serde_json::from_str(source).map_err(|error| error.to_string())?;
                    Data::from_sources(&data.dictionary, &data.pronunciation)
                },
            )
        })
        .unwrap_or_else(embedded)
}

type Ranks = HashMap<char, usize>;

fn common_ranks() -> Arc<Ranks> {
    static DATA: OnceLock<Arc<Ranks>> = OnceLock::new();
    static CACHE: Mutex<Cache<Ranks>> = Mutex::new(Cache::empty());
    public_data::current_directory()
        .and_then(|path| {
            CACHE
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .get(&path.join(public_data::RANKING), parse_ranking)
        })
        .unwrap_or_else(|| {
            DATA.get_or_init(|| {
                Arc::new(
                    EMBEDDED_RANKING
                        .lines()
                        .filter_map(|line| {
                            line.trim()
                                .strip_prefix('"')?
                                .split_once('"')?
                                .0
                                .chars()
                                .next()
                        })
                        .enumerate()
                        .map(|(rank, ch)| (ch, rank))
                        .collect(),
                )
            })
            .clone()
        })
}

pub(crate) fn parse_ranking(source: &str) -> Result<Ranks, String> {
    let mut ranks = HashMap::new();
    for (rank, line) in source.lines().enumerate() {
        let mut chars = line.chars();
        let ch = chars.next().ok_or("排名有空白列")?;
        if chars.next().is_some() || ch.is_control() || ranks.insert(ch, rank).is_some() {
            return Err("排名有無效或重複的字".into());
        }
    }
    if ranks.len() < 4_000 {
        return Err("常用字排名不完整".into());
    }
    Ok(ranks)
}

fn common(ranks: &Ranks, text: &str) -> usize {
    let mut chars = text.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        ranks.get(&ch).copied().unwrap_or(usize::MAX)
    } else {
        usize::MAX
    }
}

pub(crate) fn valid_reading(code: &str) -> bool {
    code.split(' ').all(|part| {
        part.as_bytes().split_last().is_some_and(|(tone, stem)| {
            (b'1'..=b'6').contains(tone)
                && !stem.is_empty()
                && stem.iter().all(u8::is_ascii_lowercase)
        })
    })
}

impl Data {
    pub(crate) fn from_sources(dictionary: &str, pronunciation: &str) -> Result<Self, String> {
        let (header, body) = dictionary.split_once("\n...").ok_or("缺少粵拼字典表頭")?;
        let by_weight = header.lines().any(|line| line.trim() == "sort: by_weight");
        let mut rows: HashMap<&str, HashMap<&str, (usize, f64)>> = HashMap::new();
        let mut count = 0;
        for line in body
            .lines()
            .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        {
            let mut fields = line.split('\t');
            let (text, reading) = fields.next().zip(fields.next()).ok_or("粵拼字典缺少欄位")?;
            let weight: f64 = match fields.next().filter(|value| !value.is_empty()) {
                Some(token) => {
                    let parsed: f64 = token
                        .trim_end_matches('%')
                        .parse()
                        .map_err(|_| "粵拼權重無效")?;
                    if !parsed.is_finite() || parsed < 0.0 {
                        return Err("粵拼權重無效".into());
                    }
                    // 無預設詞頻時，百分比乘以零；直接權重照原值使用。
                    if by_weight && !token.ends_with('%') {
                        parsed
                    } else {
                        0.0
                    }
                }
                None => 0.0,
            };
            if text.chars().count() != 1
                || text.contains('\0')
                || !valid_reading(reading)
                || fields.next().is_some()
                || rows
                    .entry(text)
                    .or_default()
                    .insert(reading, (count, weight))
                    .is_some()
            {
                return Err("粵拼字典有無效或重複的讀音".into());
            }
            count += 1;
        }
        if count < 20_000 {
            return Err("粵拼字典不完整".into());
        }

        let mut readings: HashMap<Arc<str>, Vec<Arc<Reading>>> = HashMap::new();
        let mut multisyllable = Vec::new();
        let mut canonical = vec![None; count];
        for (order, line) in pronunciation.lines().enumerate() {
            let mut fields = line.split('\t');
            let (text, reading) = fields.next().zip(fields.next()).ok_or("讀音資料缺少欄位")?;
            let rank = fields
                .next()
                .and_then(|rank| rank.parse().ok())
                .filter(|rank| (1..=4).contains(rank))
                .ok_or("讀音分類無效")?;
            if fields.next().is_some() {
                return Err("讀音資料欄位無效".into());
            }
            let (index, weight) = rows
                .get_mut(text)
                .and_then(|values| values.remove(reading))
                .ok_or("粵拼字典與 CanCLID 讀音不相容")?;
            let entry = Arc::new(Reading {
                text: Arc::from(text),
                reading: Arc::from(reading),
                rank,
                order,
                weight,
            });
            readings
                .entry(entry.text.clone())
                .or_default()
                .push(entry.clone());
            if reading.contains(' ') {
                multisyllable.push(entry);
            } else {
                canonical[index] = Some(entry);
            }
        }
        if rows.values().any(|values| !values.is_empty()) {
            return Err("CanCLID 讀音不足以覆蓋粵拼字典".into());
        }
        for values in readings.values_mut() {
            values.sort_by_key(|entry| (entry.rank, entry.order));
        }

        let mut native_order: HashMap<String, Vec<Arc<Reading>>> = HashMap::new();
        if dictionary.lines().eq(EMBEDDED_DICTIONARY.lines()) {
            for line in EMBEDDED_ORDER.lines() {
                let mut fields = line.split('\t');
                let code = fields.next().expect("缺少無調查詢碼");
                let (text, reading) = fields.next().zip(fields.next()).expect("缺少本機讀音");
                if let Some(entry) = readings
                    .get(text)
                    .and_then(|values| values.iter().find(|entry| &*entry.reading == reading))
                {
                    native_order
                        .entry(code.to_owned())
                        .or_default()
                        .push(entry.clone());
                }
            }
        }
        Ok(Self {
            readings,
            multisyllable,
            canonical: canonical.into_iter().flatten().collect(),
            native_order,
        })
    }
}

fn strip_tone(reading: &str) -> String {
    reading
        .chars()
        .filter(|ch| !matches!(ch, '1'..='6'))
        .collect()
}

struct Rule {
    pattern: Regex,
    replacement: String,
}

pub(crate) struct Fuzzy {
    rules: Vec<Rule>,
    syllables: HashMap<Arc<str>, Vec<String>>,
    aliases: HashMap<String, Vec<Arc<Reading>>>,
    data: Arc<Data>,
    baseline: bool,
}

const DEFAULT: &str = r#"enabled: true
rules:
  - 'derive/^ng([aeiou])/$1/'
  - 'derive/^([aeiou])/ng$1/'
  - 'derive/^n(?!g)/l/'
  - 'derive/n(?=\d)/ng/'
  - 'derive/ng(?=\d)/n/'
  - 'derive/t(?=\d)/k/'
  - 'derive/k(?=\d)/t/'
"#;

impl Fuzzy {
    pub(crate) fn standard() -> Arc<Self> {
        static STANDARD: OnceLock<Arc<Fuzzy>> = OnceLock::new();
        STANDARD
            .get_or_init(|| Self::standard_for(embedded()))
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn from_config(source: &str) -> Result<Arc<Self>, String> {
        Self::for_data(source, embedded())
    }

    pub(crate) fn for_data(source: &str, data: Arc<Data>) -> Result<Arc<Self>, String> {
        Self::parse(source, data).map(Arc::new)
    }

    pub(crate) fn standard_for(data: Arc<Data>) -> Arc<Self> {
        Self::for_data(DEFAULT, data).expect("內建模糊音規則無效")
    }

    pub(crate) fn uses(&self, data: &Arc<Data>) -> bool {
        Arc::ptr_eq(&self.data, data)
    }

    fn parse(source: &str, data: Arc<Data>) -> Result<Self, String> {
        const MAX_RULES: usize = 64;
        if source.len() > 64 * 1024 {
            return Err("模糊音設定太長".into());
        }
        let docs = YamlLoader::load_from_str(source).map_err(|error| error.to_string())?;
        let [doc] = docs.as_slice() else {
            return Err("需要一份模糊音設定".into());
        };
        let enabled = doc["enabled"]
            .as_bool()
            .ok_or("enabled 需要 true 或 false")?;
        let definitions = doc["rules"].as_vec().ok_or("rules 需要規則清單")?;
        if definitions.len() > MAX_RULES {
            return Err("模糊音規則太多".into());
        }
        let mut rules = Vec::new();
        for definition in definitions {
            let value = definition.as_str().ok_or("模糊音規則需要字串")?;
            let mut fields = value.split('/');
            match (
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
                fields.next(),
            ) {
                (Some("derive"), Some(pattern), Some(replacement), Some(""), None)
                    if !pattern.is_empty() && pattern.len() <= 256 && replacement.len() <= 64 =>
                {
                    rules.push(Rule {
                        pattern: fancy_regex::RegexBuilder::new(pattern)
                            .backtrack_limit(10_000)
                            .build()
                            .map_err(|err| err.to_string())?,
                        replacement: replacement.to_owned(),
                    });
                }
                _ => return Err(format!("無效模糊音規則：{value}")),
            }
        }
        let baseline_defs = YamlLoader::load_from_str(DEFAULT).expect("內建模糊音設定無效");
        let baseline = enabled && doc["rules"] == baseline_defs[0]["rules"];
        if !enabled {
            rules.clear();
        }
        let mut syllables = HashMap::new();
        let mut aliases: HashMap<_, Vec<_>> = HashMap::new();
        // 反查與同音搜尋共用每個標準讀音的展開結果。
        for entry in &data.canonical {
            let reading = &entry.reading;
            let variants = match syllables.entry(reading.clone()) {
                Entry::Occupied(existing) => existing.into_mut(),
                Entry::Vacant(slot) => slot.insert(Self::derive_codes(&rules, reading)?),
            };
            for code in variants {
                aliases.entry(code.clone()).or_default().push(entry.clone());
            }
        }
        Ok(Self {
            data,
            rules,
            syllables,
            aliases,
            baseline,
        })
    }

    fn codes(&self, reading: &str) -> Cow<'_, [String]> {
        if let Some(variants) = self.syllables.get(reading) {
            Cow::Borrowed(variants)
        } else {
            Cow::Owned(Self::derive_codes(&self.rules, reading).unwrap_or_default())
        }
    }

    fn derive_codes(rules: &[Rule], reading: &str) -> Result<Vec<String>, String> {
        let mut variants = vec![reading.to_owned()];
        let mut seen = HashSet::from([reading.to_owned()]);
        for rule in rules {
            for index in 0..variants.len() {
                let value = &variants[index];
                let changed = rule
                    .pattern
                    .try_replacen(value, 0, rule.replacement.as_str())
                    .map_err(|error| error.to_string())?;
                if changed.len() <= 64
                    && changed
                        .bytes()
                        .all(|ch| ch.is_ascii_lowercase() || (b'1'..=b'6').contains(&ch))
                    && seen.insert(changed.to_string())
                {
                    if variants.len() >= 128 {
                        return Err("單一粵拼的模糊變體超過 128 個".into());
                    }
                    variants.push(changed.into_owned());
                }
            }
        }
        let mut seen = HashSet::new();
        Ok(variants
            .into_iter()
            .map(|value| strip_tone(&value))
            .filter(|value| !value.is_empty() && seen.insert(value.clone()))
            .collect())
    }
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

impl Data {
    fn group<'a>(
        &'a self,
        fuzzy: &'a Fuzzy,
        ranks: &Ranks,
        reading: &str,
        exact: bool,
    ) -> Vec<&'a str> {
        struct Ranked<'a> {
            text: &'a str,
            level: u8,
            common_rank: usize,
            weight: f64,
        }
        let mut entries: Vec<Ranked<'_>> = Vec::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let use_native = (exact || fuzzy.baseline) && !self.native_order.is_empty();
        let mut add = |entry: &'a Reading| {
            if exact && &*entry.reading != reading {
                return;
            }
            let text = &*entry.text;
            let level = if entry.rank <= 2 { 1 } else { entry.rank - 1 };
            let weight = if use_native { 0.0 } else { entry.weight };
            if let Some(&index) = seen.get(text) {
                entries[index].weight = entries[index].weight.max(weight);
                entries[index].level = entries[index].level.min(level);
            } else {
                seen.insert(text, entries.len());
                entries.push(Ranked {
                    text,
                    level,
                    common_rank: common(ranks, text),
                    weight,
                });
            }
        };
        if reading.contains(' ') {
            let query: Option<Vec<_>> =
                (!exact).then(|| reading.split(' ').map(|part| fuzzy.codes(part)).collect());
            for entry in &self.multisyllable {
                if query.as_ref().map_or(&*entry.reading == reading, |parts| {
                    multisyllable_matches(fuzzy, parts, &entry.reading)
                }) {
                    add(entry);
                }
            }
        } else {
            let codes = if exact {
                Cow::Owned(vec![strip_tone(reading)])
            } else {
                fuzzy.codes(reading)
            };
            for code in codes.iter() {
                let values = if use_native {
                    self.native_order.get(code)
                } else {
                    fuzzy.aliases.get(code)
                };
                if let Some(values) = values {
                    for entry in values {
                        add(entry);
                    }
                }
            }
        }
        // 同級、同排名及同權重時，保留原表次序。
        entries.sort_by(|a, b| {
            a.level
                .cmp(&b.level)
                .then_with(|| a.common_rank.cmp(&b.common_rank))
                .then_with(|| b.weight.total_cmp(&a.weight))
        });
        entries.into_iter().map(|entry| entry.text).collect()
    }
}

/// `tone_index` 為零時查普通同音；由一開始依來源字的讀音次序查完整音。
pub(crate) fn lookup(fuzzy: &Fuzzy, source: &str, tone_index: usize) -> Vec<(String, String)> {
    let data = &fuzzy.data;
    let readings = data.readings.get(source).map(Vec::as_slice).unwrap_or(&[]);
    if readings.is_empty() && tone_index == 0 {
        return vec![(source.to_owned(), "無拼音數據".to_owned())];
    }
    if tone_index > readings.len() {
        return vec![("「輸入錯誤」".to_owned(), String::new())];
    }
    let selected = if tone_index == 0 {
        readings
    } else {
        &readings[tone_index - 1..tone_index]
    };
    let label = selected
        .iter()
        .map(|entry| &*entry.reading)
        .collect::<Vec<_>>()
        .join(", ");
    let comment = format!(
        "\"{label}\"嘅{}同音字",
        if tone_index == 0 { "" } else { "完全" }
    );
    let mut result = vec![(source.to_owned(), comment)];
    let mut seen = HashSet::from([source]);
    let mut groups = HashSet::new();
    let ranks = common_ranks();
    for entry in selected {
        if !groups.insert(strip_tone(&entry.reading)) {
            continue;
        }
        for text in data.group(fuzzy, &ranks, &entry.reading, tone_index != 0) {
            if seen.insert(text) {
                result.push((text.to_owned(), String::new()));
            }
        }
    }
    result
}

/// 反查用字頻、權重和字典次序；同等字頻時優先標準拼法。
pub(crate) fn reverse(fuzzy: &Fuzzy, code: &str, exact: bool) -> Vec<(String, String)> {
    let mut stem = code;
    let mut tone = None;
    for (suffix, number) in [
        ("vv", b'4'),
        ("xx", b'5'),
        ("qq", b'6'),
        ("v", b'1'),
        ("x", b'2'),
        ("q", b'3'),
    ] {
        if let Some(value) = code.strip_suffix(suffix) {
            stem = value;
            tone = Some(number);
            break;
        }
    }
    let Some(entries) = fuzzy.aliases.get(stem) else {
        return Vec::new();
    };
    let ranks = common_ranks();
    let mut entries: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let (last, spelling) = entry.reading.as_bytes().split_last()?;
            let canonical = spelling == stem.as_bytes();
            if (exact && !canonical) || tone.is_some_and(|tone| tone != *last) {
                return None;
            }
            Some((entry, common(&ranks, &entry.text), canonical))
        })
        .collect();
    entries.sort_by(|(a, rank_a, canonical_a), (b, rank_b, canonical_b)| {
        rank_a
            .cmp(rank_b)
            .then_with(|| b.weight.total_cmp(&a.weight))
            .then_with(|| canonical_b.cmp(canonical_a))
    });
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|(entry, _, _)| seen.insert(&entry.text))
        .map(|(entry, _, _)| (entry.text.to_string(), String::new()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(source: &str, tone: usize) -> Vec<(String, String)> {
        super::lookup(&Fuzzy::standard(), source, tone)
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
        let reverse_contains = |fuzzy: &Fuzzy, code, exact, text| {
            reverse(fuzzy, code, exact)
                .iter()
                .any(|(value, _)| value == text)
        };
        assert_eq!(reverse(&ordinary, "ngo", false)[0].0, "我");
        assert!(reverse_contains(&ordinary, "ngoxx", true, "我"));
        assert!(!reverse_contains(&ordinary, "ngov", true, "我"));
        let custom = Fuzzy::from_config("enabled: true\nrules: ['derive/^ngo/xyz/']\n").unwrap();
        assert!(reverse_contains(&custom, "xyzxx", false, "我"));
        assert!(!reverse_contains(&custom, "xyzxx", true, "我"));
        assert!(super::lookup(&custom, "我", 0).len() > 1);
        let plain = Fuzzy::from_config("enabled: false\nrules: []\n").unwrap();
        assert!(!reverse_contains(&plain, "oxx", false, "我"));
    }

    #[test]
    fn lookup_keeps_source_tones_and_exact_candidates() {
        let normal = lookup("日", 0);
        assert_eq!(normal[0], ("日".into(), "\"jat6, mik6\"嘅同音字".into()));
        assert_eq!(normal[1].0, "一");
        let exact = lookup("日", 1);
        assert_eq!(exact[0], ("日".into(), "\"jat6\"嘅完全同音字".into()));
        assert!(!exact.iter().any(|candidate| candidate.0 == "一"));
        assert_eq!(lookup("日", 3)[0].0, "「輸入錯誤」");
        assert_eq!(lookup("測試無讀音", 0)[0].1, "無拼音數據");
    }

    #[test]
    fn candidates_match_isolated_rime_reference() {
        let mut case = None;
        let mut expected = Vec::new();
        let check = |case: Option<(&str, bool, bool)>, expected: &Vec<(String, String)>| {
            let Some((code, restricted, simplified)) = case else {
                return;
            };
            let (source, suffix) = code.split_once('z').unwrap();
            let source = match source {
                "a" => "日",
                "hqi" => "我",
                "mf" => "不",
                "onf" => "你",
                "ygrv" => "遠",
                "wirm" => "國",
                _ => panic!("未知參考碼：{source}"),
            };
            let mut seen = HashSet::new();
            let actual: Vec<_> = lookup(source, suffix.len())
                .into_iter()
                .filter(|(text, _)| {
                    !restricted
                        || text.chars().all(|ch| {
                            (ch as u32) <= 0xffff || (0x1f000..=0x1ffff).contains(&(ch as u32))
                        })
                })
                .flat_map(|(text, comment)| {
                    let forms = if simplified {
                        crate::simplify::current().candidate_forms(&text)
                    } else {
                        vec![text]
                    };
                    forms.into_iter().map(move |text| (text, comment.clone()))
                })
                .filter(|(text, _)| seen.insert(text.clone()))
                .collect();
            assert_eq!(&actual, expected, "參考碼 {code}");
        };
        for line in include_str!("../tests/fixtures/homophone-rime.tsv").lines() {
            if let Some(header) = line.strip_prefix("@\t") {
                check(case, &expected);
                expected.clear();
                let mut fields = header.split('\t');
                case = Some((
                    fields.next().unwrap(),
                    fields.next().unwrap() == "1",
                    fields.next().unwrap() == "1",
                ));
            } else {
                let (text, comment) = line.split_once('\t').unwrap();
                expected.push((text.to_owned(), comment.to_owned()));
            }
        }
        check(case, &expected);
    }

    #[test]
    fn multisyllable_readings_match_isolated_rime() {
        let mut case = None;
        let mut expected = Vec::new();
        let check = |case: Option<(&str, usize)>, expected: &Vec<(String, String)>| {
            if let Some((source, tone)) = case {
                assert_eq!(
                    &lookup(source, tone),
                    expected,
                    "來源 {source}，音序 {tone}"
                );
            }
        };
        for line in include_str!("../tests/fixtures/homophone-multisyllable-rime.tsv").lines() {
            if let Some(header) = line.strip_prefix("@\t") {
                check(case, &expected);
                expected.clear();
                let (source, tone) = header.split_once('\t').unwrap();
                case = Some((source, tone.parse().unwrap()));
            } else {
                let (text, comment) = line.split_once('\t').unwrap();
                expected.push((text.to_owned(), comment.to_owned()));
            }
        }
        check(case, &expected);
    }
}
