//! 建立獨立的使用者資料，並在確認後安全還原字庫。
use std::fs;
use std::io;
use std::path::Path;

use super::{session, setup, windows};
use crate::public_data::{template_names, MAX_BYTES};
use crate::update::settings::{DEFAULT_PERIOD, GROUPS, INTERVAL, POLICY};
use crate::{project_files, update};

pub(super) const DEFAULT_POLICY: &str = "cangjie,stroke,jyutping,opencc,s2t";
pub(super) const REPORT: &str = "last-update.txt";
const BASELINE: &str = ".initialized";
const RESET: &str = "setting/.dictionary-reset";
const CLEANUP: &str = "setting/.dictionary-reset-cleanup";
const JOURNAL: &str = "oxide-ime-dictionary-reset-v1";
const READY: &str = "ready";
const COMMITTED: &str = "committed";
const ASSETS: [&str; 5] = [
    "oxide-ime.png",
    "通用操作.png",
    "倉頡／速成操作.png",
    "筆劃操作.png",
    "粵拼操作.png",
];

pub(super) fn validate_directory(root: &Path, directory: &Path) -> Result<(), String> {
    if !directory.is_absolute() || !directory.is_dir() {
        return Err("請選擇現有資料夾的完整路徑。".into());
    }
    let root = root.canonicalize().map_err(error)?;
    let directory = directory.canonicalize().map_err(error)?;
    if directory
        .ancestors()
        .any(|path| windows::same_path(path, &root))
        || root
            .ancestors()
            .any(|path| windows::same_path(path, &directory))
    {
        return Err("請選擇與程式安裝目錄分開的資料夾。".into());
    }
    Ok(())
}

pub(super) fn initialise(data: &Path, root: &Path, selection: &str) -> Result<Vec<String>, String> {
    let policy = if selection == "-" {
        String::new()
    } else {
        let groups: Vec<_> = selection.split(',').collect();
        if !groups.iter().all(|group| GROUPS.contains(group)) {
            return Err("無效的公用資料選項".into());
        }
        groups.join("\n") + "\n"
    };
    let notices = {
        let sources = setup::templates(root)?;
        initialise_at(data, &sources.path, &policy)?
    };
    refresh_assets(data, root)?;
    Ok(notices)
}

fn initialised(data: &Path) -> Result<bool, String> {
    Ok(setup::plain(&data.join(BASELINE), false)? && !reset_pending(data)?)
}

fn initialise_at(data: &Path, templates: &Path, policy: &str) -> Result<Vec<String>, String> {
    fs::create_dir_all(data.join("assets")).map_err(error)?;
    update::with_dictionary_reset(data, || {
        let dictionaries = data.join("dictionaries");
        if initialised(data)? {
            return update::seed_new_templates(data, templates, |name, bytes| {
                seed_dictionary(&dictionaries, name, bytes)
            });
        }
        let baseline = update::initial_baseline_bytes(templates)?;
        let notices = seed_dictionaries(&dictionaries, templates)?;
        let interval = format!("{DEFAULT_PERIOD}\n");
        for (name, contents) in [
            ("startup-mode.txt", "en\n"),
            (POLICY, policy),
            (INTERVAL, &interval),
        ] {
            write_new(&data.join("setting").join(name), contents.as_bytes())?;
        }
        write_new(&data.join(BASELINE), &baseline)?;
        Ok(notices)
    })
}

fn refresh_assets(data: &Path, root: &Path) -> Result<(), String> {
    let destination = data.join("assets");
    if !setup::plain(&destination, true)? {
        fs::create_dir_all(&destination).map_err(error)?;
    }
    if let Some(source) = setup::asset_sources(root)? {
        copy_assets(&destination, &source.path)?;
    }
    Ok(())
}

