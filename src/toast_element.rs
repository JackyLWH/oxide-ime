//! 令短暫中英提示遵守宿主的 TSF UIElement 顯示決定。
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::ffi::{self, Guid, HResult, Raw, UiElementMgrVtbl, UiElementVtbl, UnknownVtbl};
use crate::OBJECTS;

const GUID: Guid = Guid::new(
    0x93b8a3fa,
    0xe6c1,
    0x4872,
    [0x9b, 0x80, 0xa2, 0x1c, 0x66, 0x0f, 0x74, 0x20],
);

#[repr(C)]
struct Element {
    vtbl: *const UiElementVtbl,
    refs: AtomicU32,
    owner: Raw,
    callback: unsafe fn(Raw, bool),
    ascii: bool,
    shown: bool,
}

static VTABLE: UiElementVtbl = UiElementVtbl {
    base: UnknownVtbl {
        query,
        add_ref,
        release,
    },
    description,
    guid,
    show,
    is_shown,
};

pub(crate) struct ToastUi {
    manager: Raw,
    element: Raw,
    id: u32,
    begun: bool,
    require_manager: bool,
}

impl ToastUi {
    pub(crate) fn new() -> Self {
        Self {
            manager: ptr::null_mut(),
            element: ptr::null_mut(),
            id: 0,
            begun: false,
            require_manager: false,
        }
    }

    pub(crate) unsafe fn attach(
        &mut self,
        manager: Raw,
        owner: Raw,
        callback: unsafe fn(Raw, bool),
        require_manager: bool,
    ) {
        self.require_manager = require_manager;
        self.manager = ffi::query(manager, &ffi::IID_ITfUIElementMgr).unwrap_or(ptr::null_mut());
        self.element = Box::into_raw(Box::new(Element {
            vtbl: &VTABLE,
            refs: AtomicU32::new(1),
            owner,
            callback,
            ascii: true,
            shown: false,
        }))
        .cast();
        OBJECTS.fetch_add(1, Ordering::SeqCst);
    }

    pub(crate) unsafe fn begin(this: *mut Self, ascii: bool) -> bool {
        Self::end(this);
        if (*this).element.is_null() {
            return !(*this).require_manager;
        }
        let element = (*this).element as *mut Element;
        (*element).ascii = ascii;
        if (*this).manager.is_null() {
            (*element).shown = !(*this).require_manager;
            return (*element).shown;
        }
        let mut show = 1;
        let mut id = 0;
        let hr = (ffi::vtable::<UiElementMgrVtbl>((*this).manager).begin)(
            (*this).manager,
            (*this).element,
            &mut show,
            &mut id,
        );
        if hr < 0 {
            (*element).shown = !(*this).require_manager;
            return (*element).shown;
        }
        (*this).id = id;
        (*this).begun = true;
        (*element).shown = show != 0;
        (*element).shown
    }

    pub(crate) unsafe fn end(this: *mut Self) {
        if (*this).begun && !(*this).manager.is_null() {
            (*this).begun = false;
            let _ =
                (ffi::vtable::<UiElementMgrVtbl>((*this).manager).end)((*this).manager, (*this).id);
        }
        if !(*this).element.is_null() {
            (*((*this).element as *mut Element)).shown = false;
        }
    }

    pub(crate) unsafe fn detach(this: *mut Self) {
        if !(*this).element.is_null() {
            (*((*this).element as *mut Element)).owner = ptr::null_mut();
        }
        Self::end(this);
        let element = std::mem::replace(&mut (*this).element, ptr::null_mut());
        let manager = std::mem::replace(&mut (*this).manager, ptr::null_mut());
        if !element.is_null() {
            ffi::release(element);
        }
        if !manager.is_null() {
            ffi::release(manager);
        }
    }
}

impl Drop for ToastUi {
    fn drop(&mut self) {
        unsafe { Self::detach(self) }
    }
}

unsafe extern "system" fn query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    if iid.is_null() || out.is_null() {
        return ffi::E_POINTER;
    }
    *out = ptr::null_mut();
    if *iid != ffi::IID_IUnknown && *iid != ffi::IID_ITfUIElement {
        return ffi::E_NOINTERFACE;
    }
    *out = this;
    add_ref(this);
    ffi::S_OK
}
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    (*(this as *mut Element))
        .refs
        .fetch_add(1, Ordering::Relaxed)
        + 1
}
unsafe extern "system" fn release(this: Raw) -> u32 {
    let element = this as *mut Element;
    let refs = (*element).refs.fetch_sub(1, Ordering::Release) - 1;
    if refs == 0 {
        std::sync::atomic::fence(Ordering::Acquire);
        drop(Box::from_raw(element));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocStringLen(text: *const u16, length: u32) -> Raw;
}
unsafe extern "system" fn description(this: Raw, out: *mut Raw) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    let text: Vec<u16> = if (*(this as *mut Element)).ascii {
        "英"
    } else {
        "中"
    }
    .encode_utf16()
    .collect();
    *out = SysAllocStringLen(text.as_ptr(), text.len() as u32);
    if (*out).is_null() {
        ffi::E_FAIL
    } else {
        ffi::S_OK
    }
}
unsafe extern "system" fn guid(_: Raw, out: *mut Guid) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = GUID;
    ffi::S_OK
}
unsafe extern "system" fn show(this: Raw, value: i32) -> HResult {
    let element = this as *mut Element;
    (*element).shown = value != 0;
    let owner = (*element).owner;
    if !owner.is_null() {
        ((*element).callback)(owner, value != 0);
    }
    ffi::S_OK
}
unsafe extern "system" fn is_shown(this: Raw, out: *mut i32) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = (*(this as *mut Element)).shown as i32;
    ffi::S_OK
}
