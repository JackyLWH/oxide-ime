//! 記錄同卷發佈及還原所需的檔案，保留編輯器並行儲存的內容。
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};

use crate::project_files::{
    file_identity, move_open_file, open_for_move, publish_new, read_bounded_file,
    rename_stable_identity,
};
use crate::update::digest;

use super::{message, write_atomic, Failure, MAX_BYTES};

const FORMAT: u32 = 2;
const STAGE_PREFIX: &str = ".oxide-publish-";

#[derive(Deserialize, Serialize)]
struct Stage {
    directory: String,
    identity: Option<(u64, [u8; 16])>,
}

#[derive(Deserialize, Serialize)]
struct Change {
    name: String,
    before: Option<String>,
    after: String,
    #[serde(default)]
    stage: Option<Stage>,
}

#[derive(Deserialize, Serialize)]
struct Journal {
    format: u32,
    committed: bool,
    changes: Vec<Change>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OnDisk {
    Current(Journal),
    Legacy(Vec<Change>),
}

pub(super) struct Publication<'a> {
    directory: &'a Path,
    marker: &'a Path,
    journal: Journal,
}

struct Paths {
    target: PathBuf,
    moved: PathBuf,
    staged: PathBuf,
    temporary: Option<PathBuf>,
}

fn stage_directory(parent: &Path) -> io::Result<(String, PathBuf)> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("{STAGE_PREFIX}{}-{sequence}", std::process::id());
        let directory = parent.join(&name);
        match fs::create_dir(&directory) {
            Ok(()) => return Ok((name, directory)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
}

fn valid_stage(stage: &Stage) -> bool {
    stage
        .directory
        .strip_prefix(STAGE_PREFIX)
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(pid, sequence)| {
            pid.parse::<u32>().is_ok() && sequence.parse::<u32>().is_ok()
        })
}

