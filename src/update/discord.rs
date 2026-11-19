//! 透過本機 Windows 認證傳送簡轉繁選詞通知。
use std::ffi::c_void;
use std::fs;
use std::io::{self, Write};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::ptr;

use crate::win32::{wide, LocalTime};

use super::files::write_atomic;
use super::message;
use super::s2t::Choices;

const CREDENTIAL_TARGET: &str = "OxideIME/DiscordWebhook";
const SENT_FILE: &str = ".s2t-discord-sent.json";
const URL_PREFIX: &str = "https://discord.com/api/webhooks/";

#[repr(C)]
struct Credential {
    flags: u32,
    kind: u32,
    target: *mut u16,
    comment: *mut u16,
    last_written: [u32; 2],
    blob_size: u32,
    blob: *const u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut c_void,
    alias: *mut u16,
    username: *mut u16,
}

#[link(name = "advapi32")]
extern "system" {
    fn CredReadW(
        target: *const u16,
        kind: u32,
        flags: u32,
        credential: *mut *mut Credential,
    ) -> i32;
    fn CredFree(buffer: *mut c_void);
}

struct StoredCredential(*mut Credential);

impl Drop for StoredCredential {
    fn drop(&mut self) {
        unsafe { CredFree(self.0.cast()) };
    }
}

