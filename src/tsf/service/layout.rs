//! 候選窗固定於組字起點；宿主取得版面或捲動後重新定位。
use std::time::{Duration, Instant};
use std::{mem::offset_of, ptr};

use super::focus::{same_object, FocusStamp, SinkSubscription};
use super::{edit, processor_add_ref, processor_query, processor_release, TextService};
use crate::diagnostics::{self, Level};
use crate::tsf::ffi::{self, ComPtr, Guid, HResult, Raw, Rect, TextLayoutSinkVtbl, UnknownVtbl};
use crate::tsf::ui_element::CandidateUi;
use crate::win32::GetFocus;
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect},
};

pub(super) const REFRESH_LAYOUT: usize = 4;
pub(super) const INITIAL_LAYOUT_TIMEOUT: usize = 6;
const WORKSHEET_WAIT_MS: u32 = 60;

pub(super) struct LayoutWatch {
    context: ComPtr,
    _subscription: SinkSubscription,
    queued: bool,
    worksheet: Option<WorksheetLayout>,
}

#[derive(Clone, Copy)]
struct WorksheetLayout {
    top: i32,
    started: Instant,
}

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
    if let Some(subscription) =
        SinkSubscription::advise(context.as_raw(), &ffi::IID_ITfTextLayoutSink, sink)
    {
        if scope.is_current(service, context.as_raw()) {
            (*service).layout = Some(LayoutWatch {
                context,
                _subscription: subscription,
                queued: false,
                worksheet: None,
            });
        }
    }
}

pub(super) unsafe fn stop(service: *mut TextService) {
    let layout = (*service).layout.take();
    if layout
        .as_ref()
        .is_some_and(|layout| layout.worksheet.is_some())
    {
        (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    }
}

unsafe fn worksheet_top() -> Option<i32> {
    let window = GetFocus();
    let mut class = [0u16; 16];
    let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
    if len != 6 || class[..6].iter().copied().ne("EXCEL7".encode_utf16()) {
        return None;
    }
    let mut rect = RECT::default();
    (GetWindowRect(window, &mut rect) != 0).then_some(rect.top)
}

pub(super) unsafe fn await_worksheet_layout(
    service: *mut TextService,
    anchor: Option<Rect>,
) -> bool {
    let Some(layout) = (*service).layout.as_ref() else {
        return false;
    };
    if let Some(worksheet) = layout.worksheet {
        if let Some(anchor) = anchor.filter(|anchor| anchor.bottom > worksheet.top) {
            finish_worksheet_wait(service, false);
            (*service).window.relocate(anchor);
            return false;
        }
        return true;
    }
    if (*service).window.visible_rect().is_some() || anchor.is_none() {
        return false;
    }
    let Some(top) = worksheet_top() else {
        return false;
    };
    // Excel 的首個組字範圍可能仍指向工作表上方的公式列。
    // 等工作表的佈局通知，保留公式列編輯時的後備座標。
    let started = Instant::now();
    if anchor.is_some_and(|anchor| anchor.bottom <= top)
        && (*service)
            .window
            .start_hidden_timer(INITIAL_LAYOUT_TIMEOUT, WORKSHEET_WAIT_MS)
    {
        if let Some(layout) = (*service).layout.as_mut() {
            layout.worksheet = Some(WorksheetLayout { top, started });
            diagnostics::event(Level::Detail, "layout", "worksheet_wait", &[]);
            return true;
        }
        (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    }
    false
}

unsafe fn finish_worksheet_wait(service: *mut TextService, timed_out: bool) {
    let Some(wait) = (*service)
        .layout
        .as_mut()
        .and_then(|layout| layout.worksheet.take())
    else {
        return;
    };
    (*service).window.cancel_event_timer(INITIAL_LAYOUT_TIMEOUT);
    diagnostics::event(
        Level::Detail,
        "layout",
        "worksheet_position",
        &[
            ("timed_out", i64::from(timed_out)),
            ("elapsed_ms", diagnostics::millis(wait.started.elapsed())),
        ],
    );
}

pub(super) unsafe fn refresh(service: *mut TextService, epoch: u32) {
    if (*service).focus_epoch != epoch {
        return;
    }
    refresh_window(service, false);
}

pub(super) unsafe fn worksheet_timeout(service: *mut TextService) {
    if (*service)
        .layout
        .as_ref()
        .and_then(|layout| layout.worksheet)
        .is_some_and(|wait| {
            wait.started.elapsed() >= Duration::from_millis(u64::from(WORKSHEET_WAIT_MS))
        })
    {
        refresh_window(service, true);
    }
}

unsafe fn refresh_window(service: *mut TextService, timed_out: bool) {
    let Some(layout) = (*service).layout.as_mut() else {
        return;
    };
    layout.queued = false;
    let worksheet = layout.worksheet;
    let context = ComPtr::retain(layout.context.as_raw());
    let focus = FocusStamp::capture(service);
    let anchor = edit::inspect_anchor(service, context.as_raw(), focus);
    if focus.is_current(service, context.as_raw())
        && CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui))
        && (worksheet.is_some() || (*service).window.visible_rect().is_some())
        && same_object((*service).composition.context(), context.as_raw())
    {
        if let Some(worksheet) = worksheet {
            if !timed_out && anchor.is_none_or(|anchor| anchor.bottom <= worksheet.top) {
                return;
            }
            finish_worksheet_wait(service, timed_out);
        } else if anchor.is_none() {
            return;
        }
        if let Some(anchor) = anchor {
            (*service).window.relocate(anchor);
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

unsafe fn layout_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, layout_sink_vtbl))
        .cast()
}

unsafe extern "system" fn layout_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("layout.layout_query", ffi::E_FAIL, || {
        processor_query(layout_owner(this).cast(), iid, out)
    })
}

unsafe extern "system" fn layout_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("layout.layout_add_ref", 0, || {
        processor_add_ref(layout_owner(this).cast())
    })
}

unsafe extern "system" fn layout_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("layout.layout_release", 0, || {
        processor_release(layout_owner(this).cast())
    })
}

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
            && (layout.worksheet.is_some() || (*service).window.visible_rect().is_some())
        {
            layout.queued = (*service)
                .window
                .post_event(REFRESH_LAYOUT, (*service).focus_epoch as isize);
        }
        ffi::S_OK
    })
    .unwrap_or(ffi::E_FAIL)
}
