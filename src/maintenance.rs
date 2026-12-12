//! 維護程式的命令入口。登入工作與互動視窗各自在獨立程序執行。
pub(crate) mod data;
mod dialogs;
pub(crate) mod events;
mod fonts;
mod registration;
mod session;
mod setup;
mod uninstall;
mod windows;

use std::process::{Child, Command};
use std::{ffi::OsString, path::Path};

use crate::diagnostics::{self, Level};
use crate::project_files::{self, Binary};
use crate::tsf::registration::{self as profile, InputLanguage};
use crate::win32::hidden_command;
use crate::{broker, update};

const RELEASE: &str = diagnostics::RELEASE.trim_ascii();

pub(super) fn run() -> Result<(), String> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let root = project_files::executable_root()?;
    match args.as_slice() {
        [command] if command == "--probe-colrv1" => {
            if crate::tsf::supports_colrv1() {
                println!("OXIDE_IME_COLRV1");
            }
            Ok(())
        }
        [command] if command == "--session" => session::run(&root),
        #[cfg(feature = "integration-fixtures")]
        [command] if command == "--test-clipboard-hotkey" => {
            session::clipboard::listen(&root.join("data"));
            Ok(())
        }
        [command] if command == "--prepare-install" => registration::prepare_install(),
        [command] if command == "--update-public" => {
            require_normal_user()?;
            update::run(&root, |_| {})?.status()
        }
        [command] if command == "--update-scheduled" => dialogs::scheduled_update(&root),
        [command, args @ ..] if command == "--events" => dialogs::event_command(args),
        [command, csv, words, output] if command == "--rebuild-jyutping" => {
            require_normal_user()?;
            crate::update::rebuild_jyutping(Path::new(csv), Path::new(words), Path::new(output))
        }
        [command, words, essay, characters, output] if command == "--rebuild-jyutping-words" => {
            require_normal_user()?;
            update::rebuild_jyutping_words(
                Path::new(words),
                Path::new(essay),
                Path::new(characters),
                Path::new(output),
            )
        }
        [command, counts, output] if command == "--rebuild-ranking" => {
            require_normal_user()?;
            update::rebuild_ranking(&root, Path::new(counts), Path::new(output))
        }
        [command, folder] if command == "--stage-cangjie" => {
            require_normal_user()?;
            crate::update::stage_cangjie(Path::new(folder))
        }
        [command, updates, rest @ ..] if command == "--initialize" => {
            require_normal_user()?;
            let updates = updates.to_str().ok_or("無效的公用資料選項")?;
            let chosen = match rest {
                [] => None,
                [option, path] if option == "--data-directory" => Some(Path::new(path)),
                _ => return Err("無效的初始化參數".into()),
            };
            initialise(&root, updates, chosen, true)
        }
        [command, arguments @ ..] if command == "--enable-profile" => {
            let result = optional_language(arguments)?
                .map_or_else(profile::installed_language, Ok)
                .and_then(profile::enable_profile_for_user);
            diagnostics::result("profile", "enable_for_user", result.err().unwrap_or(0));
            result.map_err(|hr| {
                format!(
                    "無法將 Oxide IME 加入 Windows 鍵盤清單（0x{:08X}）。",
                    hr as u32
                )
            })
        }
        [command, arguments @ ..]
            if command == "--release-profile" || command == "--activate-profile" =>
        {
            change_input_profile(
                command == "--activate-profile",
                optional_language(arguments)?,
            )
        }
        [command] if command == "--register" => registration::install(&root, None),
        [command, options @ ..] if command == "--unregister" => {
            if options
                .iter()
                .any(|option| option != "--remove-user-data" && option != "--remove-fonts")
            {
                return Err("無效的卸載選項".into());
            }
            registration::uninstall(
                &root,
                options.iter().any(|option| option == "--remove-user-data"),
                options.iter().any(|option| option == "--remove-fonts"),
            )
        }
        [command, source, hash] if command == "--install-font" => {
            let hash = hash.to_str().ok_or("無效的字體雜湊")?;
            registration::install_font(&root, Path::new(source), hash)
        }
        [command, sources, hashes] if command == "--register" => {
            let hashes = hashes.to_str().ok_or("無效的範本清單雜湊")?;
            registration::install(&root, Some((Path::new(sources), hashes)))
        }
        [command, action] if command == "--action" => {
            let result = match action.to_str() {
                Some("Restart") => session::restart(&root, || true).map(|_| ()),
                Some(action) => dialogs::run(&root, action),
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

fn optional_language(arguments: &[OsString]) -> Result<Option<InputLanguage>, String> {
    match arguments {
        [] => Ok(None),
        [value] => InputLanguage::parse(value)
            .map(Some)
            .ok_or_else(|| "無效的 Windows 輸入法語言".into()),
        _ => Err("只可選擇一種 Windows 輸入法語言".into()),
    }
}

fn change_input_profile(activate: bool, language: Option<InputLanguage>) -> Result<(), String> {
    let operation = if activate { "啟用" } else { "釋放" };
    language
        .or_else(profile::active_language)
        .map_or_else(profile::installed_language, Ok)
        .and_then(|language| profile::change_profile(activate, language))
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
    chosen: Option<&Path>,
    interactive: bool,
) -> Result<(), String> {
    if !project_files::installed(root) {
        return Err("初始化需要正式安裝版".into());
    }
    let default_directory = project_files::user_data(root)?;
    if let Some(directory) = chosen {
        data::validate_directory(root, directory)?;
    }
    let directory = chosen.unwrap_or(&default_directory);
    let notices = data::initialise(directory, root, updates)?;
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
    hidden_command(Binary::Broker.path(&project_files::binaries(root), RELEASE))
}

fn spawn_self(arguments: &[&str]) -> Result<Child, String> {
    hidden_command(std::env::current_exe().map_err(|error| error.to_string())?)
        .args(arguments)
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
