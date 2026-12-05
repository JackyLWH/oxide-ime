//! 由維護程序以登入者權限同步已選擇的公開來源。
#[cfg(feature = "private-discord")]
pub(crate) mod discord;
mod download;
mod files;
mod jyutping;
mod ranking;
pub(crate) mod release;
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
pub(crate) use files::{
    digest, initial_baseline_bytes, publication_reader, seed_new_templates, write_atomic,
};

const OPENCC: &str = "BYVoid/OpenCC";
const RIME: &str = "rime/rime-cantonese";
const CANCLID: &str = "CanCLID/rime-cantonese-upstream";
const CANGJIE: &str = "Arthurmcarthur/Cangjie3-Plus";
const STROKE: &str = "rime/rime-stroke";

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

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

impl Update<'_> {
    fn publish(&self, files: &[(&str, &[u8])]) -> Result<bool, Failure> {
        files::replace(self.data, self.setting, files, &[])
    }
}

fn opencc(update: &Update<'_>) -> Result<Updated, Failure> {
    let source = update.source.latest(OPENCC, "master")?;
    let characters = source.file("data/dictionary/TSCharacters.txt")?;
    let phrases = source.file("data/dictionary/TSPhrases.txt")?;
    Converter::new(&characters, &phrases)?;
    let changed = update.publish(&[
        (public_data::CHARACTERS, characters.as_bytes()),
        (public_data::PHRASES, phrases.as_bytes()),
    ])?;
    Ok(status(changed, &source.sha))
}

fn s2t(update: &Update<'_>) -> Result<Updated, Failure> {
    let rules = files::read_build_inputs(update.data, public_data::S2T_RULES)?;
    let source = update.source.latest(OPENCC, "master")?;
    let build = s2t::build(
        &source.file("data/dictionary/STPhrases.txt")?,
        rules.each_ref().map(String::as_str),
    )?;
    let inputs: [_; 3] = std::array::from_fn(|i| (public_data::S2T_RULES[i], rules[i].as_str()));
    let changed = files::replace(
        update.data,
        update.setting,
        &[(public_data::S2T_PHRASES, build.json.as_bytes())],
        &inputs,
    )?;
    let report = status(changed, &source.sha);
    #[cfg(feature = "private-discord")]
    let report = {
        let mut report = report;
        let notice = discord::notify_s2t(update.setting, &update.source.curl, &build.choices);
        match notice {
            Ok(Some(count)) => report
                .record
                .push_str(&format!("。已向 Discord 通知 {count} 個雙候選詞組")),
            Ok(None) => (),
            Err(error) => {
                diagnostics::event(Level::Warning, "update", "s2t_discord_notify_failed", &[]);
                report
                    .record
                    .push_str(&format!("。Discord 通知未完成（{error}）"));
            }
        }
        report
    };
    Ok(report)
}

fn jyutping(update: &Update<'_>) -> Result<Updated, Failure> {
    let rime = update.source.latest(RIME, "main")?;
    let canclid = update.source.latest(CANCLID, "main")?;
    let yaml = rime.file("jyut6ping3.words.dict.yaml")?;
    let essay = rime.file("essay-cantonese.txt")?;
    let characters = jyutping::build(&canclid.file("char.csv")?, &yaml)?;
    let words = jyutping::build_words(&yaml, &essay, &characters)?;
    let changed = update.publish(&[
        (public_data::JYUTPING, characters.as_bytes()),
        (public_data::JYUTPING_WORDS, words.as_bytes()),
    ])?;
    Ok(status(
        changed,
        &format!("Rime {}，CanCLID {}", rime.sha, canclid.sha),
    ))
}

pub(super) fn rebuild_jyutping(csv: &Path, words: &Path, destination: &Path) -> Result<(), String> {
    let contents = jyutping::build(&read_source(csv)?, &read_source(words)?)?;
    // 開發用匯出只接受新路徑。正式更新由資料保護流程發佈。
    crate::project_files::write_new_file(destination, contents.as_bytes()).map_err(message)
}

pub(super) fn rebuild_jyutping_words(
    yaml: &Path,
    essay: &Path,
    characters: &Path,
    destination: &Path,
) -> Result<(), String> {
    let contents = jyutping::build_words(
        &read_source(yaml)?,
        &read_source(essay)?,
        &read_source(characters)?,
    )?;
    crate::project_files::write_new_file(destination, contents.as_bytes()).map_err(message)
}

fn read_source(path: &Path) -> Result<String, String> {
    crate::project_files::read_text_bounded(path, public_data::MAX_BYTES).map_err(message)
}

pub(super) fn rebuild_ranking(
    root: &Path,
    source: &Path,
    destination: &Path,
) -> Result<(), String> {
    let corpus = crate::project_files::user_data(root)?
        .join("dictionaries")
        .join(public_data::NAER_COUNTS);
    let contents = ranking::build(&read_source(source)?, &read_source(&corpus)?)?;
    crate::project_files::write_new_file(destination, contents.as_bytes()).map_err(message)
}