fn valid_webhook(url: &str) -> bool {
    url.strip_prefix(URL_PREFIX)
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(id, key)| {
            !id.is_empty()
                && id.len() <= 20
                && id.bytes().all(|b| b.is_ascii_digit())
                && !key.is_empty()
                && key.len() <= 200
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
}

fn webhook() -> Result<Option<String>, String> {
    const CRED_TYPE_GENERIC: u32 = 1;
    const ERROR_NOT_FOUND: i32 = 1168;
    let mut raw = ptr::null_mut();
    if unsafe {
        CredReadW(
            wide(CREDENTIAL_TARGET).as_ptr(),
            CRED_TYPE_GENERIC,
            0,
            &mut raw,
        )
    } == 0
    {
        let code = io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return if code == ERROR_NOT_FOUND {
            Ok(None)
        } else {
            Err(format!("無法讀取 Windows 認證（{code}）"))
        };
    }
    let credential = StoredCredential(raw);
    let data = unsafe { &*credential.0 };
    let size = data.blob_size as usize;
    if data.blob.is_null() || !(2..=1024).contains(&size) {
        return Err("Windows 認證中的 Discord 網址格式無效".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(data.blob, size) };
    let (pairs, remainder) = bytes.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("Windows 認證中的 Discord 網址格式無效".into());
    }
    let units: Vec<_> = pairs.iter().copied().map(u16::from_le_bytes).collect();
    let url = String::from_utf16(&units).map_err(|_| "Windows 認證中的 Discord 網址格式無效")?;
    let url = url.trim_matches(|ch: char| ch == '\0' || ch.is_whitespace());
    if !valid_webhook(url) {
        return Err("Windows 認證中的 Discord 網址格式無效".into());
    }
    Ok(Some(url.to_owned()))
}

fn format_message(timestamp: &str, changes: &[(&str, &str)]) -> String {
    let mut result = format!(
        "時間：{timestamp}\n程式：{}\n狀態：成功\n結果：簡轉繁詞組自動採用 {count} 個雙候選詞嘅首選",
        crate::PRODUCT_NAME,
        count = changes.len(),
    );
    let mut units = 0;
    for (index, (word, value)) in changes.iter().enumerate() {
        let item = format!(
            "{}「{word}」→「{value}」",
            if index == 0 { "（" } else { "、" }
        );
        units += item.encode_utf16().count();
        if units > 1500 {
            let remaining = changes.len() - index;
            if index == 0 {
                result.push_str(&format!("（其餘 {remaining} 個）"));
            } else {
                result.push_str(&format!("，另有 {remaining} 個）"));
            }
            break;
        }
        result.push_str(&item);
        if index + 1 == changes.len() {
            result.push('）');
        }
    }
    result.push_str("\n主機：localhost\n----------------------------");
    result
}

fn request(curl: &Path, url: &str, body: &str) -> Result<(), String> {
    // URL 由標準輸入傳入，避免將 Webhook 密鑰放入子程序命令列或錯誤紀錄。
    let data = body.replace('\\', "\\\\").replace('"', "\\\"");
    let config = format!("url = \"{url}?wait=true\"\ndata-binary = \"{data}\"\n");
    let mut child = Command::new(curl)
        .args([
            "--disable",
            "--config",
            "-",
            "--proto",
            "=https",
            "--globoff",
            "--connect-timeout",
            "5",
            "--max-time",
            "15",
            "--silent",
            "--header",
            "Content-Type: application/json",
            "--user-agent",
            "OxideIme-Update/1",
            "--output",
            "NUL",
            "--write-out",
            "%{http_code}",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .spawn()
        .map_err(|_| "無法啟動 HTTPS 通知")?;
    let written = child
        .stdin
        .take()
        .expect("已建立 stdin 管道")
        .write_all(config.as_bytes());
    let output = child
        .wait_with_output()
        .map_err(|_| "無法取得 HTTPS 通知結果")?;
    written.map_err(|_| "無法寫入 HTTPS 通知")?;
    if !output.status.success() {
        return Err(format!(
            "HTTPS 連線失敗（curl {}）",
            output.status.code().unwrap_or(-1)
        ));
    }
    let status = String::from_utf8_lossy(&output.stdout)
        .parse::<u16>()
        .map_err(|_| "無法辨識 Discord HTTP 狀態")?;
    if !(200..300).contains(&status) {
        return Err(format!("HTTP {status}"));
    }
    Ok(())
}

pub(super) fn notify_s2t(
    setting: &Path,
    curl: &Path,
    choices: &Choices,
) -> Result<Option<usize>, String> {
    notify_new_choices(&setting.join(SENT_FILE), choices, |changes| {
        let Some(url) = webhook()? else {
            return Ok(false);
        };
        let now = LocalTime::now();
        let date = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            now.year, now.month, now.day, now.hour, now.minute, now.second
        );
        let body = serde_json::json!({
            "content": format_message(&date, changes),
            "allowed_mentions": { "parse": [] },
        });
        request(curl, &url, &body.to_string())?;
        Ok(true)
    })
}

// 只有 Discord 確認接收後才標記新詞組為已通知，失敗時下次檢查會重試。
fn notify_new_choices(
    path: &Path,
    choices: &Choices,
    send: impl FnOnce(&[(&str, &str)]) -> Result<bool, String>,
) -> Result<Option<usize>, String> {
    let known: Choices = match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(message)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Choices::new(),
        Err(error) => return Err(message(error)),
    };
    if &known == choices {
        return Ok(None);
    }
    let changes: Vec<_> = choices
        .iter()
        .filter(|(key, choice)| known.get(*key) != Some(*choice))
        .map(|(key, choice)| (key.as_str(), choice.output.as_str()))
        .collect();
    if !changes.is_empty() && !send(&changes)? {
        return Ok(None);
    }
    write_atomic(path, &serde_json::to_vec(choices).map_err(message)?)?;
    Ok((!changes.is_empty()).then_some(changes.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_discord_endpoint_and_formats_a_bounded_notification() {
        assert!(valid_webhook(
            "https://discord.com/api/webhooks/123/Example-Token_1"
        ));
        assert!(!valid_webhook(
            "https://discord.com.example/api/webhooks/123/Example-Token_1"
        ));
        assert!(!valid_webhook(
            "https://discord.com/api/webhooks/123/key?wait=true"
        ));
        assert!(!valid_webhook(
            "https://discord.com/api/webhooks/123/key\nurl = other"
        ));
        let result = format_message("2026-11-20 08:00:00", &[("升平", "昇平")]);
        assert_eq!(result, "時間：2026-11-20 08:00:00\n程式：Oxide IME\n狀態：成功\n結果：簡轉繁詞組自動採用 1 個雙候選詞嘅首選（「升平」→「昇平」）\n主機：localhost\n----------------------------");
        let many = vec![("詞組", "首選"); 300];
        let result = format_message("2026-11-20 08:00:00", &many);
        assert!(result.encode_utf16().count() < 2000);
        assert!(result.contains("另有"));
    }

    #[test]
    fn only_repeats_unsent_or_changed_two_candidate_cases() {
        let root = crate::tests::fixture_dir("s2t-discord");
        let state = root.join(SENT_FILE);
        let dictionary = |second: &str| -> Choices {
            serde_json::from_value(serde_json::json!({
                "升平": { "candidates": ["昇平", second], "output": "昇平" },
            }))
            .unwrap()
        };
        let first = dictionary("升平");
        assert_eq!(
            notify_new_choices(&state, &first, |_| Ok(false)).unwrap(),
            None
        );
        assert!(notify_new_choices(&state, &first, |_| Err("中斷".into())).is_err());
        assert!(!state.exists());
        assert_eq!(
            notify_new_choices(&state, &first, |entries| {
                assert_eq!(entries, &[("升平", "昇平")]);
                Ok(true)
            })
            .unwrap(),
            Some(1)
        );
        assert_eq!(
            notify_new_choices(&state, &first, |_| panic!("不應重複發送")).unwrap(),
            None
        );
        assert_eq!(
            notify_new_choices(&state, &dictionary("不同候選"), |_| Ok(true)).unwrap(),
            Some(1)
        );
        assert_eq!(
            notify_new_choices(&state, &Choices::new(), |_| panic!("沒有新詞組")).unwrap(),
            None
        );
        crate::tests::remove_fixture(&root);
    }
}