fn stage_file(parent: &Path, contents: &[u8]) -> io::Result<Stage> {
    let (name, directory) = stage_directory(parent)?;
    let staged = directory.join("staged");
    let result = (|| {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&staged)?;
        file.write_all(contents)?;
        file.sync_all()?;
        Ok(Stage {
            directory: name,
            identity: rename_stable_identity(&file),
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(staged);
        let _ = fs::remove_dir(directory);
    }
    result
}

fn matches(file: &File, expected: &str) -> Result<bool, String> {
    match read_bounded_file(file, MAX_BYTES) {
        Ok(bytes) => Ok(digest(&bytes)? == expected),
        Err(error) if error.kind() == io::ErrorKind::InvalidData => Ok(false),
        Err(error) => Err(message(error)),
    }
}

fn is_absent_or_non_file(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::InvalidData
    )
}

fn destination_exists(result: &io::Error, target: &Path) -> bool {
    result.kind() == io::ErrorKind::AlreadyExists || fs::symlink_metadata(target).is_ok()
}

impl<'a> Publication<'a> {
    pub(super) fn prepare(
        directory: &'a Path,
        marker: &'a Path,
        entries: Vec<(&str, &[u8], Option<String>)>,
    ) -> Result<Self, String> {
        // 整組須符合讀取器的大小及編碼限制，通過後才建立暫存檔。
        for &(name, contents, _) in &entries {
            if contents.len() as u64 > MAX_BYTES {
                return Err(format!("{name}：檔案大小超出上限（{MAX_BYTES} 位元組）"));
            }
            std::str::from_utf8(contents).map_err(|error| format!("{name}：{error}"))?;
        }
        let mut pending = Self {
            directory,
            marker,
            journal: Journal {
                format: FORMAT,
                committed: false,
                changes: Vec::with_capacity(entries.len()),
            },
        };
        let result = (|| {
            for (name, contents, before) in entries {
                let after = digest(contents)?;
                let file = directory.join(name);
                let stage = stage_file(file.parent().ok_or("無法定位發佈目錄")?, contents)
                    .map_err(|error| format!("{name}：{error}"))?;
                pending.journal.changes.push(Change {
                    name: name.into(),
                    before,
                    after,
                    stage: Some(stage),
                });
            }
            pending.write_marker()
        })();
        match result {
            Ok(()) => Ok(pending),
            Err(error) => {
                pending.clear_stages();
                Err(error)
            }
        }
    }

    pub(super) fn read(
        directory: &'a Path,
        marker: &'a Path,
        allowed: impl Fn(&str) -> bool,
    ) -> Result<Option<Self>, String> {
        let bytes = match fs::read(marker) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(message(error)),
        };
        let on_disk: OnDisk = serde_json::from_slice(&bytes).map_err(message)?;
        let journal = match on_disk {
            OnDisk::Current(journal) if journal.format == FORMAT => journal,
            OnDisk::Legacy(changes) => Journal {
                format: 1,
                committed: false,
                changes,
            },
            _ => return Err("字庫更新復原紀錄的版本不符".into()),
        };
        if journal.changes.is_empty()
            || journal.changes.len() > 2
            || journal.changes.iter().enumerate().any(|(index, change)| {
                !allowed(&change.name)
                    || journal.changes[..index].iter().any(|other| {
                        other.name == change.name
                            || other
                                .stage
                                .as_ref()
                                .zip(change.stage.as_ref())
                                .is_some_and(|(a, b)| a.directory == b.directory)
                    })
                    || match &change.stage {
                        Some(stage) => journal.format != FORMAT || !valid_stage(stage),
                        None => journal.format != 1 || change.before.is_none(),
                    }
            })
        {
            return Err("字庫更新復原紀錄無效".into());
        }
        Ok(Some(Self {
            directory,
            marker,
            journal,
        }))
    }

    pub(super) fn changes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.journal
            .changes
            .iter()
            .map(|change| (change.name.as_str(), change.after.as_str()))
    }

    fn paths(&self, index: usize, change: &Change) -> Paths {
        let target = self.directory.join(&change.name);
        let temporary = change
            .stage
            .as_ref()
            .map(|stage| target.with_file_name(&stage.directory));
        let (moved, staged) = if let Some(temporary) = &temporary {
            (temporary.join("original"), temporary.join("staged"))
        } else {
            (
                self.marker
                    .with_file_name(format!(".dictionary-update-{index}.bak")),
                target.with_file_name(format!(".dictionary-rollback-{index}.tmp")),
            )
        };
        Paths {
            target,
            moved,
            staged,
            temporary,
        }
    }

    pub(super) fn publish(&self) -> Result<(), Failure> {
        for (index, change) in self.journal.changes.iter().enumerate() {
            let Paths {
                target,
                moved,
                staged,
                ..
            } = self.paths(index, change);
            let edited = || Failure::Changed(vec![change.name.clone()]);
            #[cfg(test)]
            super::tests::save_from_editor(&target);
            if let Some(before) = &change.before {
                let current = match open_for_move(&target) {
                    Ok(file) => file,
                    Err(error) if is_absent_or_non_file(&error) => return Err(edited()),
                    Err(error) => return Err(format!("無法鎖定 {}：{error}", change.name).into()),
                };
                if !matches(&current, before)? {
                    return Err(edited());
                }
                move_open_file(&current, &moved)
                    .map_err(|error| format!("無法保存 {}：{error}", change.name))?;
            }
            if let Err(error) = publish_new(&staged, &target) {
                // 若編輯器在兩次改名之間建立檔案，保留該檔案。
                return Err(if destination_exists(&error, &target) {
                    edited()
                } else {
                    format!("無法發佈 {}：{error}", change.name).into()
                });
            }
        }
        Ok(())
    }

    pub(super) fn mark_committed(&mut self) -> Result<(), String> {
        self.journal.committed = true;
        self.write_marker()
    }

    fn write_marker(&self) -> Result<(), String> {
        write_atomic(
            self.marker,
            &serde_json::to_vec(&self.journal).map_err(message)?,
        )
    }

    pub(super) fn recover(self, committed: bool) -> Result<(), String> {
        if !committed && !self.journal.committed {
            for (index, change) in self.journal.changes.iter().enumerate().rev() {
                self.restore_change(change, self.paths(index, change))
                    .map_err(|error| format!("無法復原 {}：{error}", change.name))?;
            }
        }
        fs::remove_file(self.marker).map_err(message)?;
        self.clear_stages();
        Ok(())
    }

    fn restore_change(&self, change: &Change, paths: Paths) -> Result<(), String> {
        let Paths {
            target,
            moved,
            staged,
            ..
        } = paths;
        let published = if staged.try_exists().map_err(message)? {
            match fs::symlink_metadata(&target) {
                // 尚未發佈，或還原期間已有編輯器接手這個路徑。
                Ok(_) => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(message(error)),
            }
        } else {
            #[cfg(test)]
            super::tests::save_from_editor(&target);
            let current = match open_for_move(&target) {
                Ok(file) => file,
                // 保留發佈後使用者刪除檔案的結果。
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(message(error)),
            };
            if let Some(expected) = change.stage.as_ref().and_then(|stage| stage.identity) {
                if file_identity(&current).map_err(message)? != expected {
                    return Ok(());
                }
            }
            // 以同一句柄核對內容及還原。超出讀取上限時保留日誌與原檔。
            let bytes = read_bounded_file(&current, MAX_BYTES).map_err(message)?;
            if digest(&bytes)? != change.after {
                return Ok(());
            }
            Some(current)
        };
        let original = match &change.before {
            Some(before) => match open_for_move(&moved) {
                Ok(file) if matches(&file, before)? => Some(file),
                Ok(_) => return Err("復原檔案校驗失敗".into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    return Err("缺少復原原檔".into());
                }
                Err(error) => return Err(message(error)),
            },
            None => None,
        };
        if let Some(current) = published {
            // 暫存名稱再度出現，表示還原中斷後可以補回已移走的原檔。
            move_open_file(&current, &staged).map_err(message)?;
        }
        if let Some(original) = original {
            if let Err(error) = move_open_file(&original, &target) {
                if !destination_exists(&error, &target) {
                    return Err(message(error));
                }
            }
        }
        Ok(())
    }

    fn clear_stages(&self) {
        for (index, change) in self.journal.changes.iter().enumerate() {
            let paths = self.paths(index, change);
            let _ = fs::remove_file(paths.moved);
            let _ = fs::remove_file(paths.staged);
            if let Some(directory) = paths.temporary {
                let _ = fs::remove_dir(directory);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAME: &str = "dictionary";

    fn prepare<'a>(root: &'a Path, marker: &'a Path) -> Publication<'a> {
        fs::write(root.join(NAME), b"original").unwrap();
        let entries = vec![(NAME, &b"update"[..], Some(digest(b"original").unwrap()))];
        Publication::prepare(root, marker, entries).unwrap()
    }

    fn read<'a>(root: &'a Path, marker: &'a Path) -> Publication<'a> {
        Publication::read(root, marker, |name| name == NAME)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn interrupted_publication_and_interrupted_rollback_fill_the_gap() {
        for rollback in [false, true] {
            let root = crate::tests::fixture_dir("journal-gap");
            let marker = root.join("pending");
            let pending = prepare(&root, &marker);
            let paths = pending.paths(0, &pending.journal.changes[0]);
            let next = if rollback {
                assert!(pending.publish().is_ok());
                &paths.staged
            } else {
                &paths.moved
            };
            let file = open_for_move(&paths.target).unwrap();
            move_open_file(&file, next).unwrap();
            drop(file);
            assert!(!paths.target.exists());
            drop(pending);

            read(&root, &marker).recover(false).unwrap();
            assert_eq!(fs::read(&paths.target).unwrap(), b"original");
            assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
            crate::tests::remove_fixture(&root);
        }
    }

    #[test]
    fn atomic_editor_save_during_publication_gap_is_kept() {
        let root = crate::tests::fixture_dir("journal-racing-save");
        let marker = root.join("pending");
        let pending = prepare(&root, &marker);
        let paths = pending.paths(0, &pending.journal.changes[0]);
        let original = open_for_move(&paths.target).unwrap();
        assert!(crate::project_files::replace_file(&paths.target, b"held").is_err());
        move_open_file(&original, &paths.moved).unwrap();
        drop(original);

        crate::project_files::replace_file(&paths.target, b"edited after original moved").unwrap();
        assert!(publish_new(&paths.staged, &paths.target).is_err());
        drop(pending);
        read(&root, &marker).recover(false).unwrap();
        assert_eq!(
            fs::read(&paths.target).unwrap(),
            b"edited after original moved"
        );
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn recovery_leaves_later_deletions_and_retains_a_committed_snapshot() {
        let root = crate::tests::fixture_dir("journal-retry");
        let marker = root.join("pending");
        let mut pending = prepare(&root, &marker);
        assert!(pending.publish().is_ok());
        fs::remove_file(root.join(NAME)).unwrap();
        drop(pending);
        read(&root, &marker).recover(false).unwrap();
        assert!(!root.join(NAME).exists());
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

        pending = prepare(&root, &marker);
        assert!(pending.publish().is_ok());
        pending.mark_committed().unwrap();
        drop(pending);
        read(&root, &marker).recover(false).unwrap();
        assert_eq!(fs::read(root.join(NAME)).unwrap(), b"update");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn rollback_keeps_pending_publication_when_original_is_unavailable() {
        let root = crate::tests::fixture_dir("journal-missing-original");
        let marker = root.join("pending");
        let pending = prepare(&root, &marker);
        let paths = pending.paths(0, &pending.journal.changes[0]);
        pending.publish().unwrap_or_else(|_| panic!("發佈失敗"));
        let unavailable = root.join("unavailable");
        fs::rename(&paths.moved, &unavailable).unwrap();
        let journal = fs::read(&marker).unwrap();
        drop(pending);

        assert!(read(&root, &marker).recover(false).is_err());
        assert_eq!(fs::read(&marker).unwrap(), journal);
        assert_eq!(fs::read(&paths.target).unwrap(), b"update");

        fs::rename(unavailable, paths.moved).unwrap();
        read(&root, &marker).recover(false).unwrap();
        assert_eq!(fs::read(paths.target).unwrap(), b"original");
        assert!(!marker.exists());
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn rollback_keeps_original_when_published_bytes_cannot_be_checked() {
        let root = crate::tests::fixture_dir("journal-unchecked-target");
        let marker = root.join("pending");
        let pending = prepare(&root, &marker);
        let paths = pending.paths(0, &pending.journal.changes[0]);
        pending.publish().unwrap_or_else(|_| panic!("發佈失敗"));
        OpenOptions::new()
            .write(true)
            .open(&paths.target)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        let journal = fs::read(&marker).unwrap();
        drop(pending);

        assert!(read(&root, &marker).recover(false).is_err());
        assert_eq!(fs::read(&marker).unwrap(), journal);
        assert_eq!(fs::read(&paths.moved).unwrap(), b"original");
        assert_eq!(fs::metadata(&paths.target).unwrap().len(), MAX_BYTES + 1);

        fs::write(&paths.target, b"update").unwrap();
        read(&root, &marker).recover(false).unwrap();
        assert_eq!(fs::read(paths.target).unwrap(), b"original");
        assert!(!marker.exists());
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn rollback_keeps_staged_bytes_when_the_original_cannot_fill_the_gap() {
        let root = crate::tests::fixture_dir("journal-unfilled-gap");
        let marker = root.join("pending");
        let pending = prepare(&root, &marker);
        let paths = pending.paths(0, &pending.journal.changes[0]);
        let unavailable = root.join("unavailable");
        fs::rename(&paths.target, &unavailable).unwrap();
        let journal = fs::read(&marker).unwrap();
        drop(pending);

        assert!(read(&root, &marker).recover(false).is_err());
        assert_eq!(fs::read(&marker).unwrap(), journal);
        assert_eq!(fs::read(&paths.staged).unwrap(), b"update");
        assert!(!paths.target.exists());

        fs::rename(unavailable, paths.moved).unwrap();
        read(&root, &marker).recover(false).unwrap();
        assert_eq!(fs::read(paths.target).unwrap(), b"original");
        assert!(!marker.exists());
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn rollback_leaves_a_different_file_with_the_same_contents() {
        let root = crate::tests::fixture_dir("journal-same-content");
        let marker = root.join("pending");
        let pending = prepare(&root, &marker);
        let stage = pending.journal.changes[0].stage.as_ref().unwrap();
        if stage.identity.is_some() {
            assert!(pending.publish().is_ok());
            let target = root.join(NAME);
            crate::project_files::replace_file(&target, b"update").unwrap();
            drop(pending);
            read(&root, &marker).recover(false).unwrap();
            assert_eq!(fs::read(target).unwrap(), b"update");
            assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        }
        crate::tests::remove_fixture(&root);
    }
}
