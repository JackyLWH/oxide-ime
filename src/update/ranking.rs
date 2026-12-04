//! 按粵典及國家教育研究院的字頻重建常用字排名。
use super::{message, status, Failure, Update, Updated};
use crate::public_data;
use std::collections::HashMap;
use unicode_normalization::UnicodeNormalization;

const WORDS_HK: &str = "https://words.hk/faiman/analysis/charcount.json";
const CORPUS_112: &str = include_str!("../../assets/naer-112-charcount.csv");
const CUTOFF_PARTS_PER_MILLION: u128 = 3; // 0.0003%
const WORDS_HK_WEIGHT: u128 = 65;
const CORPUS_112_WEIGHT: u128 = 35;

type Counts = HashMap<char, u64>;

fn one_han(value: &str) -> Option<char> {
    let mut chars = value.nfc();
    let ch = chars.next()?;
    // Unicode 17.0 的 CJK Unified Ideograph 與 CJK Compatibility Ideograph 字名範圍。
    (chars.next().is_none()
        && matches!(ch as u32,
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFA6D | 0xFA70..=0xFAD9
            | 0x20000..=0x2A6DF | 0x2A700..=0x2B81D | 0x2B820..=0x2CEAD
            | 0x2CEB0..=0x2EBE0 | 0x2EBF0..=0x2EE5D | 0x2F800..=0x2FA1D
            | 0x30000..=0x3134A | 0x31350..=0x33479))
    .then_some(ch)
}

fn add_count(counts: &mut Counts, ch: char, count: u64) -> Result<(), String> {
    if count == 0 {
        return Err(format!("字頻須為正整數（{ch}）"));
    }
    let stored = counts.entry(ch).or_default();
    *stored = stored.checked_add(count).ok_or("字頻超出有效範圍")?;
    Ok(())
}

fn words_hk_counts(source: &str) -> Result<Counts, String> {
    let rows: HashMap<String, u64> = serde_json::from_str(source).map_err(message)?;
    let mut counts = Counts::new();
    for (name, count) in rows {
        if let Some(ch) = one_han(&name) {
            add_count(&mut counts, ch, count)?;
        }
    }
    Ok(counts)
}

fn corpus_112_counts(source: &str) -> Result<Counts, String> {
    let mut reader = csv::Reader::from_reader(source.as_bytes());
    if reader.headers().map_err(message)?.iter().ne(["字", "字頻"]) {
        return Err("112 年語料缺少字及字頻欄".into());
    }
    let mut counts = Counts::new();
    for row in reader.records() {
        let row = row.map_err(message)?;
        if let Some(ch) = one_han(&row[0]) {
            let count = row[1]
                .parse()
                .map_err(|_| format!("112 年語料字頻無效（{ch}）"))?;
            add_count(&mut counts, ch, count)?;
        }
    }
    Ok(counts)
}

fn keep_frequent(counts: &mut Counts) -> Result<u128, String> {
    let before = counts
        .values()
        .copied()
        .try_fold(0u64, u64::checked_add)
        .ok_or("字頻總和超出有效範圍")?;
    let minimum = (u128::from(before) * CUTOFF_PARTS_PER_MILLION).div_ceil(1_000_000);
    counts.retain(|_, count| u128::from(*count) >= minimum);
    let after = counts.values().sum::<u64>();
    if after == 0 {
        return Err("來源沒有通過門檻的漢字".into());
    }
    Ok(u128::from(after))
}

fn combine(mut hk: Counts, mut tw: Counts) -> Result<String, String> {
    let hk_total = keep_frequent(&mut hk)?;
    let tw_total = keep_frequent(&mut tw)?;
    // 兩個來源使用同一分母；比較整數分子可避免浮點誤差改變同分次序。
    hk_total
        .checked_mul(tw_total)
        .and_then(|denominator| denominator.checked_mul(WORDS_HK_WEIGHT + CORPUS_112_WEIGHT))
        .ok_or("字頻超出有效範圍")?;
    let mut scores: HashMap<_, _> = hk
        .into_iter()
        .map(|(ch, count)| (ch, u128::from(count) * WORDS_HK_WEIGHT * tw_total))
        .collect();
    for (ch, count) in tw {
        *scores.entry(ch).or_default() += u128::from(count) * CORPUS_112_WEIGHT * hk_total;
    }
    let mut ranked: Vec<_> = scores.into_iter().collect();
    ranked.sort_unstable_by(|(left, left_score), (right, right_score)| {
        right_score.cmp(left_score).then_with(|| left.cmp(right))
    });
    let mut result = String::with_capacity(ranked.len() * 4);
    for (ch, _) in ranked {
        result.push(ch);
        result.push('\n');
    }
    Ok(result)
}

pub(super) fn build(counts: &str) -> Result<String, String> {
    let hk = words_hk_counts(counts)?;
    let tw = corpus_112_counts(CORPUS_112)?;
    if hk.len() < 4_000 {
        return Err("粵典字頻資料不完整".into());
    }
    if tw.len() < 4_000 {
        return Err("112 年語料字頻資料不完整".into());
    }
    let contents = combine(hk, tw)?;
    crate::dictionary::Ranking::parse(&contents)?;
    Ok(contents)
}

pub(super) fn update(update: &Update<'_>) -> Result<Updated, Failure> {
    let count = update.source.get(WORDS_HK)?;
    let contents = build(&count)?;
    let changed = update.publish(&[(public_data::RANKING, contents.as_bytes())])?;
    Ok(status(
        changed,
        "粵典字頻 65%，國家教育研究院 112 年語料 35%",
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalizes_ideographs_and_excludes_non_ideographs() {
        assert_eq!(super::one_han("\u{fa08}"), Some('行'));
        assert_eq!(super::one_han("〇"), None);
        assert_eq!(super::one_han("一二"), None);
        assert_eq!(super::one_han("\u{33479}"), Some('\u{33479}'));
    }

    #[test]
    fn filters_each_source_inclusively_after_normalizing_and_aggregating() {
        let hk = super::words_hk_counts(
            r#"{"大":999991,"行":1,"行":2,"甲":2,"小":1,"乙":3,"〇":10000000,"甲乙":10000000}"#,
        )
        .unwrap();
        let tw = super::corpus_112_counts("字,字頻\n大,999994\n甲,3\n丁,3\n").unwrap();
        assert_eq!(super::combine(hk, tw).unwrap(), "大\n乙\n行\n丁\n甲\n");
        let mut fractional = [('大', 999994), ('甲', 3), ('乙', 4)].into();
        super::keep_frequent(&mut fractional).unwrap();
        assert!(!fractional.contains_key(&'甲'));
        assert!(fractional.contains_key(&'乙'));
    }

    #[test]
    fn uses_retained_totals_and_breaks_exact_weighted_ties_by_code_point() {
        let tw = [('中', 399987), ('乙', 13)];
        let hk = [('中', 399993), ('甲', 7)];
        assert_eq!(
            super::combine(hk.into(), tw.into()).unwrap(),
            "中\n乙\n甲\n"
        );
        let hk = [('中', 399992), ('甲', 7), ('另', 1)];
        assert_eq!(
            super::combine(hk.into(), tw.into()).unwrap(),
            "中\n甲\n乙\n"
        );
    }

    #[test]
    fn rejects_invalid_frequencies_and_unexpected_sheet_columns() {
        assert!(super::words_hk_counts(r#"{"一":-1}"#).is_err());
        assert!(super::corpus_112_counts("字,字頻\n一,0\n").is_err());
        assert!(super::corpus_112_counts("字,排序\n一,1\n").is_err());
        assert!(super::build(r#"{"一":1}"#).is_err());
    }
}
