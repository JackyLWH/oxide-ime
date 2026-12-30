//! TSF 按鍵回呼、宿主編輯判斷及 Shift 放開時序。
use std::ptr;
use std::time::Instant;

use super::{modifiers, shift_key, translate_key, KeyMessage, ShiftTap, SHIFT_TAP_WAIT};
use crate::engine::Key;
use crate::tsf::ffi::{self, ComPtr, Guid, HResult, Raw};
use crate::tsf::ui_element::CandidateUi;

use super::super::{
    focus::{is_current_context, same_object, FocusStamp},
    guard_callback,
    input::{
        before_host_edit, clear_candidate_context, edits_host_text, effective_session,
        host_edit_waits, perform_key, synchronize_modes,
    },
    key_owner, npp_trace, scope, TextService,
};

pub(in crate::tsf::service) const PROXY_BACKSPACE: usize = 9;

// SAFETY: 事件由持有服務嘅視窗執行緒派送，組字結束會連同 LayoutWatch 清空。
pub(in crate::tsf::service) unsafe fn proxy_backspace(service: *mut TextService, token: isize) {
    let Some(watch) = (*service).layout.as_mut() else {
        return;
    };
    let Some(&(id, focus)) = watch.backspaces.front() else {
        return;
    };
    if token != id {
        return;
    }
    watch.backspaces.pop_front();
    let context = watch.context.clone();
    let raw = context.as_raw();
    if focus.is_current(service, raw)
        && (*service).composition.context() == raw
        && !scope::bypass(service, raw)
        && effective_session(service, raw).is_some_and(|s| s.is_composing() && !s.menu_open)
    {
        perform_key(service, raw, Key::Backspace);
    }
}

// SAFETY: 只排程已由引擎接受嘅退格，試探期間唔進入可寫編輯工作階段。
unsafe fn queue_proxy_backspace(service: *mut TextService, context: Raw) {
    use std::sync::atomic::{AtomicIsize, Ordering};
    static NEXT: AtomicIsize = AtomicIsize::new(1);
    if crate::tsf::candidate_window::placement::detached_root().is_none()
        || (*service).composition.context() != context
    {
        return;
    }
    let focus = FocusStamp::capture(service);
    let Some(watch) = (*service).layout.as_mut() else {
        return;
    };
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    if watch.backspaces.len() < 64 && (*service).window.post_event(PROXY_BACKSPACE, id) {
        watch.backspaces.push_back((id, focus));
    }
}

pub(in crate::tsf::service) const FINISH_SHIFT_TAP: usize = 7;