fn copy_assets(destination: &Path, source: &Path) -> Result<(), String> {
    let files = ASSETS.map(|name| {
        let path = source.join(name);
        project_files::read_bounded(&path, MAX_BYTES)
            .map(|bytes| (name, bytes))
            .map_err(|error| format!("無法讀取安裝資源 {}（{error}）", path.display()))
    });
    let files = files.into_iter().collect::<Result<Vec<_>, _>>()?;
    for (name, bytes) in files {
        let path = destination.join(name);
        if !same_contents(&path, &bytes) {
            update::write_atomic(&path, &bytes)?;
        }
    }
    Ok(())
}

fn seed_dictionaries(dictionaries: &Path, templates: &Path) -> Result<Vec<String>, String> {
    let mut notices = Vec::new();
    for name in template_names() {
        let bytes = project_files::read_bounded(&templates.join(name), MAX_BYTES)
            .map_err(|error| format!("無法讀取字庫範本 {name}（{error}）"))?;
        if !seed_dictionary(dictionaries, name, &bytes)? {
            notices.push(name.to_owned());
        }
    }
    Ok(notices)
}

fn seed_dictionary(dictionaries: &Path, name: &str, bytes: &[u8]) -> Result<bool, String> {
    let path = dictionaries.join(name);
    write_new(&path, bytes)?;
    Ok(same_contents(&path, bytes))
}

fn same_contents(path: &Path, expected: &[u8]) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.len() == expected.len() as u64)
        && project_files::read_bounded(path, MAX_BYTES).is_ok_and(|bytes| bytes == expected)
}

fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn write_new(path: &Path, contents: &[u8]) -> Result<(), String> {
    if setup::plain(path, false)? {
        return Ok(());
    }
    let parent = path.parent().ok_or("無法取得上層資料目錄")?;
    fs::create_dir_all(parent).map_err(error)?;
    match project_files::write_staged(path, contents, project_files::publish_new) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists && path.is_file() => Ok(()),
        result => result.map_err(error),
    }
}

pub(super) fn reset(root: &Path) -> Result<(), String> {
    let data = project_files::user_data(root)?;
    let templates = setup::templates(root)?;
    reset_at(&data, &templates.path)?;
    session::reload_broker(root)
        .map_err(|error| format!("已還原字庫。字庫服務未能重新啟動（{error}）"))
}

fn reset_paths(data: &Path) -> [(std::path::PathBuf, bool); 2] {
    [
        (data.join("dictionaries"), true),
        (data.join(BASELINE), false),
    ]
}

fn reset_at(data: &Path, templates: &Path) -> Result<(), String> {
    update::with_dictionary_reset(data, || {
        let transaction = data.join(RESET);
        cleanup(data)?;
        if setup::plain(&transaction, true)? && !has_journal(&transaction)? {
            // 只有建立交易目錄後立即中斷才會留下空目錄。
            fs::remove_dir(&transaction).map_err(error)?;
        }
        fs::create_dir(&transaction).map_err(error)?;
        fs::File::create_new(transaction.join(JOURNAL))
            .and_then(|file| file.sync_all())
            .map_err(error)?;
        let replace = || {
            let baseline = update::initial_baseline_bytes(templates)?;
            seed_dictionaries(&transaction.join("new-0"), templates)?;
            write_new(&transaction.join("new-1"), &baseline)?;
            write_new(&transaction.join(READY), b"")?;
            for (index, (path, directory)) in reset_paths(data).into_iter().enumerate() {
                if setup::plain(&path, directory)? {
                    publish(&path, &transaction.join(format!("old-{index}")))?;
                }
                publish(&transaction.join(format!("new-{index}")), &path)?;
            }
            write_new(&transaction.join(COMMITTED), b"")
        };
        let result = replace();
        let recover = recover_reset_locked(data);
        match (result, recover) {
            (Ok(()), result) | (result, Ok(())) => result,
            (Err(error), Err(recover)) => Err(format!("{error} 還原資料未完成。{recover}")),
        }
    })
}

pub(crate) fn reset_pending(data: &Path) -> Result<bool, String> {
    has_journal(&data.join(RESET))
}

