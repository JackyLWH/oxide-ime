//! 不搶焦點的原生橫向候選窗。
mod paint;

use std::ptr;

use super::ffi::{Raw, Rect};
use super::font;
use super::gdi::{DeleteObject, SelectObject};
use crate::engine::{CandidateView, SwitchView};
use paint::{paint_buffered, paint_layered};

const WS_POPUP: u32 = 0x80000000;
const SS_NOTIFY: u32 = 0x00000100;
const WS_EX_TOOLWINDOW: u32 = 0x00000080;
const WS_EX_TOPMOST: u32 = 0x00000008;
const WS_EX_NOACTIVATE: u32 = 0x08000000;
const WS_EX_LAYERED: u32 = 0x00080000;
const WM_SETTEXT: u32 = 0x000c;
const SW_HIDE: i32 = 0;
const SW_SHOWNOACTIVATE: i32 = 4;
const SWP_NOACTIVATE: u32 = 0x0010;
const LOGPIXELSY: i32 = 90;
const GWLP_WNDPROC: i32 = -4;
const GWLP_HWNDPARENT: i32 = -8;
const GWLP_USERDATA: i32 = -21;
const GWL_EXSTYLE: i32 = -20;
const WM_PAINT: u32 = 0x000f;
const WM_ERASEBKGND: u32 = 0x0014;
const WM_MOUSEACTIVATE: u32 = 0x0021;
const WM_TIMER: u32 = 0x0113;
const WM_LBUTTONDOWN: u32 = 0x0201;
const MA_NOACTIVATE: isize = 3;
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
#[derive(Default)]
struct TextMetric {
    height: i32,
    ascent: i32,
    descent: i32,
    internal_leading: i32,
    external_leading: i32,
    average_width: i32,
    max_width: i32,
    weight: i32,
    overhang: i32,
    digitized_aspect_x: i32,
    digitized_aspect_y: i32,
    first_char: u16,
    last_char: u16,
    default_char: u16,
    break_char: u16,
    italic: u8,
    underlined: u8,
    struck_out: u8,
    pitch_and_family: u8,
    charset: u8,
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
    runs: Vec<PaintRun>,
    rect: Rect,
    selected: bool,
}

struct PaintRun {
    text: Vec<u16>,
    font: Raw,
    width: i32,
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
    border_width: i32,
    corner_diameter: i32,
    selection_corner_diameter: i32,
    layered: bool,
    strengthen_text: bool,
    clickable_count: usize,
    click_owner: Raw,
    click_handler: Option<unsafe fn(Raw, usize)>,
    timer_owner: Raw,
    timer_handler: Option<unsafe fn(Raw)>,
    #[cfg(test)]
    show_events: std::cell::Cell<usize>,
    #[cfg(test)]
    hide_events: std::cell::Cell<usize>,
    #[cfg(test)]
    paint_events: std::cell::Cell<usize>,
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
    fn GetFocus() -> Raw;
    fn GetAncestor(window: Raw, flags: u32) -> Raw;
    fn NotifyWinEvent(event: u32, window: Raw, object: i32, child: i32);
    fn IsWindowVisible(window: Raw) -> i32;
    fn GetWindowRect(window: Raw, rect: *mut Rect) -> i32;
    fn SetWindowTextW(window: Raw, text: *const u16) -> i32;
    fn SetWindowPos(window: Raw, after: Raw, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SetWindowRgn(window: Raw, region: Raw, redraw: i32) -> i32;
    fn GetDC(window: Raw) -> Raw;
    fn ReleaseDC(window: Raw, dc: Raw) -> i32;
    fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
    fn ClientToScreen(window: Raw, point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> Raw;
    fn GetMonitorInfoW(monitor: Raw, info: *mut MonitorInfo) -> i32;
    #[cfg_attr(target_arch = "x86", link_name = "GetWindowLongW")]
    fn GetWindowLongPtrW(window: Raw, index: i32) -> isize;
    #[cfg_attr(target_arch = "x86", link_name = "SetWindowLongW")]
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
    fn InvalidateRect(window: Raw, rect: *const Rect, erase: i32) -> i32;
    fn UpdateWindow(window: Raw) -> i32;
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
    fn GetDeviceCaps(dc: Raw, index: i32) -> i32;
    fn GetTextExtentPoint32W(dc: Raw, text: *const u16, count: i32, size: *mut Size) -> i32;
    fn GetTextMetricsW(dc: Raw, metrics: *mut TextMetric) -> i32;
    fn GetTextFaceW(dc: Raw, count: i32, face: *mut u16) -> i32;
    fn GetFontData(dc: Raw, table: u32, offset: u32, data: Raw, bytes: u32) -> u32;
    fn CreateRoundRectRgn(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> Raw;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

struct CandidateFont {
    handle: Raw,
    cmap: Vec<u8>,
}

impl Drop for CandidateFont {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.handle) };
    }
}

fn candidate_runs(text: &str, fonts: &[CandidateFont], fallback: Raw) -> Vec<(String, Raw)> {
    let mut runs: Vec<(String, Raw)> = Vec::new();
    for ch in text.chars() {
        let selected = fonts
            .iter()
            .find(|face| font::supports(&face.cmap, ch))
            .map_or(fallback, |face| face.handle);
        if let Some((value, face)) = runs.last_mut() {
            if *face == selected {
                value.push(ch);
                continue;
            }
        }
        runs.push((ch.to_string(), selected));
    }
    runs
}

fn candidate_items(candidates: &[CandidateView]) -> Vec<(String, bool)> {
    candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| (format!("{}. {}", i + 1, candidate.text), candidate.selected))
        .collect()
}

