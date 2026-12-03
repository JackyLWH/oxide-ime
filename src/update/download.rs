//! 公開更新的 HTTPS 下載及 GitHub 修訂定位。
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{message, Failure};
use crate::diagnostics::{self, Level};
use crate::public_data;
use crate::win32::hidden_command;

pub(super) fn https_get(curl: &Path) -> Command {
    let mut command = hidden_command(curl);
    command.args([
        "--disable",
        "--silent",
        "--show-error",
        "--location",
        "--max-redirs",
        "3",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
    ]);
    command
}

pub(super) struct Download {
    folder: PathBuf,
    pub(super) curl: PathBuf,
}

pub(super) fn system_curl() -> Result<PathBuf, String> {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|windows| windows.join("System32/curl.exe"))
        .ok_or("找不到 Windows 目錄".into())
}

impl Download {
    pub(super) fn new(folder: &Path) -> Result<Self, String> {
        Ok(Self {
            folder: folder.to_owned(),
            curl: system_curl()?,
        })
    }

    pub(super) fn get(&self, url: &str) -> Result<String, Failure> {
        let path = self.folder.join(".download");
        let result = (|| {
            let output = https_get(&self.curl)
                .args([
                    "--fail",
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
            fs::read_to_string(&path)
                .map(|text| text.replace("\r\n", "\n"))
                .map_err(message)
        })();
        let _ = fs::remove_file(path);
        result.map_err(Failure::Download)
    }

    pub(super) fn latest(&self, repo: &'static str, branch: &str) -> Result<Revision<'_>, Failure> {
        let url = format!("https://api.github.com/repos/{repo}/commits/{branch}");
        let source = self.get(&url)?;
        let json: serde_json::Value = serde_json::from_str(&source).map_err(message)?;
        let sha = json["sha"]
            .as_str()
            .filter(|value| value.len() == 40 && value.bytes().all(|ch| ch.is_ascii_hexdigit()))
            .ok_or_else(|| "GitHub 修訂編號無效".to_owned())?;
        Ok(Revision {
            download: self,
            repo,
            sha: sha.to_owned(),
        })
    }
}

pub(super) struct Revision<'a> {
    download: &'a Download,
    repo: &'static str,
    pub(super) sha: String,
}

impl Revision<'_> {
    pub(super) fn file(&self, path: &str) -> Result<String, Failure> {
        self.download.get(&format!(
            "https://raw.githubusercontent.com/{}/{}/{path}",
            self.repo, self.sha,
        ))
    }
}
