//! Notepad++ 採證只記錄兩種約定操作的 TSF 處理狀態。
use super::ffi::Raw;
use super::keys::{dispatch::KeyDecision, KeyMessage};
use super::{scintilla, TextService};
use crate::diagnostics::{self, Level};
use crate::win32::{wide, GetAncestor, GetFocus, GetForegroundWindow};
use std::sync::OnceLock;
use windows_sys::Win32::Foundation::{CloseHandle, SetLastError, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{OpenEventW, WaitForSingleObject};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;

const GA_ROOT: u32 = 2;
const SYNCHRONIZE: u32 = 0x0010_0000;
const VK_C: usize = 0x43;
const VK_F: usize = 0x46;

fn enabled() -> bool {
    static GATE_NAME: OnceLock<Option<Vec<u16>>> = OnceLock::new();
    let last_error = crate::win32::last_error_code();
    let name = GATE_NAME.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        exe.file_name()?
            .eq_ignore_ascii_case("notepad++.exe")
            .then(|| {
                wide(&format!(
                    "Local\\OxideIme.NppCopyTrace.{}",
                    std::process::id()
                ))
            })
    });
    // 不保留 handle。採證程序退出後，由 Windows 結束這個啟用狀態。
    // SAFETY: 事件名稱由 OnceLock 持有，只查詢已開啟嘅事件並配對關閉。
    let signaled = name.as_ref().is_some_and(|name| unsafe {
        let handle = OpenEventW(SYNCHRONIZE, 0, name.as_ptr());
        if handle.is_null() {
            false
        } else {
            let signaled = WaitForSingleObject(handle, 0) == WAIT_OBJECT_0;
            CloseHandle(handle);
            signaled
        }
    });
    // SAFETY: 還原本執行緒進入診斷前嘅錯誤碼。
    unsafe { SetLastError(last_error) };
    signaled
}

fn probe_kind(key: usize, ctrl: bool) -> Option<i64> {
    match key {
        VK_C if ctrl => Some(1), // 複製快捷鍵
        VK_F => Some(2),         // 合成測試鍵
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct State {
    ascii: i64,
    composing: bool,
}

impl State {
    // SAFETY: 只讀由當前按鍵回呼保活嘅服務狀態，唔保存借用。
    unsafe fn get(service: *const TextService) -> Self {
        Self {
            ascii: (*service)
                .session
                .as_ref()
                .map_or(-1, |session| i64::from(session.ascii_mode)),
            composing: (*service).composition.is_active(),
        }
    }
}

pub(super) struct Probe {
    kind: i64,
    ctrl: bool,
    message_ms: u32,
    editor: Raw,
    before: State,
}

impl Probe {
    /// 在輸入範圍已獲准處理後，由 TSF 的兩種按下回呼呼叫。
    // SAFETY: 目前按鍵回呼持有服務，編輯器控制代碼只作同步狀態核對。
    pub(super) unsafe fn begin(service: *const TextService, message: KeyMessage) -> Option<Self> {
        if !matches!(message.key, VK_C | VK_F) {
            return None;
        }
        let message_ms = message.initial_press_time()?;
        if !enabled() {
            return None;
        }
        let ctrl = GetKeyState(0x11) < 0;
        let kind = probe_kind(message.key, ctrl)?;
        let editor = scintilla::focused_editor()?;
        if GetAncestor(editor, GA_ROOT) != GetForegroundWindow() {
            return None;
        }
        Some(Self {
            kind,
            ctrl,
            message_ms,
            editor,
            before: State::get(service),
        })
    }

    // SAFETY: 目前按鍵回呼持有服務，編輯器控制代碼只作同步狀態核對。
    pub(super) unsafe fn finish(
        self,
        service: *const TextService,
        operation: &'static str,
        handled: bool,
        decision: KeyDecision,
    ) {
        if !enabled()
            || self.editor != GetFocus()
            || GetAncestor(self.editor, GA_ROOT) != GetForegroundWindow()
        {
            return;
        }
        let after = State::get(service);
        diagnostics::event(
            Level::Detail,
            "tsf",
            operation,
            &[
                ("probe", self.kind),
                ("eaten", i64::from(handled)),
                ("decision", decision as i64),
                ("ctrl", i64::from(self.ctrl)),
                ("ascii_before", self.before.ascii),
                ("ascii_after", after.ascii),
                ("composing_before", i64::from(self.before.composing)),
                ("composing_after", i64::from(after.composing)),
                ("message_ms", i64::from(self.message_ms)),
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trace_has_only_two_fixed_probe_kinds() {
        for key in 0..=255 {
            for ctrl in [false, true] {
                let expected = match (key, ctrl) {
                    (0x43, true) => Some(1),
                    (0x46, _) => Some(2),
                    _ => None,
                };
                assert_eq!(probe_kind(key, ctrl), expected);
            }
        }
    }
}
