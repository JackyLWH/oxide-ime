//! 各宿主程序按專案字典的檔案狀態重新載入，失敗時保留上一份有效字庫。
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use super::{Dictionary, DICTIONARY_FILES};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::homophone::Fuzzy;

use crate::project_files::{self, FileStamp};
use crate::public_data;

#[derive(PartialEq, Eq)]
struct Tables {
    base: (PathBuf, FileStamp),
    custom: Option<FileStamp>,
}

pub(crate) struct DictionaryStore {
    directory: PathBuf,
    baseline: PathBuf,
    published: Option<PathBuf>,
    attempted: Option<Tables>,
    current: Option<Arc<Dictionary>>,
    fuzzy_stamp: Option<FileStamp>,
    fuzzy: Option<Arc<Fuzzy>>,
    fuzzy_config: Option<String>,
}

impl DictionaryStore {
    #[cfg(test)]
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self::with_paths(directory.join(DICTIONARY_FILES[0]), directory, None)
    }

    pub(crate) fn for_root(root: &Path) -> Result<Self, String> {
        let directory = project_files::user_data(root)?;
        let baseline = root.join("data").join(DICTIONARY_FILES[0]);
        let published = project_files::installed(root)
            .then(|| root.join(public_data::DIRECTORY).join(public_data::CANGJIE));
        Ok(Self::with_paths(baseline, directory, published))
    }

    fn with_paths(baseline: PathBuf, directory: PathBuf, published: Option<PathBuf>) -> Self {
        Self {
            directory,
            baseline,
            published,
            attempted: None,
            current: None,
            fuzzy_stamp: None,
            fuzzy: None,
            fuzzy_config: None,
        }
    }

    fn stamps(&self, custom: &Path) -> Result<Tables, String> {
        let user_base = self.directory.join(DICTIONARY_FILES[0]);
        let override_base = self.published.as_ref().and_then(|published| {
            [&user_base, published].into_iter().find_map(|path| {
                FileStamp::read(path)
                    .ok()
                    .map(|stamp| (path.clone(), stamp))
            })
        });
        let base = match override_base {
            Some(base) => base,
            None => {
                let stamp = FileStamp::read(&self.baseline)
                    .map_err(|error| format!("無法讀取公用字庫：{error}"))?;
                (self.baseline.clone(), stamp)
            }
        };
        let custom = match FileStamp::read(custom) {
            Ok(stamp) => Some(stamp),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("無法讀取私人詞庫：{error}")),
        };
        Ok(Tables { base, custom })
    }

    pub(crate) fn fuzzy(&mut self) -> Arc<Fuzzy> {
        let path = self.directory.join("homophone.fuzzy.yaml");
        let data = crate::homophone::current();
        let stamp = FileStamp::read(&path)
            .ok()
            .filter(|stamp| stamp.size <= 64 * 1024);
        if self.fuzzy_stamp != stamp {
            let source = stamp
                .as_ref()
                .and_then(|_| std::fs::read_to_string(&path).ok());
            if let Some(source) = source {
                if FileStamp::read(&path).ok() == stamp {
                    self.fuzzy_stamp = stamp;
                    match Fuzzy::for_data(&source, data.clone()) {
                        Ok(fuzzy) => {
                            diagnostics::event(Level::Info, "dictionary", "fuzzy_loaded", &[]);
                            self.fuzzy_config = Some(source);
                            self.fuzzy = Some(fuzzy);
                        }
                        Err(_) => {
                            diagnostics::event(Level::Warning, "dictionary", "fuzzy_invalid", &[])
                        }
                    }
                }
            }
        }
        if let Some(value) = self.fuzzy.as_ref().filter(|value| value.uses(&data)) {
            return value.clone();
        }
        let fuzzy = self
            .fuzzy_config
            .as_ref()
            .and_then(|source| Fuzzy::for_data(source, data.clone()).ok())
            .unwrap_or_else(|| Fuzzy::standard_for(data));
        self.fuzzy = Some(fuzzy.clone());
        fuzzy
    }

    pub(crate) fn refresh(&mut self) -> Result<Arc<Dictionary>, String> {
        static FAILED_STAMP: WarningLimit = WarningLimit::new();
        let custom = self.directory.join(DICTIONARY_FILES[1]);
        let before = match self.stamps(&custom) {
            Ok(stamps) => stamps,
            Err(error) => {
                if FAILED_STAMP.ready() {
                    diagnostics::event(
                        Level::Warning,
                        "dictionary",
                        "metadata_error",
                        &[("keep_previous", i64::from(self.current.is_some()))],
                    );
                }
                return self.current.clone().ok_or(error);
            }
        };
        if self.attempted.as_ref() == Some(&before) {
            if let Some(current) = &self.current {
                return Ok(current.clone());
            }
        }
        let defaults = self.published.is_some();
        let custom_path = before.custom.as_ref().map(|_| custom.as_path());
        let started = Instant::now();
        let mut loaded = Dictionary::load(&before.base.0, custom_path, defaults);
        if loaded.is_err() && self.current.is_none() && defaults {
            // 首次啟動若外部檔案無效，仍可使用安裝時的公用字庫。
            diagnostics::event(Level::Warning, "dictionary", "use_bundled_table", &[]);
            loaded = Dictionary::load(&self.baseline, custom_path, defaults)
                .or_else(|_| Dictionary::load(&self.baseline, None, defaults));
        }
        // 編輯器可能正在覆寫或替換檔案；不要發佈讀取期間改變的半成品。
        if self.stamps(&custom).ok().as_ref() != Some(&before) {
            diagnostics::event(Level::Detail, "dictionary", "changed_during_read", &[]);
            return self
                .current
                .clone()
                .ok_or_else(|| "字庫正在更新，請再試一次".into());
        }
        let source = if before.base.0 == self.baseline {
            0
        } else if self.published.as_ref() == Some(&before.base.0) {
            1
        } else {
            2
        };
        let has_custom = before.custom.is_some();
        self.attempted = Some(before);
        match loaded {
            Ok(dictionary) => {
                diagnostics::event(
                    Level::Info,
                    "dictionary",
                    "loaded",
                    &[
                        ("base_source", source),
                        ("custom_available", i64::from(has_custom)),
                        ("entries", dictionary.entries.len() as i64),
                        ("elapsed_ms", diagnostics::millis(started.elapsed())),
                    ],
                );
                let dictionary = Arc::new(dictionary);
                self.current = Some(dictionary.clone());
                Ok(dictionary)
            }
            Err(error) => {
                if FAILED_STAMP.ready() {
                    diagnostics::event(
                        Level::Warning,
                        "dictionary",
                        "load_failed",
                        &[("keep_previous", i64::from(self.current.is_some()))],
                    );
                }
                self.current.clone().ok_or(error)
            }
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
    fn custom_dictionary_can_be_added_after_initial_load() {
        let dir = crate::tests::fixture_dir("dictionary-custom-optional");
        std::fs::write(dir.join(DICTIONARY_FILES[0]), "---\n...\n日\ta\n").unwrap();
        let mut store = DictionaryStore::new(dir.clone());
        let first = store.refresh().unwrap();
        let mut session = Session::new(first.clone());
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        assert_eq!(session.candidates()[0].text, "日");
        std::fs::write(dir.join(DICTIONARY_FILES[1]), "這不是有效字典").unwrap();
        assert!(Arc::ptr_eq(&first, &store.refresh().unwrap()));
        std::fs::write(dir.join(DICTIONARY_FILES[1]), "---\n...\n詞\ta\n").unwrap();
        assert!(!Arc::ptr_eq(&first, &store.refresh().unwrap()));
        crate::tests::remove_fixture(&dir);
    }

    #[test]
    fn full_user_table_takes_priority_over_a_new_public_update() {
        let dir = crate::tests::fixture_dir("dictionary-user-override");
        let user = dir.join("user");
        std::fs::create_dir(&user).unwrap();
        let baseline = dir.join("installed.yaml");
        let published = dir.join("published.yaml");
        let replacement = user.join(DICTIONARY_FILES[0]);
        std::fs::write(&baseline, "---\n...\n初\ta\n").unwrap();
        std::fs::write(&published, "---\n...\n新\ta\n").unwrap();
        let mut store = DictionaryStore::with_paths(baseline, user, Some(published.clone()));
        let get = |store: &mut DictionaryStore| {
            let dictionary = store.refresh().unwrap();
            let candidate = dictionary.lookup("a", true, None)[0];
            dictionary.text(candidate, None).into_owned()
        };
        assert_eq!(get(&mut store), "新");
        std::fs::write(&replacement, "---\n...\n自訂\ta\n").unwrap();
        assert_eq!(get(&mut store), "自訂");
        std::fs::write(&published, "---\n...\n再更新\ta\n").unwrap();
        assert_eq!(get(&mut store), "自訂");
        std::fs::remove_file(replacement).unwrap();
        assert_eq!(get(&mut store), "再更新");
        std::fs::remove_file(dir.join("installed.yaml")).unwrap();
        std::fs::remove_file(published).unwrap();
        std::fs::remove_dir(dir.join("user")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
}
