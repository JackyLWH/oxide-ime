//! 在 Rust 離開 COM／Win32 的非 unwind ABI 前接住 panic。
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::diagnostics::{self, Level};

#[cfg(panic = "abort")]
compile_error!("Oxide IME TSF DLL 需要 panic=unwind。");

pub(super) fn catch<T>(f: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(value) => Some(value),
        Err(payload) => {
            // 一般 payload 正常釋放。即使自訂解構函式再 panic，也要停喺邊界。
            if let Err(secondary) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(secondary);
            }
            None
        }
    }
}

pub(super) fn record(entry: &'static str) {
    // 只記錄固定入口名。日誌失敗也不能逃出原回呼。
    let _ = catch(|| diagnostics::event(Level::Error, "tsf_panic", entry, &[]));
}

pub(super) fn run<T: Copy>(entry: &'static str, fallback: T, f: impl FnOnce() -> T) -> T {
    catch(f).unwrap_or_else(|| {
        record(entry);
        fallback
    })
}
