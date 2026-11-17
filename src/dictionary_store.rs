//! 各宿主程序按專案字典的檔案狀態重新載入，失敗時保留上一份有效字庫。
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use crate::engine::{Dictionary, DICTIONARY_FILES};
use crate::homophone::Fuzzy;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: SystemTime,
}

pub(crate) struct DictionaryStore {
    directory: PathBuf,
    include_custom: bool,
    attempted: Option<[Option<Stamp>; 2]>,
    current: Option<Arc<Dictionary>>,
    fuzzy_stamp: Option<Stamp>,
    fuzzy: Option<Arc<Fuzzy>>,
}

impl DictionaryStore {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self::with_custom(directory, true)
    }

    pub(crate) fn with_custom(directory: PathBuf, include_custom: bool) -> Self {
        Self {
            directory,
            include_custom,
            attempted: None,
            current: None,
            fuzzy_stamp: None,
            fuzzy: None,
        }
    }

    fn stamp(path: &Path) -> Result<Stamp, String> {
        let metadata =
            std::fs::metadata(path).map_err(|error| format!("無法讀取字庫狀態：{error}"))?;
        let modified = metadata
            .modified()
            .map_err(|error| format!("無法讀取字庫更新時間：{error}"))?;
        Ok(Stamp {
            size: metadata.len(),
            modified,
        })
    }

    fn stamps(&self) -> Result<[Option<Stamp>; 2], String> {
        Ok([
            Some(Self::stamp(&self.directory.join(DICTIONARY_FILES[0]))?),
            if self.include_custom {
                Some(Self::stamp(&self.directory.join(DICTIONARY_FILES[1]))?)
            } else {
                None
            },
        ])
    }

    pub(crate) fn fuzzy(&mut self) -> Arc<Fuzzy> {
        let path = self.directory.join("homophone.fuzzy.yaml");
        let stamp = match Self::stamp(&path) {
            Ok(stamp) => stamp,
            Err(_) => return self.fuzzy.clone().unwrap_or_else(Fuzzy::standard),
        };
        if self.fuzzy_stamp.as_ref() != Some(&stamp) && stamp.size <= 64 * 1024 {
            if let Ok(source) = std::fs::read_to_string(&path) {
                if Self::stamp(&path).ok().as_ref() == Some(&stamp) {
                    self.fuzzy_stamp = Some(stamp);
                    if let Ok(fuzzy) = Fuzzy::from_config(&source) {
                        self.fuzzy = Some(fuzzy);
                    }
                }
            }
        }
        self.fuzzy.clone().unwrap_or_else(Fuzzy::standard)
    }

    pub(crate) fn refresh(&mut self) -> Result<Arc<Dictionary>, String> {
        let before = match self.stamps() {
            Ok(stamps) => stamps,
            Err(error) => return self.current.clone().ok_or(error),
        };
        if self.attempted.as_ref() == Some(&before) {
            if let Some(current) = &self.current {
                return Ok(current.clone());
            }
        }
        let loaded = if self.include_custom {
            Dictionary::load(&self.directory)
        } else {
            Dictionary::load_tables(&self.directory, false)
        };
        // 編輯器可能正在覆寫或替換檔案；不要發佈讀取期間改變的半成品。
        if self.stamps().ok().as_ref() != Some(&before) {
            return self
                .current
                .clone()
                .ok_or_else(|| "字庫正在更新，請再試一次".into());
        }
        self.attempted = Some(before);
        match loaded {
            Ok(dictionary) => {
                let dictionary = Arc::new(dictionary);
                self.current = Some(dictionary.clone());
                Ok(dictionary)
            }
            Err(error) => self.current.clone().ok_or(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Key, Session};

    #[test]
    fn saved_changes_reload_and_invalid_intermediate_files_keep_the_last_good_table() {
        let dir = crate::tests::fixture_dir("dictionary-reload");
        let base = dir.join(DICTIONARY_FILES[0]);
        let custom = dir.join(DICTIONARY_FILES[1]);
        std::fs::write(&base, "---\n...\n日\ta\n").unwrap();
        std::fs::write(&custom, "---\n...\n").unwrap();
        let mut store = DictionaryStore::new(dir.clone());
        let first = store.refresh().unwrap();
        assert!(Arc::ptr_eq(&first, &store.refresh().unwrap()));
        std::fs::write(&custom, "---\n...\n第二版\ta\n").unwrap();
        let second = store.refresh().unwrap();
        assert!(!Arc::ptr_eq(&first, &second));
        let mut session = Session::new(second.clone());
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        assert_eq!(session.candidates()[1].text, "第二版");
        std::fs::write(&custom, "---\n...\n格式無效\n").unwrap();
        assert!(Arc::ptr_eq(&second, &store.refresh().unwrap()));
        std::fs::write(&custom, "---\n...\n已修復的詞條\ta\n").unwrap();
        let fixed = store.refresh().unwrap();
        assert!(!Arc::ptr_eq(&second, &fixed));
        crate::tests::remove_fixture(&dir);
    }

    #[test]
    fn base_only_store_never_requires_or_reloads_custom_dictionary() {
        let dir = crate::tests::fixture_dir("dictionary-base-only");
        std::fs::write(dir.join(DICTIONARY_FILES[0]), "---\n...\n日\ta\n").unwrap();
        let mut store = DictionaryStore::with_custom(dir.clone(), false);
        let first = store.refresh().unwrap();
        let mut session = Session::new(first.clone());
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        assert_eq!(session.candidates()[0].text, "日");
        std::fs::write(dir.join(DICTIONARY_FILES[1]), "這不是有效字典").unwrap();
        assert!(Arc::ptr_eq(&first, &store.refresh().unwrap()));
        crate::tests::remove_fixture(&dir);
    }
}
