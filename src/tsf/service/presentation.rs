//! 對應 TSF 的宿主繪製介面、原生視窗及滑鼠選字。
use std::ptr;

use super::super::{
    ffi::{ComPtr, Raw, Rect},
    ui_element::{CandidateUi, ToastUi},
};
use super::{
    edit,
    focus::FocusStamp,
    input::{has_confirmation, perform_key, perform_ui_selection},
    TextService,
};
use crate::engine::{Edit, Key};

pub(super) unsafe fn render_window(service: *mut TextService, anchor: Option<Rect>) {
    let Some(session) = (*service).session.as_ref() else {
        (*service).window.reset();
        return;
    };
    if session.menu_open {
        (*service)
            .window
            .update_switches(&session.switch_items(), anchor);
    } else {
        (*service)
            .window
            .update(&session.candidates(), session.page(), anchor);
    }
    (*service)
        .mode_toast
        .reposition_toast((*service).window.visible_rect());
}

pub(super) unsafe fn begin_candidates(
    service: *mut TextService,
    context: Raw,
    snapshot: &crate::engine::Session,
) {
    let ui = ptr::addr_of_mut!((*service).candidate_ui);
    if !context.is_null()
        && (*service).composition.context() == context
        && CandidateUi::context(ui).is_null()
    {
        CandidateUi::update(ui, snapshot.clone(), context);
    }
}

pub(super) unsafe fn update_window(service: *mut TextService, anchor: Option<Rect>, context: Raw) {
    let candidate_ui = ptr::addr_of_mut!((*service).candidate_ui);
    let Some(snapshot) = (*service)
        .session
        .as_ref()
        .filter(|session| session.ui_count() != 0)
        .cloned()
    else {
        super::layout::stop(service);
        CandidateUi::end(candidate_ui);
        if (*service).session.is_some() {
            (*service).window.hide();
        } else {
            (*service).window.reset();
        }
        return;
    };
    (*service).window.remember_anchor(anchor);
    let show = CandidateUi::update(candidate_ui, snapshot, context);
    if show {
        render_window(service, anchor);
        super::layout::watch(service, context);
    } else {
        super::layout::stop(service);
        (*service).window.hide();
    }
}

pub(super) unsafe fn show_mode_toast(
    service: *mut TextService,
    label: &'static str,
    anchor: Option<Rect>,
    context: Raw,
) {
    (*service).mode_toast.hide();
    (*service).toast_label = label;
    (*service).toast_anchor = anchor;
    if ToastUi::begin(ptr::addr_of_mut!((*service).toast_ui), label, context) {
        (*service)
            .mode_toast
            .show_toast(label, anchor, (*service).window.visible_rect());
    } else {
        (*service).mode_toast.start_mode_timer();
    }
}

pub(super) unsafe fn mode_icon_clicked(owner: Raw) {
    let service = owner as *mut TextService;
    let context = super::focus::current_context(service);
    let context = context.as_ref().map_or(ptr::null_mut(), ComPtr::as_raw);
    if super::scope::bypass(service, context) {
        return;
    }
    if has_confirmation(service)
        && !perform_key(service, context, Key::SelectCandidate(0)).ui_accepted()
    {
        return;
    }
    let _ = perform_key(service, context, Key::ToggleMode);
}

pub(super) unsafe fn candidate_clicked(owner: Raw, index: usize) {
    let service = owner as *mut TextService;
    if (*service).deferred.is_none() && (*service).window.visible_rect().is_some() {
        let context = current_context(service);
        if !super::scope::bypass(service, context) {
            let _ = perform_key(service, context, Key::Select(index));
        }
    }
}

unsafe fn current_context(service: *mut TextService) -> Raw {
    let context = (*service).composition.context();
    if context.is_null() {
        CandidateUi::context(ptr::addr_of!((*service).candidate_ui))
    } else {
        context
    }
}

