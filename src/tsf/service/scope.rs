//! 只在宿主明示密碼或 PIN 時放行按鍵，無法辨識時維持正常組字。
use std::{mem::size_of, ptr};

use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, SendMessageW, ES_PASSWORD, GWL_STYLE,
};

use super::super::ffi::{
    self, ComPtr, CompartmentMgrVtbl, CompartmentVtbl, ContextFullVtbl, Guid, HResult,
    PropertyVtbl, Raw, UnknownVtbl, Variant,
};
use super::focus::{is_current_context, FocusStamp};
use super::{edit, input::DispatchGuard, TextService};
use crate::win32::{GetCurrentThreadId, GetFocus};

const INPUT_SCOPE_PROPERTY: Guid = Guid::new(
    0x1713dd5a,
    0x68e7,
    0x4a5b,
    [0x9a, 0xf6, 0x59, 0x2a, 0x59, 0x5c, 0x77, 0x8d],
);
const IID_INPUT_SCOPE: Guid = Guid::new(
    0xfde1eaee,
    0x6924,
    0x4cdf,
    [0x91, 0xe7, 0xda, 0x38, 0xcf, 0xf5, 0x55, 0x9d],
);
const IID_COMPARTMENT_MGR: Guid = Guid::new(
    0x7dcf57ac,
    0x18ad,
    0x438b,
    [0x82, 0x4d, 0x97, 0x9b, 0xff, 0xb7, 0x4b, 0x7c],
);
const KEYBOARD_DISABLED: Guid = Guid::new(
    0x71a5b253,
    0x1951,
    0x466b,
    [0x9f, 0xbc, 0x9c, 0x88, 0x08, 0xfa, 0x84, 0xf2],
);
const VT_I4: u16 = 3;
const VT_UNKNOWN: u16 = 13;
const EM_GETPASSWORDCHAR: u32 = 0x00d2;

#[repr(C)]
// SAFETY: 對應 ITfInputScope 首個方法，輸出陣列同元素數量配對，使用完交還 COM。
struct InputScopeVtbl {
    base: UnknownVtbl,
    get_input_scopes: unsafe extern "system" fn(Raw, *mut *mut i32, *mut u32) -> HResult,
}

#[link(name = "oleaut32")]
extern "system" {
    fn VariantClear(value: *mut Variant) -> HResult;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: Raw);
}

// SAFETY: 透過有效 context 取得 compartment，檢查 VARIANT 類型先讀對應欄位。
unsafe fn keyboard_disabled(context: Raw) -> bool {
    let Ok(manager) = ComPtr::query(context, &IID_COMPARTMENT_MGR) else {
        return false;
    };
    let mut channel = ptr::null_mut();
    let hr = (ffi::vtable::<CompartmentMgrVtbl>(manager.as_raw()).get_compartment)(
        manager.as_raw(),
        &KEYBOARD_DISABLED,
        &mut channel,
    );
    let Ok(channel) = ComPtr::from_out(hr, channel) else {
        return false;
    };
    let mut value = Variant::EMPTY;
    let hr =
        (ffi::vtable::<CompartmentVtbl>(channel.as_raw()).get_value)(channel.as_raw(), &mut value);
    let disabled = hr == ffi::S_OK && value.kind == VT_I4 && value.data.long != 0;
    VariantClear(&mut value);
    disabled
}

// SAFETY: context 係由宿主保活嘅 ITfContext，成功後先接管屬性介面。
pub(super) unsafe fn property(context: Raw) -> Option<ComPtr> {
    let mut property = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_app_property)(
        context,
        &INPUT_SCOPE_PROPERTY,
        &mut property,
    );
    if matches!(hr, ffi::S_FALSE | ffi::E_NOTIMPL) {
        None
    } else {
        ComPtr::from_out(hr, property).ok()
    }
}

