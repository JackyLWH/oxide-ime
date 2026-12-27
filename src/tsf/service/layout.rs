//! 候選窗固定於組字起點；宿主取得版面或捲動後重新定位。
use std::time::{Duration, Instant};
use std::{mem::offset_of, ptr};

use super::focus::{has_class, same_object, FocusStamp, SinkSubscription};
use super::{edit, processor_add_ref, processor_query, processor_release, TextService};
use crate::diagnostics::{self, Level};
use crate::tsf::ffi::{self, ComPtr, Guid, HResult, Raw, Rect, TextLayoutSinkVtbl, UnknownVtbl};
use crate::tsf::ui_element::CandidateUi;
use crate::win32::GetFocus;
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{GetAncestor, GetWindowRect, GA_ROOT},
};

pub(super) const RECHECK_LAYOUT: usize = 8;
pub(super) const REFRESH_LAYOUT: usize = 4;
pub(super) const INITIAL_LAYOUT_TIMEOUT: usize = 6;
const INITIAL_WAIT_MS: u32 = 60;

pub(super) struct LayoutWatch {
    pub(super) context: ComPtr,
    _subscription: Option<SinkSubscription>,
    pub(super) backspaces: std::collections::VecDeque<(isize, FocusStamp)>,
    queued: bool,
    pending: Option<InitialLayout>,
}

#[derive(Clone, Copy)]
struct InitialLayout {
    worksheet_top: Option<i32>,
    started: Instant,
}

// SAFETY: service 及 context 由組字持有，訂閱前另取引用，訂閱後須重驗焦點。
pub(super) unsafe fn watch(service: *mut TextService, context: Raw) {
    let old = (*service)
        .layout
        .as_ref()
        .map(|layout| layout.context.as_raw());
    if old.is_some_and(|old| same_object(old, context)) {
        return;
    }
    stop(service);
    if context.is_null() || !same_object((*service).composition.context(), context) {
        return;
    }
    let context = ComPtr::retain(context);
    let scope = FocusStamp::capture(service);
    let sink = ptr::addr_of_mut!((*service).layout_sink_vtbl).cast();
    // 即使宿主冇提供版面通知，仍可喺計時器到期時重讀座標。
    let subscription =
        SinkSubscription::advise(context.as_raw(), &ffi::IID_ITfTextLayoutSink, sink);
    if scope.is_current(service, context.as_raw()) {
        (*service).layout = Some(LayoutWatch {
            context,
            _subscription: subscription,
            backspaces: Default::default(),
            queued: false,
            pending: None,
        });
    }
}

