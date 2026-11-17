//! 不搶焦點的原生橫向候選窗。
use std::ptr;

use crate::engine::{CandidateView, SwitchView};
use crate::ffi::{Raw, Rect};
use crate::font;

const WS_POPUP: u32 = 0x80000000;
const SS_CENTERIMAGE: u32 = 0x00000200;
const SS_NOPREFIX: u32 = 0x00000080;
const SS_NOTIFY: u32 = 0x00000100;
const WS_EX_TOOLWINDOW: u32 = 0x00000080;
const WS_EX_TOPMOST: u32 = 0x00000008;
const WS_EX_NOACTIVATE: u32 = 0x08000000;
const WS_EX_LAYERED: u32 = 0x00080000;
const WM_SETFONT: u32 = 0x0030;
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
const COLOR_BACKGROUND: u32 = 0x00ff_ffff;
const COLOR_BORDER: u32 = 0x00e2_e2e2;
const COLOR_SWITCH_BORDER: u32 = 0x00c4_c4c4;
const COLOR_HIGHLIGHT: u32 = 0x00ce_7539; // Weasel 的 BGR 色碼。
const COLOR_TEXT: u32 = 0;
const COLOR_PAGE: u32 = 0x0090_9090;
const SRCCOPY: u32 = 0x00cc_0020;
const SUPERSAMPLE: i32 = 4;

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

#[repr(C)]
#[derive(Default)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bit_count: u16,
    compression: u32,
    image_size: u32,
    x_pixels_per_meter: i32,
    y_pixels_per_meter: i32,
    colors_used: u32,
    colors_important: u32,
}

#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    color: u32,
}

