//! 取消發生 panic 的輸入交易，並保留已交予宿主的文字。
use std::ptr;

use super::super::{composition, ffi::ComPtr, ffi::Raw, panic_boundary};
use super::{edit, input, TextService};
use crate::diagnostics;

#[derive(Default)]
pub(super) struct CallbackState {
    depth: usize,
    generation: u32,
    pub(super) blocked: bool,
    pub(super) finalizing: bool,
    // OnTestKeyDown 出錯後，忽略對應嘅 OnKeyDown，避免同一鍵重新開始組字。
    pub(super) failed_probe: Option<(Raw, usize, isize)>,
}

#[derive(Clone, Copy)]
pub(super) struct WriteLock {
    pub context: Raw,
    pub cookie: u32,
}

/// owner 為 Rust TextService（或空指標），由同一 TSF apartment 呼叫。
// SAFETY: 非空 owner 必須指向尚未釋放嘅 TextService，執行 action 前保留引用。
pub(in crate::tsf) unsafe fn guard_callback<T: Copy>(
    owner: Raw,
    entry: &'static str,
    action: impl FnOnce() -> T,
) -> Option<T> {
    guard(owner, entry, None, action)
}

// SAFETY: owner 必須仍有效，寫鎖只可喺對應編輯回呼內使用，最外層守衛負責清理。
pub(super) unsafe fn guard<T: Copy>(
    owner: Raw,
    entry: &'static str,
    lock: Option<WriteLock>,
    action: impl FnOnce() -> T,
) -> Option<T> {
    let service = owner.cast::<TextService>();
    if service.is_null() || (*service).callbacks.finalizing {
        return panic_boundary::run(entry, None, || Some(action()));
    }
    // UIElement、視窗及 hook 只持有非擁有者指標；回呼中 TSF 可同步停用服務。
    let _keep = ComPtr::retain(owner);
    let state = ptr::addr_of_mut!((*service).callbacks);
    let depth = (*state).depth;
    (*state).depth = depth.saturating_add(1);
    // SetText 可以重入 GetString 等其他 COM 入口。內層已攔截 panic 時，
    // 外層仍須認得同一筆操作已中止，唔可再安排行為或還原舊候選。
    let generation = (*state).generation;
    let result = panic_boundary::catch(action);
    if result.is_none() {
        (*state).generation = (*state).generation.wrapping_add(1);
        (*state).blocked = true;
        (*service).focus_epoch = (*service).focus_epoch.wrapping_add(1);
        panic_boundary::record(entry);
    }
    let failed = (*state).generation != generation;
    if failed {
        if let Some(lock) = lock {
            // 在 TSF 回收寫鎖前取消，在同一文件範圍內檢查並清除暫存文字。
            panic_boundary::run("cancel_with_write_lock", (), || {
                cancel_locked(service, lock)
            });
        }
        if depth == 0 {
            // 等最外層回呼嘅 Rust 借用釋放，先清理引擎、待處理按鍵及視窗。
            panic_boundary::run("reset_input", (), || input::reset_after_panic(service));
            panic_boundary::run("cancel_without_write_lock", (), || {
                cancel_outside_lock(service)
            });
            (*state).blocked = false;
        }
    }
    (*state).depth = depth;
    if failed {
        None
    } else {
        result
    }
}

// SAFETY: 只使用當前 context 有效嘅寫入 cookie，失敗組字仍由服務持有。
unsafe fn cancel_locked(service: *mut TextService, lock: WriteLock) {
    let state = ptr::addr_of_mut!((*service).composition);
    if let Some(target) = (*state).begin_panic_cancellation(Some(lock.context)) {
        if let Err(hr) = composition::cancel_external(state, target.object.as_raw(), lock.cookie) {
            diagnostics::result("tsf_panic", "cancel_composition", hr);
        }
    }
}

// SAFETY: 服務仍由回呼守衛保活，取消前先移出組字狀態，唔沿用已失效嘅鎖。
unsafe fn cancel_outside_lock(service: *mut TextService) {
    if let Some(target) = (*service).composition.begin_panic_cancellation(None) {
        // 只排程取消操作。舊按鍵同提交工作階段已經失效。
        edit::cancel_external(service, target);
    }
}
