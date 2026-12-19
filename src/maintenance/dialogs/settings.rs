//! 設定視窗與儲存。Windows 對話框只在 Maintenance 程序內執行。
use std::fs;
use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::{Controls::*, WindowsAndMessaging::*};

use super::{native, windows};
use crate::update::settings::{self, GROUPS, INTERVAL as INTERVAL_FILE, PERIODS, POLICY};
use crate::win32::wide;

const UPDATES: u16 = 101;
const FIRST_GROUP: i32 = 110;
const INTERVAL: i32 = 116;
const PERIOD_LABELS: [&str; PERIODS.len()] =
    ["每 7 天", "每天", "每 14 天", "每 30 天", "只手動檢查"];

fn selected_updates(setting: &Path, installed: bool) -> Result<[bool; GROUPS.len()], String> {
    match settings::read_policy(setting) {
        Ok(policy) => Ok(policy.selected),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(settings::Policy::default_for(installed).selected)
        }
        Err(error) => Err(format!("無法讀取定期更新設定（{error}）")),
    }
}

fn save(path: &Path, value: &[u8]) -> Result<(), String> {
    crate::project_files::write_staged(path, value, windows::replace_setting)
        .map_err(|error| format!("無法儲存 {}（{error}）", path.display()))
}

fn save_updates(setting: &Path, selected: &[&str], period: u64) -> Result<(), String> {
    fs::create_dir_all(setting).map_err(|error| error.to_string())?;
    let interval = setting.join(INTERVAL_FILE);
    let previous = match fs::read(&interval) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.to_string()),
    };
    save(&interval, format!("{period}\n").as_bytes())?;
    if let Err(error) = save(&setting.join(POLICY), selected.join("\n").as_bytes()) {
        let restored = if let Some(previous) = previous {
            save(&interval, &previous)
        } else {
            fs::remove_file(&interval).map_err(|error| error.to_string())
        };
        return Err(match restored {
            Ok(()) => error,
            Err(restore) => format!("{error}。未能還原更新週期（{restore}）"),
        });
    }
    Ok(())
}

pub(super) fn updates(setting: &Path, installed: bool) -> Result<(), String> {
    updates_for(ptr::null_mut(), setting, installed)
}

pub(super) fn updates_for(owner: HWND, setting: &Path, installed: bool) -> Result<(), String> {
    let Some(_lock) = windows::Lock::acquire("UpdateSettings")? else {
        return Ok(());
    };
    let selected = selected_updates(setting, installed)?;
    let stored =
        settings::read_interval(setting).map_err(|error| format!("無法讀取更新週期（{error}）"))?;
    let period = PERIODS
        .iter()
        .position(|days| *days == stored)
        .unwrap_or_default();
    let state = UpdateDialog {
        setting,
        selected,
        period,
    };
    // SAFETY: 模態視窗返回前 state 同設定目錄一直有效，回呼只借用資料。
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(ptr::null()),
            UPDATES as usize as *const u16,
            owner,
            Some(update_dialog),
            ptr::from_ref(&state) as LPARAM,
        )
    };
    if result == -1 {
        return Err(format!(
            "無法開啟 Windows 設定視窗（{}）",
            io::Error::last_os_error()
        ));
    }
    Ok(())
}

struct UpdateDialog<'a> {
    setting: &'a Path,
    selected: [bool; GROUPS.len()],
    period: usize,
}

// SAFETY: 只供上面嘅 DialogBoxParamW 呼叫。WM_INITDIALOG 收到 UpdateDialog 指標，
// 其他訊息只喺同一模態視窗存續期間讀取，唔會將指標交畀其他執行緒。
unsafe extern "system" fn update_dialog(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    const USER: i32 = (2 * size_of::<isize>()) as i32; // DWLP_USER
    let command = (wparam & 0xffff) as i32;
    match (message, command) {
        (WM_INITDIALOG, _) => {
            SetWindowLongPtrW(window, USER, lparam as _);
            native::set_icon(window);
            let state = &*(lparam as *const UpdateDialog<'_>);
            for (index, enabled) in state.selected.into_iter().enumerate() {
                CheckDlgButton(window, FIRST_GROUP + index as i32, u32::from(enabled));
            }
            for label in PERIOD_LABELS {
                SendDlgItemMessageW(
                    window,
                    INTERVAL,
                    CB_ADDSTRING,
                    0,
                    wide(label).as_ptr() as LPARAM,
                );
            }
            SendDlgItemMessageW(window, INTERVAL, CB_SETCURSEL, state.period, 0);
        }
        (WM_COMMAND, IDOK) => {
            let Some(state) = (GetWindowLongPtrW(window, USER) as *const UpdateDialog<'_>).as_ref()
            else {
                return 0;
            };
            let choices: Vec<_> = GROUPS
                .into_iter()
                .enumerate()
                .filter_map(|(index, key)| {
                    (IsDlgButtonChecked(window, FIRST_GROUP + index as i32) == BST_CHECKED)
                        .then_some(key)
                })
                .collect();
            let index = SendDlgItemMessageW(window, INTERVAL, CB_GETCURSEL, 0, 0);
            let result = PERIODS
                .get(index as usize)
                .ok_or_else(|| "請選擇更新週期".to_owned())
                .and_then(|&period| save_updates(state.setting, &choices, period));
            match result {
                Ok(()) => {
                    EndDialog(window, IDOK as isize);
                }
                Err(error) => {
                    windows::show_message(window, &error, MB_ICONERROR);
                }
            }
        }
        (WM_CLOSE, _) | (WM_COMMAND, IDCANCEL) => {
            EndDialog(window, IDCANCEL as isize);
        }
        _ => return 0,
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_a_saved_policy_the_dialog_disables_ranking_updates() {
        let setting = crate::tests::fixture_dir("default-update-settings");
        assert_eq!(
            selected_updates(&setting, true).unwrap(),
            [true, true, true, true, true, false]
        );
        assert_eq!(
            selected_updates(&setting, false).unwrap(),
            [false, true, true, true, true, false]
        );
        save_updates(&setting, &["ranking"], 0).unwrap();
        assert_eq!(
            selected_updates(&setting, true).unwrap(),
            [false, false, false, false, false, true]
        );
        crate::tests::remove_fixture(&setting);
    }

    #[test]
    fn failed_policy_write_restores_the_old_interval() {
        let setting = crate::tests::fixture_dir("update-settings");
        fs::create_dir(setting.join(POLICY)).unwrap();
        fs::write(setting.join(INTERVAL_FILE), "7\n").unwrap();
        assert!(save_updates(&setting, &["s2t"], 14).is_err());
        assert_eq!(
            fs::read_to_string(setting.join(INTERVAL_FILE)).unwrap(),
            "7\n"
        );
        fs::remove_dir(setting.join(POLICY)).unwrap();
        save_updates(&setting, &["s2t"], 0).unwrap();
        assert_eq!(
            selected_updates(&setting, true).unwrap(),
            [false, false, false, false, true, false]
        );
        assert_eq!(
            fs::read_to_string(setting.join(INTERVAL_FILE)).unwrap(),
            "0\n"
        );
        crate::tests::remove_fixture(&setting);
    }
}
