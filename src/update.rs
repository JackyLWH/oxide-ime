//! 由維護程序以登入者權限同步已選擇的公開來源。
mod artifacts;
#[cfg(feature = "private-discord")]
pub(crate) mod discord;
mod download;
mod files;
#[cfg(feature = "dictionary-build")]
pub(crate) mod generate;
#[cfg(any(test, feature = "dictionary-build"))]
mod jyutping;
#[cfg(any(test, feature = "dictionary-build"))]
mod ranking;
pub(crate) mod release;
#[cfg(any(test, feature = "dictionary-build", feature = "private-discord"))]
mod s2t;
pub(crate) mod settings;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::diagnostics::{self, Level};
use crate::dictionary::Dictionary;
use crate::public_data;

use crate::simplify::Converter;
use download::Download;
pub(crate) use files::{digest, initial_baseline_bytes, publication_reader, write_atomic};

const GROUP_FILES: [&[&str]; settings::GROUPS.len()] = [
    &[public_data::CANGJIE],
    &[public_data::STROKE],
    &[public_data::JYUTPING, public_data::JYUTPING_WORDS],
    &[public_data::CHARACTERS, public_data::PHRASES],
    &[public_data::S2T_PHRASES],
    &[public_data::RANKING],
];

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

#[derive(Clone, Debug)]
enum Failure {
    Changed(Vec<String>),
    Download(String),
    Recovery(String),
    Other(String),
}

impl From<String> for Failure {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<Failure> for String {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Changed(names) => format!("檔案已更改：{}", names.join("、")),
            Failure::Download(error) | Failure::Recovery(error) | Failure::Other(error) => error,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct UpdateError {
    reason: &'static str,
    detail: String,
}

impl UpdateError {
    fn new(reason: &'static str, detail: impl std::fmt::Display) -> Self {
        Self {
            reason,
            detail: detail.to_string(),
        }
    }
}

impl From<&'static str> for UpdateError {
    fn from(reason: &'static str) -> Self {
        Self::new(reason, reason)
    }
}

impl From<UpdateError> for String {
    fn from(error: UpdateError) -> Self {
        error.detail
    }
}

fn exclusive(folder: &Path) -> Result<File, String> {
    fs::create_dir_all(folder).map_err(message)?;
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(folder.join(".update-lock"))
        .map_err(|error| format!("無法取得公用資料更新鎖：{error}"))
}

pub(crate) fn with_dictionary_reset<T>(
    data: &Path,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _lock = exclusive(&data.join("setting"))?;
    files::with_dictionary_writer(data, operation)
}

struct Update<'a> {
    data: &'a Path,
    setting: &'a Path,
    source: Download,
}

fn validate(names: &[&str], values: &[String]) -> Result<(), String> {
    use public_data::*;
    if values.len() != names.len()
        || values
            .iter()
            .any(|text| text.len() as u64 > MAX_BYTES || text.contains('\0'))
    {
        return Err("字庫檔案不完整、含空字元或超過上限".into());
    }
    match names {
        [CANGJIE] => {
            if values[0].lines().count() < 70_000 {
                return Err("倉頡碼表不完整".into());
            }
            Dictionary::parse([(CANGJIE, values[0].as_str())])?;
        }
        [STROKE] => validate_stroke(&values[0])?,
        [JYUTPING, JYUTPING_WORDS] => {
            crate::homophone::Data::from_public_json(&values[0])?;
            let Ordered(words): Ordered<Ordered<u32>> =
                serde_json::from_str(&values[1]).map_err(message)?;
            if words.len() < 50_000
                || words.iter().any(|(word, Ordered(readings))| {
                    let Some(length) = crate::smart::word_length(word) else {
                        return true;
                    };
                    readings.is_empty()
                        || readings.iter().any(|(reading, _)| {
                            reading.split(' ').count() != length
                                || !reading.split(' ').all(crate::smart::valid_word_syllable)
                        })
                })
            {
                return Err("粵拼詞庫不完整或詞音無效".into());
            }
        }
        [CHARACTERS, PHRASES] => {
            Converter::new(&values[0], &values[1])?;
        }
        [S2T_PHRASES] => {
            let Ordered(entries): Ordered<String> =
                serde_json::from_str(&values[0]).map_err(message)?;
            if entries.len() < 40_000
                || entries.iter().any(|(key, value)| {
                    key.is_empty() || value.is_empty() || key.contains('\0') || value.contains('\0')
                })
            {
                return Err("簡轉繁詞組不完整或含無效詞條".into());
            }
        }
        [RANKING] => {
            if values[0].lines().count() < 1000 {
                return Err("常用字表不完整".into());
            }
            crate::dictionary::Ranking::parse(&values[0])?;
        }
        _ => return Err("不支援的字庫組合".into()),
    }
    Ok(())
}

