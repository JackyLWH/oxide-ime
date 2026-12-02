//! 設定視窗與儲存。Windows 對話框只在 Maintenance 程序內執行。
use std::cell::{Cell, RefCell};
use std::fs;
use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::{
    Controls::*, Input::KeyboardAndMouse::EnableWindow, WindowsAndMessaging::*,
};

use super::{native, picker, windows};
use crate::maintenance::session::programs::{
    self, Rule, DEFAULT_DELAY_MS, MAX_DELAY_MS, MAX_RULES, RULES_FILE,
};
use crate::update::settings::{self, GROUPS, INTERVAL as INTERVAL_FILE, PERIODS, POLICY};
use crate::win32::{wide, wide_os};

const UPDATES: u16 = 101;
const RESTART: u16 = 102;
const FIRST_GROUP: i32 = 110;
const INTERVAL: i32 = 116;
const PROGRAMS: i32 = 120;
const ADD: i32 = 121;
const REMOVE: i32 = 122;
const DELAY: i32 = 123;
const SPIN: i32 = 124;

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
    show_for(owner, UPDATES, |window, message, wparam, _| {
        match (message, command(wparam)) {
            (WM_INITDIALOG, _) => {
                for (index, enabled) in selected.into_iter().enumerate() {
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
    })?;
    Ok(())
}

struct RestartEditor<'a> {
    setting: &'a Path,
    rules: RefCell<Vec<Rule>>,
    selection: Cell<Option<usize>>,
    filling: Cell<bool>,
}

impl RestartEditor<'_> {
    fn notify(&self, window: HWND, notification: &NMHDR, lparam: LPARAM) -> Result<isize, String> {
        match (notification.idFrom as i32, notification.code) {
            (PROGRAMS, LVN_ITEMCHANGED) if !self.filling.get() => self.selection_changed(window),
            (SPIN, UDN_DELTAPOS) if self.selection.get().is_some() => {
                let current = edit_text(window, DELAY);
                let current = parse_delay(&current).unwrap_or(DEFAULT_DELAY_MS) as i64;
                let delta = unsafe { (*(lparam as *const NMUPDOWN)).iDelta };
                let next = (current - i64::from(delta) * 250).clamp(0, MAX_DELAY_MS as i64);
                set_text(window, DELAY, &format_delay(next as u64));
                // 數值以毫秒保存，原生微調控制項只提供上／下操作。
                unsafe { SetWindowLongPtrW(window, DWLP_MSGRESULT as i32, 1) };
                return Ok(1);
            }
            _ => (),
        }
        Ok(0)
    }

    fn handle(
        &self,
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Result<isize, String> {
        match (message, command(wparam)) {
            (WM_INITDIALOG, _) => {
                self.init(window)?;
                Ok(1)
            }
            (WM_NOTIFY, _) if lparam != 0 => {
                let header = unsafe { &*(lparam as *const NMHDR) };
                self.notify(window, header, lparam)
            }
            (WM_COMMAND, ADD) => {
                self.add(window)?;
                Ok(1)
            }
            (WM_COMMAND, REMOVE) => {
                if let Some(index) = self.selection.get() {
                    self.rules.borrow_mut().remove(index);
                    let next = index.min(self.rules.borrow().len().saturating_sub(1));
                    self.fill(window, Some(next))?;
                }
                Ok(1)
            }
            (WM_COMMAND, DELAY) if (wparam >> 16) as u32 == EN_CHANGE => {
                if !self.filling.get() {
                    // 輸入小數期間容許暫時留空，按儲存時再驗證。
                    let _ = self.store_edit(window);
                }
                Ok(1)
            }
            (WM_COMMAND, IDOK) => {
                self.store_edit(window)?;
                let bytes = serde_json::to_vec_pretty(&*self.rules.borrow())
                    .map_err(|error| error.to_string())?;
                fs::create_dir_all(self.setting).map_err(|error| error.to_string())?;
                save(&self.setting.join(RULES_FILE), &bytes)?;
                accept(window)
            }
            _ => Ok(0),
        }
    }

    fn init(&self, window: HWND) -> Result<(), String> {
        send(
            window,
            PROGRAMS,
            LVM_SETEXTENDEDLISTVIEWSTYLE,
            0,
            LVS_EX_FULLROWSELECT as LPARAM,
        );
        let mut bounds = RECT {
            right: 102,
            ..Default::default()
        };
        let mut list_bounds = RECT::default();
        unsafe {
            MapDialogRect(window, &mut bounds);
            GetClientRect(GetDlgItem(window, PROGRAMS), &mut list_bounds);
        }
        for (column, title, width) in [
            (0, "執行檔路徑或名稱", list_bounds.right - bounds.right - 2),
            (1, "前景等待（秒）", bounds.right),
        ] {
            let mut title = wide(title);
            let value = LVCOLUMNW {
                mask: LVCF_TEXT | LVCF_WIDTH,
                cx: width,
                pszText: title.as_mut_ptr(),
                ..Default::default()
            };
            if send(
                window,
                PROGRAMS,
                LVM_INSERTCOLUMNW,
                column,
                ptr::from_ref(&value) as LPARAM,
            ) == -1
            {
                return Err("無法建立指定程式清單".into());
            }
        }
        send(window, DELAY, EM_LIMITTEXT, 8, 0);
        send(
            window,
            SPIN,
            UDM_SETBUDDY,
            unsafe { GetDlgItem(window, DELAY) } as usize,
            0,
        );
        // 由應用程式計算小數，讓控制項每次都可往上或往下發出通知。
        send(window, SPIN, UDM_SETRANGE32, 0, 2);
        send(window, SPIN, UDM_SETPOS32, 0, 1);
        self.fill(window, Some(0))
    }

    fn fill(&self, window: HWND, select: Option<usize>) -> Result<(), String> {
        self.filling.set(true);
        let result = self.fill_list(window, select);
        self.selection.set(None);
        self.filling.set(false);
        self.selection_changed(window);
        result
    }

    fn fill_list(&self, window: HWND, select: Option<usize>) -> Result<(), String> {
        let rules = self.rules.borrow();
        send(window, PROGRAMS, LVM_DELETEALLITEMS, 0, 0);
        for (index, rule) in rules.iter().enumerate() {
            let mut path = wide_os(rule.path.as_os_str());
            let item = LVITEMW {
                mask: LVIF_TEXT,
                iItem: index as i32,
                pszText: path.as_mut_ptr(),
                ..Default::default()
            };
            if send(
                window,
                PROGRAMS,
                LVM_INSERTITEMW,
                0,
                ptr::from_ref(&item) as LPARAM,
            ) == -1
            {
                return Err("無法加入指定程式清單".into());
            }
            self.set_delay_cell(window, index, rule.delay_ms);
        }
        if let Some(index) = select.filter(|index| *index < rules.len()) {
            let item = LVITEMW {
                stateMask: LVIS_SELECTED | LVIS_FOCUSED,
                state: LVIS_SELECTED | LVIS_FOCUSED,
                ..Default::default()
            };
            send(
                window,
                PROGRAMS,
                LVM_SETITEMSTATE,
                index,
                ptr::from_ref(&item) as LPARAM,
            );
            send(window, PROGRAMS, LVM_ENSUREVISIBLE, index, 0);
        }
        Ok(())
    }

    fn selection_changed(&self, window: HWND) {
        let index = send(
            window,
            PROGRAMS,
            LVM_GETNEXTITEM,
            usize::MAX,
            LVNI_SELECTED as LPARAM,
        );
        let selection = usize::try_from(index).ok();
        for control in [DELAY, SPIN, REMOVE] {
            unsafe { EnableWindow(GetDlgItem(window, control), i32::from(selection.is_some())) };
        }
        if self.selection.replace(selection) == selection && selection.is_some() {
            return;
        }
        let value = selection
            .and_then(|index| {
                self.rules
                    .borrow()
                    .get(index)
                    .map(|rule| format_delay(rule.delay_ms))
            })
            .unwrap_or_default();
        self.filling.set(true);
        set_text(window, DELAY, &value);
        self.filling.set(false);
    }

    fn set_delay_cell(&self, window: HWND, index: usize, delay: u64) {
        let mut text = wide(&format_delay(delay));
        let item = LVITEMW {
            iSubItem: 1,
            pszText: text.as_mut_ptr(),
            ..Default::default()
        };
        send(
            window,
            PROGRAMS,
            LVM_SETITEMTEXTW,
            index,
            ptr::from_ref(&item) as LPARAM,
        );
    }

    fn store_edit(&self, window: HWND) -> Result<(), String> {
        let Some(index) = self.selection.get() else {
            return Ok(());
        };
        let delay =
            parse_delay(&edit_text(window, DELAY)).ok_or("請輸入 0 至 600 秒，最多三位小數。")?;
        let existing = {
            let mut rules = self.rules.borrow_mut();
            let rule = rules.get_mut(index).ok_or("找不到選取的程式")?;
            std::mem::replace(&mut rule.delay_ms, delay)
        };
        if existing != delay {
            self.set_delay_cell(window, index, delay);
        }
        Ok(())
    }

    fn add(&self, window: HWND) -> Result<(), String> {
        let Some(path) = picker::executable(window)? else {
            return Ok(());
        };
        let key = programs::path_key(&path).ok_or("請選擇 Windows 執行檔（.exe）。")?;
        let mut rules = self.rules.borrow_mut();
        let selected = rules
            .iter()
            .position(|rule| programs::path_key(&rule.path).as_deref() == Some(&key));
        let index = if let Some(index) = selected {
            index
        } else {
            if rules.len() >= MAX_RULES {
                return Err(format!("最多可設定 {MAX_RULES} 個程式。"));
            }
            let index = rules.len();
            rules.push(Rule {
                path,
                delay_ms: DEFAULT_DELAY_MS,
            });
            index
        };
        drop(rules);
        self.fill(window, Some(index))
    }
}

pub(super) fn restart(setting: &Path) -> Result<bool, String> {
    let Some(_lock) = windows::Lock::acquire("RestartSettings")? else {
        return Ok(false);
    };
    let classes = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES | ICC_UPDOWN_CLASS,
    };
    if unsafe { InitCommonControlsEx(&classes) } == 0 {
        return Err(format!(
            "無法初始化 Windows 視窗元件（{}）",
            io::Error::last_os_error()
        ));
    }
    let editor = RestartEditor {
        setting,
        rules: RefCell::new(
            programs::load_rules(setting)
                .map_err(|error| format!("無法讀取指定程式設定（{error}）"))?,
        ),
        selection: Cell::new(None),
        filling: Cell::new(false),
    };
    show(RESTART, |window, message, wparam, lparam| {
        editor.handle(window, message, wparam, lparam)
    })
}

