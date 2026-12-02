//! 使用者從語言列開啟的原生維護操作。
mod help;
pub(super) mod native;
mod picker;
mod settings;
mod updates;

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::Path;

use windows_sys::Win32::UI::Controls::{
    TDCBF_CLOSE_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_ENABLE_HYPERLINKS, TDF_SIZE_TO_CONTENT,
    TDN_HYPERLINK_CLICKED,
};

use super::{data, events, require_normal_user, spawn_self, windows, RELEASE};
use crate::win32::LocalTime;
use crate::{broker, project_files, update};

pub(super) fn scheduled_update(root: &Path) -> Result<(), String> {
    require_normal_user()?;
    let setting = project_files::user_data(root)?.join("setting");
    let report = update::run(root, |_| {}).unwrap_or_else(update::Report::not_run);
    if report.failed() {
        updates::notify_scheduled(&report, &setting, project_files::installed(root))?;
    }
    report.status()
}

fn about(root: &Path, directory: &Path) -> Result<(), String> {
    const PROJECT: &str = "https://github.com/JackyLWH/oxide-ime/";
    let body = format!(
        "Windows TSF 倉頡三代、速成、筆劃及粵拼輸入法\n\n資料目錄　{}\n程式目錄　{}\n項目地址　<a href=\"project\">{PROJECT}</a>",
        native::escape(&directory.to_string_lossy()),
        native::escape(&root.to_string_lossy()),
    );
    native::Task {
        heading: &format!("Oxide IME {RELEASE}"),
        body: &body,
        buttons: TDCBF_CLOSE_BUTTON,
        flags: TDF_ENABLE_HYPERLINKS | TDF_ALLOW_DIALOG_CANCELLATION | TDF_SIZE_TO_CONTENT,
        width: native::linked_content_width(&body).unwrap_or_default(),
        ..Default::default()
    }
    .show(|window, event, _, _| {
        if event == TDN_HYPERLINK_CLICKED {
            if let Err(error) = native::open(OsStr::new(PROJECT)) {
                windows::show_message(window, &error, 0x10);
            }
        }
        0
    })
    .map(|_| ())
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

pub(super) fn run(root: &Path, action: &str) -> Result<(), String> {
    let directory = project_files::user_data(root)?;
    let setting = directory.join("setting");
    let installed = project_files::installed(root);
    match action {
        "OpenData" => {
            if !directory.is_dir() {
                require_normal_user()?;
                fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
            }
            native::open(directory.as_os_str())
        }
        "OpenProgram" => native::open(root.as_os_str()),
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
                spawn_self(&["--session"])?;
            }
            Ok(())
        }
        "UpdateDictionaries" => {
            require_normal_user()?;
            updates::dictionaries(root, &setting, installed)
        }
        "CheckProgram" => {
            require_normal_user()?;
            updates::program(RELEASE)
        }
        "ResetDictionaries" => {
            require_normal_user()?;
            if windows::confirm_dialog(
                "確定將所有字庫還原為安裝版範本？自訂詞庫及字庫修改將一併清除。圖片、設定及日誌會保留。",
            ) {
                data::reset(root)?;
                windows::info_dialog("已完整重置及重新載入字庫。");
            }
            Ok(())
        }
        "ExportLogs" => export(&directory),
        "ClearLogs" => {
            if windows::confirm_dialog(
                "確定清空事件檢視器的 Oxide IME 操作及詳細日誌？清空後無法復原。",
            ) {
                events::clear(broker::is_elevated()?)?;
                windows::info_dialog("已清空 Oxide IME 的操作及詳細日誌。");
            }
            Ok(())
        }
        "Help" => help::show(&directory.join("assets")),
        "About" => about(root, &directory),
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
        [action] if action == "clear" => {
            if !broker::is_elevated()? {
                return Err("這項操作需要管理員權限".into());
            }
            events::clear(true)
        }
        _ => Err("無效的日誌操作".into()),
    }
}
