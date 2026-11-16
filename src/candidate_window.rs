//! 不搶焦點的原生橫向候選窗。
use std::ptr;

use crate::engine::{CandidateView, SwitchView};
use crate::ffi::{Raw, Rect};

const WS_POPUP: u32 = 0x80000000;
const SS_CENTERIMAGE: u32 = 0x00000200;
const SS_NOPREFIX: u32 = 0x00000080;
const WS_EX_TOOLWINDOW: u32 = 0x00000080;
const WS_EX_TOPMOST: u32 = 0x00000008;
const WS_EX_NOACTIVATE: u32 = 0x08000000;
const WM_SETFONT: u32 = 0x0030;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SWP_NOACTIVATE: u32 = 0x0010;
const LOGPIXELSY: i32 = 90;
const GWLP_WNDPROC: i32 = -4;
const GWLP_USERDATA: i32 = -21;
const WM_PAINT: u32 = 0x000f;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_TIMER: u32 = 0x0113;
const WM_LBUTTONDOWN: u32 = 0x0201;
const COLOR_BACKGROUND: u32 = 0x00ff_ffff;
const COLOR_BORDER: u32 = 0x00e2_e2e2;
const COLOR_HIGHLIGHT: u32 = 0x00ce_7539; // Weasel 的 BGR 色碼。
const COLOR_TEXT: u32 = 0;
const COLOR_PAGE: u32 = 0x0090_9090;
const SRCCOPY: u32 = 0x00cc_0020;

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
struct PaintStruct {
    dc: Raw,
    erase: i32,
    paint: Rect,
    restore: i32,
    incremental: i32,
    reserved: [u8; 32],
}

struct PaintItem {
    text: Vec<u16>,
    rect: Rect,
    selected: bool,
}

struct PaintPage {
    text: Vec<u16>,
    rect: Rect,
}

