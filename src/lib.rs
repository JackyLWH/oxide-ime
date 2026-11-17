//! Windows TSF 原型。

#[cfg(not(all(windows, any(target_arch = "x86_64", target_arch = "x86"))))]
compile_error!("此原型只支援 x64 或 x86 Windows。");

mod broker;
mod candidate_window;
mod com;
mod commands;
mod composition;
mod dictionary;
mod dictionary_store;
mod display_attribute;
mod engine;
mod ffi;
mod font;
mod homophone;
mod language_bar;
mod project_files;
mod punctuation;
mod registration;
mod service;
mod simplify;
mod toast_element;
mod ui_element;

#[cfg(test)]
mod tests;

#[doc(hidden)]
pub fn run_dictionary_broker() -> Result<(), String> {
    broker::serve()
}

#[doc(hidden)]
pub fn check_dictionary_broker() -> Result<(), String> {
    broker::check()
}

#[doc(hidden)]
#[cfg(feature = "integration-fixtures")]
pub fn set_test_sandbox_permission(sid: &str, enabled: bool) -> Result<(), String> {
    broker::set_test_permission(sid, enabled)
}

#[cfg(feature = "integration-fixtures")]
#[no_mangle]
pub extern "system" fn RustImeSyntheticClipboardFixture() -> i32 {
    1
}

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicPtr, Ordering};

use ffi::{Guid, HResult, CLASS_E_CLASSNOTAVAILABLE, S_FALSE, S_OK};

pub(crate) static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
pub(crate) static OBJECTS: AtomicIsize = AtomicIsize::new(0);

pub(crate) const CLSID: Guid = Guid::new(
    0x4bd0700e,
    0x5dd1,
    0x4310,
    [0xa9, 0xd2, 0xf3, 0xd5, 0x79, 0xd5, 0x47, 0x30],
);
pub(crate) const PROFILE: Guid = Guid::new(
    0x21a75529,
    0x20a1,
    0x4cf2,
    [0xb7, 0xd8, 0x1b, 0xb9, 0x42, 0x67, 0xe1, 0xc9],
);
pub(crate) const LANGUAGE: u16 = 0x0404; // 中文（繁體，台灣）

#[no_mangle]
pub extern "system" fn DllMain(module: *mut c_void, reason: u32, _reserved: *mut c_void) -> i32 {
    if reason == 1 {
        MODULE.store(module, Ordering::Relaxed);
    }
    1
}

#[no_mangle]
/// 提供 Windows COM 載入文字服務所需的類別工廠。
///
/// # Safety
/// 非空輸入指標必須指向有效的 GUID；`out` 必須可寫入一個 COM 指標。
pub unsafe extern "system" fn DllGetClassObject(
    clsid: *const Guid,
    iid: *const Guid,
    out: *mut *mut c_void,
) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = std::ptr::null_mut();
    if clsid.is_null() || iid.is_null() {
        return ffi::E_POINTER;
    }
    if *clsid != CLSID {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    com::create_factory(iid, out)
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HResult {
    if OBJECTS.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HResult {
    unsafe { registration::register() }
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HResult {
    unsafe { registration::unregister() }
}

#[no_mangle]
/// 更新已註冊文字服務的系統匣、UIElement、沉浸式或顯示屬性類別。
///
/// # Safety
/// `command` 為空指標或指向有效的 NUL 結尾 UTF-16 字串。
pub unsafe extern "system" fn DllInstall(install: i32, command: *const u16) -> HResult {
    unsafe {
        let mut length = 0usize;
        if !command.is_null() {
            while length < 32 && *command.add(length) != 0 {
                length += 1;
            }
            if length == 32 {
                return 0x80070057u32 as i32;
            }
        }
        let argument = if command.is_null() {
            String::new()
        } else {
            String::from_utf16_lossy(std::slice::from_raw_parts(command, length))
        };
        let category = if argument.is_empty() || argument.eq_ignore_ascii_case("tray") {
            &ffi::GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT
        } else if argument.eq_ignore_ascii_case("uielement") {
            &ffi::GUID_TFCAT_TIPCAP_UIELEMENTENABLED
        } else if argument.eq_ignore_ascii_case("immersive") {
            &ffi::GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT
        } else if argument.eq_ignore_ascii_case("displayattribute") {
            &ffi::GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER
        } else {
            return 0x80070057u32 as i32;
        };
        registration::install_capability(install != 0, category)
    }
}
