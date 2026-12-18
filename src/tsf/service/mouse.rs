//! 組字只監聽宿主執行緒。F4 原生選單開啟時也接收桌面上的外部點擊。
use std::sync::atomic::Ordering;
use std::{cell::Cell, ptr};

use super::{
    input::{cancel_from_click, DISMISS_MENU},
    TextService,
};
use crate::tsf::ffi::Raw;
use crate::tsf::MODULE;
use crate::win32::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, WindowFromPhysicalPoint, HC_ACTION,
    MSG, MSLLHOOKSTRUCT, PM_REMOVE, WH_GETMESSAGE, WH_MOUSE_LL, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCMBUTTONDBLCLK,
    WM_NCMBUTTONDOWN, WM_NCRBUTTONDBLCLK, WM_NCRBUTTONDOWN, WM_NCXBUTTONDBLCLK, WM_NCXBUTTONDOWN,
    WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_XBUTTONDBLCLK, WM_XBUTTONDOWN,
};

thread_local! {
    static MOUSE_HOOK_OWNER: Cell<*mut TextService> = const { Cell::new(ptr::null_mut()) };
}

// SAFETY: 掛鈎擁有者必須活到解除掛鈎，執行緒本地狀態只記錄本服務。
pub(super) unsafe fn install_mouse_hook(service: *mut TextService, menu: bool) {
    MOUSE_HOOK_OWNER.with(|owner| {
        let previous = owner.get();
        if !previous.is_null() && previous != service {
            remove_mouse_hook(previous);
        }
        if (*service).mouse_hook.is_null() {
            (*service).mouse_hook = SetWindowsHookExW(
                WH_GETMESSAGE,
                Some(mouse_message_hook),
                ptr::null_mut(),
                GetCurrentThreadId(),
            );
        }
        if menu && (*service).menu_mouse_hook.is_null() {
            // WH_MOUSE_LL 在本執行緒回呼，不會將 DLL 注入其他視窗的程序。
            (*service).menu_mouse_hook = SetWindowsHookExW(
                WH_MOUSE_LL,
                Some(desktop_mouse_hook),
                MODULE.load(Ordering::Relaxed),
                0,
            );
        } else if !menu {
            unhook(&mut (*service).menu_mouse_hook);
        }
        if !(*service).mouse_hook.is_null() || !(*service).menu_mouse_hook.is_null() {
            owner.set(service);
        }
    });
}

// SAFETY: 只解除原服務所持有嘅掛鈎，釋放服務前清除本地指標。
pub(super) unsafe fn remove_mouse_hook(service: *mut TextService) {
    let _ = MOUSE_HOOK_OWNER.try_with(|owner| {
        if owner.get() == service {
            owner.set(ptr::null_mut());
        }
    });
    unhook(&mut (*service).mouse_hook);
    unhook(&mut (*service).menu_mouse_hook);
}

// SAFETY: 只處理 SetWindowsHookExW 取得嘅掛鈎，取出後先解除以防重入。
unsafe fn unhook(handle: &mut Raw) {
    let hook = std::mem::replace(handle, ptr::null_mut());
    if !hook.is_null() {
        UnhookWindowsHookEx(hook);
    }
}

// SAFETY: 只喺 HC_ACTION 且非空時按低階滑鼠掛鈎 ABI 讀取 MSLLHOOKSTRUCT。
unsafe extern "system" fn desktop_mouse_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == HC_ACTION as i32
        && lparam != 0
        && matches!(
            wparam as u32,
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
        )
    {
        let service = MOUSE_HOOK_OWNER
            .try_with(Cell::get)
            .unwrap_or(ptr::null_mut());
        super::guard_callback(service.cast(), "desktop_mouse_hook", || {
            if service.is_null() || (*service).menu_mouse_hook.is_null() {
                return;
            }
            // 只排入關閉訊息，讓原點擊照常送達。
            let window = WindowFromPhysicalPoint((*(lparam as *const MSLLHOOKSTRUCT)).pt);
            if !(*service).window.owns_window(window) {
                (*service)
                    .window
                    .post_event(DISMISS_MENU, (*service).menu_mouse_hook as isize);
            }
        });
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}

// SAFETY: 掛鈎訊息只喺系統回呼期間有效，先核對事件種類同本地服務指標。
unsafe extern "system" fn mouse_message_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    if code == HC_ACTION as i32 && wparam == PM_REMOVE as usize && lparam != 0 {
        let message = &*(lparam as *const MSG);
        if matches!(
            message.message,
            WM_LBUTTONDOWN
                | WM_LBUTTONDBLCLK
                | WM_RBUTTONDOWN
                | WM_RBUTTONDBLCLK
                | WM_MBUTTONDOWN
                | WM_MBUTTONDBLCLK
                | WM_XBUTTONDOWN
                | WM_XBUTTONDBLCLK
                | WM_NCLBUTTONDOWN
                | WM_NCLBUTTONDBLCLK
                | WM_NCRBUTTONDOWN
                | WM_NCRBUTTONDBLCLK
                | WM_NCMBUTTONDOWN
                | WM_NCMBUTTONDBLCLK
                | WM_NCXBUTTONDOWN
                | WM_NCXBUTTONDBLCLK
        ) {
            let service = MOUSE_HOOK_OWNER
                .try_with(Cell::get)
                .unwrap_or(ptr::null_mut());
            super::guard_callback(service.cast(), "mouse_message_hook", || {
                if !service.is_null() && !(*service).window.owns_window(message.hwnd) {
                    cancel_from_click(service);
                }
            });
        }
    }
    CallNextHookEx(ptr::null_mut(), code, wparam, lparam)
}
