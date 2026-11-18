//! 只同步公開來源，獨立於 TSF 宿主，由 Windows 排程執行。
mod ranking;

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::diagnostics::{self, Level};
use crate::dictionary::Dictionary;
use crate::homophone::{self, Data};
use crate::public_data::{self, Jyutping, OpenCc};
use crate::simplify::Converter;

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
            let output = Command::new(&self.curl)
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
                .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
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

// 每組資料只有一份可見檔案，讀取者只會看見更新前或更新後的完整版本。
fn publish(folder: &Path, name: &str, contents: &[u8]) -> Result<bool, String> {
    let destination = folder.join(name);
    if fs::read(&destination).is_ok_and(|old| old == contents) {
        return Ok(false);
    }
    let stage = folder.join(".publish");
    let result = (|| {
        let mut file = File::create(&stage).map_err(message)?;
        file.write_all(contents).map_err(message)?;
        file.sync_all().map_err(message)?;
        drop(file);
        fs::rename(&stage, &destination).map_err(message)?;
        Ok(true)
    })();
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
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

#[cfg(test)]
#[test]
fn public_table_replacement_preserves_the_current_file_if_it_fails() {
    let folder = crate::tests::fixture_dir("public-table-publication");
    let table = folder.join(public_data::CANGJIE);
    assert!(publish(&folder, public_data::CANGJIE, b"old table").unwrap());
    let reader = OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&table)
        .unwrap();
    assert!(publish(&folder, public_data::CANGJIE, b"new table").is_err());
    drop(reader);
    assert_eq!(fs::read(&table).unwrap(), b"old table");
    assert!(!folder.join(".publish").exists());
    assert!(publish(&folder, public_data::CANGJIE, b"new table").unwrap());
    assert_eq!(fs::read(&table).unwrap(), b"new table");
    fs::remove_file(table).unwrap();
    fs::remove_dir(folder).unwrap();
}

fn opencc(download: &Download) -> Result<String, String> {
    let source = download.latest(OPENCC, "master")?;
    let bundle = OpenCc {
        characters: source.file("data/dictionary/TSCharacters.txt")?,
        phrases: source.file("data/dictionary/TSPhrases.txt")?,
    };
    Converter::new(&bundle.characters, &bundle.phrases)?;
    let bytes = serde_json::to_vec(&bundle).map_err(message)?;
    let changed = publish(&download.folder, public_data::OPENCC, &bytes)?;
    Ok(status(changed, &source.sha))
}

fn pronunciation(source: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(source.trim_start_matches('\u{feff}').as_bytes());
    for (index, row) in reader.records().enumerate() {
        let row = row.map_err(message)?;
        if index == 0
            && row.len() == 6
            && &row[0] == "char"
            && &row[1] == "jyutping"
            && &row[2] == "pron_rank"
        {
            continue; // 新版 CSV 有表頭，舊版快照則直接以詞條起首。
        }
        if row.len() != 6
            || row[0].chars().count() != 1
            || row[0].contains(['\t', '\r', '\n', '\0'])
            || !homophone::valid_reading(&row[1])
        {
            return Err("CanCLID 讀音列無效".into());
        }
        let rank = match &row[2] {
            "預設" => '1',
            "常用" => '2',
            "罕見" => '3',
            "棄用" => '4',
            _ => return Err("CanCLID 讀音分類無效".into()),
        };
        out.push_str(&row[0]);
        out.push('\t');
        out.push_str(&row[1]);
        out.push('\t');
        out.push(rank);
        out.push('\n');
    }
    Ok(out)
}

fn jyutping(download: &Download) -> Result<String, String> {
    let rime = download.latest(RIME, "main")?;
    let canclid = download.latest(CANCLID, "main")?;
    let bundle = Jyutping {
        dictionary: rime.file("jyut6ping3.chars.dict.yaml")?,
        pronunciation: pronunciation(&canclid.file("char.csv")?)?,
    };
    Data::from_sources(&bundle.dictionary, &bundle.pronunciation)?;
    let bytes = serde_json::to_vec(&bundle).map_err(message)?;
    let changed = publish(&download.folder, public_data::JYUTPING, &bytes)?;
    Ok(status(
        changed,
        &format!("Rime {}，CanCLID {}", rime.sha, canclid.sha),
    ))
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

fn cangjie(download: &Download) -> Result<String, String> {
    let source = download.latest(CANGJIE, "master")?;
    let contents = cangjie_yaml(&source.file("cj3.txt")?, &source.sha)?;
    let changed = publish(&download.folder, public_data::CANGJIE, contents.as_bytes())?;
    Ok(status(changed, &source.sha))
}

pub(super) fn stage_cangjie(folder: &Path) -> Result<(), String> {
    let _lock = exclusive(folder)?;
    let download = Download::new(folder)?;
    let source = download.latest(CANGJIE, "master")?;
    let contents = cangjie_yaml(&source.file("cj3.txt")?, &source.sha)?;
    let license = source.file("LICENSE")?;
    if !license.starts_with("MIT License") {
        return Err("Cangjie3-Plus 授權檔案與預期不符".into());
    }
    publish(folder, "LICENSE.txt", license.as_bytes())?;
    publish(folder, public_data::CANGJIE, contents.as_bytes())?;
    Ok(())
}

fn status(changed: bool, revision: &str) -> String {
    let verb = if changed { "已套用" } else { "已是最新" };
    format!("{verb}（{revision}）")
}

pub(super) fn run(root: &Path) -> Result<(), String> {
    type Update = fn(&Download) -> Result<String, String>;
    let groups: [(&str, &str, Update); 4] = [
        ("opencc", "繁轉簡", opencc),
        ("jyutping", "粵拼", jyutping),
        ("ranking", "常用字及字頻", ranking::update),
        ("cangjie", "倉頡", cangjie),
    ];
    let config = match fs::read_to_string(
        crate::project_files::update_settings(root).join("update-policy.txt"),
    ) {
        Ok(config) => config,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && !crate::project_files::installed(root) =>
        {
            "opencc\njyutping\nranking".into()
        }
        Err(error) => return Err(message(error)),
    };
    let active: HashSet<&str> = config.split_ascii_whitespace().collect();
    if !active
        .iter()
        .all(|key| groups.iter().any(|group| group.0 == *key))
    {
        return Err("公用資料更新選項無效".into());
    }
    let folder = crate::project_files::public_data_directory(root);
    let _lock = exclusive(&folder)?;
    let download = Download::new(&folder)?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(message)?
        .as_secs();
    let mut log = format!("UTC Unix 時間 {timestamp}\n");
    let mut failed = false;
    for (key, label, update) in groups {
        let started = Instant::now();
        let mut applied = true;
        let result = if active.contains(key) {
            match update(&download) {
                Ok(result) => result,
                Err(error) => {
                    failed = true;
                    applied = false;
                    format!("沿用上一版（{error}）")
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
                ("enabled", i64::from(active.contains(key))),
                ("ok", i64::from(applied)),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
        log.push_str(&format!("{label}　{result}\n"));
    }
    publish(&folder, "last-update.txt", log.as_bytes())?;
    if failed {
        Err("部分公用資料更新失敗，詳見 last-update.txt".into())
    } else {
        Ok(())
    }
}
