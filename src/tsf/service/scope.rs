//! 依照宿主明示的 TSF 鍵盤限制、輸入範圍及原生密碼標記放行按鍵。
use std::{mem::size_of, ptr};

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetWindowLongW, GetWindowThreadProcessId, SendMessageW, ES_PASSWORD, GWL_STYLE,
};

use super::super::ffi::{
    self, ComPtr, CompartmentMgrVtbl, CompartmentVtbl, ContextFullVtbl, Guid, HResult,
    PropertyVtbl, Raw, UnknownVtbl, Variant, VariantData,
};
use super::focus::{is_current_context, same_object, FocusStamp};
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
    let mut value: Variant = std::mem::zeroed();
    let hr =
        (ffi::vtable::<CompartmentVtbl>(channel.as_raw()).get_value)(channel.as_raw(), &mut value);
    let disabled = hr == ffi::S_OK && value.kind == VT_I4 && value.data.long != 0;
    VariantClear(&mut value);
    disabled
}

pub(super) unsafe fn property(context: Raw) -> Result<Option<ComPtr>, HResult> {
    let mut property = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_app_property)(
        context,
        &INPUT_SCOPE_PROPERTY,
        &mut property,
    );
    if matches!(hr, ffi::S_FALSE | ffi::E_NOTIMPL) {
        Ok(None)
    } else {
        ComPtr::from_out(hr, property).map(Some)
    }
}

pub(super) unsafe fn read_property(
    service: *const TextService,
    context: Raw,
    cookie: u32,
    property: Raw,
) -> Option<bool> {
    // InputScope 屬於整個 TSF context。以文件起點取得屬性，無需讀取文字。
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_start)(context, cookie, &mut range);
    let range = ComPtr::from_out(hr, range).ok()?;
    let mut variant = Variant {
        kind: 0,
        reserved: [0; 3],
        data: VariantData { storage: [0; 2] },
    };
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
    if hr == ffi::E_FAIL {
        if let Some(edit) = focused_native_edit().filter(|edit| edit.is_d2dpt) {
            // RichEditD2DPT（例如 Windows 記事本）在沒有 InputScope 時會回傳 E_FAIL。
            // 仍以原生標記和同一 context 先前讀到的明確密碼範圍為準。
            return Some(edit.password() || marked_password(service, context));
        }
    }
    if hr < 0 {
        return None;
    }
    let Some(scope) = scope else {
        return Some(false);
    };
    let mut values = ptr::null_mut();
    let mut count = 0;
    let hr = (ffi::vtable::<InputScopeVtbl>(scope.as_raw()).get_input_scopes)(
        scope.as_raw(),
        &mut values,
        &mut count,
    );
    let password = if hr < 0 {
        None
    } else if values.is_null() || count as usize > isize::MAX as usize / size_of::<i32>() {
        Some(false)
    } else {
        let values = std::slice::from_raw_parts(values, count as usize);
        // Password、NumericPassword、NumericPin、AlphanumericPin、AlphanumericPinSet。
        Some(values.iter().any(|scope| matches!(scope, 31 | 63..=66)))
    };
    CoTaskMemFree(values.cast());
    password
}

struct NativeEdit {
    window: HWND,
    is_d2dpt: bool,
}

impl NativeEdit {
    unsafe fn password(&self) -> bool {
        (GetWindowLongW(self.window, GWL_STYLE) as u32 & ES_PASSWORD as u32) != 0
            || SendMessageW(self.window, EM_GETPASSWORDCHAR, 0, 0) != 0
    }
}

unsafe fn focused_native_edit() -> Option<NativeEdit> {
    let window = GetFocus();
    if window.is_null() || GetWindowThreadProcessId(window, ptr::null_mut()) != GetCurrentThreadId()
    {
        return None;
    }
    let mut class = [0u16; 32];
    let len = GetClassNameW(window, class.as_mut_ptr(), class.len() as i32);
    if len <= 0 {
        return None;
    }
    let class = String::from_utf16_lossy(&class[..len as usize]);
    let is_d2dpt = class.eq_ignore_ascii_case("RichEditD2DPT");
    (is_d2dpt
        || ["Edit", "RichEdit20A", "RichEdit20W", "RichEdit50W"]
            .iter()
            .any(|name| class.eq_ignore_ascii_case(name)))
    .then_some(NativeEdit { window, is_d2dpt })
}

unsafe fn native_password() -> bool {
    focused_native_edit().is_some_and(|edit| edit.password())
}

unsafe fn marked_password(service: *const TextService, context: Raw) -> bool {
    (*service)
        .password_context
        .as_ref()
        .is_some_and(|old| same_object(old.as_raw(), context))
}

pub(super) unsafe fn bypass(service: *mut TextService, context: Raw) -> bool {
    if (*service).dispatching || (*service).client_id == 0 {
        return true;
    }
    if !context.is_null() && !is_current_context(service, context) {
        return true;
    }
    let focus = FocusStamp::capture(service);
    let _dispatch = DispatchGuard::enter(service);
    let previously_marked = marked_password(service, context);
    // Chromium 對密碼欄停用 TSF 鍵盤。IS_PRIVATE 亦用於無痕模式的普通欄位。
    let blocked = native_password() || (!context.is_null() && keyboard_disabled(context));
    let scope = if blocked {
        Some(true)
    } else if !context.is_null() && super::focus::has_manager(service) {
        edit::read_scope(service, context)
    } else {
        Some(false)
    };
    if !focus.matches_windows(service) {
        return true;
    }
    let password = scope.unwrap_or(previously_marked);
    let keep = password && !context.is_null() && !blocked;
    if keep != previously_marked {
        (*service).password_context = keep.then(|| ComPtr::retain(context));
    }
    if password {
        super::cancel_pending(service);
        super::ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
        (*service).mode_toast.reset();
    }
    // 宿主暫未提供可讀取的範圍時，這次按鍵交回宿主，下次再讀取標記。
    if password || scope.is_none() {
        (*service).shift_pending = false;
        (*service).eaten_keys.fill(false);
        return true;
    }
    false
}

pub(super) unsafe fn can_write_deferred(
    service: *const TextService,
    context: Raw,
    cookie: u32,
) -> bool {
    if native_password() || keyboard_disabled(context) {
        return false;
    }
    if !super::focus::has_manager(service) {
        return true;
    }
    match property(context) {
        Ok(None) => true,
        Ok(Some(property)) => {
            read_property(service, context, cookie, property.as_raw()) == Some(false)
        }
        Err(_) => false,
    }
}
