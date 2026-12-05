//! 防止更新覆蓋使用者的詞庫。每組驗證、發佈、提交基準或還原。
mod publication;

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::ptr;

use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION;

use crate::maintenance::data as dictionary_reset;
use crate::public_data::{template_names, CANGJIE, DICTIONARY_NAMES, MAX_BYTES};
use crate::tsf::ffi::Raw;
use crate::win32::wide;

use super::{message, Failure};
use publication::Publication;

const MARKER: &str = ".initialized";
const PENDING: &str = ".dictionary-update.json";
const TRANSACTION_LOCK: &str = ".dictionary-update-lock";
const SNAPSHOT_PENDING: &str = ".cangjie-snapshot-update.json";
const LICENSE: &str = "LICENSE.txt";

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptOpenAlgorithmProvider(
        handle: *mut Raw,
        id: *const u16,
        provider: *const u16,
        flags: u32,
    ) -> i32;
    fn BCryptHash(
        handle: Raw,
        secret: *const u8,
        secret_len: u32,
        input: *const u8,
        len: u32,
        output: *mut u8,
        output_len: u32,
    ) -> i32;
    fn BCryptCloseAlgorithmProvider(handle: Raw, flags: u32) -> i32;
}

pub(crate) fn digest(bytes: &[u8]) -> Result<String, String> {
    use std::fmt::Write as _;
    let len = u32::try_from(bytes.len()).map_err(message)?;
    let mut handle = ptr::null_mut();
    let status = unsafe {
        BCryptOpenAlgorithmProvider(&mut handle, wide("SHA256").as_ptr(), ptr::null(), 0)
    };
    if status < 0 {
        return Err(format!("無法開啟 SHA-256（0x{:08X}）", status as u32));
    }
    let mut hash = [0u8; 32];
    let status = unsafe {
        BCryptHash(
            handle,
            ptr::null(),
            0,
            bytes.as_ptr(),
            len,
            hash.as_mut_ptr(),
            hash.len() as u32,
        )
    };
    unsafe { BCryptCloseAlgorithmProvider(handle, 0) };
    if status < 0 {
        return Err(format!("無法計算 SHA-256（0x{:08X}）", status as u32));
    }
    let mut hex = String::with_capacity(64);
    for byte in hash {
        write!(hex, "{byte:02x}").expect("寫入字串應成功");
    }
    Ok(hex)
}

#[derive(Deserialize, Serialize)]
struct Baseline {
    format: u32,
    sha256: BTreeMap<String, String>,
}

impl Baseline {
    fn read(data: &Path) -> Result<Self, String> {
        let source = fs::read(data.join(MARKER)).map_err(message)?;
        let value: Self = serde_json::from_slice(&source).map_err(message)?;
        if value.format != 1 {
            return Err("無法辨識資料目錄的字庫更新基準".into());
        }
        Ok(value)
    }