// SAFETY: 於有效讀鎖內查詢屬性，按 VARIANT 類型讀取，釋放輸入範圍陣列前完成檢查。
pub(super) unsafe fn read_property(context: Raw, cookie: u32, property: Raw) -> bool {
    // InputScope 屬於整個 TSF context。以文件起點取得屬性，無需讀取文字。
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_start)(context, cookie, &mut range);
    let Ok(range) = ComPtr::from_out(hr, range) else {
        return false;
    };
    let mut variant = Variant::EMPTY;
    let hr = (ffi::vtable::<PropertyVtbl>(property).get_value)(
        property,
        cookie,
        range.as_raw(),
        &mut variant,
    );
    let scope = if hr == ffi::S_OK && variant.kind == VT_UNKNOWN && !variant.data.unknown.is_null()
    {
        ComPtr::query(variant.data.unknown, &IID_INPUT_SCOPE).ok()
    } else {
        None
    };
    VariantClear(&mut variant);
    let Some(scope) = scope else {
        return false;
    };
    let mut values = ptr::null_mut();
    let mut count = 0;
    let hr = (ffi::vtable::<InputScopeVtbl>(scope.as_raw()).get_input_scopes)(
        scope.as_raw(),
        &mut values,
        &mut count,
    );
    let password =
        if hr < 0 || values.is_null() || count as usize > isize::MAX as usize / size_of::<i32>() {
            false
        } else {
            // SAFETY: GetInputScopes 成功，已檢查非空同切片長度，CoTaskMemFree 前讀完。
            let values = std::slice::from_raw_parts(values, count as usize);
            // Password、NumericPassword、NumericPin、AlphanumericPin、AlphanumericPinSet。
            // Chromium 密碼欄同時標示 IS_PRIVATE 及停用 TSF 鍵盤；
            // 任一標記單獨出現時不代表密碼欄。
            values.iter().any(|scope| matches!(scope, 31 | 63..=66))
                || (values.contains(&61) && keyboard_disabled(context))
        };
    CoTaskMemFree(values.cast());
    password
}

// SAFETY: 只查詢目前執行緒嘅原生編輯視窗，訊息唔傳遞借用指標。
unsafe fn native_password() -> bool {
    let window = GetFocus();
    if window.is_null() || GetWindowThreadProcessId(window, ptr::null_mut()) != GetCurrentThreadId()
    {
        return false;
    }
    let mut class = [0u16; 32];
    let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
    if len <= 0 {
        return false;
    }
    let class = String::from_utf16_lossy(&class[..len as usize]);
    [
        "Edit",
        "RichEdit20A",
        "RichEdit20W",
        "RichEdit50W",
        "RichEditD2DPT",
    ]
    .iter()
    .any(|name| class.eq_ignore_ascii_case(name))
        && ((GetWindowLongW(window, GWL_STYLE) as u32 & ES_PASSWORD as u32) != 0
            || SendMessageW(window, EM_GETPASSWORDCHAR, 0, 0) != 0)
}

// SAFETY: 由按鍵回呼持有服務及 context，跨屬性查詢須防止重入。
pub(super) unsafe fn bypass(service: *mut TextService, context: Raw) -> bool {
    if (*service).dispatching || (*service).client_id == 0 {
        return true;
    }
    if !context.is_null() && !is_current_context(service, context) {
        return true;
    }
    let focus = FocusStamp::capture(service);
    let _dispatch = DispatchGuard::enter(service);
    let password = native_password()
        || (!context.is_null()
            && super::focus::has_manager(service)
            && edit::read_scope(service, context));
    if !focus.matches_windows(service) {
        return true;
    }
    if password {
        super::cancel_pending(service);
        super::ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
        (*service).mode_toast.reset();
        super::keys::dispatch::reset_shift(service);
        (*service).eaten_keys.fill(false);
    }
    password
}

// SAFETY: 延期操作須持有原 context，寫入前再核對焦點及密碼標記。
pub(super) unsafe fn can_write_deferred(
    service: *const TextService,
    context: Raw,
    cookie: u32,
) -> bool {
    !native_password()
        && (!super::focus::has_manager(service)
            || !property(context).is_some_and(|p| read_property(context, cookie, p.as_raw())))
}
