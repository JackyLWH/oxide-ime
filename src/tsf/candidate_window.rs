//! 不搶焦點的原生橫向候選窗。
use crate::win32::wide;
use crate::win32::{GetAncestor, GetFocus};
mod emoji;
pub(crate) use emoji::supports_colrv1;
mod layout;
mod paint;
pub(super) mod placement;
use layout::{CandidateFont, PANEL_FONT_POINTS};
use placement::{fit_to_monitor, fit_toast, monitor_work_area};
use windows_sys::Win32::Foundation::POINT as Point;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;

use std::cell::RefCell;
use std::ptr;

use super::ffi::{Raw, Rect};
use super::gdi::{create_font, DeleteObject, DEFAULT_QUALITY};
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
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_SHOWWINDOW: u32 = 0x0040;
const SWP_NOOWNERZORDER: u32 = 0x0200;
const HWND_TOPMOST: Raw = (-1isize) as Raw;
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
const WM_OXIDE_EVENT: u32 = 0x8000;
const MA_NOACTIVATE: isize = 3;

#[repr(C)]
#[derive(Default)]
struct Size {
    cx: i32,
    cy: i32,
}

#[repr(C)]
#[derive(Default)]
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
    line_height: i32,
    body_height: i32,
    reading_height: i32,
    rect: Rect,
    selected: bool,
}

struct PaintRun {
    text: Vec<u16>,
    reading: Option<PaintReading>,
    font: Raw,
    width: i32,
    line: i32,
    emoji: Option<emoji::EmojiLayout>,
}

struct PaintReading {
    text: Vec<u16>,
    width: i32,
}

struct PanelItem<'a> {
    label: String,
    selected: bool,
    readings: &'a [Option<std::sync::Arc<str>>],
}

impl PanelItem<'_> {
    fn plain(label: String, selected: bool) -> Self {
        Self {
            label,
            selected,
            readings: &[],
        }
    }
}

struct PaintPage {
    text: Vec<u16>,
    rect: Rect,
}

struct PaintModel {
    original_proc: isize,
    font: Raw,
    page_font: Raw,
    reading_font: Raw,
    items: Vec<PaintItem>,
    emoji: RefCell<emoji::EmojiRenderer>,
    page: Option<PaintPage>,
    width: i32,
    height: i32,
    padding: i32,
    border_width: i32,
    corner_diameter: i32,
    layered: bool,
    clickable_count: usize,
    click_owner: Raw,
    // SAFETY: 點擊同視窗事件共用 click_owner，計時器使用 timer_owner，回呼唔延長擁有者壽命。
    click_handler: Option<unsafe fn(Raw, usize)>,
    event_handler: Option<unsafe fn(Raw, usize, isize)>,
    timer_owner: Raw,
    timer_handler: Option<unsafe fn(Raw)>,
    #[cfg(test)]
    show_events: std::cell::Cell<usize>,
    #[cfg(test)]
    hide_events: std::cell::Cell<usize>,
    #[cfg(test)]
    paint_events: std::cell::Cell<usize>,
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
    fn NotifyWinEvent(event: u32, window: Raw, object: i32, child: i32);
    fn IsWindowVisible(window: Raw) -> i32;
    fn GetWindowRect(window: Raw, rect: *mut Rect) -> i32;
    fn SetWindowTextW(window: Raw, text: *const u16) -> i32;
    fn SetWindowPos(window: Raw, after: Raw, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> i32;
    fn SetWindowRgn(window: Raw, region: Raw, redraw: i32) -> i32;
    fn GetDC(window: Raw) -> Raw;
    fn ReleaseDC(window: Raw, dc: Raw) -> i32;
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
    fn PostMessageW(window: Raw, message: u32, wparam: usize, lparam: isize) -> i32;
    fn SetTimer(window: Raw, id: usize, interval: u32, callback: Raw) -> usize;
    fn KillTimer(window: Raw, id: usize) -> i32;
}

#[link(name = "gdi32")]
extern "system" {
    fn GetDeviceCaps(dc: Raw, index: i32) -> i32;
    fn CreateRoundRectRgn(
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
        width: i32,
        height: i32,
    ) -> Raw;
}

fn candidate_items(candidates: &[CandidateView]) -> Vec<PanelItem<'_>> {
    candidates
        .iter()
        .enumerate()
        .map(|(i, candidate)| PanelItem {
            label: format!("{}. {}", i + 1, candidate.text),
            selected: candidate.selected,
            readings: &candidate.readings,
        })
        .collect()
}