    fn write(&self, data: &Path) -> Result<(), String> {
        write_atomic(&data.join(MARKER), &self.bytes()?)
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = serde_json::to_vec_pretty(self).map_err(message)?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

pub(crate) fn initial_baseline_bytes(dictionaries: &Path) -> Result<Vec<u8>, String> {
    let mut baseline = Baseline {
        format: 1,
        sha256: BTreeMap::new(),
    };
    for name in template_names() {
        let bytes = read_table(&dictionaries.join(name))
            .map_err(|error| format!("無法讀取字庫範本 {name}（{error}）"))?;
        baseline.sha256.insert(name.to_owned(), digest(&bytes)?);
    }
    baseline.bytes()
}

pub(crate) fn seed_new_templates(
    data: &Path,
    templates: &Path,
    mut seed: impl FnMut(&str, &[u8]) -> Result<bool, String>,
) -> Result<Vec<String>, String> {
    let mut baseline = Baseline::read(data)?;
    let mut notices = Vec::new();
    let mut changed = false;
    for name in template_names() {
        if baseline.sha256.contains_key(name) {
            continue;
        }
        let bytes = read_table(&templates.join(name))
            .map_err(|error| format!("無法讀取字庫範本 {name}（{error}）"))?;
        if !seed(name, &bytes)? {
            notices.push(name.to_owned());
        }
        baseline.sha256.insert(name.to_owned(), digest(&bytes)?);
        changed = true;
    }
    if changed {
        baseline.write(data)?;
    }
    Ok(notices)
}

pub(super) fn with_dictionary_writer<T>(
    data: &Path,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let setting = data.join("setting");
    let _writer = writer(&setting).map_err(message)?;
    recover_locked(data, &setting)?;
    operation()
}

#[cfg(test)]
fn initial_baseline() -> Result<Baseline, String> {
    let templates = crate::project_files::templates(Path::new(env!("CARGO_MANIFEST_DIR")));
    serde_json::from_slice(&initial_baseline_bytes(&templates)?).map_err(message)
}

fn read_table(path: &Path) -> io::Result<Vec<u8>> {
    crate::project_files::read_bounded(path, MAX_BYTES)
}

pub(crate) fn write_atomic(destination: &Path, contents: &[u8]) -> Result<(), String> {
    crate::project_files::replace_file(destination, contents)
        .map_err(|error| format!("{}：{error}", destination.display()))
}

pub(crate) fn publication_reader(dictionaries: &Path) -> Result<Option<File>, String> {
    let data = dictionaries.parent().ok_or("無法定位資料目錄")?;
    let setting = data.join("setting");
    let guard = match File::open(setting.join(TRANSACTION_LOCK)) {
        Ok(guard) => Some(guard),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(message(error)),
    };
    if setting.join(PENDING).try_exists().map_err(message)?
        || dictionary_reset::reset_pending(data)?
    {
        return Err("字庫更新尚未完成".into());
    }
    Ok(guard)
}

fn writer(setting: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(setting.join(TRANSACTION_LOCK))
}

pub(super) fn recover(data: &Path, setting: &Path) -> Result<bool, String> {
    if !setting.join(PENDING).try_exists().map_err(message)?
        && !dictionary_reset::reset_pending(data)?
    {
        return Ok(true);
    }
    let _writer = match writer(setting) {
        Ok(lock) => lock,
        Err(error) if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) => {
            return Ok(false);
        }
        Err(error) => return Err(message(error)),
    };
    recover_locked(data, setting)?;
    Ok(true)
}

fn recover_locked(data: &Path, setting: &Path) -> Result<(), String> {
    dictionary_reset::recover_reset_locked(data)?;
    let dictionaries = data.join("dictionaries");
    let marker = setting.join(PENDING);
    let Some(pending) = Publication::read(&dictionaries, &marker, |name| {
        DICTIONARY_NAMES.contains(&name)
    })?
    else {
        return Ok(());
    };
    let baseline = Baseline::read(data)?;
    let committed = pending
        .changes()
        .all(|(name, after)| baseline.sha256.get(name).map(String::as_str) == Some(after));
    pending.recover(committed)
}

pub(super) fn read_build_inputs<const N: usize>(
    data: &Path,
    names: [&str; N],
) -> Result<[String; N], Failure> {
    let baseline = Baseline::read(data)?;
    let dictionaries = data.join("dictionaries");
    let mut inputs = [const { String::new() }; N];
    let mut rejected = Vec::new();
    for (name, input) in names.into_iter().zip(&mut inputs) {
        match read_table(&dictionaries.join(name)) {
            Ok(bytes) if baseline.sha256.get(name) == Some(&digest(&bytes)?) => {
                *input = String::from_utf8(bytes)
                    .map_err(|error| format!("重建資料 {name} 編碼無效：{error}"))?;
            }
            Ok(_) => rejected.push(name.to_owned()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                rejected.push(name.to_owned());
            }
            Err(error) => return Err(format!("無法核對 {name}：{error}").into()),
        }
    }
    if rejected.is_empty() {
        Ok(inputs)
    } else {
        Err(Failure::Changed(rejected))
    }
}

pub(super) fn check_sources(data: &Path, names: &[&str]) -> Result<(), Failure> {
    let baseline = Baseline::read(data)?;
    let dictionaries = data.join("dictionaries");
    let mut rejected = Vec::new();
    for &name in names {
        match read_table(&dictionaries.join(name)) {
            Ok(bytes) if baseline.sha256.get(name) == Some(&digest(&bytes)?) => (),
            Ok(_) => rejected.push(name.to_owned()),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                rejected.push(name.to_owned());
            }
            Err(error) => return Err(format!("無法核對 {name}（{error}）").into()),
        }
    }
    if rejected.is_empty() {
        Ok(())
    } else {
        Err(Failure::Changed(rejected))
    }
}

