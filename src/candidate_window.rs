//! 不搶焦點的原生橫向候選窗。
use std::ptr;

use crate::engine::CandidateView;
use crate::ffi::{Raw, Rect};

const WS_POPUP: u32 = 0x80000000;
const WS_BORDER: u32 = 0x00800000;
const SS_CENTERIMAGE: u32 = 0x00000200;
const SS_NOPREFIX: u32 = 0x00000080;
const WS_EX_TOOLWINDOW: u32 = 0x00000080;
const WS_EX_TOPMOST: u32 = 0x00000008;
const WS_EX_NOACTIVATE: u32 = 0x08000000;
const WM_SETFONT: u32 = 0x0030;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_SHOWWINDOW: u32 = 0x0040;
const LOGPIXELSY: i32 = 90;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Default)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
struct GuiThreadInfo {
    size: u32,
    flags: u32,
    active: Raw,
    focus: Raw,
    capture: Raw,
    menu_owner: Raw,
    move_size: Raw,
    caret: Raw,
    caret_rect: Rect,
}

#[repr(C)]
struct MonitorInfo {
    size: u32,
    monitor: Rect,
    work: Rect,
    flags: u32,
}

#[link(name = "user32")]
extern "system" {
    fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        name: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Raw,
        menu: Raw,
        instance: Raw,
        param: Raw,
    ) -> Raw;
    fn DestroyWindow(window: Raw) -> i32;
    fn ShowWindow(window: Raw, command: i32) -> i32;
    fn SetWindowTextW(window: Raw, text: *const u16) -> i32;
    fn SendMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn SetWindowPos(window: Raw, after: Raw, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn GetDC(window: Raw) -> Raw;
    fn ReleaseDC(window: Raw, dc: Raw) -> i32;
    fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
    fn ClientToScreen(window: Raw, point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> Raw;
    fn GetMonitorInfoW(monitor: Raw, info: *mut MonitorInfo) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> Raw;
    fn DeleteObject(object: Raw) -> i32;
    fn SelectObject(dc: Raw, object: Raw) -> Raw;
    fn GetDeviceCaps(dc: Raw, index: i32) -> i32;
    fn GetTextExtentPoint32W(dc: Raw, text: *const u16, count: i32, size: *mut Size) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn label(candidates: &[CandidateView], page: usize, has_next: bool) -> String {
    let mut parts = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        if candidate.selected {
            parts.push(format!("【{}】{}", index + 1, candidate.text));
        } else {
            parts.push(format!(" {}. {}", index + 1, candidate.text));
        }
    }
    if page > 0 || has_next {
        parts.push(format!(
            "  {}{}",
            page + 1,
            if has_next { " ›" } else { "" }
        ));
    }
    parts.join("   ")
}

pub(crate) struct CandidateWindow {
    window: Raw,
    font: Raw,
    anchor: Option<Rect>,
}

impl CandidateWindow {
    pub(crate) fn new() -> Self {
        Self {
            window: ptr::null_mut(),
            font: ptr::null_mut(),
            anchor: None,
        }
    }

    pub(crate) fn hide(&mut self) {
        if !self.window.is_null() {
            unsafe {
                ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    pub(crate) fn reset(&mut self) {
        self.hide();
        self.anchor = None;
    }

    pub(crate) fn update(
        &mut self,
        candidates: &[CandidateView],
        page: usize,
        has_next: bool,
        anchor: Option<Rect>,
    ) {
        if let Some(rect) =
            anchor.filter(|r| r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0)
        {
            self.anchor = Some(rect);
        }
        if candidates.is_empty() {
            self.hide();
            return;
        }
        unsafe {
            if !self.ensure_window() {
                return;
            }
            let text = wide(&label(candidates, page, has_next));
            if SetWindowTextW(self.window, text.as_ptr()) == 0 {
                return;
            }
            let dc = GetDC(self.window);
            let mut size = Size::default();
            if !dc.is_null() {
                let old = if self.font.is_null() {
                    ptr::null_mut()
                } else {
                    SelectObject(dc, self.font)
                };
                let _ =
                    GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
                if !old.is_null() {
                    SelectObject(dc, old);
                }
                ReleaseDC(self.window, dc);
            }
            let width = (size.cx + 18).max(100);
            let height = (size.cy + 12).max(30);
            let Some(rect) = self.anchor.or_else(|| fallback_rect()) else {
                self.hide();
                return;
            };
            let (x, y) = fit_to_monitor(rect, width, height);
            SetWindowPos(
                self.window,
                (-1isize) as Raw,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            ShowWindow(self.window, SW_SHOWNOACTIVATE);
        }
    }

    unsafe fn ensure_window(&mut self) -> bool {
        if !self.window.is_null() {
            return true;
        }
        self.window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            wide("STATIC").as_ptr(),
            wide("").as_ptr(),
            WS_POPUP | WS_BORDER | SS_CENTERIMAGE | SS_NOPREFIX,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if self.window.is_null() {
            return false;
        }
        let dc = GetDC(self.window);
        let dpi = if dc.is_null() {
            96
        } else {
            GetDeviceCaps(dc, LOGPIXELSY)
        };
        if !dc.is_null() {
            ReleaseDC(self.window, dc);
        }
        let height = -((17 * dpi.max(1) + 36) / 72);
        self.font = CreateFontW(
            height,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            1,
            0,
            0,
            0,
            0,
            wide("DFKai-SB").as_ptr(),
        );
        if !self.font.is_null() {
            SendMessageW(self.window, WM_SETFONT, self.font as usize, 1);
        }
        true
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

unsafe fn fallback_rect() -> Option<Rect> {
    let mut info = GuiThreadInfo {
        size: std::mem::size_of::<GuiThreadInfo>() as u32,
        flags: 0,
        active: ptr::null_mut(),
        focus: ptr::null_mut(),
        capture: ptr::null_mut(),
        menu_owner: ptr::null_mut(),
        move_size: ptr::null_mut(),
        caret: ptr::null_mut(),
        caret_rect: Rect::default(),
    };
    if GetGUIThreadInfo(GetCurrentThreadId(), &mut info) == 0 {
        return None;
    }
    if !info.caret.is_null() {
        let mut top = Point {
            x: info.caret_rect.left,
            y: info.caret_rect.top,
        };
        let mut bottom = Point {
            x: info.caret_rect.right,
            y: info.caret_rect.bottom,
        };
        if ClientToScreen(info.caret, &mut top) != 0 && ClientToScreen(info.caret, &mut bottom) != 0
        {
            return Some(Rect {
                left: top.x,
                top: top.y,
                right: bottom.x,
                bottom: bottom.y,
            });
        }
    }
    // 部分應用程式沒有傳回 TSF 文字座標，也不使用系統插入點。
    // 至少將候選窗放在取得焦點的控制項內，避免候選完全無法顯示。
    if info.focus.is_null() {
        return None;
    }
    let mut top = Point { x: 8, y: 8 };
    if ClientToScreen(info.focus, &mut top) == 0 {
        return None;
    }
    Some(Rect {
        left: top.x,
        top: top.y,
        right: top.x + 1,
        bottom: top.y + 24,
    })
}

unsafe fn fit_to_monitor(anchor: Rect, width: i32, height: i32) -> (i32, i32) {
    let point = Point {
        x: anchor.left,
        y: anchor.bottom,
    };
    let monitor = MonitorFromPoint(point, 2); // MONITOR_DEFAULTTONEAREST
    let mut info = MonitorInfo {
        size: std::mem::size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(),
        work: Rect::default(),
        flags: 0,
    };
    if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
        return (point.x, point.y);
    }
    let x = point.x.clamp(
        info.work.left,
        (info.work.right - width).max(info.work.left),
    );
    let y = if point.y + height <= info.work.bottom {
        point.y
    } else {
        (anchor.top - height).max(info.work.top)
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[link(name = "user32")]
    extern "system" {
        fn CreateDesktopW(
            name: *const u16,
            device: Raw,
            devmode: Raw,
            flags: u32,
            access: u32,
            security: Raw,
        ) -> Raw;
        fn GetThreadDesktop(thread: u32) -> Raw;
        fn SetThreadDesktop(desktop: Raw) -> i32;
        fn CloseDesktop(desktop: Raw) -> i32;
        fn IsWindowVisible(window: Raw) -> i32;
        fn GetWindowTextW(window: Raw, text: *mut u16, capacity: i32) -> i32;
        fn GetWindowLongPtrW(window: Raw, index: i32) -> isize;
    }
    #[test]
    fn labels_mark_the_selected_item_without_changing_its_text() {
        let views = vec![
            CandidateView {
                text: "日".into(),
                selected: true,
            },
            CandidateView {
                text: "長詞…".into(),
                selected: false,
            },
        ];
        assert_eq!(label(&views, 0, true), "【1】日    2. 長詞…     1 ›");
    }

    #[test]
    #[ignore = "需要 Windows 互動工作站；只在獨立且不可見的測試桌面建立視窗"]
    fn candidate_window_shows_and_hides_without_activation() {
        struct Desktop {
            old: Raw,
            test: Raw,
        }
        impl Drop for Desktop {
            fn drop(&mut self) {
                unsafe {
                    SetThreadDesktop(self.old);
                    CloseDesktop(self.test);
                }
            }
        }
        unsafe {
            let old = GetThreadDesktop(GetCurrentThreadId());
            let name = wide(&format!("rust-ime-ui-test-{}", std::process::id()));
            let test = CreateDesktopW(
                name.as_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                0x000f_01ff,
                ptr::null_mut(),
            );
            assert!(!old.is_null() && !test.is_null(), "無法建立隔離桌面");
            assert_ne!(SetThreadDesktop(test), 0, "無法切換測試執行緒桌面");
            let _desktop = Desktop { old, test };
            let mut window = CandidateWindow::new();
            let candidates = [
                CandidateView {
                    text: "日".into(),
                    selected: true,
                },
                CandidateView {
                    text: "曰".into(),
                    selected: false,
                },
            ];
            window.update(
                &candidates,
                0,
                true,
                Some(Rect {
                    left: 100,
                    top: 100,
                    right: 101,
                    bottom: 120,
                }),
            );
            assert!(!window.window.is_null());
            assert_ne!(IsWindowVisible(window.window), 0);
            assert_ne!(
                GetWindowLongPtrW(window.window, -20) & WS_EX_NOACTIVATE as isize,
                0
            );
            let mut text = [0u16; 128];
            let len = GetWindowTextW(window.window, text.as_mut_ptr(), text.len() as i32);
            assert_eq!(
                String::from_utf16_lossy(&text[..len as usize]),
                "【1】日    2. 曰     1 ›"
            );
            let original = format!("{}\n第二行", "長".repeat(30));
            let long = [CandidateView {
                text: crate::engine::preview(&original),
                selected: true,
            }];
            window.update(&long, 0, false, None);
            let len = GetWindowTextW(window.window, text.as_mut_ptr(), text.len() as i32);
            let displayed = String::from_utf16_lossy(&text[..len as usize]);
            assert!(displayed.contains('…'));
            assert!(!displayed.contains('\n') && !displayed.contains(&original));
            window.reset();
            assert_eq!(IsWindowVisible(window.window), 0);
        }
    }
}
