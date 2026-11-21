//! 由維護程序以登入者權限同步已選擇的公開來源。
#[cfg(feature = "private-discord")]
pub(crate) mod discord;
mod files;
mod jyutping;
mod ranking;
mod s2t;
pub(crate) mod settings;

use std::fs::{self, File, OpenOptions};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::diagnostics::{self, Level};
use crate::dictionary::Dictionary;
use crate::public_data;

use crate::simplify::Converter;
use crate::win32::hidden_command;
use files::Failure;
pub(crate) use files::{digest, publication_reader, register_initial_sources, write_atomic};

const OPENCC: &str = "BYVoid/OpenCC";
const RIME: &str = "rime/rime-cantonese";
const CANCLID: &str = "CanCLID/rime-cantonese-upstream";
const CANGJIE: &str = "Arthurmcarthur/Cangjie3-Plus";

fn message(error: impl std::fmt::Display) -> String {
    error.to_string()
}

struct Download {
    folder: PathBuf,
    curl: PathBuf,
}

impl Download {
    fn new(folder: &Path) -> Result<Self, String> {
        let windows = std::env::var_os("SystemRoot")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or("找不到 Windows 目錄")?;
        Ok(Self {
            folder: folder.to_owned(),
            curl: windows.join("System32/curl.exe"),
        })
    }

