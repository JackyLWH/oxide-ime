//! 使用者從語言列開啟的原生維護操作。
mod picker;
mod settings;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};

use super::{data, events, require_normal_user, spawn_self, windows};
use crate::win32::{wide, wide_os, LocalTime};
use crate::{broker, project_files, update};

pub(super) fn choose_data(root: &Path, initial: &Path) -> Result<Option<PathBuf>, String> {
    let Some(path) = picker::directory(initial)? else {
        return Ok(None);
    };
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let target = path.canonicalize().map_err(|error| error.to_string())?;
    if target
        .ancestors()
        .any(|path| windows::same_path(path, &root))
    {
        return Err("請將使用者資料放在程式安裝目錄以外。".into());
    }
    Ok(Some(path))
}

fn open_folder(folder: &Path) -> Result<(), String> {
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            wide("open").as_ptr(),
            wide_os(folder.as_os_str()).as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(format!(
            "無法開啟資料夾（Windows 錯誤 {}）",
            result as isize
        ))
    } else {
        Ok(())
    }
}

fn check_updates(root: &Path, setting: &Path, installed: bool) -> Result<(), String> {
    require_normal_user()?;
    if !settings::selected_updates(setting, installed)?
        .into_iter()
        .any(|active| active)
    {
        windows::info_dialog("請先在定期更新設定選擇要檢查的公用資料。");
        return Ok(());
    }
    let report = update::run(root, |_| {})?;
    let text = report.summary.trim_end().replace('\n', "\r\n");
    if report.failed {
        windows::error_dialog(&text);
    } else {
        windows::info_dialog(&text);
    }
    Ok(())
}

fn export(data_dir: &Path) -> Result<(), String> {
    require_normal_user()?;
    let folder = data_dir.join("logs");
    fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let time = LocalTime::now();
    let filename = format!(
        "OxideIme-{:04}{:02}{:02}-{:02}{:02}{:02}.jsonl",
        time.year, time.month, time.day, time.hour, time.minute, time.second,
    );
    if let Some(file) = picker::save_log(&folder, &filename)? {
        let mut contents = Vec::new();
        let count = events::write_jsonl(&mut contents, 168, 10_000)
            .map_err(|error| format!("無法讀取 Oxide IME 日誌（{error}）"))?;
        project_files::replace_file(&file, &contents)
            .map_err(|error| format!("無法儲存匯出的日誌（{error}）"))?;
        windows::info_dialog(&format!("已匯出 {count} 筆事件。"));
    }
    Ok(())
}

pub(super) fn run(root: &Path, action: &str, release: &OsStr, arch: &OsStr) -> Result<(), String> {
    let directory = project_files::user_data(root)?;
    let setting = directory.join("setting");
    let installed = project_files::installed(root);
    match action {
        "OpenData" => {
            if !directory.is_dir() {
                require_normal_user()?;
                fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
            }
            open_folder(&directory)
        }
        "OpenProgram" => open_folder(root),
        "UpdateSettings" => {
            require_normal_user()?;
            settings::updates(&setting, installed)
        }
        "RestartSettings" => {
            require_normal_user()?;
            if !installed {
                return Err("指定程式重啟功能由正式版的登入維護程序提供。".into());
            }
            if settings::restart(&setting)? {
                spawn_self("--session")?;
            }
            Ok(())
        }
        "CheckUpdates" => check_updates(root, &setting, installed),
        "ExportLogs" => export(&directory),
        "Diagnostics" => {
            let enable = !events::detailed_enabled()
                .map_err(|error| format!("無法讀取 Oxide IME 詳細日誌通道（{error}）"))?;
            events::change_detailed(enable, broker::is_elevated()?)?;
            windows::info_dialog(if enable {
                "已開啟詳細日誌。"
            } else {
                "已關閉詳細日誌。"
            });
            Ok(())
        }
        "ClearLogs" => {
            if windows::confirm_dialog(
                "確定清空事件檢視器的 Oxide IME 操作及詳細日誌？清空後無法復原。",
            ) {
                events::clear(broker::is_elevated()?)?;
                windows::info_dialog("已清空 Oxide IME 的操作及詳細日誌。");
            }
            Ok(())
        }
        "About" => {
            windows::info_dialog(&format!(
                "{} {} ({})\r\nWindows TSF 倉頡三代、速成、筆劃及粵拼輸入法\r\n資料目錄　{}",
                crate::PRODUCT_NAME,
                release.to_string_lossy(),
                arch.to_string_lossy(),
                directory.display()
            ));
            Ok(())
        }
        #[cfg(feature = "private-discord")]
        "DiscordSettings" => {
            require_normal_user()?;
            settings::discord(&setting)
        }
        _ => Err("無效的維護選項".into()),
    }
}

pub(super) fn event_command(args: &[std::ffi::OsString]) -> Result<(), String> {
    match args {
        [action, hours, limit] if action == "read" => {
            let parse = |value: &OsStr| -> Result<u32, String> {
                value
                    .to_str()
                    .and_then(|text| text.parse().ok())
                    .ok_or_else(|| "無效的日誌查詢範圍".into())
            };
            let (hours, limit) = (parse(hours)?, parse(limit)?);
            events::validate_range(hours, limit)?;
            events::write_jsonl(io::BufWriter::new(io::stdout().lock()), hours, limit)
                .map(|_| ())
                .map_err(|error| format!("無法讀取 Oxide IME 日誌（{error}）"))
        }
        [action]
            if ["enable", "disable", "clear"]
                .iter()
                .any(|name| action == name) =>
        {
            if !broker::is_elevated()? {
                return Err("這項操作需要管理員權限".into());
            }
            if action == "clear" {
                events::clear(true)
            } else {
                events::change_detailed(action == "enable", true)
            }
        }
        _ => Err("無效的日誌操作".into()),
    }
}
