//! 對應 TSF 的宿主繪製介面、原生視窗及滑鼠選字。
use std::ptr;

use super::super::{
    ffi::{ComPtr, Raw, Rect},
    ui_element::{CandidateUi, ToastUi},
};
use super::{
    edit,
    focus::FocusStamp,
    input::{perform_key, perform_ui_selection},
    TextService,
};
use crate::engine::{Edit, Key};

// SAFETY: 服務及繪圖模型由同一 UI 執行緒持有，顯示期間須容許視窗訊息重入。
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

// SAFETY: context 須與組字相同，交畀 TSF 嘅候選介面須維持獨立引用。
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

// SAFETY: 服務存活至 UI 更新完成，跨宿主回呼使用候選快照，唔借用 session。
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
    let show = CandidateUi::update(candidate_ui, snapshot, context);
    if show {
        super::layout::watch(service, context);
        if !super::layout::await_initial_layout(service, anchor) {
            render_window(service, anchor);
        }
    } else {
        super::layout::stop(service);
        (*service).window.hide();
    }
}

// SAFETY: 顯示及計時器回呼期間保留 owner，通知介面解除後先釋放服務。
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

// SAFETY: owner 來自仍連接嘅語言列，須喺所屬 TSF 執行緒操作。
pub(super) unsafe fn mode_icon_clicked(owner: Raw) {
    let service = owner as *mut TextService;
    let context = super::focus::current_context(service);
    let context = context.as_ref().map_or(ptr::null_mut(), ComPtr::as_raw);
    if super::scope::bypass(service, context) {
        return;
    }
    let _ = perform_key(service, context, Key::ToggleMode);
}

// SAFETY: owner 來自已綁定嘅候選窗，點擊期間服務受回呼守衛保護。
pub(super) unsafe fn candidate_clicked(owner: Raw, index: usize) {
    let service = owner as *mut TextService;
    if (*service).deferred.is_none() && (*service).window.visible_rect().is_some() {
        let context = current_context(service);
        if !super::scope::bypass(service, context) {
            let _ = perform_key(service, context, Key::Select(index));
        }
    }
}

// SAFETY: 當前服務同管理器仍有效，返回文件頂層時須維持相應引用。
unsafe fn current_context(service: *mut TextService) -> Raw {
    let context = (*service).composition.context();
    if context.is_null() {
        CandidateUi::context(ptr::addr_of!((*service).candidate_ui))
    } else {
        context
    }
}

// SAFETY: 由候選介面傳回存活嘅 owner，按當前快照核對索引。
pub(super) unsafe fn ui_set_selection(owner: Raw, index: usize) -> bool {
    let service = owner as *mut TextService;
    let context = current_context(service);
    !super::scope::bypass(service, context) && perform_ui_selection(service, context, index)
}

// SAFETY: 結束選字前 owner 同候選文件仍有效，可能同步觸發編輯回呼。
pub(super) unsafe fn ui_finalize(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    if (*service).deferred.is_some() {
        return false;
    }
    let Some(session) = (*service).session.as_ref() else {
        return false;
    };
    let Some(index) = session.ui_selection() else {
        return false;
    };
    let context = current_context(service);
    !context.is_null()
        && !super::scope::bypass(service, context)
        && perform_key(service, context, Key::FinalizeCandidate(index)).ui_accepted()
}

// SAFETY: 介面仍連接目標服務，只可喺原執行緒取消對應組字。
pub(super) unsafe fn ui_abort(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    if (*service).deferred.is_some() {
        return false;
    }
    let context = current_context(service);
    !context.is_null()
        && !super::scope::bypass(service, context)
        && perform_key(service, context, Key::Escape).ui_accepted()
}

// SAFETY: owner 由 UIElement 連接嘅服務保活，跨取座標回呼持有文件引用。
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
        super::layout::watch(service, context.as_raw());
        if !super::layout::await_initial_layout(service, anchor) {
            if let Some(anchor) = anchor {
                (*service).window.relocate(anchor);
            }
            render_window(service, None);
        }
    } else {
        super::layout::stop(service);
        (*service).window.hide();
    }
}

// SAFETY: owner 喺提示介面連接期間有效，只由原視窗執行緒顯示。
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

// SAFETY: 計時器傳入服務嘅綁定地址，解除視窗回呼前服務必須存活。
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

        // SAFETY: 測試服務由 ComPtr 保持有效，回呼解除前唔釋放擁有者。
        unsafe {
            let mut raw = ptr::null_mut();
            let hr = super::super::create(&ffi::IID_IUnknown, &mut raw);
            let owner = ComPtr::from_out(hr, raw).unwrap();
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
