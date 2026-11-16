//! 依原 RIME 的 OpenCC t2s 詞表，使用最長詞優先的繁轉簡。
use std::collections::HashMap;
use std::sync::OnceLock;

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
            Some((from, values.split_whitespace().next()?))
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

pub(crate) fn to_simplified(text: &str) -> String {
    let converter = converter();
    let mut out = String::with_capacity(text.len());
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        let ends = rest
            .char_indices()
            .take(converter.max_phrase_chars)
            .map(|(i, ch)| i + ch.len_utf8())
            .collect::<Vec<_>>();
        let phrase = ends.into_iter().rev().find_map(|end| {
            converter
                .phrases
                .get(&rest[..end])
                .map(|value| (end, *value))
        });
        if let Some((len, value)) = phrase {
            out.push_str(value);
            offset += len;
        } else {
            let len = rest.chars().next().unwrap().len_utf8();
            let character = &rest[..len];
            out.push_str(
                converter
                    .characters
                    .get(character)
                    .copied()
                    .unwrap_or(character),
            );
            offset += len;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::to_simplified;

    #[test]
    fn converts_characters_phrases_and_preserves_other_text() {
        assert_eq!(
            to_simplified("頭髮與發展、老態龍鍾 😀\n繁體"),
            "头发与发展、老态龙钟 😀\n繁体"
        );
    }
}
