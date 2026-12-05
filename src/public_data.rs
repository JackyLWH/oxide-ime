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
pub(crate) const JYUTPING_WORDS: &str = "jyut6ping3.words.dict.csv.json";
pub(crate) const RANKING: &str = "common-rank.txt";
pub(crate) const NAER_COUNTS: &str = "build/naer-112-charcount.csv";
pub(crate) const CANGJIE: &str = "cangjie3.dict.yaml";
pub(crate) const CUSTOM: &str = "custom.dict.yaml";
pub(crate) const STROKE: &str = "stroke.dict.yaml";
pub(crate) const FUZZY: &str = "homophone.fuzzy.yaml";
pub(crate) const S2T_RULES: [&str; 3] = [
    "build/s2t-rules/STPhrasesMultiOverrideHK.json",
    "build/s2t-rules/uncommon-fonts.json",
    "build/s2t-rules/exclusions.json",
];
pub(crate) const DICTIONARY_NAMES: &[&str] = &[
    S2T[0],
    S2T[1],
    S2T[2],
    CHARACTERS,
    PHRASES,
    CANGJIE,
    CUSTOM,
    STROKE,
    JYUTPING,
    JYUTPING_WORDS,
    FUZZY,
    RANKING,
];
pub(crate) const MAX_BYTES: u64 = 16 * 1024 * 1024;

pub(crate) fn template_names() -> impl Iterator<Item = &'static str> {
    DICTIONARY_NAMES
        .iter()
        .copied()
        .chain(S2T_RULES)
        .chain([NAER_COUNTS])
}

#[cfg(test)]
pub(crate) fn test_template(name: &str) -> String {
    std::fs::read_to_string(
        project_files::templates(Path::new(env!("CARGO_MANIFEST_DIR"))).join(name),
    )
    .unwrap_or_else(|error| panic!("缺少測試範本 {name}（{error}）"))
}

pub(crate) fn load_template<T, const N: usize>(
    files: [&str; N],
    dataset: &'static str,
    parse: impl FnOnce([&str; N]) -> Result<T, String>,
) -> Option<T> {
    #[cfg(test)]
    let root = Some(Path::new(env!("CARGO_MANIFEST_DIR")));
    #[cfg(not(test))]
    let root = project_files::runtime_root();
    let directory = project_files::templates(root?);
    let value = read_array(files, |name| {
        project_files::read_text_bounded(&directory.join(name), MAX_BYTES).ok()
    })
    .and_then(|sources| parse(sources.each_ref().map(String::as_str)).ok());
    diagnostics::event(
        if value.is_some() {
            Level::Info
        } else {
            Level::Warning
        },
        "public_data",
        dataset,
        &[("valid", i64::from(value.is_some())), ("template", 1)],
    );
    value
}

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

    pub(crate) fn invalidate(&mut self) {
        self.attempted = None;
    }

    pub(crate) fn get(
        &mut self,
        directory: &Path,
        files: [&str; N],
        dataset: &'static str,
        parse: impl FnOnce([&str; N]) -> Result<T, String>,
    ) -> Option<Arc<T>> {
        let Some((before, sources)) = self.read_changed(directory, files) else {
            return self.value.clone();
        };
        let result = parse(sources.each_ref().map(String::as_str));
        self.attempted = Some(before);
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
        self.value.clone()
    }

    fn read_changed(
        &self,
        directory: &Path,
        files: [&str; N],
    ) -> Option<([FileStamp; N], [String; N])> {
        let paths = files.map(|name| directory.join(name));
        let stamps = || {
            read_array(paths.each_ref(), |path| {
                FileStamp::read(path)
                    .ok()
                    .filter(|stamp| stamp.size <= MAX_BYTES)
            })
        };
        let before = stamps()?;
        if self.attempted.as_ref() == Some(&before) {
            return None;
        }

        let guard = crate::update::publication_reader(directory).ok()?;
        let sources = read_array(paths.each_ref(), |path| {
            crate::project_files::read_text_bounded(path, MAX_BYTES).ok()
        })?;
        // 首次發佈可能在讀取前後建立鎖檔，此時須取得同一把鎖再核對檔案。
        let _guard = match guard {
            Some(guard) => Some(guard),
            None => crate::update::publication_reader(directory).ok()?,
        };
        (stamps()? == before).then_some((before, sources))
    }
}

fn read_array<I, T, const N: usize>(
    inputs: [I; N],
    mut read: impl FnMut(I) -> Option<T>,
) -> Option<[T; N]> {
    let mut values = [const { None }; N];
    for (slot, input) in values.iter_mut().zip(inputs) {
        *slot = Some(read(input)?);
    }
    Some(values.map(|value| value.expect("已讀取所有檔案")))
}