fn candidate_label(items: &[(String, bool)], page: usize) -> String {
    let page = format!("第 {} 頁", page + 1);
    items
        .iter()
        .map(|(text, _)| text.as_str())
        .chain(std::iter::once(page.as_str()))
        .collect::<Vec<_>>()
        .join("   ")
}

unsafe fn hide_window(window: Raw) {
    KillTimer(window, 1);
    if IsWindowVisible(window) != 0 {
        ShowWindow(window, SW_HIDE);
        NotifyWinEvent(0x8028, window, -4, 0);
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
        if message == WM_MOUSEACTIVATE {
            // STATIC 的預設程序可能回覆 MA_ACTIVATE，令宿主在點擊前終止組字。
            return MA_NOACTIVATE;
        }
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
            hide_window(window);
            if let Some(handler) = (*model).timer_handler {
                let owner = (*model).timer_owner;
                if !owner.is_null() {
                    handler(owner);
                }
            }
            return 0;
        }
        if message == WM_ERASEBKGND {
            return 1;
        }
        if message == WM_SETTEXT {
            // 只更新視窗的無障礙名稱；STATIC 的預設繪字交由下方的雙緩衝重繪。
            return DefWindowProcW(window, message, wparam, lparam);
        }
        if message == WM_PAINT {
            let mut paint: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(window, &mut paint);
            if !dc.is_null() && !(*model).layered {
                paint_buffered(dc, &*model);
                #[cfg(test)]
                (*model).paint_events.set((*model).paint_events.get() + 1);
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
    styled_fonts: Option<((i32, i32), Vec<CandidateFont>)>,
    anchor: Option<Rect>,
    rounded: bool,
    model: Box<PaintModel>,
}

#[derive(Clone, Copy)]
enum WindowContent {
    Candidates(usize),
    Switches,
    Mode,
}

impl CandidateWindow {
    pub(crate) fn new() -> Self {
        Self {
            window: ptr::null_mut(),
            styled_fonts: None,
            anchor: None,
            rounded: false,
            model: Box::new(PaintModel {
                original_proc: 0,
                font: ptr::null_mut(),
                page_font: ptr::null_mut(),
                items: Vec::new(),
                page: None,
                width: 0,
                height: 0,
                padding: 2,
                border_width: 1,
                corner_diameter: 0,
                selection_corner_diameter: 4,
                layered: true,
                strengthen_text: false,
                clickable_count: 0,
                click_owner: ptr::null_mut(),
                click_handler: None,
                timer_owner: ptr::null_mut(),
                timer_handler: None,
                #[cfg(test)]
                show_events: std::cell::Cell::new(0),
                #[cfg(test)]
                hide_events: std::cell::Cell::new(0),
                #[cfg(test)]
                paint_events: std::cell::Cell::new(0),
            }),
        }
    }

    pub(crate) fn hide(&mut self) {
        if !self.window.is_null() {
            unsafe { hide_window(self.window) };
        }
    }

    pub(crate) fn set_click_handler(&mut self, owner: Raw, handler: unsafe fn(Raw, usize)) {
        self.model.click_owner = owner;
        self.model.click_handler = Some(handler);
    }

    pub(crate) fn owns_window(&self, window: Raw) -> bool {
        !window.is_null() && self.window == window
    }

    pub(crate) fn set_timer_handler(&mut self, owner: Raw, handler: unsafe fn(Raw)) {
        self.model.timer_owner = owner;
        self.model.timer_handler = Some(handler);
    }

    pub(crate) fn start_mode_timer(&mut self) {
        unsafe {
            if self.ensure_window() {
                KillTimer(self.window, 1);
                SetTimer(self.window, 1, 1200, ptr::null_mut());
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
        anchor: Option<Rect>,
    ) {
        let items = candidate_items(candidates);
        self.update_items(
            &items,
            WindowContent::Candidates(page),
            &candidate_label(&items, page),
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

    pub(crate) fn show_toast(&mut self, label: &str, anchor: Option<Rect>) {
        self.anchor = None;
        self.update_items(
            &[(label.to_owned(), true)],
            WindowContent::Mode,
            label,
            anchor,
        );
        self.start_mode_timer();
    }

    fn update_items(
        &mut self,
        items: &[(String, bool)],
        content: WindowContent,
        accessible: &str,
        anchor: Option<Rect>,
    ) {
        if self.anchor.is_none() {
            self.anchor =
                anchor.filter(|r| r.left != 0 || r.top != 0 || r.right != 0 || r.bottom != 0);
        }
        if items.is_empty() {
            self.hide();
            return;
        }
        unsafe {
            if !self.ensure_window() {
                return;
            }
            let focus = GetFocus();
            if !focus.is_null() {
                let ancestor = GetAncestor(focus, 2); // GA_ROOT
                let owner = if ancestor.is_null() { focus } else { ancestor };
                if GetWindowLongPtrW(self.window, GWLP_HWNDPARENT) != owner as isize {
                    SetWindowLongPtrW(self.window, GWLP_HWNDPARENT, owner as isize);
                }
            }
            let vertical = matches!(content, WindowContent::Switches);
            let compact = matches!(content, WindowContent::Mode);
            let dc = GetDC(self.window);
            if dc.is_null() {
                return;
            }
            let old = if self.model.font.is_null() {
                ptr::null_mut()
            } else {
                SelectObject(dc, self.model.font)
            };
            let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(1);
            self.ensure_styled_fonts(dc, dpi, compact);
            let (_, fonts) = self.styled_fonts.as_ref().expect("字型已初始化");
            let scale = |n: i32| (n * dpi + 48) / 96;
            let margin_x = scale(if compact { 9 } else { 12 }).max(1);
            let margin_y = scale(if compact { 9 } else { 12 }).max(1);
            let gap = scale(5).max(1);
            let padding = scale(2).max(1);
            let mut paint_items = Vec::with_capacity(items.len());
            let mut x = margin_x;
            let mut y = margin_y;
            let mut max_width = 0;
            let mut max_height = 0;
            for (value, selected) in items {
                let groups = candidate_runs(value, fonts, self.model.font);
                let mut runs = Vec::with_capacity(groups.len());
                let (mut text_width, mut text_height) = (0, 0);
                for (value, face) in groups {
                    if !face.is_null() {
                        SelectObject(dc, face);
                    }
                    let text = wide(&value);
                    let mut size = Size::default();
                    GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size);
                    text_width += size.cx;
                    text_height = text_height.max(size.cy);
                    runs.push(PaintRun {
                        text,
                        font: face,
                        width: size.cx,
                    });
                }
                let item_width = (text_width + padding * 2).max(1);
                let item_height = (text_height + padding * 2).max(scale(24));
                paint_items.push(PaintItem {
                    runs,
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
                let previous = if self.model.page_font.is_null() {
                    ptr::null_mut()
                } else {
                    SelectObject(dc, self.model.page_font)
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
            if self.anchor.is_none() {
                self.anchor = fallback_rect();
            }
            let Some(rect) = self.anchor else {
                self.hide();
                return;
            };
            let work = if compact {
                None
            } else {
                monitor_work_area(rect)
            };
            let width = if matches!(content, WindowContent::Candidates(_)) {
                work.map_or(width, |work| width.min((work.right - work.left).max(1)))
            } else {
                width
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
            self.model.strengthen_text = true;
            self.model.border_width = scale(3).max(1);
            self.model.corner_diameter = scale(10).max(2);
            self.model.selection_corner_diameter = self.model.corner_diameter;
            let (x, y) = if compact {
                fit_above_right(rect, width, height)
            } else {
                let gap = if matches!(content, WindowContent::Candidates(_)) {
                    scale(6).max(1)
                } else {
                    0
                };
                fit_to_monitor(rect, width, height, gap, work)
            };
            let mut current = Rect::default();
            let exists = GetWindowRect(self.window, &mut current) != 0;
            let resized = !exists
                || current.right - current.left != width
                || current.bottom - current.top != height;
            let moved = !exists || current.left != x || current.top != y || resized;
            if self.model.layered {
                if paint_layered(self.window, &self.model, x, y) {
                    #[cfg(test)]
                    self.model
                        .paint_events
                        .set(self.model.paint_events.get() + 1);
                } else {
                    // 分層視窗不可用時退回原本的 GDI 繪圖，避免候選框消失。
                    let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
                    SetWindowLongPtrW(self.window, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
                    self.model.layered = false;
                }
            }
            if !self.model.layered && moved {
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
            if moved && IsWindowVisible(self.window) != 0 {
                NotifyWinEvent(0x8029, self.window, -4, 0);
            }
            if !self.model.layered && (resized || !self.rounded) {
                let region = CreateRoundRectRgn(
                    0,
                    0,
                    width + 1,
                    height + 1,
                    self.model.corner_diameter,
                    self.model.corner_diameter,
                );
                if !region.is_null() {
                    if SetWindowRgn(self.window, region, 0) != 0 {
                        self.rounded = true;
                    } else {
                        DeleteObject(region);
                    }
                }
            }
            let text = wide(accessible);
            let _ = SetWindowTextW(self.window, text.as_ptr());
            if !self.model.layered {
                InvalidateRect(self.window, ptr::null(), 0);
            }
            if IsWindowVisible(self.window) == 0 {
                ShowWindow(self.window, SW_SHOWNOACTIVATE);
                NotifyWinEvent(0x8027, self.window, -4, 0);
            }
            // 新顯示的視窗仍要處理 Windows 自行安排的 WM_PAINT。
            UpdateWindow(self.window);
        }
    }

    unsafe fn ensure_styled_fonts(&mut self, dc: Raw, dpi: i32, toast: bool) {
        let points = if toast { 18 } else { 17 };
        if self
            .styled_fonts
            .as_ref()
            .is_some_and(|(key, _)| *key == (dpi, points))
        {
            return;
        }
        let height = -((points * dpi + 36) / 72);
        let create = |face: &str, width| {
            CreateFontW(
                height,
                width,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                4, // ANTIALIASED_QUALITY：灰階平滑，避免 ClearType 彩色子像素邊緣。
                0,
                wide(face).as_ptr(),
            )
        };
        let create_wider = |face: &str| {
            let normal = create(face, 0);
            if normal.is_null() {
                return normal;
            }
            let old = SelectObject(dc, normal);
            if old.is_null() || old as isize == -1 {
                return normal;
            }
            let mut metrics = TextMetric::default();
            let measured = GetTextMetricsW(dc, &mut metrics) != 0;
            SelectObject(dc, old);
            if !measured || metrics.average_width <= 0 {
                return normal;
            }
            let width = (metrics.average_width * 110 + 50) / 100;
            let wider = create(face, width);
            if wider.is_null() {
                return normal;
            }
            DeleteObject(normal);
            wider
        };
        let open = |names: &[&str]| {
            for name in names {
                // 候選用字型原有的字寬及間距，浮標保留稍闊的樣式。
                let handle = if toast {
                    create_wider(name)
                } else {
                    create(name, 0)
                };
                if handle.is_null() {
                    continue;
                }
                let mut font = CandidateFont {
                    handle,
                    cmap: Vec::new(),
                };
                let old = SelectObject(dc, handle);
                if old.is_null() || old as isize == -1 {
                    continue;
                }
                let mut face = [0; 64];
                let count = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
                let actual = String::from_utf16_lossy(
                    &face[..face.iter().position(|&ch| ch == 0).unwrap_or(face.len())],
                );
                // GDI 在指定家族不存在時仍可能回傳一個替代字型。
                if count > 0 && names.iter().any(|name| actual.eq_ignore_ascii_case(name)) {
                    const CMAP: u32 = u32::from_le_bytes(*b"cmap");
                    let bytes = GetFontData(dc, CMAP, 0, ptr::null_mut(), 0);
                    if (1..=2_000_000).contains(&bytes) {
                        font.cmap.resize(bytes as usize, 0);
                        if GetFontData(dc, CMAP, 0, font.cmap.as_mut_ptr().cast(), bytes) != bytes {
                            font.cmap.clear();
                        }
                    }
                }
                SelectObject(dc, old);
                if !font.cmap.is_empty() {
                    return Some(font);
                }
            }
            None
        };
        let mut fonts = Vec::new();
        fonts.extend(
            open(&["TeXGyreTermes", "TeX Gyre Termes"]).or_else(|| open(&["Times New Roman"])),
        );
        fonts.extend(open(&["全字庫正楷體", "TW-Kai"]));
        fonts.extend(open(&["KaiTi", "楷体", "SimKai"]));
        fonts.extend(open(&["標楷體", "DFKai-SB"]));
        self.styled_fonts = Some(((dpi, points), fonts));
    }

    unsafe fn ensure_window(&mut self) -> bool {
        if !self.window.is_null() {
            return true;
        }
        self.window = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            wide("STATIC").as_ptr(),
            wide("").as_ptr(),
            // STATIC 預設將滑鼠命中視為透明，必須開啟 SS_NOTIFY 才會收到實際點擊。
            WS_POPUP | SS_NOTIFY,
            0,
            0,
            0,
            0,
            // 沉浸式程式必須在建立視窗時指定擁有者，之後再設定可能被宿主遮蓋。
            GetFocus(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        );
        if self.window.is_null() {
            static FAILED: crate::diagnostics::WarningLimit =
                crate::diagnostics::WarningLimit::new();
            let error = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            if FAILED.ready() {
                crate::diagnostics::event(
                    crate::diagnostics::Level::Warning,
                    "window",
                    "create_failed",
                    &[("win32", i64::from(error))],
                );
            }
            return false;
        }
        let model = (&mut *self.model as *mut PaintModel) as isize;
        SetWindowLongPtrW(self.window, GWLP_USERDATA, model);
        self.model.original_proc =
            SetWindowLongPtrW(self.window, GWLP_WNDPROC, window_proc as *const () as isize);
        if self.model.original_proc == 0 || GetWindowLongPtrW(self.window, GWLP_USERDATA) != model {
            crate::diagnostics::event(
                crate::diagnostics::Level::Error,
                "window",
                "subclass_failed",
                &[],
            );
            DestroyWindow(self.window);
            self.window = ptr::null_mut();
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
        self.model.font = CreateFontW(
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
        let page_height = -((9 * dpi.max(1) + 36) / 72);
        self.model.page_font = CreateFontW(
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
        true
    }
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            if !self.model.font.is_null() {
                DeleteObject(self.model.font);
            }
            if !self.model.page_font.is_null() {
                DeleteObject(self.model.page_font);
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

fn fit_vertical(anchor: Rect, height: i32, gap: i32, work: Rect) -> i32 {
    let below = anchor.bottom.saturating_add(gap);
    let above = anchor.top.saturating_sub(height).saturating_sub(gap);
    let max_top = (work.bottom - height).max(work.top);
    if below >= work.top && below <= max_top {
        below
    } else if above >= work.top && above <= max_top {
        above
    } else {
        below.clamp(work.top, max_top)
    }
}

unsafe fn monitor_work_area(anchor: Rect) -> Option<Rect> {
    work_area_at(Point {
        x: anchor.left,
        y: anchor.bottom,
    })
}

unsafe fn work_area_at(point: Point) -> Option<Rect> {
    let monitor = MonitorFromPoint(point, 2); // MONITOR_DEFAULTTONEAREST
    let mut info = MonitorInfo {
        size: std::mem::size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(),
        work: Rect::default(),
        flags: 0,
    };
    (!monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.work)
}

fn fit_to_monitor(
    anchor: Rect,
    width: i32,
    height: i32,
    gap: i32,
    work: Option<Rect>,
) -> (i32, i32) {
    let Some(work) = work else {
        return (anchor.left, anchor.bottom.saturating_add(gap));
    };
    let x = anchor
        .left
        .clamp(work.left, (work.right - width).max(work.left));
    (x, fit_vertical(anchor, height, gap, work))
}

unsafe fn fit_above_right(anchor: Rect, width: i32, height: i32) -> (i32, i32) {
    let point = Point {
        x: anchor.right + 4,
        y: anchor.top,
    };
    let Some(work) = work_area_at(point) else {
        return (point.x, point.y - height - 4);
    };
    let x = point
        .x
        .clamp(work.left, (work.right - width).max(work.left));
    let above = point.y - height - 4;
    let y = if above >= work.top {
        above
    } else {
        (anchor.bottom + 4).min((work.bottom - height).max(work.top))
    };
    (x, y)
}

#[cfg(test)]
mod tests;