    fn get(&self, url: &str) -> Result<String, String> {
        let path = self.folder.join(".download");
        let result = (|| {
            let output = hidden_command(&self.curl)
                .args([
                    "--disable",
                    "--fail",
                    "--silent",
                    "--show-error",
                    "--location",
                    "--max-redirs",
                    "3",
                    "--proto",
                    "=https",
                    "--proto-redir",
                    "=https",
                    "--connect-timeout",
                    "10",
                    "--max-time",
                    "45",
                    "--retry",
                    "2",
                    "--retry-delay",
                    "1",
                    "--retry-max-time",
                    "50",
                    "--max-filesize",
                ])
                .arg(public_data::MAX_BYTES.to_string())
                .arg("--output")
                .arg(&path)
                .args(["--user-agent", "OxideIme-PublicData/1", "--", url])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .map_err(message)?;
            if !output.status.success() {
                diagnostics::event(
                    Level::Warning,
                    "update",
                    "download_error",
                    &[("curl_exit", i64::from(output.status.code().unwrap_or(-1)))],
                );
                return Err(format!(
                    "{url}：{}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ));
            }
            if fs::metadata(&path).map_err(message)?.len() > public_data::MAX_BYTES {
                return Err(format!("{url} 超過公用資料大小上限"));
            }
            fs::read_to_string(&path).map_err(message)
        })();
        let _ = fs::remove_file(path);
        result
    }

    fn latest(&self, repo: &'static str, branch: &str) -> Result<Revision<'_>, String> {
        let url = format!("https://api.github.com/repos/{repo}/commits/{branch}");
        let source = self.get(&url)?;
        let json: serde_json::Value = serde_json::from_str(&source).map_err(message)?;
        let sha = json["sha"]
            .as_str()
            .filter(|value| value.len() == 40 && value.bytes().all(|ch| ch.is_ascii_hexdigit()))
            .ok_or("GitHub 修訂編號無效")?;
        Ok(Revision {
            download: self,
            repo,
            sha: sha.to_owned(),
        })
    }
}

struct Revision<'a> {
    download: &'a Download,
    repo: &'static str,
    sha: String,
}

impl Revision<'_> {
    fn file(&self, path: &str) -> Result<String, String> {
        self.download.get(&format!(
            "https://raw.githubusercontent.com/{}/{}/{path}",
            self.repo, self.sha,
        ))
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

fn opencc(update: &Update<'_>) -> Result<String, Failure> {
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

fn s2t(update: &Update<'_>) -> Result<String, Failure> {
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
            Ok(Some(count)) => {
                report.push_str(&format!("。已向 Discord 通知 {count} 個雙候選詞組"))
            }
            Ok(None) => (),
            Err(error) => {
                diagnostics::event(Level::Warning, "update", "s2t_discord_notify_failed", &[]);
                report.push_str(&format!("。Discord 通知未完成（{error}）"));
            }
        }
        report
    };
    Ok(report)
}

fn jyutping(update: &Update<'_>) -> Result<String, Failure> {
    let rime = update.source.latest(RIME, "main")?;
    let canclid = update.source.latest(CANCLID, "main")?;
    let contents = jyutping::build(
        &canclid.file("char.csv")?,
        &rime.file("jyut6ping3.words.dict.yaml")?,
    )?;
    let changed = update.publish(&[(public_data::JYUTPING, contents.as_bytes())])?;
    Ok(status(
        changed,
        &format!("Rime {}，CanCLID {}", rime.sha, canclid.sha),
    ))
}

pub(super) fn rebuild_jyutping(csv: &Path, words: &Path, destination: &Path) -> Result<(), String> {
    let read = |path: &Path| fs::read_to_string(path).map_err(message);
    let contents = jyutping::build(&read(csv)?, &read(words)?)?;
    // 開發用匯出只接受新路徑。正式更新由資料保護流程發佈。
    crate::project_files::write_staged(
        destination,
        contents.as_bytes(),
        crate::project_files::publish_new,
    )
    .map_err(message)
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

fn cangjie(update: &Update<'_>) -> Result<String, Failure> {
    let source = update.source.latest(CANGJIE, "master")?;
    let contents = cangjie_yaml(&source.file("cj3.txt")?, &source.sha)?;
    let changed = update.publish(&[(public_data::CANGJIE, contents.as_bytes())])?;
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

fn status(changed: bool, revision: &str) -> String {
    let verb = if changed { "已套用" } else { "已是最新" };
    format!("{verb}（{revision}）")
}

pub(crate) struct Report {
    pub(crate) summary: String,
    pub(crate) failed: bool,
}

impl Report {
    pub(crate) fn status(self) -> Result<(), String> {
        if self.failed {
            Err("部分公用資料更新失敗，詳見 last-update.txt".into())
        } else {
            Ok(())
        }
    }
}

pub(super) fn run(root: &Path, notify: impl FnOnce(&str)) -> Result<Report, String> {
    let result = update_enabled_groups(root, notify);
    let success = result.as_ref().is_ok_and(|report| !report.failed);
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

fn update_enabled_groups(root: &Path, notify: impl FnOnce(&str)) -> Result<Report, String> {
    type Refresh = fn(&Update<'_>) -> Result<String, Failure>;
    let groups: [(&str, Refresh); settings::GROUPS.len()] = [
        ("繁轉簡", opencc),
        ("簡轉繁詞組", s2t),
        ("粵拼", jyutping),
        ("常用字及字頻", ranking::update),
        ("倉頡", cangjie),
    ];
    let data = crate::project_files::user_data(root)?;
    let setting = data.join("setting");
    let _lock = exclusive(&setting)?;
    if !files::recover(&data, &setting)
        .map_err(|error| format!("字庫更新已停止，未能完成復原：{error}"))?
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
        Err(error) => return Err(message(error)),
    };
    if !policy.valid {
        return Err("公用資料更新選項無效".into());
    }
    let context = Update {
        data: &data,
        setting: &setting,
        source: Download::new(&setting)?,
    };
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(message)?
        .as_secs();
    let mut summary = String::new();
    let mut failed = false;
    let mut changed_files = Vec::new();
    for ((key, (label, update)), enabled) in settings::GROUPS
        .into_iter()
        .zip(groups)
        .zip(policy.selected)
    {
        let started = Instant::now();
        let mut applied = true;
        let mut recovery_blocked = false;
        let result = if enabled {
            match update(&context) {
                Ok(result) => result,
                Err(Failure::Other(error)) => {
                    failed = true;
                    applied = false;
                    format!("沿用上一版（{error}）")
                }
                Err(Failure::Recovery(error)) => {
                    failed = true;
                    applied = false;
                    recovery_blocked = true;
                    format!("未能完成復原，已停止後續更新並保留復原紀錄（{error}）")
                }
                Err(Failure::Changed(files)) => {
                    failed = true;
                    applied = false;
                    let summary = format!("{label}：{}", files.join("、"));
                    changed_files.push(summary);
                    format!("已取消此組更新，檔案已更改或刪除：{}", files.join("、"))
                }
            }
        } else {
            "已停用更新".into()
        };
        diagnostics::event(
            if applied { Level::Info } else { Level::Error },
            "update",
            key,
            &[
                ("enabled", i64::from(enabled)),
                ("ok", i64::from(applied)),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
        summary.push_str(&format!("{label}　{result}\n"));
        if recovery_blocked {
            break;
        }
    }
    let log = format!("UTC Unix 時間 {timestamp}\n{summary}");
    write_atomic(&setting.join("last-update.txt"), log.as_bytes())?;
    drop(_lock);
    if !changed_files.is_empty() {
        notify(&format!(
            "已保留你更改或刪除嘅詞庫，並取消以下組別嘅更新：\n{}",
            changed_files.join("\n")
        ));
    }
    Ok(Report { summary, failed })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manually_checks_a_bom_policy_when_the_interval_is_disabled() {
        let root = crate::tests::fixture_dir("audit-manual-bom");
        let data = root.join("data");
        let setting = data.join("setting");
        fs::create_dir_all(&setting).unwrap();
        // 缺少字頻重建輸入，更新會在發出任何網絡請求前報告使用者變更。
        fs::write(data.join(".initialized"), r#"{"format":1,"sha256":{}}"#).unwrap();
        fs::write(setting.join("update-policy.txt"), "\u{feff}ranking\r\n").unwrap();
        fs::write(setting.join("update-interval.txt"), "\u{feff}0\r\n").unwrap();
        let mut notice = None;
        let report = run(&root, |value| notice = Some(value.to_owned())).unwrap();
        assert!(report.failed);
        assert!(notice.unwrap().contains(public_data::CUHK_RANK));
        assert!(report.summary.contains("常用字及字頻　已取消此組更新"));
        assert!(report.summary.contains("繁轉簡　已停用更新"));
        crate::tests::remove_fixture(&root);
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
