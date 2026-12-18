//! Maintenance 登入程序專用的全域剪貼簿快捷鍵。
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::{ptr, thread};

use windows_sys::Win32::Foundation::{HWND, WAIT_FAILED};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOD_ALT, MOD_CONTROL, VK_CONTROL, VK_LCONTROL,
    VK_MENU,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetGUIThreadInfo, MsgWaitForMultipleObjectsEx, PeekMessageW, GUITHREADINFO, MSG,
    MWMO_INPUTAVAILABLE, PM_REMOVE, QS_HOTKEY, WM_HOTKEY,
};

use super::{log_session, windows};
use crate::commands::{is_clipboard_setting, read_clipboard, CLIPBOARD_HOTKEY};
use crate::project_files::{read_text_bounded, FileStamp};
use crate::public_data::{CUSTOM, MAX_BYTES};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Hotkey {
    modifiers: u32,
    vk: u32,
}

const INVALID: &str = "custom.dict.yaml 的剪貼簿快捷鍵格式有誤。請用一個 Tab 分隔 __oxide_send_input_clipboard_raw__ 和快捷鍵，例如 Alt+V、Ctrl+8 或 Ctrl+Alt+V。";

fn parse(source: &str) -> Result<Option<Hotkey>, &'static str> {
    let mut settings = source
        .trim_start_matches('\u{feff}')
        .lines()
        .filter(|row| is_clipboard_setting(row));
    let Some(line) = settings.next() else {
        return Ok(None);
    };
    if settings.next().is_some() {
        return Err("custom.dict.yaml 重複設定了剪貼簿快捷鍵。請只保留一行。");
    }
    let (keys, letter) = line
        .strip_prefix(CLIPBOARD_HOTKEY)
        .and_then(|tail| tail.strip_prefix('\t'))
        .and_then(|keys| keys.rsplit_once('+'))
        .ok_or(INVALID)?;
    let modifiers = match keys.to_ascii_lowercase().as_str() {
        "ctrl" => MOD_CONTROL,
        "alt" => MOD_ALT,
        "ctrl+alt" | "alt+ctrl" => MOD_CONTROL | MOD_ALT,
        _ => return Err(INVALID),
    };
    let [vk] = letter.as_bytes() else {
        return Err(INVALID);
    };
    if !vk.is_ascii_alphanumeric() {
        return Err(INVALID);
    }
    Ok(Some(Hotkey {
        modifiers,
        vk: vk.to_ascii_uppercase().into(),
    }))
}

impl Hotkey {
    // 每種組合有獨立 ID，換鍵後可直接丟棄仍在佇列內的舊訊息。
    fn id(self) -> i32 {
        ((self.modifiers << 8) | self.vk) as i32
    }

    fn unregister(self) -> bool {
        // SAFETY: 由註冊快捷鍵嘅執行緒解除相同 ID。
        unsafe { UnregisterHotKey(ptr::null_mut(), self.id()) != 0 }
    }
}

fn replace(current: &mut Option<Hotkey>, next: Option<Hotkey>) -> Result<(), &'static str> {
    if *current == next {
        return Ok(());
    }
    if let Some(new) = next {
        // SAFETY: 空 HWND 將快捷鍵綁定目前訊息執行緒，按鍵及修飾鍵以數值傳入。
        if unsafe { RegisterHotKey(ptr::null_mut(), new.id(), new.modifiers, new.vk) } == 0 {
            return Err(
                "剪貼簿快捷鍵已被佔用或 Windows 無法註冊。請在 custom.dict.yaml 選用其他組合。",
            );
        }
    }
    if current.is_some_and(|old| !old.unregister()) {
        if let Some(new) = next {
            new.unregister();
        }
        return Err("無法解除原有的剪貼簿快捷鍵。");
    }
    *current = next;
    Ok(())
}

pub(super) fn start(root: PathBuf) {
    // 登入工作有機會等候 Broker 重啟，快捷鍵另用自己的 Windows 訊息佇列。
    if thread::Builder::new()
        .name("clipboard-hotkey".into())
        .spawn(move || listen(&root))
        .is_err()
    {
        log_session("clipboard_hotkey_start_failed", false);
    }
}