fn validate_stroke(contents: &str) -> Result<(), String> {
    let mut entries = contents
        .lines()
        .skip_while(|line| line.trim() != "...")
        .skip(1)
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'));
    let count = entries.try_fold(0usize, |count, line| {
        let (text, code) = line.split_once('\t').ok_or("筆劃碼表缺少字碼")?;
        if text.is_empty()
            || text.chars().any(char::is_control)
            || code.is_empty()
            || !code.bytes().all(|key| b"hspnz".contains(&key))
        {
            return Err("筆劃碼表有無效詞條");
        }
        Ok(count + 1)
    })?;
    if count < 70_000 {
        return Err("筆劃碼表不完整".into());
    }
    let base = Dictionary::parse([(public_data::CANGJIE, "...\n日\ta\n")])?;
    Dictionary::parse_stroke(contents, &base)?;
    Ok(())
}

pub(crate) fn recover_pending(data: &Path, setting: &Path) -> Result<bool, String> {
    files::recover(data, setting)
}

pub(crate) struct Updated {
    outcome: &'static str,
    record: String,
}

fn status(changed: bool, revision: &str) -> Updated {
    let outcome = if changed { "已套用" } else { "已是最新" };
    Updated {
        outcome,
        record: format!("{outcome}（{revision}）"),
    }
}

pub(crate) enum GroupStatus {
    Success(Updated),
    Disabled,
    Changed(Vec<String>),
    Failed(UpdateError),
    RecoveryIncomplete(String),
    NotRun(UpdateError),
}

impl GroupStatus {
    pub(crate) fn failed(&self) -> bool {
        !matches!(self, Self::Success(_) | Self::Disabled)
    }

    pub(crate) fn popup_text(&self) -> String {
        match self {
            Self::Success(update) => update.outcome.into(),
            Self::Disabled => "已停用更新".into(),
            Self::Changed(names) => format!(
                "已取消此組更新，檔案已更改或刪除（{}）。可在定期更新設定中停用此組更新。",
                names.join("、")
            ),
            Self::Failed(error) => format!("更新失敗，已保留上一版（{}）", error.reason),
            Self::RecoveryIncomplete(_) => "未能完成復原，已停止後續更新並保留復原紀錄".into(),
            Self::NotRun(error) => format!("未執行更新（{}）", error.reason),
        }
    }

    fn record(&self) -> String {
        match self {
            Self::Success(update) => update.record.clone(),
            Self::Failed(error) => format!("更新失敗，已保留上一版（{}）", error.detail),
            Self::RecoveryIncomplete(detail) => {
                format!("未能完成復原，已停止後續更新並保留復原紀錄（{detail}）")
            }
            Self::NotRun(error) => format!("未執行更新（{}）", error.detail),
            _ => self.popup_text(),
        }
    }
}

pub(crate) struct GroupReport {
    pub(crate) label: &'static str,
    pub(crate) status: GroupStatus,
}

pub(crate) struct Report(pub(crate) Vec<GroupReport>);

impl Report {
    pub(crate) fn not_run(error: UpdateError) -> Self {
        Self(
            settings::LABELS
                .into_iter()
                .map(|label| GroupReport {
                    label,
                    status: GroupStatus::NotRun(error.clone()),
                })
                .collect(),
        )
    }

    pub(crate) fn failed(&self) -> bool {
        self.0.iter().any(|group| group.status.failed())
    }

    fn record(&self) -> String {
        self.0
            .iter()
            .map(|group| format!("{}　{}\n", group.label, group.status.record()))
            .collect()
    }