struct PaintModel {
    original_proc: isize,
    font: Raw,
    page_font: Raw,
    items: Vec<PaintItem>,
    page: Option<PaintPage>,
    width: i32,
    height: i32,
    padding: i32,
    clickable_count: usize,
    click_owner: Raw,
    click_handler: Option<unsafe fn(Raw, usize)>,
    #[cfg(test)]
    show_events: std::cell::Cell<usize>,
    #[cfg(test)]
    hide_events: std::cell::Cell<usize>,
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
    fn IsWindowVisible(window: Raw) -> i32;
    fn GetWindowRect(window: Raw, rect: *mut Rect) -> i32;
    fn SetWindowTextW(window: Raw, text: *const u16) -> i32;
    fn SendMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn SetWindowPos(window: Raw, after: Raw, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn GetDC(window: Raw) -> Raw;
    fn ReleaseDC(window: Raw, dc: Raw) -> i32;
    fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
    fn ClientToScreen(window: Raw, point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> Raw;
    fn GetMonitorInfoW(monitor: Raw, info: *mut MonitorInfo) -> i32;
    fn GetWindowLongPtrW(window: Raw, index: i32) -> isize;
    fn SetWindowLongPtrW(window: Raw, index: i32, value: isize) -> isize;
    fn CallWindowProcW(
        proc: isize,
        window: Raw,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize;
    fn DefWindowProcW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn BeginPaint(window: Raw, paint: *mut PaintStruct) -> Raw;
    fn EndPaint(window: Raw, paint: *const PaintStruct) -> i32;
    fn FillRect(dc: Raw, rect: *const Rect, brush: Raw) -> i32;
    fn FrameRect(dc: Raw, rect: *const Rect, brush: Raw) -> i32;
    fn DrawTextW(dc: Raw, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
    fn InvalidateRect(window: Raw, rect: *const Rect, erase: i32) -> i32;
    fn SetTimer(window: Raw, id: usize, interval: u32, callback: Raw) -> usize;
    fn KillTimer(window: Raw, id: usize) -> i32;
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
    fn CreateSolidBrush(color: u32) -> Raw;
    fn CreatePen(style: i32, width: i32, color: u32) -> Raw;
    fn CreateCompatibleDC(dc: Raw) -> Raw;
    fn DeleteDC(dc: Raw) -> i32;
    fn CreateCompatibleBitmap(dc: Raw, width: i32, height: i32) -> Raw;
    fn BitBlt(
        dest: Raw,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        source: Raw,
        source_x: i32,
        source_y: i32,
        rop: u32,
    ) -> i32;
    fn SetTextColor(dc: Raw, color: u32) -> u32;
    fn SetBkMode(dc: Raw, mode: i32) -> i32;
    fn RoundRect(
        dc: Raw,
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

fn label(candidates: &[CandidateView], page: usize) -> String {
    let mut parts = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        parts.push(format!("{}. {}", index + 1, candidate.text));
    }
    parts.push(format!("第 {} 頁", page + 1));
    parts.join("   ")
}

unsafe fn paint_contents(dc: Raw, model: &PaintModel) {
    let bounds = Rect {
        left: 0,
        top: 0,
        right: model.width,
        bottom: model.height,
    };
    let background = CreateSolidBrush(COLOR_BACKGROUND);
    let border = CreateSolidBrush(COLOR_BORDER);
    let highlighted = CreateSolidBrush(COLOR_HIGHLIGHT);
    let pen = CreatePen(0, 1, COLOR_HIGHLIGHT);
    FillRect(dc, &bounds, background);
    FrameRect(dc, &bounds, border);
    let mut old_font = if model.font.is_null() {
        ptr::null_mut()
    } else {
        SelectObject(dc, model.font)
    };
    SetBkMode(dc, 1); // TRANSPARENT
    for item in &model.items {
        if item.selected {
            let old_brush = SelectObject(dc, highlighted);
            let old_pen = SelectObject(dc, pen);
            RoundRect(
                dc,
                item.rect.left,
                item.rect.top,
                item.rect.right,
                item.rect.bottom,
                4,
                4,
            );
            SelectObject(dc, old_pen);
            SelectObject(dc, old_brush);
        }
        SetTextColor(
            dc,
            if item.selected {
                COLOR_BACKGROUND
            } else {
                COLOR_TEXT
            },
        );
        let mut text_rect = item.rect;
        text_rect.left += model.padding;
        text_rect.right -= model.padding;
        DrawTextW(
            dc,
            item.text.as_ptr(),
            (item.text.len() - 1) as i32,
            &mut text_rect,
            0x0000_0020 | 0x0000_0004 | 0x0000_0800,
        );
    }
    if let Some(page) = &model.page {
        if !model.page_font.is_null() {
            let previous = SelectObject(dc, model.page_font);
            if old_font.is_null() {
                old_font = previous;
            }
        }
        SetTextColor(dc, COLOR_PAGE);
        let mut rect = page.rect;
        DrawTextW(
            dc,
            page.text.as_ptr(),
            (page.text.len() - 1) as i32,
            &mut rect,
            0x0000_0020 | 0x0000_0002 | 0x0000_0008 | 0x0000_0800,
        );
    }
    if !old_font.is_null() {
        SelectObject(dc, old_font);
    }
    DeleteObject(pen);
    DeleteObject(highlighted);
    DeleteObject(border);
    DeleteObject(background);
}

unsafe fn paint_buffered(dc: Raw, model: &PaintModel) {
    let memory = CreateCompatibleDC(dc);
    if memory.is_null() {
        paint_contents(dc, model);
        return;
    }
    let bitmap = CreateCompatibleBitmap(dc, model.width, model.height);
    if bitmap.is_null() {
        DeleteDC(memory);
        paint_contents(dc, model);
        return;
    }
    let previous = SelectObject(memory, bitmap);
    if previous.is_null() || previous as isize == -1 {
        DeleteObject(bitmap);
        DeleteDC(memory);
        paint_contents(dc, model);
        return;
    }
    paint_contents(memory, model);
    let copied = BitBlt(dc, 0, 0, model.width, model.height, memory, 0, 0, SRCCOPY);
    SelectObject(memory, previous);
    DeleteObject(bitmap);
    DeleteDC(memory);
    if copied == 0 {
        paint_contents(dc, model);
    }
}

unsafe extern "system" fn window_proc(
    window: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let model = GetWindowLongPtrW(window, GWLP_USERDATA) as *const PaintModel;
    if !model.is_null() {
        #[cfg(test)]
        if message == 0x0018 {
            let events = if wparam == 0 {
                &(*model).hide_events
            } else {
                &(*model).show_events
            };
            events.set(events.get() + 1);
        }
        if message == WM_LBUTTONDOWN {
            let x = (lparam as u16 as i16) as i32;
            let y = ((lparam >> 16) as u16 as i16) as i32;
            let index = (*model)
                .items
                .iter()
                .take((*model).clickable_count)
                .position(|item| {
                    x >= item.rect.left
                        && x < item.rect.right
                        && y >= item.rect.top
                        && y < item.rect.bottom
                });
            if let (Some(index), Some(handler)) = (index, (*model).click_handler) {
                let owner = (*model).click_owner;
                if !owner.is_null() {
                    handler(owner, index);
                }
            }
            return 0;
        }
        if message == WM_TIMER && wparam == 1 {
            KillTimer(window, 1);
            ShowWindow(window, SW_HIDE);
            return 0;
        }
        if message == WM_ERASEBKGND {
            return 1;
        }
        if message == WM_PAINT {
            let mut paint: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(window, &mut paint);
            if !dc.is_null() {
                paint_buffered(dc, &*model);
            }
            EndPaint(window, &paint);
            return 0;
        }
        return CallWindowProcW((*model).original_proc, window, message, wparam, lparam);
    }
    DefWindowProcW(window, message, wparam, lparam)
}

pub(crate) struct CandidateWindow {
    window: Raw,
    font: Raw,
    page_font: Raw,
    anchor: Option<Rect>,
    model: Box<PaintModel>,
}

enum WindowContent {
    Candidates(usize),
    Switches,
    Mode,
}

impl CandidateWindow {
    pub(crate) fn new() -> Self {
        Self {
            window: ptr::null_mut(),
            font: ptr::null_mut(),
            page_font: ptr::null_mut(),
            anchor: None,
            model: Box::new(PaintModel {
                original_proc: 0,
                font: ptr::null_mut(),
                page_font: ptr::null_mut(),
                items: Vec::new(),
                page: None,
                width: 0,
                height: 0,
                padding: 2,
                clickable_count: 0,
                click_owner: ptr::null_mut(),
                click_handler: None,
                #[cfg(test)]
                show_events: std::cell::Cell::new(0),
                #[cfg(test)]
                hide_events: std::cell::Cell::new(0),
            }),
        }
    }

    pub(crate) fn hide(&mut self) {
        if !self.window.is_null() {
            unsafe {
                KillTimer(self.window, 1);
                ShowWindow(self.window, SW_HIDE);
            }
        }
    }

    pub(crate) fn set_click_handler(&mut self, owner: Raw, handler: unsafe fn(Raw, usize)) {
        self.model.click_owner = owner;
        self.model.click_handler = Some(handler);
    }

    pub(crate) fn reset(&mut self) {
        self.hide();
        self.anchor = None;
    }

    pub(crate) fn update(
        &mut self,
        candidates: &[CandidateView],
        page: usize,
        anchor: Option<Rect>,
    ) {
        let items: Vec<(String, bool)> = candidates
            .iter()
            .enumerate()
            .map(|(i, candidate)| (format!("{}. {}", i + 1, candidate.text), candidate.selected))
            .collect();
        self.update_items(
            &items,
            WindowContent::Candidates(page),
            &label(candidates, page),
            anchor,
        );
    }

    pub(crate) fn update_switches(&mut self, switches: &[SwitchView], anchor: Option<Rect>) {
        let items: Vec<(String, bool)> = switches
            .iter()
            .enumerate()
            .map(|(i, option)| {
                (
                    format!("{}. {}　{}", i + 1, option.name, option.state),
                    option.selected,
                )
            })
            .collect();
        let accessible = items
            .iter()
            .map(|(s, _)| s.as_str())
            .collect::<Vec<_>>()
            .join("  ");
        self.update_items(&items, WindowContent::Switches, &accessible, anchor);
    }

    pub(crate) fn show_mode(&mut self, ascii: bool, anchor: Option<Rect>) {
        let label = if ascii { "英" } else { "中" };
        self.anchor = None;
        self.update_items(
            &[(label.to_owned(), true)],
            WindowContent::Mode,
            label,
            anchor,
        );
        unsafe {
            if !self.window.is_null() && IsWindowVisible(self.window) != 0 {
                KillTimer(self.window, 1);
                SetTimer(self.window, 1, 1200, ptr::null_mut());
            }
        }
    }

    fn update_items(
        &mut self,
        items: &[(String, bool)],
        content: WindowContent,
        accessible: &str,
        anchor: Option<Rect>,
    ) {
        if let Some(rect) =
            anchor.filter(|r| r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0)
        {
            self.anchor = Some(rect);
        }
        if items.is_empty() {
            self.hide();
            return;
        }
        unsafe {
            if !self.ensure_window() {
                return;
            }
            let vertical = matches!(content, WindowContent::Switches);
            let compact = matches!(content, WindowContent::Mode);
            let dc = GetDC(self.window);
            if dc.is_null() {
                return;
            }
            let old = if self.font.is_null() {
                ptr::null_mut()
            } else {
                SelectObject(dc, self.font)
            };
            let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(1);
            let scale = |n: i32| (n * dpi + 48) / 96;
            let margin_x = scale(if compact { 6 } else { 12 }).max(1);
            let margin_y = scale(if compact { 6 } else { 12 }).max(1);
            let gap = scale(5).max(1);
            let padding = scale(2).max(1);
            let mut paint_items = Vec::with_capacity(items.len());
            let mut x = margin_x;
            let mut y = margin_y;
            let mut max_width = 0;
            let mut max_height = 0;
            for (value, selected) in items {
                let text = wide(value);
                let mut size = Size::default();
                GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
                let item_width = (size.cx + padding * 2).max(1);
                let item_height = (size.cy + padding * 2).max(scale(24));
                paint_items.push(PaintItem {
                    text,
                    selected: *selected,
                    rect: Rect {
                        left: x,
                        top: y,
                        right: x + item_width,
                        bottom: y + item_height,
                    },
                });
                max_width = max_width.max(item_width);
                max_height = max_height.max(item_height);
                if vertical {
                    y += item_height + gap;
                } else {
                    x += item_width + gap;
                }
            }
            let page = if let WindowContent::Candidates(page) = content {
                let text = wide(&(page + 1).to_string());
                let previous = if self.page_font.is_null() {
                    ptr::null_mut()
                } else {
                    SelectObject(dc, self.page_font)
                };
                let mut size = Size::default();
                GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
                if !previous.is_null() {
                    SelectObject(dc, previous);
                }
                Some((text, size))
            } else {
                None
            };
            if !old.is_null() {
                SelectObject(dc, old);
            }
            ReleaseDC(self.window, dc);
            let width = if vertical {
                (max_width + margin_x * 2).max(scale(160))
            } else {
                let right = x - gap;
                let page_width = page.as_ref().map_or(0, |(_, size)| size.cx + scale(7));
                right + margin_x.max(page_width)
            };
            let height = if vertical {
                y - gap + margin_y
            } else {
                max_height + margin_y * 2
            };
            if vertical {
                for item in &mut paint_items {
                    item.rect.right = width - margin_x;
                }
            }
            self.model.items = paint_items;
            self.model.page = page.map(|(text, size)| {
                let right = width - scale(4).max(1);
                let bottom = height - scale(3).max(1);
                PaintPage {
                    text,
                    rect: Rect {
                        left: right - size.cx,
                        top: bottom - size.cy,
                        right,
                        bottom,
                    },
                }
            });
            self.model.clickable_count = if compact { 0 } else { items.len() };
            self.model.width = width;
            self.model.height = height;
            self.model.padding = padding;
            let Some(rect) = self.anchor.or_else(|| fallback_rect()) else {
                self.hide();
                return;
            };
            let (x, y) = if compact {
                fit_above_right(rect, width, height)
            } else {
                fit_to_monitor(rect, width, height)
            };
            let mut current = Rect::default();
            if GetWindowRect(self.window, &mut current) == 0
                || current.left != x
                || current.top != y
                || current.right - current.left != width
                || current.bottom - current.top != height
            {
                SetWindowPos(
                    self.window,
                    (-1isize) as Raw,
                    x,
                    y,
                    width,
                    height,
                    SWP_NOACTIVATE,
                );
            }
            let text = wide(accessible);
            let _ = SetWindowTextW(self.window, text.as_ptr());
            InvalidateRect(self.window, ptr::null(), 0);
            if IsWindowVisible(self.window) == 0 {
                ShowWindow(self.window, SW_SHOWNOACTIVATE);
            }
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
            WS_POPUP | SS_CENTERIMAGE | SS_NOPREFIX,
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
        SetWindowLongPtrW(
            self.window,
            GWLP_USERDATA,
            (&mut *self.model as *mut PaintModel) as isize,
        );
        self.model.original_proc =
            SetWindowLongPtrW(self.window, GWLP_WNDPROC, window_proc as *const () as isize);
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
            self.model.font = self.font;
            SendMessageW(self.window, WM_SETFONT, self.font as usize, 1);
        }
        let page_height = -((9 * dpi.max(1) + 36) / 72);
        self.page_font = CreateFontW(
            page_height,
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
            wide("Segoe UI").as_ptr(),
        );
        self.model.page_font = self.page_font;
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
            if !self.page_font.is_null() {
                DeleteObject(self.page_font);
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

unsafe fn fit_above_right(anchor: Rect, width: i32, height: i32) -> (i32, i32) {
    let point = Point {
        x: anchor.right + 4,
        y: anchor.top,
    };
    let monitor = MonitorFromPoint(point, 2);
    let mut info = MonitorInfo {
        size: std::mem::size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(),
        work: Rect::default(),
        flags: 0,
    };
    if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
        return (point.x, point.y - height - 4);
    }
    let x = point.x.clamp(
        info.work.left,
        (info.work.right - width).max(info.work.left),
    );
    let above = point.y - height - 4;
    let y = if above >= info.work.top {
        above
    } else {
        (anchor.bottom + 4).min((info.work.bottom - height).max(info.work.top))
    };
    (x, y)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[repr(C)]
    struct Message {
        window: Raw,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: Point,
        private: u32,
    }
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
        fn UpdateWindow(window: Raw) -> i32;
        fn GetWindowRect(window: Raw, rect: *mut Rect) -> i32;
        fn GetGuiResources(process: Raw, flags: u32) -> u32;
        fn PeekMessageW(message: *mut Message, window: Raw, min: u32, max: u32, remove: u32)
            -> i32;
        fn DispatchMessageW(message: *const Message) -> isize;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn GetPixel(dc: Raw, x: i32, y: i32) -> u32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Raw;
    }

    unsafe fn capture_if_requested(window: &CandidateWindow, name: &str) {
        if std::env::var_os("RUST_IME_CAPTURE").is_none() {
            return;
        }
        UpdateWindow(window.window);
        let width = window.model.width as u32;
        let height = window.model.height as u32;
        let stride = (width * 3 + 3) & !3;
        let mut bytes = vec![0u8; (54 + stride * height) as usize];
        bytes[0..2].copy_from_slice(b"BM");
        let length = bytes.len() as u32;
        bytes[2..6].copy_from_slice(&length.to_le_bytes());
        bytes[10..14].copy_from_slice(&54u32.to_le_bytes());
        bytes[14..18].copy_from_slice(&40u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&width.to_le_bytes());
        bytes[22..26].copy_from_slice(&height.to_le_bytes());
        bytes[26..28].copy_from_slice(&1u16.to_le_bytes());
        bytes[28..30].copy_from_slice(&24u16.to_le_bytes());
        let dc = GetDC(window.window);
        for y in 0..height {
            for x in 0..width {
                let color = GetPixel(dc, x as i32, (height - 1 - y) as i32);
                let index = (54 + y * stride + x * 3) as usize;
                bytes[index] = (color >> 16) as u8;
                bytes[index + 1] = (color >> 8) as u8;
                bytes[index + 2] = color as u8;
            }
        }
        ReleaseDC(window.window, dc);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("work");
        std::fs::write(root.join(name), bytes).unwrap();
    }
    #[test]
    fn accessible_label_contains_the_page_without_an_arrow() {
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
        assert_eq!(label(&views, 0), "1. 日   2. 長詞…   第 1 頁");
        assert_eq!(label(&views, 12), "1. 日   2. 長詞…   第 13 頁");
    }

    #[test]
    #[ignore = "需要 Windows 互動工作站；只在獨立且不可見的測試桌面建立視窗"]
    fn candidate_window_shows_and_hides_without_activation() {
        unsafe fn record_click(owner: Raw, index: usize) {
            (*(owner as *mut std::sync::atomic::AtomicUsize))
                .store(index + 1, std::sync::atomic::Ordering::SeqCst);
        }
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
            let clicked = std::sync::atomic::AtomicUsize::new(0);
            window.set_click_handler(
                (&clicked as *const std::sync::atomic::AtomicUsize)
                    .cast_mut()
                    .cast(),
                record_click,
            );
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
                "1. 日   2. 曰   第 1 頁"
            );
            let page = window.model.page.as_ref().unwrap();
            assert_eq!(
                String::from_utf16_lossy(&page.text[..page.text.len() - 1]),
                "1"
            );
            assert!(page.rect.left >= window.model.items[1].rect.right);
            assert!(page.rect.bottom < window.model.height);
            assert!(page.rect.top > window.model.items[1].rect.top);
            let candidate_rect = window.model.items[1].rect;
            assert!(page.rect.bottom - page.rect.top < candidate_rect.bottom - candidate_rect.top);
            UpdateWindow(window.window);
            let dc = GetDC(window.window);
            assert!(!dc.is_null());
            assert_eq!(GetPixel(dc, 0, 0), COLOR_BORDER);
            let selected = &window.model.items[0].rect;
            assert_eq!(
                GetPixel(dc, selected.left + 5, selected.top + 1),
                COLOR_HIGHLIGHT
            );
            ReleaseDC(window.window, dc);
            capture_if_requested(&window, "stage4-candidates.bmp");
            let initial_show_events = window.model.show_events.get();
            let initial_hide_events = window.model.hide_events.get();
            for page_number in [1, 2, 130, 1, 2, 1] {
                window.update(&candidates, page_number - 1, None);
                assert_ne!(IsWindowVisible(window.window), 0);
                assert_eq!(window.model.show_events.get(), initial_show_events);
                assert_eq!(window.model.hide_events.get(), initial_hide_events);
                let page = window.model.page.as_ref().unwrap();
                assert_eq!(
                    String::from_utf16_lossy(&page.text[..page.text.len() - 1]),
                    page_number.to_string()
                );
                assert!(page.rect.left >= window.model.items[1].rect.right);
            }
            UpdateWindow(window.window);
            let gdi_before = GetGuiResources(GetCurrentProcess(), 0);
            for page in 0..200 {
                window.update(&candidates, page % 3, None);
                UpdateWindow(window.window);
            }
            let gdi_after = GetGuiResources(GetCurrentProcess(), 0);
            assert!(gdi_before > 0 && gdi_after <= gdi_before + 1);
            assert_eq!(window.model.show_events.get(), initial_show_events);
            assert_eq!(window.model.hide_events.get(), initial_hide_events);
            let original = format!("{}\n第二行", "長".repeat(30));
            let long = [CandidateView {
                text: crate::engine::preview(&original),
                selected: true,
            }];
            window.update(&long, 0, None);
            let len = GetWindowTextW(window.window, text.as_mut_ptr(), text.len() as i32);
            let displayed = String::from_utf16_lossy(&text[..len as usize]);
            assert!(displayed.contains('…'));
            assert!(!displayed.contains('\n') && !displayed.contains(&original));
            let switches = [
                SwitchView {
                    name: "同音搜尋",
                    state: "開啟同音",
                    selected: false,
                },
                SwitchView {
                    name: "字集",
                    state: "香港字",
                    selected: true,
                },
                SwitchView {
                    name: "繁簡",
                    state: "繁",
                    selected: false,
                },
                SwitchView {
                    name: "中英",
                    state: "中文",
                    selected: false,
                },
                SwitchView {
                    name: "字形",
                    state: "半角",
                    selected: false,
                },
                SwitchView {
                    name: "標點",
                    state: "．，",
                    selected: false,
                },
            ];
            window.update_switches(&switches, None);
            let len = GetWindowTextW(window.window, text.as_mut_ptr(), text.len() as i32);
            assert!(String::from_utf16_lossy(&text[..len as usize]).contains("香港字"));
            assert!(window.model.items[1].rect.top > window.model.items[0].rect.top);
            let second = window.model.items[1].rect;
            let position = ((second.top + 2) as isize) << 16 | (second.left + 2) as isize;
            SendMessageW(window.window, WM_LBUTTONDOWN, 0, position);
            assert_eq!(clicked.load(std::sync::atomic::Ordering::SeqCst), 2);
            capture_if_requested(&window, "stage4-options.bmp");
            window.show_mode(
                false,
                Some(Rect {
                    left: 100,
                    top: 100,
                    right: 101,
                    bottom: 120,
                }),
            );
            let len = GetWindowTextW(window.window, text.as_mut_ptr(), text.len() as i32);
            assert_eq!(String::from_utf16_lossy(&text[..len as usize]), "中");
            capture_if_requested(&window, "stage4-toast.bmp");
            let mut toast_rect = Rect::default();
            assert_ne!(GetWindowRect(window.window, &mut toast_rect), 0);
            assert!(toast_rect.left >= 101 && toast_rect.bottom <= 100);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while IsWindowVisible(window.window) != 0 && std::time::Instant::now() < deadline {
                let mut message: Message = std::mem::zeroed();
                while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, 1) != 0 {
                    DispatchMessageW(&message);
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert_eq!(IsWindowVisible(window.window), 0);
            window.reset();
            assert_eq!(IsWindowVisible(window.window), 0);
        }
    }
}