pub(in crate::maintenance) fn listen(root: &Path) {
    let path = root.join("dictionaries").join(CUSTOM);
    let mut state = Shortcut::default();
    let mut next_read = std::time::Instant::now();
    let mut burst_target = None;
    loop {
        let now = std::time::Instant::now();
        if now >= next_read {
            state.reload(&path);
            next_read = now + std::time::Duration::from_millis(125);
        }
        // 每個 Windows WM_HOTKEY 對應一次輸入，連發節奏由系統決定。
        let mut message = MSG::default();
        // SAFETY: MSG 由本執行緒獨佔，取得訊息後先讀取。
        if unsafe {
            PeekMessageW(
                &mut message,
                ptr::null_mut(),
                WM_HOTKEY,
                WM_HOTKEY,
                PM_REMOVE,
            )
        } != 0
        {
            if state
                .current
                .is_some_and(|key| key.id() as usize == message.wParam)
            {
                // 剪貼簿延遲回應期間可能已轉換視窗，不把排隊中的舊連發送去新焦點。
                if let Some(target) = *burst_target.get_or_insert_with(focus) {
                    if focus() == Some(target) {
                        send_clipboard(target);
                    }
                }
            }
            continue;
        }
        burst_target = None;
        // SAFETY: 等候訊息期間控制代碼數目同傳入陣列相符。
        if unsafe {
            MsgWaitForMultipleObjectsEx(0, ptr::null(), 125, QS_HOTKEY, MWMO_INPUTAVAILABLE)
        } == WAIT_FAILED
        {
            log_session("clipboard_hotkey_wait_failed", false);
            break;
        }
    }
    let _ = replace(&mut state.current, None);
}

#[derive(Default)]
struct Shortcut {
    current: Option<Hotkey>,
    stamp: Option<FileStamp>,
    missing: bool,
    warning: Option<thread::JoinHandle<()>>,
}

