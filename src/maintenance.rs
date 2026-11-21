//! 維護程式的命令入口。登入工作與互動視窗各自在獨立程序執行。
pub(crate) mod caret;
mod data;
mod dialogs;
pub(crate) mod events;
mod registration;
mod session;
mod setup;
mod windows;

use std::path::Path;
use std::process::{Child, Command};

use crate::diagnostics::{self, Level};
use crate::tsf::registration as profile;
use crate::win32::hidden_command;
use crate::{broker, project_files, update};

const RELEASE: &str = diagnostics::RELEASE.trim_ascii();

pub(super) fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let root = project_files::executable_root()?;
    match args.as_slice() {
        [command] if command == "--session" => session::run(&root, false),
        [command] if command == "--session-after-upgrade" => session::run(&root, true),
        [command] if command == "--correct-caret" => caret::run(),
        [command] if command == "--update-public" => {
            require_normal_user()?;
            update::run(&root, |_| {})?.status()
        }
        [command] if command == "--update-scheduled" => {
            require_normal_user()?;
            update::run(&root, windows::warning_dialog)?.status()
        }
        [command, args @ ..] if command == "--events" => dialogs::event_command(args),
        [command, csv, words, output] if command == "--rebuild-jyutping" => {
            require_normal_user()?;
            crate::update::rebuild_jyutping(Path::new(csv), Path::new(words), Path::new(output))
        }
        [command, folder] if command == "--stage-cangjie" => {
            require_normal_user()?;
            crate::update::stage_cangjie(Path::new(folder))
        }
        [command, updates, rest @ ..] if command == "--initialize" => {
            require_normal_user()?;
            let updates = updates.to_str().ok_or("無效的公用資料選項")?;
            let choose = match rest {
                [] => false,
                [option] if option == "--select-data" => true,
                _ => return Err("無效的初始化參數".into()),
            };
            let sources = setup::templates()?.ok_or("找不到已發布的共用重建來源")?;
            initialise(&root, updates, choose, Some(&sources.path), true)?;
            spawn_self("--session").map(|_| ())
        }
        [command] if command == "--release-profile" => change_input_profile(false),
        [command] if command == "--activate-profile" => change_input_profile(true),
        [command]
            if ["--register", "--prepare-upgrade", "--unregister"]
                .iter()
                .any(|arg| command == arg) =>
        {
            registration::manage(&root, command, None)
        }
        [command, sources, hashes] if command == "--register" => {
            let hashes = hashes.to_str().ok_or("無效的重建來源雜湊")?;
            registration::manage(&root, command, Some((Path::new(sources), hashes)))
        }
        [command, action, release, architecture] if command == "--action" => {
            if !matches!(architecture.to_str(), Some("x64" | "x86")) {
                return Err("無效的輸入法架構".into());
            }
            let result = match action.to_str() {
                Some("Restart") => session::restart(&root, || true).map(|_| ()),
                Some(action) => dialogs::run(&root, action, release, architecture),
                None => Err("無效的維護選項".into()),
            };
            if let Err(error) = &result {
                windows::error_dialog(error);
            }
            result
        }
        _ => Err("無效的維護參數".into()),
    }
}

fn change_input_profile(activate: bool) -> Result<(), String> {
    let operation = if activate { "啟用" } else { "釋放" };
    profile::change_profile(activate)
        .map_err(|hr| format!("無法{operation}輸入法（0x{:08X}）", hr as u32))
}

fn require_normal_user() -> Result<(), String> {
    if broker::is_elevated()? {
        Err("請從一般權限的程式執行這項使用者操作。".into())
    } else {
        Ok(())
    }
}

fn initialise(
    root: &Path,
    updates: &str,
    choose: bool,
    templates: Option<&Path>,
    interactive: bool,
) -> Result<(), String> {
    if !project_files::installed(root) {
        return Err("初始化需要正式安裝版".into());
    }
    let default_directory = project_files::user_data(root)?;
    let chosen = if choose {
        dialogs::choose_data(root, &default_directory)?
    } else {
        None
    };
    let directory = chosen.as_deref().unwrap_or(&default_directory);
    if !directory.is_absolute() {
        return Err("請選擇完整的資料目錄路徑".into());
    }
    let docs = project_files::user_root()?.join("docs");
    let notices = data::initialise(directory, &docs, templates, updates)?;
    if interactive {
        data::refresh_guide(&docs)?;
    }
    if interactive && !notices.is_empty() {
        windows::warning_dialog(&format!(
            "已保留資料目錄中修改過嘅檔案：\n{}",
            notices.join("、")
        ));
    }
    if chosen.is_some() {
        project_files::configure_user_data(directory)?;
    }
    Ok(())
}

fn broker_command(root: &Path) -> Command {
    hidden_command(project_files::binaries(root).join(format!("oxide_ime_broker_{RELEASE}.exe")))
}

fn spawn_self(argument: &str) -> Result<Child, String> {
    hidden_command(std::env::current_exe().map_err(|error| error.to_string())?)
        .arg(argument)
        .spawn()
        .map_err(|error| error.to_string())
}

fn log_session(operation: &'static str, ok: bool) {
    diagnostics::event(
        if ok { Level::Info } else { Level::Warning },
        "maintenance",
        operation,
        &[("ok", i64::from(ok))],
    );
}