pub(in crate::tsf::service) struct DeferredShiftTap {
    context: ComPtr,
    focus: FocusStamp,
    ready_at: Instant,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyCallback {
    ProbeDown,
    Down,
    ProbeUp,
    Up,
}

// SAFETY: this 屬於服務嘅按鍵介面，非空 eaten 可寫，context 只喺按鍵回呼期間借用。
unsafe fn guarded_key(
    this: Raw,
    context: Raw,
    key: usize,
    flags: isize,
    eaten: *mut i32,
    kind: KeyCallback,
    action: impl FnOnce(*mut TextService) -> HResult,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    *eaten = 0;
    let service = key_owner(this);
    let message = (context, key, flags);
    let failed = (*service).callbacks.failed_probe.take();
    if kind == KeyCallback::Down && failed == Some(message) {
        *eaten = 1;
        return ffi::S_OK;
    }
    let entry = match kind {
        KeyCallback::ProbeDown => "OnTestKeyDown",
        KeyCallback::Down => "OnKeyDown",
        KeyCallback::ProbeUp => "OnTestKeyUp",
        KeyCallback::Up => "OnKeyUp",
    };
    guard_callback(service.cast(), entry, || action(service)).unwrap_or_else(|| {
        if kind == KeyCallback::ProbeDown {
            (*service).callbacks.failed_probe = Some(message);
        }
        // 提交可能已完成。消耗出錯嘅 keydown，避免宿主再插入一次。
        *eaten = i32::from(matches!(kind, KeyCallback::ProbeDown | KeyCallback::Down));
        ffi::S_OK
    })
}

// SAFETY: TSF 按鍵回呼嘅介面同 context 喺呼叫期間有效，非空 eaten 可寫入一個 BOOL。
pub(in crate::tsf::service) unsafe extern "system" fn on_test_key_down(
    this: Raw,
    context: Raw,
    key: usize,
    flags: isize,
    eaten: *mut i32,
) -> HResult {
    guarded_key(
        this,
        context,
        key,
        flags,
        eaten,
        KeyCallback::ProbeDown,
        |service| {
            #[cfg(feature = "integration-fixtures")]
            crate::tsf::panic_fixture::inject(crate::tsf::panic_fixture::Point::TestKeyDown);
            let message = KeyMessage::capture(key, flags);
            if scope::bypass(service, context) {
                return ffi::S_OK;
            }
            let probe = npp_trace::Probe::begin(service, message);
            let (handled, decision) = match observe_key_down(service, context, message) {
                Ok(action) => {
                    if matches!(action, Key::Backspace) {
                        queue_proxy_backspace(service, context);
                    }
                    (true, KeyDecision::EngineAction)
                }
                Err(_) if host_edit_waits(service, context, key) => {
                    (true, KeyDecision::FinishHostEdit)
                }
                Err(reason) => (false, reason),
            };
            if !handled && edits_host_text(key) {
                // 失鎖期間可能只截住長按的第一個 keydown，解鎖後交還原生 keyup。
                (*service).eaten_keys[key] = false;
            }
            if !handled {
                before_native_key(service, key, decision);
            }
            *eaten = i32::from(handled);
            if let Some(probe) = probe {
                probe.finish(service, "npp_test_key_down", handled, decision);
            }
            ffi::S_OK
        },
    )
}

// SAFETY: TSF 按鍵回呼嘅介面同 context 喺呼叫期間有效，非空 eaten 可寫入一個 BOOL。
pub(in crate::tsf::service) unsafe extern "system" fn on_test_key_up(
    this: Raw,
    context: Raw,
    key: usize,
    flags: isize,
    eaten: *mut i32,
) -> HResult {
    guarded_key(
        this,
        context,
        key,
        flags,
        eaten,
        KeyCallback::ProbeUp,
        |service| {
            let message = KeyMessage::capture(key, flags);
            if scope::bypass(service, context) {
                return ffi::S_OK;
            }
            resolve_shift_before(service, context, message, false);
            *eaten = if shift_key(key) {
                i32::from(observe_shift_up(service, context, message, true))
            } else {
                (key < 256 && (*service).eaten_keys[key]) as i32
            };
            ffi::S_OK
        },
    )
}

// SAFETY: TSF 按鍵回呼嘅介面同 context 喺呼叫期間有效，非空 eaten 可寫入一個 BOOL。
pub(in crate::tsf::service) unsafe extern "system" fn on_key_down(
    this: Raw,
    context: Raw,
    key: usize,
    flags: isize,
    eaten: *mut i32,
) -> HResult {
    guarded_key(
        this,
        context,
        key,
        flags,
        eaten,
        KeyCallback::Down,
        |service| {
            let message = KeyMessage::capture(key, flags);
            if scope::bypass(service, context) {
                return ffi::S_OK;
            }
            if key == 8 {
                if let Some(watch) = (*service).layout.as_mut() {
                    if watch.context.as_raw() == context {
                        watch.backspaces.pop_back();
                    }
                }
            }
            // 有些 TSF 宿主直接呼叫 OnKeyDown／OnKeyUp，不會先試探按鍵。
            let probe = npp_trace::Probe::begin(service, message);
            let (handled, decision) = deliver_key_down(service, context, message);
            if !handled {
                before_native_key(service, key, decision);
            }
            if key < 256 {
                (*service).eaten_keys[key] = handled;
            }
            *eaten = i32::from(handled);
            if let Some(probe) = probe {
                probe.finish(service, "npp_key_down", handled, decision);
            }
            ffi::S_OK
        },
    )
}

// SAFETY: TSF 按鍵回呼嘅介面同 context 喺呼叫期間有效，非空 eaten 可寫入一個 BOOL。
pub(in crate::tsf::service) unsafe extern "system" fn on_key_up(
    this: Raw,
    context: Raw,
    key: usize,
    flags: isize,
    eaten: *mut i32,
) -> HResult {
    guarded_key(
        this,
        context,
        key,
        flags,
        eaten,
        KeyCallback::Up,
        |service| {
            let message = KeyMessage::capture(key, flags);
            if scope::bypass(service, context) {
                return ffi::S_OK;
            }
            resolve_shift_before(service, context, message, false);
            if shift_key(key) {
                observe_shift_up(service, context, message, false);
                // Shift down 已交給應用程式，release 也必須交還，避免黏鍵。
            } else if key < 256 && (*service).eaten_keys[key] {
                (*service).eaten_keys[key] = false;
                *eaten = 1;
            }
            ffi::S_OK
        },
    )
}

// SAFETY: TSF 按鍵回呼嘅介面同 context 喺呼叫期間有效，非空 eaten 可寫入一個 BOOL。
pub(in crate::tsf::service) unsafe extern "system" fn on_preserved_key(
    _this: Raw,
    _context: Raw,
    _guid: *const Guid,
    eaten: *mut i32,
) -> HResult {
    crate::tsf::panic_boundary::run("dispatch.on_preserved_key", ffi::E_FAIL, || {
        if eaten.is_null() {
            return ffi::E_POINTER;
        }
        *eaten = 0;
        ffi::S_OK
    })
}

#[derive(Clone, Copy)]
#[repr(i64)]
pub(in crate::tsf::service) enum KeyDecision {
    EngineAction = 0,
    Dispatching = 1,
    NoContext = 2,
    UnfocusedContext = 3,
    Shift = 4,
    NoSession = 5,
    Unmapped = 6,
    EngineDeclined = 7,
    FinishHostEdit = 8,
}

// SAFETY: 原生按鍵交還前服務仍由按鍵守衛持有，取消組字時允許重入。
unsafe fn before_native_key(service: *mut TextService, key: usize, decision: KeyDecision) {
    if matches!(
        decision,
        KeyDecision::EngineAction
            | KeyDecision::EngineDeclined
            | KeyDecision::Unmapped
            | KeyDecision::FinishHostEdit
    ) && !matches!(key, 0x11 | 0x12 | 0x5b | 0x5c | 0xa2..=0xa5)
    {
        // 原生移動、刪除及貼上可改變文字位置。候選瀏覽及單獨修飾鍵不算。
        clear_candidate_context(service);
    }
}

// SAFETY: 服務喺按鍵回呼期間有效，唔可跨 TSF 查詢持有 session 可變借用。
unsafe fn observe_key_down(
    service: *mut TextService,
    context: Raw,
    message: KeyMessage,
) -> Result<Key, KeyDecision> {
    if (*service).dispatching {
        return Err(KeyDecision::Dispatching);
    }
    if context.is_null() {
        return Err(KeyDecision::NoContext);
    }
    let mods = modifiers();
    resolve_shift_before(service, context, message, true);
    if !is_current_context(service, context) {
        return Err(KeyDecision::UnfocusedContext);
    }
    let key = message.key;
    if shift_key(key) {
        (*service).shift_tap.press(message, mods);
        return Err(KeyDecision::Shift);
    }
    (*service).shift_tap.cancel_tap();
    // 多數宿主先試探再執行同一按鍵，兩個回呼共用剛取得的模式。
    if (*service)
        .next_mode_check
        .is_none_or(|next| Instant::now() >= next)
    {
        synchronize_modes(service);
    }
    let session = effective_session(service, context).ok_or(KeyDecision::NoSession)?;
    let action = if key == 0x73
        && mods.plain()
        && (session.menu_open || (!session.ascii_mode && session.is_composing()))
    {
        Key::Menu
    } else {
        translate_key(
            key,
            mods,
            session.is_composing(),
            session.menu_open,
            session.stroke_input(),
            message.is_keypad_navigation(),
            message.is_keypad_enter(),
        )
        .ok_or(KeyDecision::Unmapped)?
    };
    let action = match action {
        Key::Select(row) => {
            CandidateUi::index_for_host_row(ptr::addr_of!((*service).candidate_ui), session, row)
                .map_or(action, |choice| {
                    choice.map_or(Key::Block, Key::SelectCandidate)
                })
        }
        Key::MoveCaret(_) if !session.can_move_caret() => Key::Block,
        _ => action,
    };
    session
        .accepts(action)
        .then_some(action)
        .ok_or(KeyDecision::EngineDeclined)
}

// SAFETY: 按鍵同 context 來自當前 TSF 回呼，延期前須取得獨立引用。
unsafe fn deliver_key_down(
    service: *mut TextService,
    context: Raw,
    message: KeyMessage,
) -> (bool, KeyDecision) {
    match observe_key_down(service, context, message) {
        Ok(action) => (
            perform_key(service, context, action).eaten(),
            KeyDecision::EngineAction,
        ),
        Err(_) if host_edit_waits(service, context, message.key) => (
            before_host_edit(service, context),
            KeyDecision::FinishHostEdit,
        ),
        Err(reason) => (false, reason),
    }
}

// SAFETY: 服務喺放鍵回呼期間有效，延期判斷須持有原文件引用。
unsafe fn observe_shift_up(
    service: *mut TextService,
    context: Raw,
    message: KeyMessage,
    test: bool,
) -> bool {
    let mods = modifiers();
    if !context.is_null() {
        if let Some(toggle) = (*service).shift_tap.defer_release(message, mods) {
            if toggle && (*service).deferred_shift.is_none() {
                (*service).deferred_shift = Some(DeferredShiftTap {
                    focus: FocusStamp::capture(service),
                    context: ComPtr::retain(context),
                    ready_at: Instant::now() + SHIFT_TAP_WAIT,
                });
                // 先讓佇列中的鍵盤訊息到達。無法建立計時器時由下一鍵判斷。
                (*service)
                    .window
                    .start_event_timer(FINISH_SHIFT_TAP, SHIFT_TAP_WAIT.as_millis() as u32);
            }
            return false;
        }
    }
    if test {
        return (*service).shift_tap.test_release(message, mods);
    }
    if (*service).shift_tap.release(message, mods) {
        let _ = perform_key(service, context, Key::ToggleMode);
    }
    false
}

// SAFETY: 由按鍵執行緒消費尚存嘅 Shift 狀態，焦點變更後唔可沿用舊文件。
unsafe fn resolve_shift_before(
    service: *mut TextService,
    context: Raw,
    message: KeyMessage,
    down: bool,
) {
    if let Some(toggle) = (*service).shift_tap.before_message(message, down) {
        finish_shift_tap(service, toggle, Some(context));
    }
}

// SAFETY: 計時器 owner 指向仍綁定視窗嘅服務，於原執行緒處理。
pub(in crate::tsf::service) unsafe fn shift_timer(service: *mut TextService) {
    let Some(tap) = (*service).deferred_shift.as_ref() else {
        (*service).window.cancel_event_timer(FINISH_SHIFT_TAP);
        return;
    };
    if (*service).dispatching || Instant::now() < tap.ready_at {
        return;
    }
    let toggle = (*service).shift_tap.finish_release(false).unwrap_or(false);
    finish_shift_tap(service, toggle, None);
}

// SAFETY: 服務及延期文件仍然有效，切換前核對下一個 context。
unsafe fn finish_shift_tap(service: *mut TextService, toggle: bool, next: Option<Raw>) {
    let Some(tap) = (*service).deferred_shift.take() else {
        return;
    };
    (*service).window.cancel_event_timer(FINISH_SHIFT_TAP);
    let context = tap.context.as_raw();
    if toggle
        && next.is_none_or(|next| same_object(next, context))
        && tap.focus.is_current(service, context)
        && (next.is_some() || !scope::bypass(service, context))
    {
        let _ = perform_key(service, context, Key::ToggleMode);
    }
}

// SAFETY: 清除計時器同延期狀態時服務視窗仍由原執行緒持有。
pub(in crate::tsf::service) unsafe fn reset_shift(service: *mut TextService) {
    (*service).callbacks.failed_probe = None;
    (*service).shift_tap = ShiftTap::default();
    finish_shift_tap(service, false, None);
}
