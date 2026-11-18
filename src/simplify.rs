//! 依原 RIME 的 OpenCC t2s 詞表，使用最長詞優先的繁轉簡。
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::conversion::{longest_prefix, replace_prefixes};
use crate::public_data::{self, Cache, OpenCc};

pub(crate) struct Converter {
    characters: HashMap<String, String>,
    phrases: HashMap<String, String>,
    max_phrase_chars: usize,
}

fn parse(source: &str, single: bool) -> Result<HashMap<String, String>, String> {
    let mut result = HashMap::new();
    for line in source.trim_start_matches('\u{feff}').lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let (from, values) = line.split_once('\t').ok_or("OpenCC 字詞表缺少欄位")?;
        let count = from.chars().count();
        if count == 0
            || count > 64
            || (single && count != 1)
            || from.chars().any(char::is_whitespace)
            || values.contains('\t')
            || values.split_whitespace().next().is_none()
            || line.contains('\0')
            || result.insert(from.to_owned(), values.to_owned()).is_some()
        {
            return Err("OpenCC 字詞表有無效或重複詞條".into());
        }
    }
    if result.len() < if single { 1000 } else { 100 } {
        return Err("OpenCC 字詞表不完整".into());
    }
    Ok(result)
}

pub(crate) fn current() -> Arc<Converter> {
    static EMBEDDED: OnceLock<Arc<Converter>> = OnceLock::new();
    static CACHE: Mutex<Cache<Converter>> = Mutex::new(Cache::empty());
    if let Some(path) = public_data::current_directory() {
        if let Some(value) = CACHE.lock().unwrap_or_else(|error| error.into_inner()).get(
            &path.join(public_data::OPENCC),
            |source| {
                let tables: OpenCc =
                    serde_json::from_str(source).map_err(|error| error.to_string())?;
                Converter::new(&tables.characters, &tables.phrases)
            },
        ) {
            return value;
        }
    }
    EMBEDDED
        .get_or_init(|| {
            Arc::new(
                Converter::new(
                    include_str!("../data/opencc/TSCharacters.txt"),
                    include_str!("../data/opencc/TSPhrases.txt"),
                )
                .expect("內建 OpenCC 字詞表無效"),
            )
        })
        .clone()
}

impl Converter {
    pub(crate) fn new(characters: &str, phrases: &str) -> Result<Self, String> {
        let characters = parse(characters, true)?;
        let phrases = parse(phrases, false)?;
        let max_phrase_chars = phrases.keys().map(|s| s.chars().count()).max().unwrap_or(0);
        Ok(Self {
            characters,
            phrases,
            max_phrase_chars,
        })
    }

    pub(crate) fn convert(&self, text: &str) -> String {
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
    /// Rime 優先將完整候選當作一個詞查表，保留該詞的所有轉換形式。
    pub(crate) fn candidate_forms(&self, text: &str) -> Vec<String> {
        if let Some(values) = self.phrases.get(text).or_else(|| self.characters.get(text)) {
            values.split_whitespace().map(str::to_owned).collect()
        } else {
            vec![self.convert(text)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{current, Converter};
    use std::collections::HashMap;

    #[test]
    fn converts_characters_phrases_and_preserves_other_text() {
        assert_eq!(
            current().convert("頭髮與發展、老態龍鍾 😀\n繁體"),
            "头发与发展、老态龙钟 😀\n繁体"
        );
        assert_eq!(current().candidate_forms("钁"), ["镢", "䦆"]);
    }

    #[test]
    fn longest_phrase_wins_at_unicode_boundaries() {
        let converter = Converter {
            characters: HashMap::from([
                ("甲".into(), "一".into()),
                ("乙".into(), "二".into()),
                ("丙".into(), "三".into()),
            ]),
            phrases: HashMap::from([
                ("甲乙".into(), "短".into()),
                ("甲乙丙".into(), "長".into()),
                ("🙂甲".into(), "笑".into()),
            ]),
            max_phrase_chars: 3,
        };
        assert_eq!(converter.convert("甲乙丙🙂甲甲乙甲"), "長笑短一");
        assert_eq!(converter.convert("未知😀"), "未知😀");
    }
}