pub(super) unsafe fn ui_set_selection(owner: Raw, index: usize) -> bool {
    let service = owner as *mut TextService;
    let context = current_context(service);
    !super::scope::bypass(service, context) && perform_ui_selection(service, context, index)
}

pub(super) unsafe fn ui_finalize(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    if (*service).deferred.is_some() {
        return false;
    }
    let Some(session) = (*service).session.as_ref() else {
        return false;
    };
    let index = session.ui_selection().or_else(|| {
        session
            .is_pending_confirmation()
            .then(|| session.confirmation_selection().unwrap_or(0))
    });
    let Some(index) = index else {
        return false;
    };
    let context = current_context(service);
    !context.is_null()
        && !super::scope::bypass(service, context)
        && perform_key(service, context, Key::SelectCandidate(index)).ui_accepted()
}

pub(super) unsafe fn ui_abort(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    if (*service).deferred.is_some() {
        return false;
    }
    let context = current_context(service);
    let key = if has_confirmation(service) {
        Key::SelectCandidate(0)
    } else {
        Key::Escape
    };
    !context.is_null()
        && !super::scope::bypass(service, context)
        && perform_key(service, context, key).ui_accepted()
}

pub(super) unsafe fn ui_show(owner: Raw, show: bool) {
    let service = owner as *mut TextService;
    let context = current_context(service);
    let focus = FocusStamp::capture(service);
    if show && !context.is_null() && focus.is_current(service, context) {
        let context = ComPtr::retain(context);
        // 自繪期間可能已捲動。取不到版面時仍可沿用本次組字已知的位置。
        let anchor = if (*service).composition.is_active() {
            edit::inspect_anchor(service, context.as_raw(), focus)
        } else {
            edit::request_edit(service, context.as_raw(), Edit::Inspect).flatten()
        };
        if !focus.is_current(service, context.as_raw())
            || !CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui))
        {
            return;
        }
        if let Some(anchor) = anchor {
            (*service).window.relocate(anchor);
        }
        render_window(service, None);
        super::layout::watch(service, context.as_raw());
    } else {
        super::layout::stop(service);
        (*service).window.hide();
    }
}

pub(super) unsafe fn toast_show(owner: Raw, show: bool) {
    let service = owner as *mut TextService;
    if show {
        (*service).mode_toast.show_toast(
            (*service).toast_label,
            (*service).toast_anchor,
            (*service).window.visible_rect(),
        );
    } else {
        (*service).mode_toast.hide();
        (*service).mode_toast.start_mode_timer();
    }
}

pub(super) unsafe fn toast_expired(owner: Raw) {
    let service = owner as *mut TextService;
    ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::Dictionary;
    use crate::tsf::ffi;
    use std::sync::Arc;

    #[test]
    fn first_candidates_stay_closed_when_the_host_has_ended_the_composition() {
        let dictionary = Dictionary::parse([("fixture", "---\n...\n日\ta\n")]).unwrap();
        let mut snapshot = crate::engine::Session::new(Arc::new(dictionary));
        snapshot.handle(crate::engine::Key::ToggleMode);
        snapshot.handle(crate::engine::Key::Letter('a'));
        assert!(snapshot.is_composing() && snapshot.ui_count() != 0);

        unsafe {
            let mut raw = ptr::null_mut();
            let hr = super::super::create(&ffi::IID_IUnknown, &mut raw);
            let owner = super::super::ComPtr::from_out(hr, raw).unwrap();
            let service = raw.cast::<TextService>();
            (*service).candidate_ui.attach(
                raw,
                super::super::UiCallbacks {
                    owner: raw,
                    set_selection: ui_set_selection,
                    finalize: ui_finalize,
                    abort: ui_abort,
                    show: ui_show,
                },
                false,
            );
            // 宿主可在原編輯回呼返回前同步結束組字。
            begin_candidates(service, owner.as_raw(), &snapshot);
            let ui = ptr::addr_of_mut!((*service).candidate_ui);
            let announced = !CandidateUi::context(ui).is_null();
            CandidateUi::end(ui);
            assert!(!announced);
        }
    }
}
