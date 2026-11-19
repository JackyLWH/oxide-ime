//! 資料目錄、初始範本及宿主快取。
use std::path::Path;
use std::sync::Arc;

use crate::diagnostics::{self, Level};
use crate::project_files::{self, FileStamp};

pub(crate) const CHARACTERS: &str = "t2s/TSCharacters.txt";
pub(crate) const PHRASES: &str = "t2s/TSPhrases.txt";
pub(crate) const S2T_PHRASES: &str = "s2t/s2t-phrase.min.json";
pub(crate) const S2T: [&str; 3] = ["s2t/custom.json", S2T_PHRASES, "s2t/s2t-char.min.json"];
pub(crate) const JYUTPING: &str = "jyut6ping3.chars.dict.csv.json";
pub(crate) const RANKING: &str = "common-rank.txt";
pub(crate) const CANGJIE: &str = "cangjie3.dict.yaml";
pub(crate) const CUSTOM: &str = "cangjie3_custom.dict.yaml";
pub(crate) const FUZZY: &str = "homophone.fuzzy.yaml";
pub(crate) const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) const INITIAL_CHARACTERS: &str =
    include_str!("../assets/templates/t2s/TSCharacters.txt");
pub(crate) const INITIAL_PHRASES: &str = include_str!("../assets/templates/t2s/TSPhrases.txt");
pub(crate) const INITIAL_JYUTPING: &str =
    include_str!("../assets/templates/jyut6ping3.chars.dict.csv.json");
pub(crate) const TEMPLATES: &[(&str, &[u8])] = &[
    (
        S2T[0],
        include_bytes!("../assets/templates/s2t/custom.json"),
    ),
    (
        S2T[1],
        include_bytes!("../assets/templates/s2t/s2t-phrase.min.json"),
    ),
    (
        S2T[2],
        include_bytes!("../assets/templates/s2t/s2t-char.min.json"),
    ),
    (CHARACTERS, INITIAL_CHARACTERS.as_bytes()),
    (PHRASES, INITIAL_PHRASES.as_bytes()),
    (
        CANGJIE,
        include_bytes!("../assets/templates/cangjie3.dict.yaml"),
    ),
    (
        CUSTOM,
        include_bytes!("../assets/templates/cangjie3_custom.dict.yaml"),
    ),
    (JYUTPING, INITIAL_JYUTPING.as_bytes()),
    (
        FUZZY,
        include_bytes!("../assets/templates/homophone.fuzzy.yaml"),
    ),
    (
        RANKING,
        include_bytes!("../assets/templates/common-rank.txt"),
    ),
];

pub(crate) fn current_directory() -> Option<&'static Path> {
    use std::path::PathBuf;
    use std::sync::OnceLock;
    static DIRECTORY_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIRECTORY_PATH
        .get_or_init(|| {
            let root = project_files::runtime_root()?;
            Some(project_files::user_data(root).ok()?.join("dictionaries"))
        })
        .as_deref()
}

pub(crate) struct Cache<T, const N: usize = 1> {
    attempted: Option<[FileStamp; N]>,
    value: Option<Arc<T>>,
}

impl<T, const N: usize> Cache<T, N> {
    pub(crate) const fn empty() -> Self {
        Self {
            attempted: None,
            value: None,
        }
    }

    pub(crate) fn get(
        &mut self,
        paths: [&Path; N],
        dataset: &'static str,
        parse: impl FnOnce([&str; N]) -> Result<T, String>,
    ) -> Option<Arc<T>> {
        let mut versions = std::array::from_fn(|_| None);
        let mut stamps = || {
            for (version, path) in versions.iter_mut().zip(paths) {
                *version = Some(
                    FileStamp::read(path)
                        .ok()
                        .filter(|stamp| stamp.size <= MAX_BYTES)?,
                );
            }
            Some(versions.each_mut().map(|version| version.take().unwrap()))
        };
        if let Some(before) = stamps().filter(|stamp| self.attempted.as_ref() != Some(stamp)) {
            let sources = paths.map(std::fs::read_to_string);
            if sources.iter().all(Result::is_ok) && stamps().as_ref() == Some(&before) {
                self.attempted = Some(before);
                let result = parse(
                    sources
                        .each_ref()
                        .map(|value| value.as_ref().unwrap().as_str()),
                );
                diagnostics::event(
                    if result.is_ok() {
                        Level::Info
                    } else {
                        Level::Warning
                    },
                    "public_data",
                    dataset,
                    &[
                        ("valid", i64::from(result.is_ok())),
                        (
                            "keep_previous",
                            i64::from(result.is_err() && self.value.is_some()),
                        ),
                    ],
                );
                if let Ok(value) = result {
                    self.value = Some(Arc::new(value));
                }
            }
        }
        self.saved()
    }

    pub(crate) fn saved(&self) -> Option<Arc<T>> {
        self.value.clone()
    }
}