/// 呼叫端持有字庫發佈鎖。回復中斷的整套字庫還原，或清理已提交的備份。
pub(crate) fn recover_reset_locked(data: &Path) -> Result<(), String> {
    let transaction = data.join(RESET);
    if !has_journal(&transaction)? {
        return Ok(());
    }
    let ready = setup::plain(&transaction.join(READY), false)?;
    let committed = setup::plain(&transaction.join(COMMITTED), false)?;
    if ready && !committed {
        for (index, (path, directory)) in reset_paths(data).into_iter().enumerate().rev() {
            let staged = transaction.join(format!("new-{index}"));
            let backup = transaction.join(format!("old-{index}"));
            if !setup::plain(&staged, directory)? {
                publish(&path, &staged)?;
            }
            if setup::plain(&backup, directory)? {
                publish(&backup, &path)?;
            }
        }
    }
    cleanup(data)?;
    // 整個目錄移出發佈鎖的檢查範圍後，才刪除交易標記和已不用的檔案。
    publish(&transaction, &data.join(CLEANUP))?;
    if cleanup(data).is_err() {
        super::log_session("dictionary_reset_cleanup_failed", false);
    }
    Ok(())
}

fn has_journal(path: &Path) -> Result<bool, String> {
    Ok(setup::plain(path, true)? && setup::plain(&path.join(JOURNAL), false)?)
}

fn cleanup(data: &Path) -> Result<(), String> {
    let path = data.join(CLEANUP);
    if setup::plain(&path, true)? {
        if has_journal(&path)? {
            // 先清理交易檔及舊字庫。若有檔案遭鎖定，保留標記供下次重試。
            for child in fs::read_dir(&path).map_err(error)? {
                let child = child.map_err(error)?;
                if child.file_name() == JOURNAL {
                    continue;
                }
                let kind = child.file_type().map_err(error)?;
                if kind.is_dir() {
                    fs::remove_dir_all(child.path()).map_err(error)?;
                } else {
                    fs::remove_file(child.path()).map_err(error)?;
                }
            }
            fs::remove_file(path.join(JOURNAL)).map_err(error)?;
        }
        fs::remove_dir(path).map_err(error)?;
    }
    Ok(())
}