fn parse_delay(text: &str) -> Option<u64> {
    let text = text.trim();
    let (seconds, fraction) = text.split_once(['.', ',']).unwrap_or((text, ""));
    if (seconds.is_empty() && fraction.is_empty())
        || !seconds.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || fraction.len() > 3
    {
        return None;
    }
    let seconds = if seconds.is_empty() {
        0
    } else {
        seconds.parse::<u64>().ok()?
    };
    let millis = if fraction.is_empty() {
        0
    } else {
        fraction.parse::<u64>().ok()? * 10u64.pow(3 - fraction.len() as u32)
    };
    let delay = seconds.checked_mul(1_000)?.checked_add(millis)?;
    (delay <= MAX_DELAY_MS).then_some(delay)
}

fn format_delay(millis: u64) -> String {
    let remainder = millis % 1_000;
    let seconds = millis / 1_000;
    if remainder == 0 {
        seconds.to_string()
    } else {
        format!("{seconds}.{remainder:03}")
            .trim_end_matches('0')
            .to_owned()
    }
}

#[cfg(feature = "private-discord")]
pub(super) fn discord(setting: &Path) -> Result<(), String> {
    use crate::update::discord::{valid_webhook, SETTINGS_FILE};
    use std::io::Read;

    const DIALOG: u16 = 103;
    const URL: i32 = 130;
    const MAX_LENGTH: usize = 512;

    let path = setting.join(SETTINGS_FILE);
    let mut stored = String::new();
    let error = |_| "無法讀取 Discord 設定。請檢查資料目錄的讀取權限。".to_owned();
    match fs::File::open(&path) {
        Ok(file) => {
            file.take(MAX_LENGTH as u64 + 1)
                .read_to_string(&mut stored)
                .map_err(error)?;
            if stored.len() > MAX_LENGTH {
                stored.clear();
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(other) => return Err(error(other)),
    }
    show(DIALOG, |window, message, wparam, _| {
        match (message, command(wparam)) {
            (WM_INITDIALOG, _) => {
                send(window, URL, EM_LIMITTEXT, MAX_LENGTH, 0);
                set_text(window, URL, stored.trim_start_matches('\u{feff}').trim());
                send(window, URL, EM_SETSEL, 0, -1);
                Ok(1)
            }
            (WM_COMMAND, IDOK) => {
                let value = edit_text(window, URL);
                let value = value.trim();
                if !value.is_empty() && !valid_webhook(value) {
                    return Err("請輸入完整的 Discord Webhook 網址。".into());
                }
                fs::create_dir_all(setting)
                    .map_err(|_| "無法儲存 Discord 設定。請檢查資料目錄的寫入權限。")?;
                save(&path, value.as_bytes())
                    .map_err(|_| "無法儲存 Discord 設定。請檢查資料目錄的寫入權限。")?;
                accept(window)
            }
            _ => Ok(0),
        }
    })?;
    Ok(())
}

fn command(wparam: WPARAM) -> i32 {
    (wparam & 0xffff) as i32
}

fn send(window: HWND, control: i32, message: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    unsafe { SendDlgItemMessageW(window, control, message, wparam, lparam) }
}

fn set_text(window: HWND, control: i32, text: &str) {
    unsafe { SetDlgItemTextW(window, control, wide(text).as_ptr()) };
}

fn edit_text(window: HWND, control: i32) -> String {
    let length = unsafe { GetWindowTextLengthW(GetDlgItem(window, control)) } as usize;
    let mut value = vec![0u16; length + 1];
    let length =
        unsafe { GetDlgItemTextW(window, control, value.as_mut_ptr(), value.len() as i32) };
    String::from_utf16_lossy(&value[..length as usize])
}

fn accept(window: HWND) -> Result<isize, String> {
    unsafe { EndDialog(window, IDOK as isize) };
    Ok(1)
}

type Reply = Result<isize, String>;

fn show<F>(id: u16, handle: F) -> Result<bool, String>
where
    F: Fn(HWND, u32, WPARAM, LPARAM) -> Reply,
{
    show_for(ptr::null_mut(), id, handle)
}

fn show_for<F>(owner: HWND, id: u16, handle: F) -> Result<bool, String>
where
    F: Fn(HWND, u32, WPARAM, LPARAM) -> Reply,
{
    struct Dialog<F> {
        handle: F,
        init_error: RefCell<Option<String>>,
    }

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
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(ptr::null()),
            id as usize as *const u16,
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
    Ok(result == IDOK as isize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_parses_in_seconds_without_dropping_zero_or_milliseconds() {
        for (text, delay) in [
            ("0", 0),
            ("1.5", 1500),
            ("1,25", 1250),
            (".003", 3),
            ("600", 600_000),
        ] {
            assert_eq!(parse_delay(text), Some(delay));
            assert_eq!(parse_delay(&format_delay(delay)), Some(delay));
        }
        for invalid in [
            "",
            ".",
            "1e2",
            "-1",
            "600.001",
            "0.0001",
            "1.2.3",
            "18446744073709551615",
        ] {
            assert_eq!(parse_delay(invalid), None, "{invalid}");
        }
    }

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
