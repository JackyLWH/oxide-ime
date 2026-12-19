//! 設定視窗與儲存。Windows 對話框只在 Maintenance 程序內執行。
use std::cell::RefCell;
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
    show_for(owner, |window, message, wparam, _| {
        match (message, command(wparam)) {
            (WM_INITDIALOG, _) => {
                for (index, enabled) in selected.into_iter().enumerate() {
                    // SAFETY: 使用目前對話框同已定義嘅控制項編號，狀態以數值傳遞。
                    unsafe {
                        CheckDlgButton(window, FIRST_GROUP + index as i32, u32::from(enabled));
                    }
                }
                for label in PERIOD_LABELS {
                    send(
                        window,
                        INTERVAL,
                        CB_ADDSTRING,
                        0,
                        wide(label).as_ptr() as LPARAM,
                    );
                }
                send(window, INTERVAL, CB_SETCURSEL, period, 0);
                Ok(1)
            }
            (WM_COMMAND, IDOK) => {
                let choices: Vec<_> = GROUPS
                    .into_iter()
                    .enumerate()
                    .filter_map(|(index, key)| {
                        // SAFETY: 只讀現有對話框核取狀態，冇傳入指標。
                        (unsafe { IsDlgButtonChecked(window, FIRST_GROUP + index as i32) }
                            == BST_CHECKED)
                            .then_some(key)
                    })
                    .collect();
                let period = send(window, INTERVAL, CB_GETCURSEL, 0, 0);
                let &period = PERIODS.get(period as usize).ok_or("請選擇更新週期")?;
                save_updates(setting, &choices, period)?;
                accept(window)
            }
            _ => Ok(0),
        }
    })
}

fn command(wparam: WPARAM) -> i32 {
    (wparam & 0xffff) as i32
}

fn send(window: HWND, control: i32, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    // SAFETY: 僅供本模組同步傳送控制項訊息，指標參數嘅儲存由呼叫端維持至返回。
    unsafe { SendDlgItemMessageW(window, control, message, wparam, lparam) }
}

fn accept(window: HWND) -> Result<isize, String> {
    // SAFETY: 只結束本次模態對話框，結果係數值。
    unsafe { EndDialog(window, IDOK as isize) };
    Ok(1)
}

type Reply = Result<isize, String>;

fn show_for<F>(owner: HWND, handle: F) -> Result<(), String>
where
    F: Fn(HWND, u32, WPARAM, LPARAM) -> Reply,
{
    struct Dialog<F> {
        handle: F,
        init_error: RefCell<Option<String>>,
    }

    // SAFETY: 回呼資料須指向啟動模態視窗時傳入嘅同型別狀態，直至模態函數返回。
    unsafe extern "system" fn callback<F>(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> isize
    where
        F: Fn(HWND, u32, WPARAM, LPARAM) -> Reply,
    {
        const USER: i32 = (2 * std::mem::size_of::<isize>()) as i32; // DWLP_USER
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(window, USER, lparam as _);
            native::set_icon(window);
        }
        let state = GetWindowLongPtrW(window, USER) as *const Dialog<F>;
        let Some(state) = state.as_ref() else {
            return 0;
        };
        if message == WM_CLOSE || (message == WM_COMMAND && command(wparam) == IDCANCEL) {
            EndDialog(window, IDCANCEL as isize);
            return 1;
        }
        match (state.handle)(window, message, wparam, lparam) {
            Ok(result) => result,
            Err(error) if message == WM_INITDIALOG => {
                state.init_error.replace(Some(error));
                EndDialog(window, IDCANCEL as isize);
                1
            }
            Err(error) => {
                windows::show_message(window, &error, MB_ICONERROR);
                1
            }
        }
    }

    let state = Dialog {
        handle,
        init_error: RefCell::new(None),
    };
    // SAFETY: 模態呼叫期間 state 留喺原位，範本 ID 同 callback 泛型對應同一份狀態。
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(ptr::null()),
            UPDATES as usize as *const u16,
            owner,
            Some(callback::<F>),
            ptr::from_ref(&state) as LPARAM,
        )
    };
    if result == -1 {
        return Err(format!(
            "無法開啟 Windows 設定視窗（{}）",
            io::Error::last_os_error()
        ));
    }
    if let Some(error) = state.init_error.into_inner() {
        return Err(error);
    }
    Ok(())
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