fn panel_label(items: &[PanelItem<'_>], separator: &str) -> String {
    let size =
        items.iter().map(|item| item.label.len()).sum::<usize>() + separator.len() * items.len();
    let mut label = String::with_capacity(size + 20);
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            label.push_str(separator);
        }
        label.push_str(&item.label);
    }
    label
}

fn candidate_label(items: &[PanelItem<'_>], page: usize) -> String {
    use std::fmt::Write;
    let mut label = panel_label(items, "   ");
    if !items.is_empty() {
        label.push_str("   ");
    }
    write!(label, "第 {} 頁", page + 1).unwrap();
    label
}

// SAFETY: 只喺擁有者執行緒隱藏仍綁定模型嘅 HWND。
unsafe fn hide_window(window: Raw) {
    KillTimer(window, 1);
    hide_visible_window(window);
}

// SAFETY: HWND 喺隱藏及無障礙通知期間仍屬本執行緒。
unsafe fn hide_visible_window(window: Raw) {
    if IsWindowVisible(window) != 0 {
        ShowWindow(window, SW_HIDE);
        NotifyWinEvent(0x8028, window, -4, 0);
    }
}

// SAFETY: GWLP_USERDATA 非零時必須指向仍存活嘅 PaintModel，移除關聯先釋放模型。
unsafe extern "system" fn window_proc(
    window: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
    let model = GetWindowLongPtrW(window, GWLP_USERDATA) as *const PaintModel;
    let Some(model_ref) = model.as_ref() else {
        return DefWindowProcW(window, message, wparam, lparam);
    };
    let owner = if model_ref.click_owner.is_null() {
        model_ref.timer_owner
    } else {
        model_ref.click_owner
    };
    super::service::guard_callback(owner, "window_proc", || {
        window_message(model, window, message, wparam, lparam)
    })
    .unwrap_or(0)
}

// SAFETY: model 係該 HWND 綁定嘅模型，回呼擁有者須保持到派送完畢，WM_PAINT 配對 EndPaint。
unsafe fn window_message(
    model: *const PaintModel,
    window: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
) -> isize {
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
    if message == WM_TIMER || message == WM_OXIDE_EVENT {
        if let Some(handler) = (*model).event_handler {
            handler((*model).click_owner, wparam, lparam);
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
        struct Paint(Raw, PaintStruct);
        impl Drop for Paint {
            fn drop(&mut self) {
                // SAFETY: Paint 守衛只配對本次 BeginPaint 嘅 HWND 同 PAINTSTRUCT。
                unsafe {
                    EndPaint(self.0, &self.1);
                }
            }
        }
        let mut paint = Paint(window, PaintStruct::default());
        let dc = BeginPaint(window, &mut paint.1);
        #[cfg(feature = "integration-fixtures")]
        super::panic_fixture::inject(super::panic_fixture::Point::Paint);
        if !dc.is_null() && !(*model).layered {
            paint_buffered(dc, &*model);
            #[cfg(test)]
            (*model).paint_events.set((*model).paint_events.get() + 1);
        }
        return 0;
    }
    CallWindowProcW((*model).original_proc, window, message, wparam, lparam)
}

struct PaintedCandidates {
    items: Vec<CandidateView>,
    page: usize,
    owner: isize,
    dpi: u32,
    work_area: Rect,
}

pub(crate) struct CandidateWindow {
    painted: Option<PaintedCandidates>,
    window: Raw,
    styled_fonts: Option<(i32, Vec<CandidateFont>)>,
    anchor: Option<Rect>,
    rounded: bool,
    model: Box<PaintModel>,
}

#[derive(Clone, Copy)]
enum WindowContent {
    Candidates(usize),
    Switches,
    Mode(Option<Rect>),
}

impl CandidateWindow {
    pub(crate) fn new() -> Self {
        Self {
            painted: None,
            window: ptr::null_mut(),
            styled_fonts: None,
            anchor: None,
            rounded: false,
            model: Box::new(PaintModel {
                original_proc: 0,
                font: ptr::null_mut(),
                page_font: ptr::null_mut(),
                reading_font: ptr::null_mut(),
                items: Vec::new(),
                emoji: RefCell::default(),
                page: None,
                width: 0,
                height: 0,
                padding: 2,
                border_width: 1,
                corner_diameter: 0,
                layered: true,
                clickable_count: 0,
                click_owner: ptr::null_mut(),
                click_handler: None,
                event_handler: None,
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
        self.painted = None;
        if self.has_window() {
            // SAFETY: has_window 已核對 HWND 屬於此模型，只隱藏本身視窗。
            unsafe { hide_window(self.window) };
        }
    }

    /// owner 必須係同一執行緒嘅文字服務，並持有此視窗直至視窗銷毀。
    // SAFETY: owner 必須符合 handler 所要求嘅型別，解除回呼前唔可以釋放。
    pub(crate) unsafe fn set_click_handler(&mut self, owner: Raw, handler: unsafe fn(Raw, usize)) {
        self.model.click_owner = owner;
        self.model.click_handler = Some(handler);
    }

    pub(crate) fn owns_window(&self, window: Raw) -> bool {
        !window.is_null() && self.window == window
    }

    // SAFETY: handler 須接受 set_click_handler 綁定嘅 owner，並可處理視窗事件嘅數值參數。
    pub(crate) unsafe fn set_event_handler(&mut self, handler: unsafe fn(Raw, usize, isize)) {
        self.model.event_handler = Some(handler);
    }

    pub(crate) fn post_event(&self, kind: usize, token: isize) -> bool {
        // SAFETY: 只張貼整數事件同代號，唔傳遞短命指標。
        self.has_window() && unsafe { PostMessageW(self.window, WM_OXIDE_EVENT, kind, token) != 0 }
    }

    pub(crate) fn start_hidden_timer(&mut self, kind: usize, interval: u32) -> bool {
        // SAFETY: 先確保視窗仍屬此物件，計時器由視窗程序處理，唔傳入外部回呼。
        unsafe {
            if !self.ensure_window() || IsWindowVisible(self.window) != 0 {
                return false;
            }
            // 等候中的視窗須跨越宿主編輯控制項更換。顯示時再設定目前的擁有者。
            if GetWindowLongPtrW(self.window, GWLP_HWNDPARENT) != 0
                && SetWindowLongPtrW(self.window, GWLP_HWNDPARENT, 0) == 0
            {
                return false;
            }
            SetTimer(self.window, kind, interval, ptr::null_mut()) != 0
        }
    }

    pub(crate) fn start_event_timer(&mut self, kind: usize, interval: u32) {
        // SAFETY: 本執行緒建立視窗計時器，事件透過 WM_TIMER 送返視窗程序。
        unsafe {
            if self.ensure_window() {
                SetTimer(self.window, kind, interval, ptr::null_mut());
            }
        }
    }

    pub(crate) fn cancel_event_timer(&self, kind: usize) {
        if self.has_window() {
            // SAFETY: has_window 已核對 HWND，按原有識別碼移除計時器。
            unsafe { KillTimer(self.window, kind) };
        }
    }

    pub(crate) fn visible_rect(&self) -> Option<Rect> {
        let mut rect = Rect::default();
        (self.has_window()
            // SAFETY: 查詢時視窗仍屬此模型，矩形輸出獨立可寫。
            && unsafe {
                IsWindowVisible(self.window) != 0 && GetWindowRect(self.window, &mut rect) != 0
            })
        .then_some(rect)
    }

    fn has_window(&self) -> bool {
        !self.window.is_null()
            // SAFETY: 只比較 GWLP_USERDATA 同穩定嘅 Box 地址，唔解參考未知值。
            && unsafe { GetWindowLongPtrW(self.window, GWLP_USERDATA) }
                == (&*self.model as *const PaintModel) as isize
    }

    /// owner 嘅有效期同 set_click_handler 相同。
    // SAFETY: owner 必須涵蓋計時器回呼生命週期，並由視窗執行緒使用。
    pub(crate) unsafe fn set_timer_handler(&mut self, owner: Raw, handler: unsafe fn(Raw)) {
        self.model.timer_owner = owner;
        self.model.timer_handler = Some(handler);
    }

    pub(crate) fn start_mode_timer(&mut self) {
        // SAFETY: 計時器同回呼狀態由目前視窗持有，擁有者有效至回呼解除。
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

    pub(crate) fn relocate(&mut self, anchor: Rect) {
        self.anchor = Some(anchor);
    }

    pub(crate) fn follow_line(&mut self, rect: Rect) {
        if self
            .anchor
            .is_some_and(|old| rect.top >= old.bottom || rect.bottom <= old.top)
        {
            self.relocate(rect);
        }
    }

    pub(crate) fn has_anchor(&self) -> bool {
        self.anchor.is_some()
    }

    pub(crate) fn remember_anchor(&mut self, anchor: Option<Rect>) {
        if self.anchor.is_none() {
            self.anchor = anchor.filter(|rect| *rect != Rect::default());
        }
    }

    pub(crate) fn update<'a>(
        &mut self,
        candidates: impl Into<std::borrow::Cow<'a, [CandidateView]>>,
        page: usize,
        anchor: Option<Rect>,
    ) {
        self.remember_anchor(anchor);
        let candidates = candidates.into();
        if self.reuse_paint(&candidates, page) {
            return;
        }
        let items = candidate_items(&candidates);
        if self.update_items(
            &items,
            WindowContent::Candidates(page),
            &candidate_label(&items, page),
            anchor,
        ) {
            if let Some(work_area) = self.anchor.and_then(monitor_work_area) {
                self.painted = Some(PaintedCandidates {
                    items: candidates.into_owned(),
                    page,
                    // SAFETY: 只查詢本次繪製視窗嘅擁有者，取值唔轉移擁有權。
                    owner: unsafe { GetWindowLongPtrW(self.window, GWLP_HWNDPARENT) },
                    // SAFETY: DPI 查詢使用同一視窗，冇借用外部資料。
                    dpi: unsafe { GetDpiForWindow(self.window) },
                    work_area,
                });
            }
        }
    }

    pub(crate) fn update_switches(&mut self, switches: &[SwitchView], anchor: Option<Rect>) {
        let items: Vec<_> = switches
            .iter()
            .enumerate()
            .map(|(i, option)| {
                PanelItem::plain(
                    format!("{}. {}　{}", i + 1, option.name, option.state),
                    option.selected,
                )
            })
            .collect();
        let accessible = panel_label(&items, "  ");
        self.update_items(&items, WindowContent::Switches, &accessible, anchor);
    }

    pub(crate) fn show_toast(&mut self, label: &str, anchor: Option<Rect>, avoid: Option<Rect>) {
        self.anchor = None;
        self.update_items(
            &[PanelItem::plain(label.to_owned(), true)],
            WindowContent::Mode(avoid),
            label,
            anchor,
        );
        self.start_mode_timer();
    }

    pub(crate) fn reposition_toast(&self, avoid: Option<Rect>) {
        let (Some(rect), Some(anchor)) = (self.visible_rect(), self.anchor) else {
            return;
        };
        // SAFETY: 提示視窗仍由目前執行緒持有，定位只傳數值，唔改焦點。
        unsafe {
            let work = monitor_work_area(anchor);
            match fit_toast(anchor, self.model.width, self.model.height, work, avoid) {
                Some((x, y)) if (x, y) != (rect.left, rect.top) => {
                    SetWindowPos(
                        self.window,
                        ptr::null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                    NotifyWinEvent(0x8029, self.window, -4, 0);
                }
                None => hide_visible_window(self.window),
                _ => {}
            }
        }
    }

    fn reuse_paint(&self, candidates: &[CandidateView], page: usize) -> bool {
        let (Some(painted), Some(anchor), Some((layout_dpi, _))) =
            (&self.painted, self.anchor, &self.styled_fonts)
        else {
            return false;
        };
        if painted.page != page || painted.items != candidates {
            return false;
        }
        let Some(rect) = self.visible_rect() else {
            return false;
        };
        // SAFETY: 已核對視窗及快取，重新定位只傳座標同旗標。
        unsafe {
            let owner = GetWindowLongPtrW(self.window, GWLP_HWNDPARENT);
            if painted.owner != owner
                || focused_owner().is_some_and(|focus| focus != owner)
                || painted.dpi == 0
                || painted.dpi != GetDpiForWindow(self.window)
                || monitor_work_area(anchor) != Some(painted.work_area)
            {
                return false;
            }
            let (width, height) = (self.model.width, self.model.height);
            if rect.right - rect.left != width || rect.bottom - rect.top != height {
                return false;
            }
            let gap = ((6 * layout_dpi + 48) / 96).max(1);
            let (x, y) = fit_to_monitor(anchor, width, height, gap, Some(painted.work_area));
            if (x, y) != (rect.left, rect.top) {
                if SetWindowPos(
                    self.window,
                    ptr::null_mut(),
                    x,
                    y,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                ) == 0
                {
                    return false;
                }
                NotifyWinEvent(0x8029, self.window, -4, 0);
            }
            true
        }
    }

    fn update_items(
        &mut self,
        items: &[PanelItem<'_>],
        content: WindowContent,
        accessible: &str,
        anchor: Option<Rect>,
    ) -> bool {
        self.painted = None;
        self.remember_anchor(anchor);
        if items.is_empty() {
            self.hide();
            return false;
        }
        // SAFETY: PaintModel 由 Box 固定地址，視窗建立同繪製喺同一執行緒，DC 使用完交還。
        unsafe {
            if !self.ensure_window() {
                return false;
            }
            if let Some(owner) = focused_owner() {
                if GetWindowLongPtrW(self.window, GWLP_HWNDPARENT) != owner {
                    SetWindowLongPtrW(self.window, GWLP_HWNDPARENT, owner);
                }
            }
            let dc = GetDC(self.window);
            if dc.is_null() {
                return false;
            }
            let Some((x, y)) = self.layout(items, content, dc) else {
                self.hide();
                return false;
            };
            let (width, height) = (self.model.width, self.model.height);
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
                    HWND_TOPMOST,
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
                // 宿主對話窗可以在候選隱藏期間改變 Z 順序。
                // 再次顯示時把候選放回置頂層首位，保留宿主焦點及擁有者的順序。
                let flags =
                    SWP_SHOWWINDOW | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOSIZE | SWP_NOMOVE;
                if SetWindowPos(self.window, HWND_TOPMOST, 0, 0, 0, 0, flags) == 0 {
                    ShowWindow(self.window, SW_SHOWNOACTIVATE);
                }
                if IsWindowVisible(self.window) != 0 {
                    NotifyWinEvent(0x8027, self.window, -4, 0);
                }
            }
            // 新顯示的視窗仍要處理 Windows 自行安排的 WM_PAINT。
            UpdateWindow(self.window);
            IsWindowVisible(self.window) != 0
        }
    }

    // SAFETY: Box 內模型地址保持穩定，建立子類別後須喺模型析構前銷毀視窗。
    pub(crate) unsafe fn ensure_window(&mut self) -> bool {
        if self.has_window() {
            return true;
        }
        if !self.window.is_null() {
            // Windows 會隨擁有者一併銷毀彈窗，宿主重建控制項後需重新建立。
            crate::diagnostics::event(crate::diagnostics::Level::Detail, "window", "recreate", &[]);
        }
        self.painted = None;
        self.rounded = false;
        self.model.layered = true;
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
        if !self.model.font.is_null() {
            DeleteObject(self.model.font);
        }
        let height = -((PANEL_FONT_POINTS * dpi.max(1) + 36) / 72);
        self.model.font = create_font(height, DEFAULT_QUALITY, &wide("DFKai-SB"));
        true
    }
}

// SAFETY: 取得嘅 HWND 只借用作當次視窗擁有者查詢，唔負責銷毀。
unsafe fn focused_owner() -> Option<isize> {
    let focus = GetFocus();
    if focus.is_null() {
        return None;
    }
    let root = GetAncestor(focus, 2); // GA_ROOT
    Some(if root.is_null() { focus } else { root } as isize)
}

impl Drop for CandidateWindow {
    fn drop(&mut self) {
        self.model.click_owner = ptr::null_mut();
        self.model.timer_owner = ptr::null_mut();
        self.model.event_handler = None;
        // SAFETY: 喺視窗所屬執行緒銷毀，模型保持至銷毀訊息處理完。
        unsafe {
            if self.has_window() {
                DestroyWindow(self.window);
            }
            for font in [
                self.model.font,
                self.model.page_font,
                self.model.reading_font,
            ] {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
