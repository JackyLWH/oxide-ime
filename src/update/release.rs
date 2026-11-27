//! 透過公開的 GitHub 發佈資料比較版本，由使用者在瀏覽器選擇下載。
use serde::Deserialize;

const API: &str = "https://api.github.com/repos/JackyLWH/oxide-ime/releases/latest";
pub(crate) const PAGE: &str = "https://github.com/JackyLWH/oxide-ime/releases/latest";

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ReleaseCheck {
    Available(String),
    Current(String),
    Unpublished,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
}

fn version(value: &str) -> Result<[u32; 3], String> {
    let value = value.trim().trim_start_matches('v');
    let mut parts = value.split('.');
    let mut result = [0; 3];
    for (index, field) in result.iter_mut().enumerate() {
        match parts.next() {
            Some(part) if !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) => {
                *field = part.parse().map_err(|_| "版本號超出範圍")?;
            }
            None if index == 2 => break,
            _ => return Err(format!("無法辨識版本號「{value}」")),
        }
    }
    if parts.next().is_some() {
        return Err(format!("無法辨識版本號「{value}」"));
    }
    Ok(result)
}

fn interpret(current: &str, response: Result<(u32, &str), String>) -> Result<ReleaseCheck, String> {
    let (code, body) = response?;
    match code {
        404 => Ok(ReleaseCheck::Unpublished),
        200 => {
            let release: Release = serde_json::from_str(body)
                .map_err(|error| format!("無法讀取 GitHub 發佈資料（{error}）"))?;
            if release.draft || release.prerelease {
                return Ok(ReleaseCheck::Unpublished);
            }
            if version(&release.tag_name)? > version(current)? {
                Ok(ReleaseCheck::Available(release.tag_name))
            } else {
                Ok(ReleaseCheck::Current(release.tag_name))
            }
        }
        _ => Err(format!("GitHub 檢查更新失敗（HTTP {code}）")),
    }
}

pub(crate) fn check(current: &str) -> Result<ReleaseCheck, String> {
    let output = crate::win32::hidden_command(super::system_curl()?)
        .args([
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
            "--connect-timeout",
            "8",
            "--max-time",
            "20",
            "--max-filesize",
            "524288",
            "--user-agent",
            "OxideIme-ReleaseCheck/1",
            "--header",
            "Accept: application/vnd.github+json",
            "--write-out",
            "\n%{http_code}",
            "--",
            API,
        ])
        .output()
        .map_err(|error| format!("無法執行更新檢查（{error}）"))?;
    if !output.status.success() {
        return Err(format!(
            "無法連線至 GitHub（curl {}）",
            output.status.code().unwrap_or(-1)
        ));
    }
    let response = String::from_utf8(output.stdout).map_err(|_| "GitHub 發佈資料的編碼無效")?;
    let (body, code) = response
        .rsplit_once('\n')
        .ok_or("GitHub 沒有傳回 HTTP 狀態")?;
    interpret(
        current,
        Ok((code.parse().map_err(|_| "無效的 HTTP 狀態")?, body)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_check_compares_versions_numerically() {
        let check = |current| {
            interpret(
                current,
                Ok((
                    200,
                    r#"{"tag_name":"v1.10.0","draft":false,"prerelease":false}"#,
                )),
            )
        };
        assert_eq!(
            check("v1.9").unwrap(),
            ReleaseCheck::Available("v1.10.0".into())
        );
        assert_eq!(
            check("v1.10").unwrap(),
            ReleaseCheck::Current("v1.10.0".into())
        );
        assert_eq!(
            check("v2.0").unwrap(),
            ReleaseCheck::Current("v1.10.0".into())
        );
        assert!(version("v1.0.0.1").is_err());
        assert!(version("v1.0-beta").is_err());
    }

    #[test]
    fn release_check_distinguishes_missing_release_and_errors() {
        assert_eq!(
            interpret("v1.0", Ok((404, ""))).unwrap(),
            ReleaseCheck::Unpublished
        );
        assert!(interpret("v1.0", Ok((403, ""))).is_err());
        assert!(interpret("v1.0", Ok((200, "{}"))).is_err());
        assert_eq!(
            interpret("v1.0", Err("連線逾時".into())),
            Err("連線逾時".into())
        );
        let draft = r#"{"tag_name":"v1.1","draft":true,"prerelease":false}"#;
        assert_eq!(
            interpret("v1.0", Ok((200, draft))).unwrap(),
            ReleaseCheck::Unpublished
        );
    }
}
