//! 依原 RIME 的 OpenCC t2s 詞表，使用最長詞優先的繁轉簡。
use std::collections::HashMap;
use std::sync::OnceLock;

use crate::conversion::{longest_prefix, replace_prefixes};

struct Converter {
    characters: HashMap<&'static str, &'static str>,
    phrases: HashMap<&'static str, &'static str>,
    max_phrase_chars: usize,
}

fn parse(source: &'static str) -> HashMap<&'static str, &'static str> {
    source
        .lines()
        .filter_map(|line| {
            let (from, values) = line.split_once('\t')?;
            values.split_whitespace().next()?;
            Some((from, values))
        })
        .collect()
}

fn converter() -> &'static Converter {
    static CONVERTER: OnceLock<Converter> = OnceLock::new();
    CONVERTER.get_or_init(|| {
        let characters = parse(include_str!("../data/opencc/TSCharacters.txt"));
        let phrases = parse(include_str!("../data/opencc/TSPhrases.txt"));
        let max_phrase_chars = phrases.keys().map(|s| s.chars().count()).max().unwrap_or(0);
        Converter {
            characters,
            phrases,
            max_phrase_chars,
        }
    })
}

impl Converter {
    fn convert(&self, text: &str) -> String {
        replace_prefixes(text, |rest| {
            longest_prefix(rest, self.max_phrase_chars, |prefix| {
                self.phrases.get(prefix)?.split_whitespace().next()
            })
            .or_else(|| {
                let len = rest.chars().next()?.len_utf8();
                let value = self
                    .characters
                    .get(&rest[..len])?
                    .split_whitespace()
                    .next()?;
                Some((len, value))
            })
        })
    }
}

pub(crate) fn to_simplified(text: &str) -> String {
    converter().convert(text)
}

/// Rime 優先將完整候選當作一個詞查表，保留該詞的所有轉換形式。
pub(crate) fn candidate_forms(text: &str) -> Vec<String> {
    let converter = converter();
    if let Some(values) = converter
        .phrases
        .get(text)
        .or_else(|| converter.characters.get(text))
    {
        values.split_whitespace().map(str::to_owned).collect()
    } else {
        vec![converter.convert(text)]
    }
}

#[cfg(test)]
mod tests {
    use super::{to_simplified, Converter};
    use std::collections::HashMap;

    #[test]
    fn converts_characters_phrases_and_preserves_other_text() {
        assert_eq!(
            to_simplified("頭髮與發展、老態龍鍾 😀\n繁體"),
            "头发与发展、老态龙钟 😀\n繁体"
        );
        assert_eq!(super::candidate_forms("钁"), ["镢", "䦆"]);
    }

    #[test]
    fn longest_phrase_wins_at_unicode_boundaries() {
        let converter = Converter {
            characters: HashMap::from([("甲", "一"), ("乙", "二"), ("丙", "三")]),
            phrases: HashMap::from([("甲乙", "短"), ("甲乙丙", "長"), ("🙂甲", "笑")]),
            max_phrase_chars: 3,
        };
        assert_eq!(converter.convert("甲乙丙🙂甲甲乙甲"), "長笑短一");
        assert_eq!(converter.convert("未知😀"), "未知😀");
    }
}
