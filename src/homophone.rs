//! 根據現用粵拼字音、模糊音及香港用字次序查詢同音字。
use fancy_regex::Regex;
use std::borrow::Cow;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use yaml_rust2::YamlLoader;

#[derive(Clone, Copy)]
struct Reading {
    text: &'static str,
    reading: &'static str,
    rank: u8,
    order: usize,
}

struct Data {
    readings: HashMap<&'static str, Vec<Reading>>,
    ranks: HashMap<(&'static str, &'static str), u8>,
    multisyllable: Vec<Reading>,
    common_rank: HashMap<&'static str, usize>,
    canonical: Vec<(&'static str, &'static str)>,
    by_weight: bool,
    weights: HashMap<(&'static str, &'static str), f64>,
    native_order: HashMap<&'static str, Vec<(&'static str, &'static str)>>,
}

fn data() -> &'static Data {
    static DATA: OnceLock<Data> = OnceLock::new();
    DATA.get_or_init(|| {
        let mut readings: HashMap<&str, Vec<Reading>> = HashMap::new();
        let mut ranks = HashMap::new();
        let mut multisyllable = Vec::new();
        for (order, line) in include_str!("../data/homophone/pronunciation.tsv")
            .lines()
            .enumerate()
        {
            let mut fields = line.split('\t');
            let text = fields.next().expect("缺少同音字");
            let reading = fields.next().expect("缺少粵拼");
            let rank = fields
                .next()
                .and_then(|value| value.parse::<u8>().ok())
                .filter(|value| (1..=4).contains(value))
                .expect("粵拼分類無效");
            assert!(fields.next().is_none(), "粵拼資料欄位無效");
            let entry = Reading {
                text,
                reading,
                rank,
                order,
            };
            readings.entry(text).or_default().push(entry);
            ranks.insert((text, reading), rank);
            if reading.contains(' ') {
                multisyllable.push(entry);
            }
        }
        for values in readings.values_mut() {
            values.sort_by_key(|entry| (entry.rank, entry.order));
        }
        let common_rank = include_str!("../data/homophone/common_chars.lua")
            .lines()
            .filter_map(|line| {
                let value = line.trim().strip_prefix('"')?;
                Some(value.split_once('"')?.0)
            })
            .enumerate()
            .map(|(order, text)| (text, order))
            .collect();
        let mut native_order: HashMap<&str, Vec<(&str, &str)>> = HashMap::new();
        for line in include_str!("../data/homophone/native-order.tsv").lines() {
            let mut fields = line.split('\t');
            let code = fields.next().expect("缺少無調查詢碼");
            let text = fields.next().expect("缺少同音字");
            let reading = fields.next().expect("缺少完整讀音");
            assert!(fields.next().is_none(), "同音排序資料欄位無效");
            native_order.entry(code).or_default().push((text, reading));
        }
        let source = include_str!("../data/homophone/jyut6ping3.chars.dict.yaml");
        let (header, body) = source.split_once("\n...").expect("缺少粵拼表頭");
        let by_weight = header.lines().any(|line| line.trim() == "sort: by_weight");
        let mut weights = HashMap::new();
        let mut canonical = Vec::new();
        for line in body.lines() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let mut fields = line.split('\t');
            let Some((text, reading)) = fields.next().zip(fields.next()) else {
                continue;
            };
            // 現用字表沒有預設詞頻表。RIME 的百分比乘以預設詞頻，
            // 因此單獨的百分比權重為零；直接數值則按原值排序。
            let weight = fields
                .next()
                .and_then(|field| field.parse::<f64>().ok())
                .filter(|weight| weight.is_finite())
                .unwrap_or(0.0);
            if reading.len() > 1
                && reading.as_bytes()[reading.len() - 1].is_ascii_digit()
                && reading.as_bytes()[..reading.len() - 1]
                    .iter()
                    .all(u8::is_ascii_lowercase)
                && !weights.contains_key(&(text, reading))
            {
                weights.insert((text, reading), weight);
                canonical.push((text, reading));
            }
        }
        Data {
            readings,
            ranks,
            multisyllable,
            common_rank,
            canonical,
            by_weight,
            weights,
            native_order,
        }
    })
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
    syllables: HashMap<&'static str, Vec<String>>,
    aliases: HashMap<String, Vec<(&'static str, &'static str)>>,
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
            .get_or_init(|| Arc::new(Self::parse(DEFAULT).expect("內建模糊音規則無效")))
            .clone()
    }

    pub(crate) fn from_config(source: &str) -> Result<Arc<Self>, String> {
        if source == DEFAULT {
            Ok(Self::standard())
        } else {
            Self::parse(source).map(Arc::new)
        }
    }

    fn parse(source: &str) -> Result<Self, String> {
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
        for &(text, reading) in &data().canonical {
            let variants = match syllables.entry(reading) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(Self::derive_codes(&rules, reading)?),
            };
            for code in variants {
                aliases
                    .entry(code.clone())
                    .or_default()
                    .push((text, reading));
            }
        }
        Ok(Self {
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
    fn group(&self, fuzzy: &Fuzzy, reading: &str, exact: bool) -> Vec<&'static str> {
        struct Ranked {
            text: &'static str,
            level: u8,
            weight: f64,
        }
        let mut entries: Vec<Ranked> = Vec::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let use_weight = !fuzzy.baseline && !exact;
        let mut add = |text: &'static str, canonical: &'static str| {
            if exact && canonical != reading {
                return;
            }
            let rank = self.ranks.get(&(text, canonical)).copied().unwrap_or(4);
            let level = if rank <= 2 { 1 } else { rank - 1 };
            let weight = if use_weight {
                self.weight(text, canonical)
            } else {
                0.0
            };
            if let Some(&index) = seen.get(text) {
                entries[index].weight = entries[index].weight.max(weight);
                entries[index].level = entries[index].level.min(level);
            } else {
                seen.insert(text, entries.len());
                entries.push(Ranked {
                    text,
                    level,
                    weight,
                });
            }
        };
        if reading.contains(' ') {
            let query: Option<Vec<_>> =
                (!exact).then(|| reading.split(' ').map(|part| fuzzy.codes(part)).collect());
            for entry in &self.multisyllable {
                if query.as_ref().map_or(entry.reading == reading, |parts| {
                    multisyllable_matches(fuzzy, parts, entry.reading)
                }) {
                    add(entry.text, entry.reading);
                }
            }
        } else {
            let codes = if exact {
                Cow::Owned(vec![strip_tone(reading)])
            } else {
                fuzzy.codes(reading)
            };
            for code in codes.iter() {
                let values = if exact || fuzzy.baseline {
                    self.native_order.get(code.as_str())
                } else {
                    fuzzy.aliases.get(code)
                };
                if let Some(values) = values {
                    for &(text, canonical) in values {
                        add(text, canonical);
                    }
                }
            }
        }
        // 穩定排序保留相同級別、字頻與權重的原有次序。
        entries.sort_by(|a, b| {
            a.level
                .cmp(&b.level)
                .then_with(|| self.common(a.text).cmp(&self.common(b.text)))
                .then_with(|| b.weight.total_cmp(&a.weight))
        });
        entries.into_iter().map(|entry| entry.text).collect()
    }
    fn common(&self, text: &str) -> usize {
        self.common_rank.get(text).copied().unwrap_or(usize::MAX)
    }

    fn weight(&self, text: &str, reading: &str) -> f64 {
        if self.by_weight {
            self.weights.get(&(text, reading)).copied().unwrap_or(0.0)
        } else {
            0.0
        }
    }
}