#[repr(C)]
struct BlendFunction {
    operation: u8,
    flags: u8,
    alpha: u8,
    alpha_format: u8,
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
    fn SendMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> isize;
    fn SetWindowPos(window: Raw, after: Raw, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SetWindowRgn(window: Raw, region: Raw, redraw: i32) -> i32;
    fn UpdateLayeredWindow(
        window: Raw,
        dest_dc: Raw,
        dest: *const Point,
        size: *const Size,
        source_dc: Raw,
        source: *const Point,
        color_key: u32,
        blend: *const BlendFunction,
        flags: u32,
    ) -> i32;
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
    fn FillRect(dc: Raw, rect: *const Rect, brush: Raw) -> i32;
    fn FrameRect(dc: Raw, rect: *const Rect, brush: Raw) -> i32;
    fn DrawTextW(dc: Raw, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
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
    fn DeleteObject(object: Raw) -> i32;
    fn SelectObject(dc: Raw, object: Raw) -> Raw;
    fn GetDeviceCaps(dc: Raw, index: i32) -> i32;
    fn GetTextExtentPoint32W(dc: Raw, text: *const u16, count: i32, size: *mut Size) -> i32;
    fn GetTextMetricsW(dc: Raw, metrics: *mut TextMetric) -> i32;
    fn CreateSolidBrush(color: u32) -> Raw;
    fn AddFontMemResourceEx(data: Raw, size: u32, reserved: Raw, count: *mut u32) -> Raw;
    fn RemoveFontMemResourceEx(handle: Raw) -> i32;
    fn CreatePen(style: i32, width: i32, color: u32) -> Raw;
    fn GetStockObject(index: i32) -> Raw;
    fn CreateRoundRectRgn(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> Raw;
    fn CreateCompatibleDC(dc: Raw) -> Raw;
    fn DeleteDC(dc: Raw) -> i32;
    fn CreateCompatibleBitmap(dc: Raw, width: i32, height: i32) -> Raw;
    fn CreateDIBSection(
        dc: Raw,
        info: *const std::ffi::c_void,
        usage: u32,
        bits: *mut Raw,
        section: Raw,
        offset: u32,
    ) -> Raw;
    fn SetMapMode(dc: Raw, mode: i32) -> i32;
    fn SetWindowExtEx(dc: Raw, x: i32, y: i32, old: *mut Size) -> i32;
    fn SetViewportExtEx(dc: Raw, x: i32, y: i32, old: *mut Size) -> i32;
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
    fn GdiFlush() -> i32;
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

fn candidate_runs(text: &str, latin: Raw, cjk: Raw) -> Vec<(String, Raw)> {
    let mut runs: Vec<(String, Raw)> = Vec::new();
    for ch in text.chars() {
        let selected = if font::supports(font::PRIMARY, ch) {
            latin
        } else {
            cjk
        };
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

fn label(candidates: &[CandidateView], page: usize) -> String {
    let mut parts = Vec::new();
    for (index, candidate) in candidates.iter().enumerate() {
        parts.push(format!("{}. {}", index + 1, candidate.text));
    }
    parts.push(format!("第 {} 頁", page + 1));
    parts.join("   ")
}

unsafe fn fill_round_rect(dc: Raw, rect: &Rect, radius: i32, color: u32) {
    let brush = CreateSolidBrush(color);
    let pen = GetStockObject(8); // NULL_PEN：不要讓筆畫伸出選取區。
    if brush.is_null() || pen.is_null() {
        if !brush.is_null() {
            DeleteObject(brush);
        }
        return;
    }
    let old_brush = SelectObject(dc, brush);
    let old_pen = SelectObject(dc, pen);
    RoundRect(
        dc,
        rect.left,
        rect.top,
        rect.right,
        rect.bottom,
        radius,
        radius,
    );
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    DeleteObject(brush);
}

unsafe fn paint_contents(dc: Raw, model: &PaintModel) {
    let bounds = Rect {
        left: 0,
        top: 0,
        right: model.width,
        bottom: model.height,
    };
    let background = CreateSolidBrush(COLOR_BACKGROUND);
    let border = CreateSolidBrush(COLOR_SWITCH_BORDER);
    FillRect(dc, &bounds, background);
    if model.corner_diameter > 0 {
        let outline = CreatePen(0, model.border_width, COLOR_BORDER);
        let old_pen = SelectObject(dc, outline);
        let old_brush = SelectObject(dc, background);
        let inset = model.border_width / 2;
        RoundRect(
            dc,
            inset,
            inset,
            model.width - inset,
            model.height - inset,
            model.corner_diameter,
            model.corner_diameter,
        );
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(outline);
    } else {
        FrameRect(dc, &bounds, border);
    }
    // 先畫選取底色，避免後一項的底色蓋住前一項的文字。
    for item in model.items.iter().filter(|item| item.selected) {
        fill_round_rect(
            dc,
            &item.rect,
            model.selection_corner_diameter,
            COLOR_HIGHLIGHT,
        );
    }
    let mut old_font = if model.font.is_null() {
        ptr::null_mut()
    } else {
        SelectObject(dc, model.font)
    };
    SetBkMode(dc, 1); // TRANSPARENT
    for item in &model.items {
        SetTextColor(
            dc,
            if item.selected {
                COLOR_BACKGROUND
            } else {
                COLOR_TEXT
            },
        );
        let mut x = item.rect.left + model.padding;
        for run in &item.runs {
            if !run.font.is_null() {
                let previous = SelectObject(dc, run.font);
                if old_font.is_null() {
                    old_font = previous;
                }
            }
            let mut text_rect = Rect {
                left: x,
                top: item.rect.top,
                right: x + run.width,
                bottom: item.rect.bottom,
            };
            DrawTextW(
                dc,
                run.text.as_ptr(),
                (run.text.len() - 1) as i32,
                &mut text_rect,
                0x0000_0020 | 0x0000_0004 | 0x0000_0800,
            );
            if model.strengthen_text {
                // 重疊灰階邊緣，溫和加深筆畫；不合成整像素粗體。
                DrawTextW(
                    dc,
                    run.text.as_ptr(),
                    (run.text.len() - 1) as i32,
                    &mut text_rect,
                    0x0000_0020 | 0x0000_0004 | 0x0000_0800,
                );
            }
            x += run.width;
        }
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

struct BitmapSurface {
    dc: Raw,
    bitmap: Raw,
    previous: Raw,
    bits: *mut u32,
}

impl BitmapSurface {
    unsafe fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || (width as i64) * (height as i64) > 32_000_000 {
            return None;
        }
        let dc = CreateCompatibleDC(ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let info = BitmapInfo {
            header: BitmapInfoHeader {
                size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                width,
                height: -height,
                planes: 1,
                bit_count: 32,
                ..Default::default()
            },
            color: 0,
        };
        let mut bits = ptr::null_mut();
        let bitmap = CreateDIBSection(
            dc,
            (&info as *const BitmapInfo).cast(),
            0,
            &mut bits,
            ptr::null_mut(),
            0,
        );
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let previous = SelectObject(dc, bitmap);
        if previous.is_null() || previous as isize == -1 {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
            bits: bits.cast(),
        })
    }
}

impl Drop for BitmapSurface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn inside_round_rect(x: i32, y: i32, width: i32, height: i32, radius: i32) -> bool {
    if radius <= 0 {
        return true;
    }
    let x = x * 2 + 1;
    let y = y * 2 + 1;
    let radius = radius * 2;
    let dx = if x < radius {
        radius - x
    } else {
        (x - (width * 2 - radius)).max(0)
    };
    let dy = if y < radius {
        radius - y
    } else {
        (y - (height * 2 - radius)).max(0)
    };
    (dx as i64) * (dx as i64) + (dy as i64) * (dy as i64) <= (radius as i64) * (radius as i64)
}

unsafe fn render_surface(model: &PaintModel) -> Option<BitmapSurface> {
    let width = model.width.checked_mul(SUPERSAMPLE)?;
    let height = model.height.checked_mul(SUPERSAMPLE)?;
    let source = BitmapSurface::new(width, height)?;
    if SetMapMode(source.dc, 8) == 0 // MM_ANISOTROPIC
        || SetWindowExtEx(source.dc, 1, 1, ptr::null_mut()) == 0
        || SetViewportExtEx(source.dc, SUPERSAMPLE, SUPERSAMPLE, ptr::null_mut()) == 0
    {
        return None;
    }
    paint_contents(source.dc, model);
    GdiFlush();
    let output = BitmapSurface::new(model.width, model.height)?;
    let source_pixels = std::slice::from_raw_parts(source.bits, (width * height) as usize);
    let output_pixels =
        std::slice::from_raw_parts_mut(output.bits, (model.width * model.height) as usize);
    let radius = (model.corner_diameter * SUPERSAMPLE / 2)
        .min(width / 2)
        .min(height / 2);
    let samples = (SUPERSAMPLE * SUPERSAMPLE) as u32;
    for y in 0..model.height {
        for x in 0..model.width {
            let (mut alpha, mut red, mut green, mut blue) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let px = x * SUPERSAMPLE + sx;
                    let py = y * SUPERSAMPLE + sy;
                    if !inside_round_rect(px, py, width, height, radius) {
                        continue;
                    }
                    let color = source_pixels[(py * width + px) as usize];
                    alpha += 255;
                    red += (color >> 16) & 255;
                    green += (color >> 8) & 255;
                    blue += color & 255;
                }
            }
            // UpdateLayeredWindow 要求各色彩預乘 alpha；透明區域不混入白色背景。
            output_pixels[(y * model.width + x) as usize] = ((alpha / samples) << 24)
                | ((red / samples) << 16)
                | ((green / samples) << 8)
                | (blue / samples);
        }
    }
    Some(output)
}

unsafe fn paint_layered(window: Raw, model: &PaintModel, x: i32, y: i32) -> bool {
    let Some(surface) = render_surface(model) else {
        return false;
    };
    let dest = Point { x, y };
    let size = Size {
        cx: model.width,
        cy: model.height,
    };
    let source = Point { x: 0, y: 0 };
    let blend = BlendFunction {
        operation: 0,
        flags: 0,
        alpha: 255,
        alpha_format: 1,
    };
    UpdateLayeredWindow(
        window,
        ptr::null_mut(),
        &dest,
        &size,
        surface.dc,
        &source,
        0,
        &blend,
        2,
    ) != 0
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
            KillTimer(window, 1);
            if IsWindowVisible(window) != 0 {
                ShowWindow(window, SW_HIDE);
                NotifyWinEvent(0x8028, window, -4, 0);
            }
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
            #[cfg(test)]
            (*model).paint_events.set((*model).paint_events.get() + 1);
            let mut paint: PaintStruct = std::mem::zeroed();
            let dc = BeginPaint(window, &mut paint);
            if !dc.is_null() && !(*model).layered {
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
    latin_font: Raw,
    cjk_font: Raw,
    latin_resource: Raw,
    cjk_resource: Raw,
    candidate_fonts_loaded: bool,
    anchor: Option<Rect>,
    candidate_origin: Option<Point>,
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
            font: ptr::null_mut(),
            page_font: ptr::null_mut(),
            latin_font: ptr::null_mut(),
            cjk_font: ptr::null_mut(),
            latin_resource: ptr::null_mut(),
            cjk_resource: ptr::null_mut(),
            candidate_fonts_loaded: false,
            anchor: None,
            candidate_origin: None,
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
            unsafe {
                KillTimer(self.window, 1);
                if IsWindowVisible(self.window) != 0 {
                    ShowWindow(self.window, SW_HIDE);
                    NotifyWinEvent(0x8028, self.window, -4, 0);
                }
            }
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
        self.candidate_origin = None;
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
            let old = if self.font.is_null() {
                ptr::null_mut()
            } else {
                SelectObject(dc, self.font)
            };
            let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(1);
            let styled = matches!(content, WindowContent::Candidates(_) | WindowContent::Mode);
            if styled {
                self.ensure_candidate_fonts(dc, dpi);
            }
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
                let groups = if styled {
                    candidate_runs(
                        value,
                        if self.latin_font.is_null() {
                            self.font
                        } else {
                            self.latin_font
                        },
                        if self.cjk_font.is_null() {
                            self.font
                        } else {
                            self.cjk_font
                        },
                    )
                } else {
                    vec![(value.clone(), self.font)]
                };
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
            self.model.strengthen_text = styled;
            let rounded = styled;
            self.model.border_width = scale(if rounded { 3 } else { 2 }).max(1);
            self.model.corner_diameter = if rounded { scale(10).max(2) } else { 0 };
            self.model.selection_corner_diameter = if rounded {
                self.model.corner_diameter
            } else {
                scale(4).max(2)
            };
            if self.anchor.is_none() {
                self.anchor = fallback_rect();
            }
            let Some(rect) = self.anchor else {
                self.hide();
                return;
            };
            let (x, y) = if let (WindowContent::Candidates(_), Some(origin)) =
                (&content, self.candidate_origin)
            {
                (origin.x, origin.y)
            } else if compact {
                fit_above_right(rect, width, height)
            } else {
                let gap = if matches!(content, WindowContent::Candidates(_)) {
                    scale(6).max(1)
                } else {
                    0
                };
                fit_to_monitor(rect, width, height, gap)
            };
            if matches!(content, WindowContent::Candidates(_)) && self.candidate_origin.is_none() {
                self.candidate_origin = Some(Point { x, y });
            }
            let mut current = Rect::default();
            let exists = GetWindowRect(self.window, &mut current) != 0;
            let resized = !exists
                || current.right - current.left != width
                || current.bottom - current.top != height;
            let moved = !exists || current.left != x || current.top != y || resized;
            if self.model.layered && !paint_layered(self.window, &self.model, x, y) {
                // 分層視窗不可用時退回原本的 GDI 繪圖，避免候選框消失。
                let style = GetWindowLongPtrW(self.window, GWL_EXSTYLE);
                SetWindowLongPtrW(self.window, GWL_EXSTYLE, style & !(WS_EX_LAYERED as isize));
                self.model.layered = false;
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
            if !self.model.layered && (resized || rounded != self.rounded) {
                let region = if rounded {
                    CreateRoundRectRgn(
                        0,
                        0,
                        width + 1,
                        height + 1,
                        self.model.corner_diameter,
                        self.model.corner_diameter,
                    )
                } else {
                    ptr::null_mut()
                };
                if !rounded || !region.is_null() {
                    if SetWindowRgn(self.window, region, 0) == 0 && !region.is_null() {
                        DeleteObject(region);
                    } else {
                        self.rounded = rounded;
                    }
                }
            }
            let text = wide(accessible);
            let _ = SetWindowTextW(self.window, text.as_ptr());
            InvalidateRect(self.window, ptr::null(), 0);
            if IsWindowVisible(self.window) == 0 {
                ShowWindow(self.window, SW_SHOWNOACTIVATE);
                NotifyWinEvent(0x8027, self.window, -4, 0);
            }
            // 分層視窗已一次提交完整像素；備援模式使用雙緩衝 WM_PAINT。
            UpdateWindow(self.window);
        }
    }

    unsafe fn ensure_candidate_fonts(&mut self, dc: Raw, dpi: i32) {
        if self.candidate_fonts_loaded {
            return;
        }
        self.candidate_fonts_loaded = true;
        let mut count = 0;
        self.latin_resource = AddFontMemResourceEx(
            font::PRIMARY.as_ptr().cast_mut().cast(),
            font::PRIMARY.len() as u32,
            ptr::null_mut(),
            &mut count,
        );
        count = 0;
        self.cjk_resource = AddFontMemResourceEx(
            font::FALLBACK.as_ptr().cast_mut().cast(),
            font::FALLBACK.len() as u32,
            ptr::null_mut(),
            &mut count,
        );
        let height = -((18 * dpi.max(1) + 36) / 72);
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
        if !self.latin_resource.is_null() {
            self.latin_font = create_wider("TeXGyreTermes");
        }
        if !self.cjk_resource.is_null() {
            self.cjk_font = create_wider("TW-Kai");
        }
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
            WS_POPUP | SS_CENTERIMAGE | SS_NOPREFIX | SS_NOTIFY,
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
            if !self.latin_font.is_null() {
                DeleteObject(self.latin_font);
            }
            if !self.cjk_font.is_null() {
                DeleteObject(self.cjk_font);
            }
            if !self.latin_resource.is_null() {
                RemoveFontMemResourceEx(self.latin_resource);
            }
            if !self.cjk_resource.is_null() {
                RemoveFontMemResourceEx(self.cjk_resource);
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

unsafe fn fit_to_monitor(anchor: Rect, width: i32, height: i32, gap: i32) -> (i32, i32) {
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
        return (point.x, point.y.saturating_add(gap));
    }
    let x = point.x.clamp(
        info.work.left,
        (info.work.right - width).max(info.work.left),
    );
    let y = fit_vertical(anchor, height, gap, info.work);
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
    #[repr(C)]
    struct LogFont {
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        attributes: [u8; 8],
        face: [u16; 32],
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
        #[cfg_attr(target_arch = "x86", link_name = "GetWindowLongW")]
        fn GetWindowLongPtrW(window: Raw, index: i32) -> isize;
        fn UpdateWindow(window: Raw) -> i32;
        fn GetUpdateRect(window: Raw, rect: *mut Rect, erase: i32) -> i32;
        fn GetWindowRect(window: Raw, rect: *mut Rect) -> i32;
        fn GetGuiResources(process: Raw, flags: u32) -> u32;
        fn PeekMessageW(message: *mut Message, window: Raw, min: u32, max: u32, remove: u32)
            -> i32;
        fn DispatchMessageW(message: *const Message) -> isize;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn GetPixel(dc: Raw, x: i32, y: i32) -> u32;
        fn GetTextFaceW(dc: Raw, capacity: i32, text: *mut u16) -> i32;
        fn GetObjectW(object: Raw, size: i32, data: Raw) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> Raw;
    }

    unsafe fn capture_if_requested(window: &CandidateWindow, name: &str) {
        let Some(requested) = std::env::var_os("RUST_IME_CAPTURE") else {
            return;
        };
        if requested != "1" && requested != name {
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
        let surface = render_surface(&window.model).expect("無法建立測試畫面");
        let pixels = std::slice::from_raw_parts(surface.bits, (width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                let color = pixels[((height - 1 - y) * width + x) as usize];
                let background = 255 - (color >> 24);
                let index = (54 + y * stride + x * 3) as usize;
                bytes[index] = ((color & 255) + background) as u8;
                bytes[index + 1] = (((color >> 8) & 255) + background) as u8;
                bytes[index + 2] = (((color >> 16) & 255) + background) as u8;
            }
        }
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
    fn candidate_gap_respects_screen_edges() {
        let work = Rect {
            left: 0,
            top: 0,
            right: 500,
            bottom: 300,
        };
        let anchor = Rect {
            left: 40,
            top: 40,
            right: 41,
            bottom: 60,
        };
        assert_eq!(fit_vertical(anchor, 40, 6, work), 66);
        let near_bottom = Rect {
            left: 40,
            top: 270,
            right: 41,
            bottom: 290,
        };
        assert_eq!(fit_vertical(near_bottom, 40, 6, work), 224);
        let cramped = Rect {
            left: 40,
            top: 30,
            right: 41,
            bottom: 270,
        };
        assert_eq!(fit_vertical(cramped, 80, 6, work), 220);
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
            let dc = GetDC(window.window);
            assert!(!dc.is_null());
            assert!(window.model.layered, "應啟用透明圓角繪製");
            assert!(!window.latin_resource.is_null() && !window.cjk_resource.is_null());
            for (face, requested, expected) in [
                (window.latin_font, "TeXGyreTermes", "TeXGyreTermes"),
                (window.cjk_font, "TW-Kai", "全字庫正楷體"),
            ] {
                assert!(!face.is_null());
                let mut logical: LogFont = std::mem::zeroed();
                let size = std::mem::size_of::<LogFont>() as i32;
                assert_eq!(
                    GetObjectW(face, size, (&mut logical as *mut LogFont).cast()),
                    size
                );
                assert_eq!(logical.weight, 400, "候選字體應使用正常粗幼");
                assert_eq!(
                    logical.height,
                    -((18 * GetDeviceCaps(dc, LOGPIXELSY) + 36) / 72)
                );
                let old = SelectObject(dc, face);
                let mut name = [0u16; 128];
                let length = GetTextFaceW(dc, name.len() as i32, name.as_mut_ptr());
                let mut wider_metrics = TextMetric::default();
                assert_ne!(GetTextMetricsW(dc, &mut wider_metrics), 0);
                SelectObject(dc, old);
                let actual = String::from_utf16_lossy(&name[..length.saturating_sub(1) as usize]);
                assert_eq!(actual, expected);
                let normal = CreateFontW(
                    logical.height,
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
                    4,
                    0,
                    wide(requested).as_ptr(),
                );
                assert!(!normal.is_null());
                let old = SelectObject(dc, normal);
                let mut normal_metrics = TextMetric::default();
                assert_ne!(GetTextMetricsW(dc, &mut normal_metrics), 0);
                SelectObject(dc, old);
                DeleteObject(normal);
                assert!(
                    wider_metrics.average_width > normal_metrics.average_width,
                    "候選字體應比原來稍闊"
                );
            }
            assert!(window.model.strengthen_text, "候選文字應溫和加深");
            let runs = &window.model.items[0].runs;
            assert_eq!(runs.len(), 2);
            assert_eq!(runs[0].font, window.latin_font);
            assert_eq!(runs[1].font, window.cjk_font);
            ReleaseDC(window.window, dc);
            let surface = render_surface(&window.model).expect("無法繪製測試畫面");
            let dc = surface.dc;
            let pixels = std::slice::from_raw_parts(
                surface.bits,
                (window.model.width * window.model.height) as usize,
            );
            let mut transparent = false;
            let mut partial = false;
            for y in 0..window.model.corner_diameter {
                for x in 0..window.model.corner_diameter {
                    let alpha = pixels[(y * window.model.width + x) as usize] >> 24;
                    transparent |= alpha == 0;
                    partial |= alpha > 0 && alpha < 255;
                }
            }
            assert!(transparent && partial, "外框圓角應包含透明及平滑邊緣");
            assert_eq!(GetPixel(dc, window.model.width / 2, 1), COLOR_BORDER);
            let selected = &window.model.items[0].rect;
            assert_eq!(
                GetPixel(dc, (selected.left + selected.right) / 2, selected.top + 1),
                COLOR_HIGHLIGHT
            );
            let center = (selected.left + selected.right) / 2;
            assert_eq!(GetPixel(dc, center, selected.top - 1), COLOR_BACKGROUND);
            assert_eq!(GetPixel(dc, center, selected.top - 2), COLOR_BACKGROUND);
            let corner_size = (window.model.selection_corner_diameter + 1) / 2;
            for (right, bottom) in [(false, false), (true, false), (true, true), (false, true)] {
                let mut smoothed = false;
                for dy in 0..corner_size {
                    for dx in 0..corner_size {
                        let x = if right {
                            selected.right - 1 - dx
                        } else {
                            selected.left + dx
                        };
                        let y = if bottom {
                            selected.bottom - 1 - dy
                        } else {
                            selected.top + dy
                        };
                        let pixel = GetPixel(dc, x, y);
                        let (r, g, b) = (pixel & 255, (pixel >> 8) & 255, (pixel >> 16) & 255);
                        smoothed |=
                            r > 0x39 && r < 255 && g > 0x75 && g < 255 && b > 0xce && b < 255;
                    }
                }
                assert!(
                    smoothed,
                    "選取框四角應有平滑邊緣：right={right}, bottom={bottom}"
                );
            }
            assert_eq!(
                window.model.selection_corner_diameter,
                window.model.corner_diameter
            );
            let unselected = &window.model.items[1].rect;
            let mut has_smoothed_text = false;
            for y in unselected.top..unselected.bottom {
                for x in unselected.left..unselected.right {
                    let pixel = GetPixel(dc, x, y);
                    let (red, green, blue) = (pixel & 255, (pixel >> 8) & 255, (pixel >> 16) & 255);
                    assert_eq!((red, green), (green, blue), "文字不應出現彩色子像素");
                    has_smoothed_text |= red > 0 && red < 255;
                }
            }
            assert!(has_smoothed_text, "候選文字應保留灰階平滑邊緣");
            let mut initial_rect = Rect::default();
            assert_ne!(GetWindowRect(window.window, &mut initial_rect), 0);
            let dc = GetDC(window.window);
            let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(1);
            ReleaseDC(window.window, dc);
            assert_eq!(initial_rect.top, 120 + ((6 * dpi + 48) / 96).max(1));
            let item = window.model.items[0].rect;
            let screen_x = initial_rect.left + (item.left + item.right) / 2;
            let screen_y = initial_rect.top + (item.top + item.bottom) / 2;
            let position = ((screen_y as u16 as usize) << 16) | screen_x as u16 as usize;
            assert_eq!(
                SendMessageW(window.window, 0x0084, 0, position as isize),
                1,
                "候選必須能通過 Windows 的滑鼠點擊位置測試"
            );
            assert_eq!(
                SendMessageW(
                    window.window,
                    0x0021,
                    0,
                    (WM_LBUTTONDOWN as isize) << 16 | 1
                ),
                3,
                "點擊候選時不可搶走文字區焦點"
            );
            let changed = [CandidateView {
                text: "較長的候選文字".into(),
                selected: true,
            }];
            window.update(
                &changed,
                0,
                Some(Rect {
                    left: 300,
                    top: 300,
                    right: 301,
                    bottom: 320,
                }),
            );
            let mut moved_rect = Rect::default();
            assert_ne!(GetWindowRect(window.window, &mut moved_rect), 0);
            assert_eq!(
                (initial_rect.left, initial_rect.top),
                (moved_rect.left, moved_rect.top)
            );
            window.update(&candidates, 0, None);
            capture_if_requested(&window, "stage18-candidates.bmp");
            if std::env::var_os("RUST_IME_CAPTURE").is_some() {
                let sample = [
                    CandidateView {
                        text: "你".into(),
                        selected: false,
                    },
                    CandidateView {
                        text: "氣".into(),
                        selected: true,
                    },
                ];
                window.update(&sample, 0, None);
                capture_if_requested(&window, "stage18-sample.bmp");
                window.update(&candidates, 0, None);
            }
            let initial_show_events = window.model.show_events.get();
            let initial_hide_events = window.model.hide_events.get();
            for index in 0..20 {
                let paints_before = window.model.paint_events.get();
                window.update(
                    if index % 2 == 0 {
                        &changed
                    } else {
                        &candidates
                    },
                    0,
                    None,
                );
                assert!(
                    window.model.paint_events.get() > paints_before,
                    "更新後應立即重繪"
                );
                assert_eq!(GetUpdateRect(window.window, ptr::null_mut(), 0), 0);
                let mut resized = Rect::default();
                assert_ne!(GetWindowRect(window.window, &mut resized), 0);
                assert_eq!(
                    (resized.left, resized.top),
                    (initial_rect.left, initial_rect.top)
                );
                assert_eq!(window.model.show_events.get(), initial_show_events);
                assert_eq!(window.model.hide_events.get(), initial_hide_events);
            }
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
            capture_if_requested(&window, "stage18-options.bmp");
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
            assert!(window.model.corner_diameter > 0);
            assert_eq!(window.model.items[0].runs[0].font, window.cjk_font);
            capture_if_requested(&window, "stage18-toast.bmp");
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