fn changed_inputs(dictionaries: &Path, inputs: &[(&str, &str)]) -> Vec<String> {
    inputs
        .iter()
        .filter(|(name, expected)| {
            !read_table(&dictionaries.join(name)).is_ok_and(|bytes| bytes == expected.as_bytes())
        })
        .map(|&(name, _)| name.to_owned())
        .collect()
}

// 所有檔案通過 SHA-256 核對後才開始替換。包括組內內容未變的檔案。
pub(super) fn replace(
    data: &Path,
    setting: &Path,
    files: &[(&str, &[u8])],
    inputs: &[(&str, &str)],
) -> Result<bool, Failure> {
    let _writer = writer(setting).map_err(message)?;
    recover_locked(data, setting).map_err(Failure::Recovery)?;
    let mut baseline = Baseline::read(data)?;
    let dictionaries = data.join("dictionaries");
    let mut rejected = changed_inputs(&dictionaries, inputs);
    let mut prepared = Vec::new();
    for &(name, new) in files {
        let path = dictionaries.join(name);
        match read_table(&path) {
            Ok(old) => {
                let before = digest(&old)?;
                if baseline.sha256.get(name) != Some(&before) {
                    rejected.push(name.to_owned());
                } else if old != new {
                    prepared.push((name, new, Some(before)));
                }
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                rejected.push(name.to_owned());
            }
            Err(error) => return Err(format!("無法核對 {name}：{error}").into()),
        }
    }
    if !rejected.is_empty() {
        return Err(Failure::Changed(rejected));
    }
    if prepared.is_empty() {
        return Ok(false);
    }
    let marker = setting.join(PENDING);
    let pending = Publication::prepare(&dictionaries, &marker, prepared)?;
    let result = (|| {
        pending.publish()?;
        // 涵蓋沒有內容變動但仍屬於此組的成員，亦保留發佈期間的外部編輯。
        let mut edited = changed_inputs(&dictionaries, inputs);
        edited.extend(files.iter().filter_map(|&(name, expected)| {
            match read_table(&dictionaries.join(name)) {
                Ok(bytes) if bytes == expected => None,
                _ => Some(name.to_owned()),
            }
        }));
        if !edited.is_empty() {
            return Err(Failure::Changed(edited));
        }
        baseline.sha256.extend(
            pending
                .changes()
                .map(|(name, after)| (name.to_owned(), after.to_owned())),
        );
        baseline.write(data)?;
        Ok(())
    })();
    match result {
        Ok(()) => pending.recover(true).map_err(Failure::Recovery)?,
        Err(error) => {
            recover_locked(data, setting).map_err(Failure::Recovery)?;
            return Err(error);
        }
    }
    Ok(true)
}

pub(super) fn recover_snapshot(folder: &Path) -> Result<(), String> {
    let marker = folder.join(SNAPSHOT_PENDING);
    if let Some(pending) =
        Publication::read(folder, &marker, |name| matches!(name, LICENSE | CANGJIE))?
    {
        pending.recover(false)?;
    }
    Ok(())
}

