//! 首次登入時建立資料。更新與重裝都沿用已初始化的目錄。
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;

use super::windows;
use crate::public_data::{self, Jyutping, OpenCc};

pub(super) const GROUPS: [&str; 4] = ["opencc", "jyutping", "ranking", "cangjie"];
pub(super) const DEFAULT_POLICY: &str = "opencc,jyutping,ranking,cangjie";
pub(super) const POLICY: &str = "update-policy.txt";
pub(super) const INTERVAL: &str = "update-interval.txt";
pub(super) const REPORT: &str = "last-update.txt";

pub(super) fn initialise(data: &Path, docs: &Path, selection: &str) -> Result<(), String> {
    let policy = if selection == "-" {
        String::new()
    } else {
        let groups: Vec<_> = selection.split(',').collect();
        if !groups.iter().all(|group| GROUPS.contains(group)) {
            return Err("無效的公用資料選項".into());
        }
        groups.join("\n") + "\n"
    };
    #[cfg(packaged_cangjie)]
    let cangjie = Some(include_bytes!(env!("OXIDE_IME_PUBLIC_CANGJIE")).as_slice());
    #[cfg(not(packaged_cangjie))]
    let cangjie = None;
    initialise_at(data, docs, &policy, cangjie)
}

fn initialise_at(
    data: &Path,
    docs: &Path,
    policy: &str,
    cangjie: Option<&[u8]>,
) -> Result<(), String> {
    fs::create_dir_all(data.join("logs")).map_err(error)?;
    let initialized = data.join(".initialized");
    if initialized.is_file() {
        return Ok(());
    }
    let cangjie = cangjie.ok_or("此開發組建未包含公用倉頡字庫")?;
    let files: &[(&str, &[u8])] = &[
        (public_data::CANGJIE, cangjie),
        (
            "cangjie3_custom.dict.yaml",
            include_bytes!("../../data/templates/cangjie3_custom.dict.yaml"),
        ),
        (
            "homophone.fuzzy.yaml",
            include_bytes!("../../data/homophone.fuzzy.yaml"),
        ),
        (
            "clipboard_s2t/custom.txt",
            include_bytes!("../../data/clipboard_s2t/custom.txt"),
        ),
        (
            "clipboard_s2t/standard.txt",
            include_bytes!("../../data/clipboard_s2t/standard.txt"),
        ),
        ("startup-mode.txt", b"en\n"),
        (POLICY, policy.as_bytes()),
        (INTERVAL, b"7\n"),
    ];
    for (relative, content) in files {
        write_new(&data.join(relative), content)?;
    }
    write_new(
        &docs.join("安裝及使用.md"),
        include_bytes!("../../docs/installation.md"),
    )?;
    let opencc = || {
        serde_json::to_vec(&OpenCc {
            characters: include_str!("../../data/opencc/TSCharacters.txt").to_owned(),
            phrases: include_str!("../../data/opencc/TSPhrases.txt").to_owned(),
        })
        .map_err(error)
    };
    let jyutping = || {
        serde_json::to_vec(&Jyutping {
            dictionary: include_str!("../../data/homophone/jyut6ping3.chars.dict.yaml").to_owned(),
            pronunciation: include_str!("../../data/homophone/pronunciation.tsv").to_owned(),
        })
        .map_err(error)
    };
    let ranking = || {
        let mut contents = String::new();
        for line in include_str!("../../data/homophone/common_chars.lua").lines() {
            if let Some((ch, _)) = line
                .trim()
                .strip_prefix('"')
                .and_then(|line| line.split_once('"'))
            {
                contents.push_str(ch);
                contents.push('\n');
            }
        }
        crate::homophone::parse_ranking(&contents)?;
        Ok(contents.into_bytes())
    };
    for (name, content) in [
        (
            public_data::OPENCC,
            &opencc as &dyn Fn() -> Result<Vec<u8>, String>,
        ),
        (public_data::JYUTPING, &jyutping),
        (public_data::RANKING, &ranking),
    ] {
        let path = data.join(name);
        if !path.is_file() {
            write_new(&path, &content()?)?;
        }
    }
    write_new(&initialized, super::RELEASE.as_bytes())
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn write_new(path: &Path, contents: &[u8]) -> Result<(), String> {
    if path.is_file() {
        return Ok(());
    }
    let parent = path.parent().ok_or("無法取得上層資料目錄")?;
    fs::create_dir_all(parent).map_err(error)?;
    let name = path.file_name().ok_or("找不到初始資料檔名")?;
    let mut staged_name = std::ffi::OsString::from(".");
    staged_name.push(name);
    staged_name.push(format!(".{}.tmp", std::process::id()));
    let staged = parent.join(staged_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staged)
        .map_err(error)?;
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    let published = written.and_then(|()| windows::publish_initial(&staged, path));
    match fs::remove_file(&staged) {
        Err(error) if error.kind() != io::ErrorKind::NotFound && published.is_ok() => {
            return Err(error.to_string())
        }
        _ => (),
    }
    published.map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initialisation_preserves_existing_files_and_does_not_restore_deleted_templates() {
        let root = crate::tests::fixture_dir("installation-data");
        let data = root.join("data");
        let docs = root.join("docs");
        fs::create_dir(&data).unwrap();
        let private = data.join("cangjie3_custom.dict.yaml");
        fs::write(&private, "私人詞條").unwrap();
        initialise_at(&data, &docs, "opencc\n", Some(b"cangjie")).unwrap();
        assert_eq!(fs::read_to_string(private).unwrap(), "私人詞條");
        assert!(data.join("logs").is_dir());
        assert!(docs.join("安裝及使用.md").is_file());
        assert_eq!(fs::read(data.join(POLICY)).unwrap(), b"opencc\n");
        fs::remove_file(data.join("homophone.fuzzy.yaml")).unwrap();
        initialise_at(&data, &docs, "ranking\n", Some(b"upgraded")).unwrap();
        assert!(!data.join("homophone.fuzzy.yaml").exists());
        assert_eq!(fs::read(data.join(POLICY)).unwrap(), b"opencc\n");
        assert_eq!(
            fs::read(data.join(public_data::CANGJIE)).unwrap(),
            b"cangjie"
        );
        crate::tests::remove_fixture(&root);
    }
}
