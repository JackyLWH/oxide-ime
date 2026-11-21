//! 候選窗固定於組字起點；宿主取得版面或捲動後重新定位。
use std::{mem::offset_of, ptr};

use super::focus::{same_object, FocusStamp, SinkSubscription};
use super::{edit, processor_add_ref, processor_query, processor_release, TextService};
use crate::tsf::ffi::{self, ComPtr, Guid, HResult, Raw, TextLayoutSinkVtbl, UnknownVtbl};
use crate::tsf::ui_element::CandidateUi;

pub(super) const REFRESH_LAYOUT: usize = 4;

pub(super) struct LayoutWatch {
    context: ComPtr,
    _subscription: SinkSubscription,
    queued: bool,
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
            });
        }
    }
}

pub(super) unsafe fn stop(service: *mut TextService) {
    drop((*service).layout.take());
}

pub(super) unsafe fn refresh(service: *mut TextService, epoch: u32) {
    if (*service).focus_epoch != epoch {
        return;
    }
    let Some(layout) = (*service).layout.as_mut() else {
        return;
    };
    layout.queued = false;
    let context = ComPtr::retain(layout.context.as_raw());
    let focus = FocusStamp::capture(service);
    let Some(anchor) = edit::inspect_anchor(service, context.as_raw(), focus) else {
        return;
    };
    if focus.is_current(service, context.as_raw())
        && CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui))
        && (*service).window.visible_rect().is_some()
        && same_object((*service).composition.context(), context.as_raw())
    {
        (*service).window.relocate(anchor);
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
    processor_query(layout_owner(this).cast(), iid, out)
}

unsafe extern "system" fn layout_add_ref(this: Raw) -> u32 {
    processor_add_ref(layout_owner(this).cast())
}

unsafe extern "system" fn layout_release(this: Raw) -> u32 {
    processor_release(layout_owner(this).cast())
}

unsafe extern "system" fn layout_changed(
    this: Raw,
    context: Raw,
    code: i32,
    _view: Raw,
) -> HResult {
    let service = layout_owner(this);
    if code != 1 || (*service).window.visible_rect().is_none() {
        return ffi::S_OK;
    }
    let Some(layout) = (*service).layout.as_mut() else {
        return ffi::S_OK;
    };
    // 等宿主釋放目前的版面通知，再以唯讀編輯工作階段取得座標。
    if layout.context.as_raw() == context && !layout.queued {
        layout.queued = (*service)
            .window
            .post_event(REFRESH_LAYOUT, (*service).focus_epoch as isize);
    }
    ffi::S_OK
}