/// `tone_index` 為零時查普通同音；由一開始依來源字的讀音次序查完整音。
pub(crate) fn lookup(fuzzy: &Fuzzy, source: &str, tone_index: usize) -> Vec<(String, String)> {
    let data = data();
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
        .map(|entry| entry.reading)
        .collect::<Vec<_>>()
        .join(", ");
    let comment = format!(
        "\"{label}\"嘅{}同音字",
        if tone_index == 0 { "" } else { "完全" }
    );
    let mut result = vec![(source.to_owned(), comment)];
    let mut seen = HashSet::from([source]);
    let mut groups = HashSet::new();
    for entry in selected {
        if !groups.insert(strip_tone(entry.reading)) {
            continue;
        }
        for text in data.group(fuzzy, entry.reading, tone_index != 0) {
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
    let data = data();
    let Some(entries) = fuzzy.aliases.get(stem) else {
        return Vec::new();
    };
    let canonical = |reading: &str| &reading.as_bytes()[..reading.len() - 1] == stem.as_bytes();
    let mut entries: Vec<_> = entries
        .iter()
        .copied()
        .filter(|&(_, reading)| {
            (!exact || canonical(reading))
                && tone.is_none_or(|tone| reading.as_bytes().last() == Some(&tone))
        })
        .collect();
    entries.sort_by(|(a, ar), (b, br)| {
        data.common(a)
            .cmp(&data.common(b))
            .then_with(|| data.weight(b, br).total_cmp(&data.weight(a, ar)))
            .then_with(|| canonical(br).cmp(&canonical(ar)))
    });
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|(text, _)| seen.insert(*text))
        .map(|(text, _)| (text.to_owned(), String::new()))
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
                        crate::simplify::candidate_forms(&text)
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