impl Shortcut {
    fn reload(&mut self, path: &Path) {
        let result = match FileStamp::read(path) {
            Ok(stamp) => {
                self.missing = false;
                if self.stamp.as_ref() == Some(&stamp) {
                    return;
                }
                let setting = match read_text_bounded(path, MAX_BYTES) {
                    Ok(text) => parse(&text),
                    Err(error) if error.kind() == ErrorKind::InvalidData => {
                        Err("無法讀取 custom.dict.yaml，請檢查檔案大小及 UTF-8 編碼。")
                    }
                    Err(_) => return, // 儲存期間的分享衝突，下一輪再讀。
                };
                self.stamp = Some(stamp);
                setting
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {
                // 編輯器以新檔取代原檔時，可能有一瞬間找不到檔案。
                if !self.missing || self.stamp.is_none() {
                    self.missing = true;
                    return;
                }
                self.stamp = None;
                Ok(None)
            }
            Err(_) => return,
        };
        if let Err(error) = result.and_then(|key| replace(&mut self.current, key)) {
            if self
                .warning
                .as_ref()
                .is_some_and(|task| !task.is_finished())
            {
                return;
            }
            let status = if self.current.is_some() {
                "原有快捷鍵仍然有效。"
            } else {
                "尚未啟用快捷鍵。"
            };
            self.warning = thread::Builder::new()
                .spawn(move || windows::warning_dialog(&format!("{error}\n{status}")))
                .ok();
        }
    }
}

fn focus() -> Option<HWND> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: GUITHREADINFO 已填寫 cbSize，成功先讀焦點資料。
    (unsafe { GetGUIThreadInfo(0, &mut info) } != 0 && !info.hwndFocus.is_null())
        .then_some(info.hwndFocus)
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send_clipboard(target: HWND) {
    let Some(text) = read_clipboard() else { return };
    let mut events = Vec::with_capacity(1026);
    let mut chars = text.chars().peekable();
    while chars.peek().is_some() {
        events.clear();
        // 單按住 Alt 時，文字會變成選單用的 WM_SYSCHAR。用同一批事件
        // 暫時配合 Ctrl，避免反覆放開再按 Alt 令應用程式啟動選單。
        // SAFETY: 只查詢虛擬鍵狀態，唔涉及記憶體輸出。
        let mask_alt = unsafe {
            GetAsyncKeyState(VK_MENU.into()) < 0 && GetAsyncKeyState(VK_CONTROL.into()) >= 0
        };
        if mask_alt {
            events.push(key(VK_LCONTROL, 0, 0));
        }
        // 每批保留完整代理對，換行只按原文送出。
        for ch in chars.by_ref().take(256) {
            for &unit in ch.encode_utf16(&mut [0; 2]).iter() {
                events.push(key(0, unit, KEYEVENTF_UNICODE));
                events.push(key(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP));
            }
        }
        if mask_alt {
            events.push(key(VK_LCONTROL, 0, KEYEVENTF_KEYUP));
        }
        if focus() != Some(target) {
            return;
        }
        let count = events.len() as u32;
        // SAFETY: INPUT 陣列維持至同步呼叫返回，數量及元素大小與切片一致。
        if unsafe { SendInput(count, events.as_ptr(), size_of::<INPUT>() as i32) } != count {
            log_session("clipboard_send_failed", false);
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_hotkey_only_activates_after_removing_the_comment() {
        let template = crate::public_data::test_template(CUSTOM);
        assert_eq!(parse(&template), Ok(None));
        let enabled = template.replace(&format!("#{CLIPBOARD_HOTKEY}"), CLIPBOARD_HOTKEY);
        assert_eq!(
            parse(&enabled),
            Ok(Some(Hotkey {
                modifiers: MOD_ALT,
                vk: b'V'.into()
            }))
        );
    }

    #[test]
    fn accepts_only_one_ascii_letter_or_digit_with_ctrl_alt_or_both() {
        for (keys, modifiers, key) in [
            ("Alt+V", MOD_ALT, b'V'),
            ("ctrl+a", MOD_CONTROL, b'A'),
            ("Ctrl+Alt+0", MOD_CONTROL | MOD_ALT, b'0'),
            ("Alt+Ctrl+9", MOD_CONTROL | MOD_ALT, b'9'),
        ] {
            let source = format!("\u{feff}---\r\n...\r\n字\ta\r\n{CLIPBOARD_HOTKEY}\t{keys}\r\n");
            assert_eq!(
                parse(&source),
                Ok(Some(Hotkey {
                    modifiers,
                    vk: key.into()
                }))
            );
        }
        for keys in [
            "",
            "V",
            "Alt",
            "Alt++",
            "Ctrl+Ctrl+A",
            "Ctrl+Shift+K",
            "Win+V",
            "Alt+F10",
            "Ctrl+字",
            "Alt+Ｖ",
            "Alt+?",
            "Ctrl+Alt+",
            "Alt+ V",
            "Ctrl+1\t",
            "\tCtrl+1",
            "Ctrl+0\tAlt+V",
        ] {
            assert!(
                parse(&format!("...\n{CLIPBOARD_HOTKEY}\t{keys}")).is_err(),
                "{keys}"
            );
        }
    }

    #[test]
    fn only_an_absent_or_commented_binding_disables_the_shortcut() {
        for source in [
            "...\n",
            "...\n測試\tfoo\n",
            "...\n#__oxide_send_input_clipboard_raw__\tAlt+V",
            "...\n  # __oxide_send_input_clipboard_raw__\tAlt+V",
        ] {
            assert_eq!(parse(source), Ok(None));
        }
        for tail in [
            "",
            "  Alt+V",
            "Alt+V",
            ": Alt+V",
            "=Ctrl+A",
            "\tAlt+V\n__oxide_send_input_clipboard_raw__\tAlt+V",
        ] {
            assert!(
                parse(&format!("...\n{CLIPBOARD_HOTKEY}{tail}")).is_err(),
                "{tail}"
            );
        }
    }
}
