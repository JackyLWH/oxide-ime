//! 已驗證公用資料的磁碟格式及宿主快取。
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::diagnostics::{self, Level};
use crate::project_files::{self, FileStamp};

pub(crate) const OPENCC: &str = "opencc.json";
pub(crate) const JYUTPING: &str = "jyutping.json";
pub(crate) const RANKING: &str = "common-rank.txt";
pub(crate) const CANGJIE: &str = "cangjie3.dict.yaml";
pub(crate) const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) const INITIAL_CHARACTERS: &str = include_str!("../assets/public-data/TSCharacters.txt");
pub(crate) const INITIAL_PHRASES: &str = include_str!("../assets/public-data/TSPhrases.txt");
pub(crate) const INITIAL_JYUTPING: &str =
    include_str!("../assets/public-data/jyut6ping3.chars.dict.yaml");
pub(crate) const INITIAL_PRONUNCIATION: &str =
    include_str!("../assets/public-data/pronunciation.tsv");
pub(crate) const INITIAL_RANKING: &str = include_str!("../assets/public-data/common-rank.txt");

#[derive(Serialize, Deserialize)]
pub(crate) struct OpenCc {
    pub characters: String,
    pub phrases: String,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Jyutping {
    pub dictionary: String,
    pub pronunciation: String,
}

pub(crate) fn current_directory() -> Option<&'static Path> {
    use std::path::PathBuf;
    use std::sync::OnceLock;
    static DIRECTORY_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIRECTORY_PATH
        .get_or_init(|| {
            project_files::runtime_root().and_then(|root| project_files::user_data(root).ok())
        })
        .as_deref()
}

pub(crate) struct Cache<T> {
    attempted: Option<FileStamp>,
    value: Option<Arc<T>>,
}

impl<T> Cache<T> {
    pub(crate) const fn empty() -> Self {
        Self {
            attempted: None,
            value: None,
        }
    }

    pub(crate) fn get(
        &mut self,
        path: &Path,
        parse: impl FnOnce(&str) -> Result<T, String>,
    ) -> Option<Arc<T>> {
        if let Ok(stamp) = FileStamp::read(path) {
            if self.attempted.as_ref() != Some(&stamp) && stamp.size <= MAX_BYTES {
                if let Ok(source) = std::fs::read_to_string(path) {
                    if FileStamp::read(path).ok().as_ref() == Some(&stamp) {
                        self.attempted = Some(stamp);
                        let result = parse(&source);
                        let dataset = match path.file_name().and_then(|name| name.to_str()) {
                            Some(OPENCC) => "opencc",
                            Some(JYUTPING) => "jyutping",
                            Some(RANKING) => "ranking",
                            _ => "unknown",
                        };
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
            }
        }
        self.value.clone()
    }
}