fn cangjie_yaml(source: &str, sha: &str) -> Result<String, String> {
    let mut lines = source.trim_start_matches('\u{feff}').lines();
    if lines.next() != Some("encode=UTF-8") {
        return Err("Cangjie3-Plus 碼表編碼不符".into());
    }
    let mut lines = lines.skip_while(|line| *line != "[DATA]");
    if lines.next().is_none() {
        return Err("Cangjie3-Plus 缺少碼表正文".into());
    }
    let mut yaml =
        format!("# Cangjie3-Plus，來源修訂 {sha}\n---\nname: cangjie3\nsort: original\n...\n");
    let mut count = 0;
    for line in lines.filter(|line| !line.is_empty()) {
        let (code, text) = line
            .split_once([' ', '\t'])
            .ok_or("Cangjie3-Plus 缺少字詞")?;
        // 全形空格也是一個字詞。
        let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
        if code.is_empty()
            || code.len() > 6
            || !code.bytes().all(|b| b.is_ascii_lowercase())
            || text.is_empty()
            || text.contains(['\t', '\0'])
        {
            return Err("Cangjie3-Plus 碼表有無效詞條".into());
        }
        yaml.push_str(text);
        yaml.push('\t');
        yaml.push_str(code);
        yaml.push('\n');
        count += 1;
    }
    if count < 70_000 {
        return Err("Cangjie3-Plus 碼表不完整".into());
    }
    Dictionary::parse([(public_data::CANGJIE, yaml.as_str())])?;
    Ok(yaml)
}

fn cangjie(update: &Update<'_>) -> Result<Updated, Failure> {
    let source = update.source.latest(CANGJIE, "master")?;
    let contents = cangjie_yaml(&source.file("cj3.txt")?, &source.sha)?;
    let changed = update.publish(&[(public_data::CANGJIE, contents.as_bytes())])?;
    Ok(status(changed, &source.sha))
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

fn stroke(update: &Update<'_>) -> Result<Updated, Failure> {
    let source = update.source.latest(STROKE, "master")?;
    let contents = source.file("stroke.dict.yaml")?;
    validate_stroke(&contents)?;
    let changed = update.publish(&[(public_data::STROKE, contents.as_bytes())])?;
    Ok(status(changed, &source.sha))
}

pub(super) fn stage_cangjie(folder: &Path) -> Result<(), String> {
    let _lock = exclusive(folder)?;
    files::recover_snapshot(folder)?;
    let download = Download::new(folder)?;
    let source = download.latest(CANGJIE, "master")?;
    let contents = cangjie_yaml(&source.file("cj3.txt")?, &source.sha)?;
    let license = source.file("LICENSE")?;
    if !license.starts_with("MIT License") {
        return Err("Cangjie3-Plus 授權檔案與預期不符".into());
    }
    files::replace_snapshot(folder, contents.as_bytes(), license.as_bytes())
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
    type Refresh = fn(&Update<'_>) -> Result<Updated, Failure>;
    let groups: &[(&[&str], Refresh); settings::GROUPS.len()] = &[
        (&[public_data::CANGJIE], cangjie),
        (&[public_data::STROKE], stroke),
        (
            &[public_data::JYUTPING, public_data::JYUTPING_WORDS],
            jyutping,
        ),
        (&[public_data::CHARACTERS, public_data::PHRASES], opencc),
        (
            &[
                public_data::S2T_PHRASES,
                public_data::S2T_RULES[0],
                public_data::S2T_RULES[1],
                public_data::S2T_RULES[2],
            ],
            s2t,
        ),
        (
            &[public_data::RANKING, public_data::NAER_COUNTS],
            ranking::update,
        ),
    ];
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
    let mut report = Report(Vec::with_capacity(groups.len()));
    let mut recovery_blocked = false;
    for (index, ((key, &(names, refresh)), enabled)) in settings::GROUPS
        .into_iter()
        .zip(groups)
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
            match files::check_sources(&data, names).and_then(|()| refresh(&context)) {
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
            GroupStatus::Changed(names) if names == &[public_data::RANKING, public_data::NAER_COUNTS]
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

    #[test]
    fn failed_snapshot_publication_keeps_previous_license() {
        let folder = crate::tests::fixture_dir("audit-snapshot-failure");
        let dictionary = folder.join(public_data::CANGJIE);
        fs::write(folder.join("LICENSE.txt"), b"previous license").unwrap();
        fs::write(&dictionary, b"previous dictionary").unwrap();
        let previous = OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&dictionary)
            .unwrap();
        assert!(
            files::replace_snapshot(&folder, b"updated dictionary", b"updated license").is_err()
        );
        assert_eq!(
            fs::read(folder.join("LICENSE.txt")).unwrap(),
            b"previous license"
        );
        assert_eq!(fs::read(&dictionary).unwrap(), b"previous dictionary");
        drop(previous);
        files::replace_snapshot(&folder, b"updated dictionary", b"updated license").unwrap();
        assert_eq!(
            fs::read(folder.join("LICENSE.txt")).unwrap(),
            b"updated license"
        );
        assert_eq!(fs::read(&dictionary).unwrap(), b"updated dictionary");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 2);
        crate::tests::remove_fixture(&folder);
    }
}