    pub(crate) fn status(&self) -> Result<(), String> {
        if self.failed() {
            Err("部分公用資料更新失敗，詳見 last-update.txt".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Progress {
    pub(crate) index: usize,
    pub(crate) label: &'static str,
    pub(crate) enabled: bool,
}

pub(super) fn run(root: &Path, progress: impl FnMut(Progress)) -> Result<Report, UpdateError> {
    let result = update_enabled_groups(root, progress);
    let success = result.as_ref().is_ok_and(|report| !report.failed());
    diagnostics::event(
        if success {
            diagnostics::Level::Info
        } else {
            diagnostics::Level::Error
        },
        "update",
        "run",
        &[("ok", i64::from(success))],
    );
    result
}

fn update_enabled_groups(
    root: &Path,
    mut progress: impl FnMut(Progress),
) -> Result<Report, UpdateError> {
    let snapshot = std::cell::OnceCell::new();
    let data = crate::project_files::user_data(root)
        .map_err(|error| UpdateError::new("無法取得資料目錄，請確認資料目錄設定", error))?;
    let setting = data.join("setting");
    let _lock = exclusive(&setting)
        .map_err(|error| UpdateError::new("無法開始更新，請確認資料目錄可寫入或稍後再試", error))?;
    if !files::recover(&data, &setting)
        .map_err(|error| UpdateError::new("上一批字庫未能完成復原", error))?
    {
        return Err("另一個程序正在讀取或復原字庫，請稍後再試".into());
    }
    let policy = match settings::read_policy(&setting) {
        Ok(policy) => policy,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && !crate::project_files::installed(root) =>
        {
            settings::Policy::default_for(false)
        }
        Err(error) => return Err(UpdateError::new("無法讀取定期更新設定", error)),
    };
    if !policy.valid {
        return Err("公用資料更新選項無效".into());
    }
    let context = Update {
        data: &data,
        setting: &setting,
        source: Download::new(&setting)
            .map_err(|error| UpdateError::new("無法使用 Windows 下載工具", error))?,
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| UpdateError::new("無法取得系統時間", error))?
        .as_secs();
    let mut report = Report(Vec::with_capacity(GROUP_FILES.len()));
    let mut recovery_blocked = false;
    for (index, ((key, names), enabled)) in settings::GROUPS
        .into_iter()
        .zip(GROUP_FILES)
        .zip(policy.selected)
        .enumerate()
    {
        let label = settings::LABELS[index];
        progress(Progress {
            index,
            label,
            enabled,
        });
        let started = Instant::now();
        let status = if !enabled {
            GroupStatus::Disabled
        } else if recovery_blocked {
            GroupStatus::NotRun("上一組字庫尚未完成復原".into())
        } else {
            match files::check_sources(&data, names).and_then(|verified| {
                let snapshot = snapshot
                    .get_or_init(|| artifacts::Snapshot::fetch(&context))
                    .as_ref()
                    .map_err(Clone::clone)?;
                snapshot.apply(&context, names, &verified)
            }) {
                Ok(result) => GroupStatus::Success(result),
                Err(Failure::Download(error)) => {
                    GroupStatus::Failed(UpdateError::new("未能下載來源資料，請稍後再試", error))
                }
                Err(Failure::Other(error)) => GroupStatus::Failed(UpdateError::new(
                    "未能驗證或儲存更新資料，可查看更新紀錄",
                    error,
                )),
                Err(Failure::Recovery(error)) => {
                    recovery_blocked = true;
                    GroupStatus::RecoveryIncomplete(error)
                }
                Err(Failure::Changed(files)) => GroupStatus::Changed(files),
            }
        };
        let ok = !status.failed();
        diagnostics::event(
            if ok { Level::Info } else { Level::Error },
            "update",
            key,
            &[
                ("enabled", i64::from(enabled)),
                ("ok", i64::from(ok)),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
        report.0.push(GroupReport { label, status });
    }
    let log = format!("UTC Unix 時間 {timestamp}\n{}", report.record());
    write_atomic(&setting.join("last-update.txt"), log.as_bytes())
        .map_err(|error| UpdateError::new("無法儲存更新紀錄，請確認資料目錄可寫入", error))?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictionary_update_result_shows_outcomes_without_source_revisions() {
        let revision = "0123456789abcdef0123456789abcdef01234567";
        let report = Report(vec![
            GroupReport {
                label: "倉頡",
                status: GroupStatus::Success(status(true, revision)),
            },
            GroupReport {
                label: "筆劃",
                status: GroupStatus::Success(status(false, revision)),
            },
        ]);

        assert_eq!(report.0[0].status.popup_text(), "已套用");
        assert_eq!(report.0[1].status.popup_text(), "已是最新");
        assert_eq!(report.record().matches(revision).count(), 2);
    }

    #[test]
    fn dictionary_update_result_hides_technical_failure_details() {
        let detail = "https://raw.githubusercontent.com/example/0123456789abcdef/table：0x80004005";
        let report = Report(vec![
            GroupReport {
                label: "粵拼",
                status: GroupStatus::Failed(UpdateError::new(
                    "未能下載來源資料，請稍後再試",
                    detail,
                )),
            },
            GroupReport {
                label: "繁轉簡",
                status: GroupStatus::RecoveryIncomplete(detail.into()),
            },
            GroupReport {
                label: "簡轉繁",
                status: GroupStatus::NotRun(UpdateError::new("無法讀取定期更新設定", detail)),
            },
            GroupReport {
                label: "常用字及字頻",
                status: GroupStatus::Changed(vec!["common-rank.txt".into()]),
            },
        ]);

        let [failure, recovery, not_run, changed] =
            std::array::from_fn(|index| report.0[index].status.popup_text());
        for text in [&failure, &recovery, &not_run, &changed] {
            assert!(!text.contains("0123456789abcdef"), "{text}");
            assert!(!text.contains("0x80004005"), "{text}");
        }
        assert!(failure.starts_with("更新失敗，已保留上一版"));
        assert!(failure.contains("未能下載來源資料"));
        assert!(recovery.starts_with("未能完成復原"));
        assert!(not_run.starts_with("未執行更新"));
        assert!(not_run.contains("無法讀取定期更新設定"));
        assert!(changed.contains(public_data::RANKING));
        assert_eq!(report.record().matches(detail).count(), 3);
    }

    #[test]
    fn manual_development_update_skips_ranking_updates_without_a_saved_policy() {
        let root = crate::tests::fixture_dir("default-manual-update");
        let data = root.join("data");
        fs::create_dir_all(data.join("setting")).unwrap();
        // 空基準讓其他已選組別在下載前停下。
        fs::write(data.join(".initialized"), r#"{"format":1,"sha256":{}}"#).unwrap();
        let report = run(&root, |_| {}).unwrap();
        assert!(report.0.iter().any(|group| {
            group.label == "常用字及字頻" && group.status.popup_text() == "已停用更新"
        }));
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn manually_checks_a_bom_policy_when_the_interval_is_disabled() {
        let root = crate::tests::fixture_dir("audit-manual-bom");
        let data = root.join("data");
        let setting = data.join("setting");
        fs::create_dir_all(&setting).unwrap();
        // 字頻更新仍須在發出任何網絡請求前檢查原有排名。
        fs::write(data.join(".initialized"), r#"{"format":1,"sha256":{}}"#).unwrap();
        fs::write(setting.join("update-policy.txt"), "\u{feff}ranking\r\n").unwrap();
        fs::write(setting.join("update-interval.txt"), "\u{feff}0\r\n").unwrap();
        let report = run(&root, |_| {}).unwrap();
        assert!(report.failed());
        assert!(matches!(
            &report.0.last().unwrap().status,
            GroupStatus::Changed(names) if names.as_slice() == [public_data::RANKING]
        ));
        assert!(report
            .0
            .last()
            .unwrap()
            .status
            .popup_text()
            .starts_with("已取消此組更新"));
        assert!(report.0.iter().any(|group| {
            group.label == "繁轉簡" && group.status.popup_text() == "已停用更新"
        }));
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn modified_stroke_table_is_reported_without_downloading() {
        let root = crate::tests::fixture_dir("stroke-update-modified");
        let data = root.join("data");
        let setting = data.join("setting");
        let dictionaries = data.join("dictionaries");
        fs::create_dir_all(&setting).unwrap();
        fs::create_dir_all(&dictionaries).unwrap();
        fs::write(data.join(".initialized"), r#"{"format":1,"sha256":{}}"#).unwrap();
        let stroke = dictionaries.join(public_data::STROKE);
        fs::write(&stroke, b"edited").unwrap();
        fs::write(setting.join("update-policy.txt"), "stroke\n").unwrap();
        let mut seen = Vec::new();
        let report = run(&root, |progress| seen.push(progress.label)).unwrap();
        assert!(report.failed());
        assert_eq!(seen, settings::LABELS);
        let stroke_result = report.0.iter().find(|group| group.label == "筆劃").unwrap();
        let text = stroke_result.status.popup_text();
        assert!(text.starts_with("已取消此組更新"));
        assert!(text.contains(public_data::STROKE));
        assert_eq!(fs::read(stroke).unwrap(), b"edited");
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn stroke_update_validates_the_packaged_table_and_rejects_truncation() {
        let stroke = include_str!("../assets/templates/stroke.dict.yaml");
        validate_stroke(stroke).unwrap();
        let small = stroke.lines().take(100).collect::<Vec<_>>().join("\n");
        assert!(validate_stroke(&small).is_err());
    }
}
