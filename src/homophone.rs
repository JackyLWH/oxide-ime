//! 根據現用粵拼字音、模糊音及香港用字次序查詢同音字。
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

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
        Data {
            readings,
            ranks,
            multisyllable,
            common_rank,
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

fn replace_final(reading: &str, from: &str, to: &str) -> Option<String> {
    let tone = reading.as_bytes().last().copied()?;
    if !matches!(tone, b'1'..=b'6') {
        return None;
    }
    let stem = reading[..reading.len() - 1].strip_suffix(from)?;
    Some(format!("{stem}{to}{}", tone as char))
}

/// 與現用 schema 的 derive 規則順序相同，每條只處理當時已有的讀音一次。
fn query_codes(reading: &str) -> Vec<String> {
    let mut variants = vec![reading.to_owned()];
    let mut seen = HashSet::from([reading.to_owned()]);
    for rule in 0..7 {
        for index in 0..variants.len() {
            let value = &variants[index];
            let changed = match rule {
                0 => value
                    .strip_prefix("ng")
                    .filter(|rest| {
                        rest.as_bytes()
                            .first()
                            .is_some_and(|ch| b"aeiou".contains(ch))
                    })
                    .map(str::to_owned),
                1 => value
                    .as_bytes()
                    .first()
                    .filter(|ch| b"aeiou".contains(ch))
                    .map(|_| format!("ng{value}")),
                2 => value
                    .strip_prefix('n')
                    .filter(|rest| !rest.starts_with('g'))
                    .map(|rest| format!("l{rest}")),
                3 => replace_final(value, "n", "ng"),
                4 => replace_final(value, "ng", "n"),
                5 => replace_final(value, "t", "k"),
                6 => replace_final(value, "k", "t"),
                _ => unreachable!(),
            };
            if let Some(changed) = changed {
                if seen.insert(changed.clone()) {
                    variants.push(changed);
                }
            }
        }
    }
    let mut seen = HashSet::new();
    variants
        .into_iter()
        .map(|value| strip_tone(&value))
        .filter(|value| !value.is_empty() && seen.insert(value.clone()))
        .collect()
}

fn multisyllable_matches(left: &str, right: &str) -> bool {
    let mut left = left.split(' ');
    let mut right = right.split(' ');
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) => {
                let a = query_codes(a);
                let b = query_codes(b);
                if !a.iter().any(|value| b.contains(value)) {
                    return false;
                }
            }
            (None, None) => return true,
            _ => return false,
        }
    }
}

impl Data {
    fn group(&self, reading: &str, exact: bool) -> Vec<&'static str> {
        struct Ranked {
            text: &'static str,
            level: u8,
            order: usize,
        }
        let mut entries: Vec<Ranked> = Vec::new();
        let mut seen: HashMap<&str, usize> = HashMap::new();
        let mut order = 0;
        let mut add = |text: &'static str, canonical: &'static str| {
            if exact && canonical != reading {
                return;
            }
            order += 1;
            let rank = self.ranks.get(&(text, canonical)).copied().unwrap_or(4);
            let level = if rank <= 2 { 1 } else { rank - 1 };
            if let Some(&index) = seen.get(text) {
                entries[index].level = entries[index].level.min(level);
            } else {
                seen.insert(text, entries.len());
                entries.push(Ranked { text, level, order });
            }
        };
        if reading.contains(' ') {
            for entry in &self.multisyllable {
                if (exact && entry.reading == reading)
                    || (!exact && multisyllable_matches(reading, entry.reading))
                {
                    add(entry.text, entry.reading);
                }
            }
        } else {
            let codes = if exact {
                vec![strip_tone(reading)]
            } else {
                query_codes(reading)
            };
            for code in codes {
                if let Some(values) = self.native_order.get(code.as_str()) {
                    for &(text, canonical) in values {
                        add(text, canonical);
                    }
                }
            }
        }
        entries.sort_by_key(|entry| {
            (
                entry.level,
                self.common_rank
                    .get(entry.text)
                    .copied()
                    .unwrap_or(usize::MAX),
                entry.order,
            )
        });
        entries.into_iter().map(|entry| entry.text).collect()
    }
}

/// `tone_index` 為零時查普通同音；由一開始依來源字的讀音次序查完整音。
pub(crate) fn lookup(source: &str, tone_index: usize) -> Vec<(String, String)> {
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
    let mut seen = HashSet::from([source.to_owned()]);
    let mut groups = HashSet::new();
    for entry in selected {
        if !groups.insert(strip_tone(entry.reading)) {
            continue;
        }
        for text in data.group(entry.reading, tone_index != 0) {
            if seen.insert(text.to_owned()) {
                result.push((text.to_owned(), String::new()));
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_and_fuzzy_aliases_follow_current_rules() {
        assert_eq!(query_codes("ngo5"), ["ngo", "o"]);
        assert_eq!(query_codes("nei5"), ["nei", "lei"]);
        assert_eq!(query_codes("bat1"), ["bat", "bak"]);
        assert!(multisyllable_matches("ngaa1 nei5", "aa6 lei1"));
        assert!(!multisyllable_matches("ngaa1", "ngaa1 nei5"));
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
