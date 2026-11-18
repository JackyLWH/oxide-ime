//! 監聽目前 UI 執行緒的滑鼠訊息，以處理組字及 F4 選單的外部點擊。
use std::{cell::Cell, ptr};

use super::{cancel_pending, TextService};
use crate::tsf::ffi::Raw;
use crate::win32::GetCurrentThreadId;

#[repr(C)]
struct HookMessage {
    window: Raw,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    point_x: i32,
    point_y: i32,
    private: u32,
}

thread_local! {
    static MOUSE_HOOK_OWNER: Cell<*mut TextService> = const { Cell::new(ptr::null_mut()) };
}

#[link(name = "user32")]
extern "system" {
    fn SetWindowsHookExW(
        kind: i32,
        callback: Option<unsafe extern "system" fn(i32, usize, isize) -> isize>,
        module: Raw,
        thread: u32,
    ) -> Raw;
    fn UnhookWindowsHookEx(hook: Raw) -> i32;
    fn CallNextHookEx(hook: Raw, code: i32, wparam: usize, lparam: isize) -> isize;
}

pub(super) unsafe fn install_mouse_hook(service: *mut TextService) {
    if !(*service).mouse_hook.is_null() {
        return;
    }
    MOUSE_HOOK_OWNER.with(|owner| {
        let previous = owner.get();
        if !previous.is_null() && previous != service {
            remove_mouse_hook(previous);
        }
        // 只監看目前 UI 執行緒，組字或 F4 選單結束時立即移除。
        let hook = SetWindowsHookExW(
            3,
            Some(mouse_message_hook),
            ptr::null_mut(),
            GetCurrentThreadId(),
        );
        if !hook.is_null() {
            (*service).mouse_hook = hook;
            owner.set(service);
        }
    });
}

pub(super) unsafe fn remove_mouse_hook(service: *mut TextService) {
    let hook = std::mem::replace(&mut (*service).mouse_hook, ptr::null_mut());
    if !hook.is_null() {
        MOUSE_HOOK_OWNER.with(|owner| {
            if owner.get() == service {
                owner.set(ptr::null_mut());
            }
        });
        UnhookWindowsHookEx(hook);
    }
}

unsafe extern "system" fn mouse_message_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == 0 && wparam == 1 && lparam != 0 {
        let message = &*(lparam as *const HookMessage);
        if matches!(
            message.message,
            0x0201
                | 0x0203
                | 0x0204
                | 0x0206
                | 0x0207
                | 0x0209
                | 0x020b
                | 0x020d
                | 0x00a1
                | 0x00a3
                | 0x00a4
                | 0x00a6
                | 0x00a7
                | 0x00a9
                | 0x00ab
                | 0x00ad
        ) {
            MOUSE_HOOK_OWNER.with(|owner| {
                let service = owner.get();
                if !service.is_null() && !(*service).window.owns_window(message.window) {
                    cancel_pending(service, true);
                }
            });
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}