// SAFETY: 服務仍存活，先取出監察狀態，再釋放可能同步回呼嘅訂閱。
pub(super) unsafe fn stop(service: *mut TextService) {
    let layout = (*service).layout.take();
    if layout.is_some() {
        (*service).window.cancel_event_timer(RECHECK_LAYOUT);
    }
    if layout
        .as_ref()
        .is_some_and(|layout| layout.pending.is_some())
    {
        (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    }
}

fn focused_bounds(class: Option<&str>) -> Option<RECT> {
    // SAFETY: 焦點 HWND 只供即時查詢，唔會跨回呼保存。
    let window = unsafe { GetFocus() };
    if class.is_some_and(|name| !has_class(window, name)) {
        return None;
    }
    let bounds = window_bounds(window)?;
    if class.is_none()
        && (bounds.right <= bounds.left
            || bounds.bottom <= bounds.top
            || crate::tsf::candidate_window::placement::detached_root().is_some())
    {
        // XAML 的焦點代理 HWND 可以是 0×0；它不代表搜尋欄的可視範圍。
        // 只以同一視窗樹的根視窗驗證 TSF 座標，保留 Excel 等有效子視窗的邊界。
        // SAFETY: 只即時查詢焦點 HWND 的父系，不保存或銷毀傳回的 HWND。
        let root = unsafe { GetAncestor(window, GA_ROOT) };
        if let Some(root_bounds) =
            window_bounds(root).filter(|rect| rect.right > rect.left && rect.bottom > rect.top)
        {
            return Some(root_bounds);
        }
    }
    Some(bounds)
}

fn window_bounds(window: Raw) -> Option<RECT> {
    if window.is_null() {
        return None;
    }
    let mut rect = RECT::default();
    // SAFETY: 提供可寫嘅 RECT，GetWindowRect 成功先採用輸出。
    (unsafe { GetWindowRect(window, &mut rect) } != 0).then_some(rect)
}

fn ready(anchor: Option<Rect>, worksheet_top: Option<i32>) -> bool {
    let Some(rect) = anchor else { return false };
    if worksheet_top.is_some_and(|top| rect.bottom <= top) {
        return false;
    }
    // 視窗切換期間，TSF 可能仍回傳上一個版面嘅非空文字範圍。
    let Some(bounds) = focused_bounds(None) else {
        return true;
    };
    rect.bottom > bounds.top
        && rect.top < bounds.bottom
        && rect.right >= bounds.left
        && rect.left <= bounds.right
}

// SAFETY: 只喺服務視窗所屬執行緒啟動計時器，組字終止時必須取消。
pub(super) unsafe fn await_initial_layout(service: *mut TextService, anchor: Option<Rect>) -> bool {
    let Some(layout) = (*service).layout.as_ref() else {
        return false;
    };
    if let Some(wait) = layout.pending {
        if !ready(anchor, wait.worksheet_top) {
            return true;
        }
        finish_initial_wait(service, false);
        if let Some(anchor) = anchor {
            (*service).window.relocate(anchor);
        }
        return false;
    }
    if (*service).window.has_anchor() || (*service).window.visible_rect().is_some() {
        // Preedit 提供嘅係組字起點。只跟隨整行搬動，唔跟隨同一行嘅字碼增長。
        if let Some(rect) = anchor.filter(|_| ready(anchor, None)) {
            (*service).window.follow_line(rect);
        }
        return false;
    }
    // Excel 工作表首個範圍可能仍指向公式列，保留原座標作逾時後備。
    let top = focused_bounds(Some("EXCEL7")).map(|rect| rect.top);
    if ready(anchor, top) {
        // 宿主可喺第一幀後先調整輸入欄，亦未必再發版面通知。只覆核一次。
        (*service)
            .window
            .start_event_timer(RECHECK_LAYOUT, INITIAL_WAIT_MS);
        return false;
    }
    let started = Instant::now();
    if (*service)
        .window
        .start_hidden_timer(INITIAL_LAYOUT_TIMEOUT, INITIAL_WAIT_MS)
    {
        if let Some(layout) = (*service).layout.as_mut() {
            layout.pending = Some(InitialLayout {
                worksheet_top: top,
                started,
            });
            diagnostics::event(
                Level::Detail,
                "layout",
                "initial_wait",
                &[("worksheet", i64::from(top.is_some()))],
            );
            if top.is_some() {
                (*service).window.remember_anchor(anchor);
            }
            return true;
        }
        (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    }
    false
}

// SAFETY: 服務同視窗保持有效，先移除待定位狀態再取消對應計時器。
unsafe fn finish_initial_wait(service: *mut TextService, timed_out: bool) {
    let Some(wait) = (*service)
        .layout
        .as_mut()
        .and_then(|layout| layout.pending.take())
    else {
        return;
    };
    (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    diagnostics::event(
        Level::Detail,
        "layout",
        "initial_position",
        &[
            ("timed_out", i64::from(timed_out)),
            ("elapsed_ms", diagnostics::millis(wait.started.elapsed())),
        ],
    );
}

// SAFETY: 由服務視窗派送嘅版面事件呼叫，須先核對焦點代號。
pub(super) unsafe fn refresh(service: *mut TextService, epoch: u32) {
    if (*service).focus_epoch != epoch {
        return;
    }
    refresh_window(service, false);
}

// SAFETY: owner 必須係仍有效嘅文字服務，計時器同視窗由同一執行緒管理。
pub(super) unsafe fn initial_timeout(service: *mut TextService) {
    if (*service)
        .layout
        .as_ref()
        .and_then(|layout| layout.pending)
        .is_some_and(|wait| {
            wait.started.elapsed() >= Duration::from_millis(u64::from(INITIAL_WAIT_MS))
        })
    {
        // WM_TIMER 會重複觸發；先停錶，避免焦點喺讀取期間改變後再查舊文件。
        (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
        refresh_window(service, true);
    }
}

// SAFETY: 服務仍存活，跨唯讀編輯回呼保留 context，繪圖前重驗焦點。
unsafe fn refresh_window(service: *mut TextService, timed_out: bool) {
    let Some(layout) = (*service).layout.as_mut() else {
        return;
    };
    layout.queued = false;
    let pending = layout.pending;
    let context = layout.context.clone();
    let focus = FocusStamp::capture(service);
    let anchor = edit::inspect_anchor(service, context.as_raw(), focus);
    if focus.is_current(service, context.as_raw())
        && CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui))
        && (pending.is_some() || (*service).window.visible_rect().is_some())
        && same_object((*service).composition.context(), context.as_raw())
    {
        let position = match pending {
            Some(wait) => {
                let valid = ready(anchor, wait.worksheet_top);
                if !valid && !timed_out {
                    return;
                }
                finish_initial_wait(service, timed_out);
                anchor.filter(|_| valid)
            }
            None if !ready(anchor, None) => return,
            None => anchor,
        };
        if let Some(position) = position {
            (*service).window.relocate(position);
        }
        super::presentation::render_window(service, None);
    }
}

pub(super) static LAYOUT_SINK_VTBL: TextLayoutSinkVtbl = TextLayoutSinkVtbl {
    base: UnknownVtbl {
        query: layout_query,
        add_ref: layout_add_ref,
        release: layout_release,
    },
    on_layout_change: layout_changed,
};

// SAFETY: 傳入指標須指向 repr(C) 擁有者內對應嘅介面欄位，按欄位偏移還原仍存活嘅物件。
unsafe fn layout_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, layout_sink_vtbl))
        .cast()
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn layout_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("layout.layout_query", ffi::E_FAIL, || {
        processor_query(layout_owner(this).cast(), iid, out)
    })
}

// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn layout_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("layout.layout_add_ref", 0, || {
        processor_add_ref(layout_owner(this).cast())
    })
}

// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn layout_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("layout.layout_release", 0, || {
        processor_release(layout_owner(this).cast())
    })
}

// SAFETY: this 係 ITfTextLayoutSink 子介面，通知嘅 context 只作身分比較，唔跨訊息借用。
unsafe extern "system" fn layout_changed(
    this: Raw,
    context: Raw,
    code: i32,
    _view: Raw,
) -> HResult {
    crate::tsf::service::guard_callback(layout_owner(this).cast(), "layout.layout_changed", || {
        let service = layout_owner(this);
        if code != 1 {
            return ffi::S_OK;
        }
        let Some(layout) = (*service).layout.as_mut() else {
            return ffi::S_OK;
        };
        // 等宿主釋放目前的版面通知，再以唯讀編輯工作階段取得座標。
        if layout.context.as_raw() == context
            && !layout.queued
            && (layout.pending.is_some() || (*service).window.visible_rect().is_some())
        {
            layout.queued = (*service)
                .window
                .post_event(REFRESH_LAYOUT, (*service).focus_epoch as isize);
        }
        ffi::S_OK
    })
    .unwrap_or(ffi::E_FAIL)
}