fn publish(from: &Path, to: &Path) -> Result<(), String> {
    project_files::publish_new(from, to)
        .map_err(|error| format!("無法移動 {} 至 {}（{error}）", from.display(), to.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

    fn templates() -> &'static Path {
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/templates"))
    }

    #[test]
    fn fresh_initialisation_uses_the_private_root_and_disables_ranking_updates() {
        let root = crate::tests::fixture_dir("fresh-data-structure");
        let data = root.join("private");
        let policy = DEFAULT_POLICY.replace(',', "\n") + "\n";
        assert!(initialise_at(&data, templates(), &policy)
            .unwrap()
            .is_empty());
        let mut names: Vec<_> = fs::read_dir(&data)
            .unwrap()
            .map(|item| item.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, [".initialized", "assets", "dictionaries", "setting"]);
        assert_eq!(
            fs::read(data.join("setting").join(POLICY)).unwrap(),
            b"cangjie\nstroke\njyutping\nopencc\ns2t\n"
        );
        assert_eq!(
            fs::read(data.join("dictionaries").join(crate::public_data::RANKING)).unwrap(),
            fs::read(templates().join(crate::public_data::RANKING)).unwrap()
        );
        assert_eq!(
            fs::read(data.join("setting").join(INTERVAL)).unwrap(),
            b"30\n"
        );
        assert_eq!(
            fs::read(data.join("setting/startup-mode.txt")).unwrap(),
            b"en\n"
        );
        assert!(!root.join("docs").exists());
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn initialisation_preserves_existing_user_edits_and_preserves_deletions_on_reinstall() {
        let root = crate::tests::fixture_dir("installation-data");
        let data = root.join("private");
        let dictionaries = data.join("dictionaries");
        fs::create_dir_all(&dictionaries).unwrap();
        let private = dictionaries.join(crate::public_data::CUSTOM);
        fs::write(&private, "私人詞條").unwrap();
        assert_eq!(
            initialise_at(&data, templates(), "opencc\nranking\n").unwrap(),
            [crate::public_data::CUSTOM]
        );
        assert_eq!(fs::read_to_string(private).unwrap(), "私人詞條");
        for name in template_names() {
            if name != crate::public_data::CUSTOM {
                assert_eq!(
                    fs::read(dictionaries.join(name)).unwrap(),
                    fs::read(templates().join(name)).unwrap(),
                    "{name}"
                );
            }
        }
        let removed = dictionaries.join(crate::public_data::S2T_RULES[0]);
        fs::remove_file(&removed).unwrap();
        initialise_at(&data, templates(), "opencc\n").unwrap();
        assert!(!removed.exists());
        assert_eq!(
            fs::read(data.join("setting").join(POLICY)).unwrap(),
            b"opencc\nranking\n"
        );
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn reinstall_adds_new_templates_without_overwriting_existing_dictionaries() {
        let data = crate::tests::fixture_dir("seed-new-public-data");
        initialise_at(&data, templates(), "jyutping\n").unwrap();
        let marker = data.join(BASELINE);
        let mut baseline: serde_json::Value =
            serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        let counts = crate::public_data::NAER_COUNTS;
        let words = crate::public_data::JYUTPING_WORDS;
        let removed = crate::public_data::FUZZY;
        for name in [counts, words] {
            baseline["sha256"].as_object_mut().unwrap().remove(name);
        }
        fs::write(&marker, serde_json::to_vec(&baseline).unwrap()).unwrap();
        let dictionaries = data.join("dictionaries");
        fs::remove_file(dictionaries.join(counts)).unwrap();
        fs::remove_file(dictionaries.join(removed)).unwrap();
        fs::write(dictionaries.join(words), "自訂詞表").unwrap();
        assert_eq!(initialise_at(&data, templates(), "").unwrap(), [words]);
        assert_eq!(
            fs::read_to_string(dictionaries.join(words)).unwrap(),
            "自訂詞表"
        );
        assert_eq!(
            fs::read(dictionaries.join(counts)).unwrap(),
            fs::read(templates().join(counts)).unwrap()
        );
        assert!(!dictionaries.join(removed).exists());
        let seeded: serde_json::Value =
            serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
        let expected = update::digest(&fs::read(templates().join(words)).unwrap()).unwrap();
        assert_eq!(seeded["sha256"][words], expected);
        assert_eq!(
            fs::read(data.join("setting").join(POLICY)).unwrap(),
            b"jyutping\n"
        );
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn reinstall_refreshes_package_images_and_preserves_unrelated_private_assets() {
        let root = crate::tests::fixture_dir("installation-images");
        let assets = root.join("private-assets");
        fs::create_dir(&assets).unwrap();
        fs::write(assets.join("oxide-ime.png"), b"stale icon").unwrap();
        fs::write(assets.join("notes.txt"), b"private notes").unwrap();
        let source = root.join("package");
        fs::create_dir(&source).unwrap();
        for name in ASSETS {
            fs::write(source.join(name), name).unwrap();
        }
        copy_assets(&assets, &source).unwrap();
        for name in ASSETS {
            assert_eq!(fs::read(assets.join(name)).unwrap(), name.as_bytes());
        }
        assert_eq!(
            fs::read(assets.join("notes.txt")).unwrap(),
            b"private notes"
        );
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn reset_replaces_custom_words_and_baseline_and_keeps_all_other_user_data() {
        let root = crate::tests::fixture_dir("dictionary-reset");
        initialise_at(&root, templates(), "").unwrap();
        fs::write(root.join("assets/user.png"), b"image").unwrap();
        fs::write(root.join("setting").join(REPORT), b"update log").unwrap();
        fs::write(root.join("setting").join(INTERVAL), b"14\n").unwrap();
        fs::write(root.join("dictionaries/custom.dict.yaml"), b"private words").unwrap();
        fs::write(root.join("dictionaries/other"), b"private table").unwrap();
        fs::write(root.join(BASELINE), b"old marker").unwrap();

        reset_at(&root, templates()).unwrap();
        assert_eq!(
            fs::read(root.join("dictionaries/custom.dict.yaml")).unwrap(),
            b"---\n...\n__rime_clipboard_raw__\tzv\n__rime_clipboard_s2t__\tzv\n__rime_time__\tztime\n__rime_date__\tzdate\n"
        );
        assert!(!root.join("dictionaries/other").exists());
        let baseline: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(BASELINE)).unwrap()).unwrap();
        for name in template_names() {
            let actual =
                update::digest(&fs::read(root.join("dictionaries").join(name)).unwrap()).unwrap();
            assert_eq!(baseline["sha256"][name], actual, "{name}");
        }
        assert_eq!(fs::read(root.join("assets/user.png")).unwrap(), b"image");
        assert_eq!(
            fs::read(root.join("setting").join(REPORT)).unwrap(),
            b"update log"
        );
        assert_eq!(
            fs::read(root.join("setting").join(INTERVAL)).unwrap(),
            b"14\n"
        );
        assert!(!reset_pending(&root).unwrap());
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn a_locked_baseline_rolls_back_the_dictionary_swap() {
        let root = crate::tests::fixture_dir("dictionary-reset-rollback");
        initialise_at(&root, templates(), "").unwrap();
        fs::write(root.join("dictionaries/custom.dict.yaml"), b"private data").unwrap();
        let locked = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(root.join(BASELINE))
            .unwrap();
        let original = fs::read(root.join(BASELINE)).unwrap();
        assert!(reset_at(&root, templates()).is_err());
        assert_eq!(
            fs::read(root.join("dictionaries/custom.dict.yaml")).unwrap(),
            b"private data"
        );
        assert_eq!(fs::read(root.join(BASELINE)).unwrap(), original);
        assert!(!reset_pending(&root).unwrap());
        drop(locked);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn public_update_lock_prevents_resetting_the_dictionaries() {
        let root = crate::tests::fixture_dir("dictionary-reset-update-lock");
        initialise_at(&root, templates(), "").unwrap();
        let custom = root.join("dictionaries/custom.dict.yaml");
        fs::write(&custom, b"private data").unwrap();
        let updating = fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(root.join("setting/.update-lock"))
            .unwrap();
        assert!(reset_at(&root, templates()).is_err());
        assert_eq!(fs::read(&custom).unwrap(), b"private data");
        assert!(!reset_pending(&root).unwrap());
        drop(updating);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn interrupted_swap_is_hidden_from_readers_and_recovers_the_previous_dictionaries() {
        let root = crate::tests::fixture_dir("interrupted-dictionary-reset");
        initialise_at(&root, templates(), "").unwrap();
        let dictionaries = root.join("dictionaries");
        let custom = dictionaries.join("custom.dict.yaml");
        let marker = root.join(BASELINE);
        let original = fs::read(&marker).unwrap();
        fs::write(&custom, b"private data").unwrap();
        let transaction = root.join(RESET);
        fs::create_dir_all(transaction.join("new-0")).unwrap();
        fs::write(transaction.join("new-0/custom.dict.yaml"), b"replacement").unwrap();
        fs::write(transaction.join("new-1"), b"new baseline").unwrap();
        fs::write(transaction.join(JOURNAL), b"").unwrap();
        fs::write(transaction.join(READY), b"").unwrap();
        publish(&dictionaries, &transaction.join("old-0")).unwrap();
        publish(&transaction.join("new-0"), &dictionaries).unwrap();
        publish(&marker, &transaction.join("old-1")).unwrap();

        assert!(update::publication_reader(&dictionaries).is_err());
        assert!(update::recover_pending(&root, &root.join("setting")).unwrap());
        assert!(update::publication_reader(&dictionaries).is_ok());
        assert_eq!(fs::read(&custom).unwrap(), b"private data");
        assert_eq!(fs::read(&marker).unwrap(), original);
        assert!(!reset_pending(&root).unwrap());
        crate::tests::remove_fixture(&root);
    }
}