pub(super) fn replace_snapshot(
    folder: &Path,
    dictionary: &[u8],
    license: &[u8],
) -> Result<(), String> {
    let files = [(LICENSE, license), (CANGJIE, dictionary)];
    let mut prepared = Vec::new();
    for (name, new) in files {
        let before = match read_table(&folder.join(name)) {
            Ok(old) if old == new => continue,
            Ok(old) => Some(digest(&old)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(format!("{name}：{error}")),
        };
        prepared.push((name, new, before));
    }
    if prepared.is_empty() {
        return Ok(());
    }
    let marker = folder.join(SNAPSHOT_PENDING);
    let mut pending = Publication::prepare(folder, &marker, prepared)?;
    let committed = (|| {
        pending.publish().map_err(|error| match error {
            Failure::Changed(names) => format!("快照檔案已更改：{}", names.join("、")),
            error => error.into(),
        })?;
        for (name, expected) in files {
            if !read_table(&folder.join(name)).is_ok_and(|bytes| bytes == expected) {
                return Err(format!("快照檔案已更改：{name}"));
            }
        }
        pending.mark_committed()
    })();
    match committed {
        Ok(()) => pending.recover(true),
        Err(error) => {
            recover_snapshot(folder)
                .map_err(|recovery| format!("{error}。未能復原倉頡快照（{recovery}）"))?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_data;
    use crate::public_data::test_template;
    use std::cell::RefCell;
    use std::path::PathBuf;

    thread_local! {
        static EDITOR: RefCell<Option<(PathBuf, &'static [u8])>> = const { RefCell::new(None) };
    }

    pub(super) fn save_from_editor(destination: &Path) {
        if let Some((path, contents)) = EDITOR.with(|editor| editor.take()) {
            assert_eq!(destination, path);
            std::thread::spawn(move || crate::project_files::replace_file(&path, contents))
                .join()
                .unwrap()
                .unwrap();
        }
    }

    fn synthetic_data(prefix: &str) -> (PathBuf, PathBuf, PathBuf) {
        let data = crate::tests::fixture_dir(prefix);
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        fs::create_dir(&setting).unwrap();
        fs::create_dir(&dictionaries).unwrap();
        let path = dictionaries.join(public_data::JYUTPING);
        let mut baseline = initial_baseline().unwrap();
        for name in crate::public_data::S2T_RULES {
            baseline
                .sha256
                .insert(name.to_owned(), digest(b"original").unwrap());
        }
        baseline.sha256.insert(
            public_data::JYUTPING.to_owned(),
            digest(b"original").unwrap(),
        );
        baseline.write(&data).unwrap();
        fs::write(&path, b"original").unwrap();
        (data, setting, path)
    }

    fn backup(setting: &Path) -> PathBuf {
        setting.join(".dictionary-update-0.bak")
    }

    fn legacy_journal(setting: &Path, name: &str, before: &[u8], after: &[u8]) {
        let changes = serde_json::json!([{
            "name": name,
            "before": digest(before).unwrap(),
            "after": digest(after).unwrap(),
        }]);
        fs::write(backup(setting), before).unwrap();
        fs::write(setting.join(PENDING), serde_json::to_vec(&changes).unwrap()).unwrap();
    }

    fn interrupt_legacy_update(setting: &Path, path: &Path) {
        legacy_journal(setting, public_data::JYUTPING, b"original", b"update");
        fs::write(path, b"update").unwrap();
    }

    #[test]
    fn complete_baseline_recovers_on_initialisation_with_updates_disabled() {
        let (data, setting, path) = synthetic_data("audit-startup-recovery");
        fs::write(setting.join("update-interval.txt"), "0\r\n").unwrap();
        interrupt_legacy_update(&setting, &path);
        assert!(publication_reader(path.parent().unwrap()).is_err());
        crate::update::recover_pending(&data, &setting).unwrap();
        assert!(publication_reader(path.parent().unwrap()).is_ok());
        assert_eq!(fs::read(path).unwrap(), b"original");
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn recovery_retries_after_the_publication_writer_releases_its_lock() {
        let (data, setting, path) = synthetic_data("pending-recovery-writer");
        let lock = writer(&setting).unwrap();
        interrupt_legacy_update(&setting, &path);
        assert!(!recover(&data, &setting).unwrap());
        crate::update::recover_pending(&data, &setting).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"update");
        drop(lock);
        assert!(recover(&data, &setting).unwrap());
        assert!(publication_reader(path.parent().unwrap()).is_ok());
        assert_eq!(fs::read(path).unwrap(), b"original");
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn publication_preserves_an_atomic_save_after_its_final_comparison() {
        let (data, setting, path) = synthetic_data("audit-publish-race");
        EDITOR.with(|editor| editor.replace(Some((path.clone(), b"editor"))));
        let files = [(public_data::JYUTPING, b"update".as_slice())];
        let result = replace(&data, &setting, &files, &[]);
        assert_eq!(fs::read(&path).unwrap(), b"editor");
        assert!(matches!(result, Err(Failure::Changed(_))));
        assert_eq!(
            Baseline::read(&data).unwrap().sha256[public_data::JYUTPING],
            digest(b"original").unwrap()
        );
        assert!(!setting.join(PENDING).exists());
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn rollback_preserves_an_atomic_save_after_its_final_comparison() {
        let (data, setting, path) = synthetic_data("audit-rollback-race");
        interrupt_legacy_update(&setting, &path);
        EDITOR.with(|editor| editor.replace(Some((path.clone(), b"editor"))));
        recover(&data, &setting).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"editor");
        assert!(!setting.join(PENDING).exists());
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn oversized_pair_keeps_both_tables_and_the_previous_baseline() {
        let (data, setting, _) = synthetic_data("oversized-update-pair");
        let dictionaries = data.join("dictionaries");
        fs::create_dir(dictionaries.join("t2s")).unwrap();
        let characters = dictionaries.join(public_data::CHARACTERS);
        let phrases = dictionaries.join(public_data::PHRASES);
        let old_characters = test_template(public_data::CHARACTERS);
        let old_phrases = test_template(public_data::PHRASES);
        fs::write(&characters, &old_characters).unwrap();
        fs::write(&phrases, &old_phrases).unwrap();
        let baseline = fs::read(data.join(MARKER)).unwrap();

        let new_characters = format!("{old_characters}\n# 更新字表\n");
        let mut oversized_phrases = "#".repeat(MAX_BYTES as usize);
        oversized_phrases.push('\n');
        oversized_phrases.push_str(&old_phrases);
        crate::simplify::Converter::new(&new_characters, &oversized_phrases).unwrap();
        let group = [
            (public_data::CHARACTERS, new_characters.as_bytes()),
            (public_data::PHRASES, oversized_phrases.as_bytes()),
        ];
        let result = replace(&data, &setting, &group, &[]);
        assert_eq!(fs::read_to_string(characters).unwrap(), old_characters);
        assert_eq!(
            fs::metadata(&phrases).unwrap().len(),
            old_phrases.len() as u64
        );
        assert_eq!(fs::read_to_string(phrases).unwrap(), old_phrases);
        assert_eq!(fs::read(data.join(MARKER)).unwrap(), baseline);
        assert!(!setting.join(PENDING).exists());
        assert!(matches!(result, Err(Failure::Other(_))));
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn snapshot_rejects_invalid_text_without_replacing_either_file() {
        let folder = crate::tests::fixture_dir("snapshot-invalid-text");
        let dictionary = folder.join(CANGJIE);
        let license = folder.join(LICENSE);
        fs::write(&dictionary, b"original dictionary").unwrap();
        fs::write(&license, b"original license").unwrap();
        assert!(replace_snapshot(&folder, b"\xff", b"new license").is_err());
        assert_eq!(fs::read(dictionary).unwrap(), b"original dictionary");
        assert_eq!(fs::read(license).unwrap(), b"original license");
        assert!(!folder.join(SNAPSHOT_PENDING).exists());
        crate::tests::remove_fixture(&folder);
    }

    #[test]
    fn edited_or_missing_build_input_blocks_publication() {
        let data = crate::tests::fixture_dir("protected-build-inputs");
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        let name = public_data::S2T_RULES[0];
        let input = dictionaries.join(name);
        fs::create_dir_all(input.parent().unwrap()).unwrap();
        fs::create_dir(&setting).unwrap();
        let mut baseline = initial_baseline().unwrap();
        baseline
            .sha256
            .insert(name.to_owned(), digest(b"source").unwrap());
        baseline.write(&data).unwrap();
        fs::write(&input, "source").unwrap();
        let rank = dictionaries.join(public_data::RANKING);
        let original = test_template(public_data::RANKING);
        fs::write(&rank, &original).unwrap();
        let [snapshot] = read_build_inputs(&data, [name]).ok().unwrap();
        let files = [(public_data::RANKING, b"new rank".as_slice())];

        fs::write(&input, "edited").unwrap();
        assert!(
            matches!(read_build_inputs(&data, [name]), Err(Failure::Changed(names)) if names == [name])
        );
        assert!(
            matches!(replace(&data, &setting, &files, &[(name, &snapshot)]), Err(Failure::Changed(names)) if names == [name])
        );
        assert_eq!(fs::read_to_string(&rank).unwrap(), original);
        fs::remove_file(&input).unwrap();
        assert!(
            matches!(read_build_inputs(&data, [name]), Err(Failure::Changed(names)) if names == [name])
        );
        fs::write(&input, "source").unwrap();
        assert!(matches!(
            replace(&data, &setting, &files, &[(name, &snapshot)]),
            Ok(true)
        ));
        assert_eq!(fs::read(&rank).unwrap(), b"new rank");
        assert_eq!(fs::read(&input).unwrap(), b"source");
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn cache_retries_the_same_files_after_publication_completes() {
        let data = crate::tests::fixture_dir("dictionary-publication-cache");
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        fs::create_dir(&setting).unwrap();
        fs::create_dir(&dictionaries).unwrap();
        let path = dictionaries.join(public_data::JYUTPING);
        let mut cache = public_data::Cache::empty();
        let mut load = || {
            cache
                .get(
                    &dictionaries,
                    [public_data::JYUTPING],
                    "jyutping",
                    |[text]| Ok(text.to_owned()),
                )
                .unwrap()
        };

        fs::write(&path, "舊").unwrap();
        let original = load();
        let writer = writer(&setting).unwrap();
        fs::write(setting.join(PENDING), b"[]").unwrap();
        fs::write(&path, "新版").unwrap();
        assert!(std::sync::Arc::ptr_eq(&original, &load()));
        drop(writer);
        assert!(std::sync::Arc::ptr_eq(&original, &load()));
        fs::remove_file(setting.join(PENDING)).unwrap();
        assert_eq!(&*load(), "新版");
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn preserves_a_modified_pair_and_advances_successful_baselines() {
        let data = crate::tests::fixture_dir("protected-dictionaries");
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        fs::create_dir_all(dictionaries.join("t2s")).unwrap();
        fs::create_dir(&setting).unwrap();
        for name in [
            public_data::CHARACTERS,
            public_data::PHRASES,
            public_data::RANKING,
        ] {
            fs::write(dictionaries.join(name), test_template(name)).unwrap();
        }
        initial_baseline().unwrap().write(&data).unwrap();
        let characters = dictionaries.join(public_data::CHARACTERS);
        let phrases = dictionaries.join(public_data::PHRASES);
        fs::write(&phrases, "自訂").unwrap();
        let group = [
            (public_data::CHARACTERS, &b"new characters"[..]),
            (public_data::PHRASES, &b"new phrases"[..]),
        ];
        assert!(
            matches!(replace(&data, &setting, &group, &[]), Err(Failure::Changed(files)) if files == [public_data::PHRASES])
        );
        assert_eq!(
            fs::read_to_string(&characters).unwrap(),
            test_template(public_data::CHARACTERS)
        );
        assert_eq!(fs::read_to_string(&phrases).unwrap(), "自訂");
        assert!(matches!(
            replace(&data, &setting, &[(public_data::RANKING, b"new rank")], &[]),
            Ok(true)
        ));
        fs::write(&phrases, test_template(public_data::PHRASES)).unwrap();
        assert!(matches!(replace(&data, &setting, &group, &[]), Ok(true)));
        assert!(matches!(replace(&data, &setting, &group, &[]), Ok(false)));
        fs::remove_file(&characters).unwrap();
        assert!(
            matches!(replace(&data, &setting, &group, &[]), Err(Failure::Changed(files)) if files == [public_data::CHARACTERS])
        );
        assert!(!characters.exists());
        crate::tests::remove_fixture(&data);
    }

    #[test]
    fn restores_a_pair_when_the_second_replacement_fails_or_a_process_stops() {
        let data = crate::tests::fixture_dir("dictionary-rollback");
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        fs::create_dir_all(dictionaries.join("t2s")).unwrap();
        fs::create_dir(&setting).unwrap();
        let characters = dictionaries.join(public_data::CHARACTERS);
        let phrases = dictionaries.join(public_data::PHRASES);
        let characters_template = test_template(public_data::CHARACTERS);
        let phrases_template = test_template(public_data::PHRASES);
        let original = characters_template.as_bytes();
        let new = b"new characters";
        fs::write(&characters, original).unwrap();
        fs::write(&phrases, &phrases_template).unwrap();
        initial_baseline().unwrap().write(&data).unwrap();
        let reader = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&phrases)
            .unwrap();
        let group = [
            (public_data::CHARACTERS, &new[..]),
            (public_data::PHRASES, &b"new phrases"[..]),
        ];
        assert!(matches!(
            replace(&data, &setting, &group, &[]),
            Err(Failure::Other(_))
        ));
        assert_eq!(fs::read(&characters).unwrap(), original);
        assert_eq!(fs::read_to_string(&phrases).unwrap(), phrases_template);
        assert!(!setting.join(PENDING).exists());
        drop(reader);

        legacy_journal(&setting, public_data::CHARACTERS, original, new);
        fs::write(&characters, new).unwrap();
        assert!(publication_reader(&dictionaries).is_err());
        let rank = dictionaries.join(public_data::RANKING);
        fs::write(&rank, test_template(public_data::RANKING)).unwrap();
        let other = [(public_data::RANKING, b"new ranking".as_slice())];
        let blocked = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&characters)
            .unwrap();
        let journal = fs::read(setting.join(PENDING)).unwrap();
        assert!(matches!(
            replace(&data, &setting, &other, &[]),
            Err(Failure::Recovery(_)),
        ));
        assert_eq!(fs::read(setting.join(PENDING)).unwrap(), journal);
        assert_eq!(fs::read(backup(&setting)).unwrap(), original);
        assert_eq!(
            fs::read_to_string(&rank).unwrap(),
            test_template(public_data::RANKING)
        );
        drop(blocked);
        assert!(matches!(replace(&data, &setting, &other, &[]), Ok(true)));
        assert!(!setting.join(PENDING).exists());
        assert_eq!(fs::read(&characters).unwrap(), original);
        assert!(publication_reader(&dictionaries).is_ok());
        assert!(matches!(replace(&data, &setting, &group, &[]), Ok(true)));
        crate::tests::remove_fixture(&data);
    }
}
