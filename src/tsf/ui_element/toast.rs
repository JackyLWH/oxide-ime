//! 透過標準 TSF 閱讀提示公開狀態文字，亦允許宿主選擇自行繪製。
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use super::Registration;
use crate::tsf::ffi::{
    self, ComPtr, Guid, HResult, Raw, ReadingUiVtbl, UiElementVtbl, UnknownVtbl,
};
use crate::tsf::OBJECTS;

const GUID: Guid = Guid::new(
    0x93b8a3fa,
    0xe6c1,
    0x4872,
    [0x9b, 0x80, 0xa2, 0x1c, 0x66, 0x0f, 0x74, 0x20],
);

#[repr(C)]
struct Element {
    vtbl: *const ReadingUiVtbl,
    refs: AtomicU32,
    owner: Raw,
    // SAFETY: 只喺提示介面仍連接服務時傳入對應 owner，唔將借用指標帶出回呼。
    callback: unsafe fn(Raw, bool),
    label: &'static str,
    context: Option<ComPtr>,
    shown: bool,
}

static VTABLE: ReadingUiVtbl = ReadingUiVtbl {
    base: UiElementVtbl {
        base: UnknownVtbl {
            query,
            add_ref,
            release,
        },
        description,
        guid,
        show,
        is_shown,
    },
    flags,
    context: get_context,
    string: description,
    max_length,
    error_index,
    vertical,
};

pub(crate) struct ToastUi {
    registration: Registration,
    element: Raw,
}

impl ToastUi {
    pub(crate) fn new() -> Self {
        Self {
            registration: Registration::default(),
            element: ptr::null_mut(),
        }
    }

    // SAFETY: 管理器同提示回呼擁有者喺連接期間有效，跨呼叫保留嘅 COM 介面須持有引用。
    pub(crate) unsafe fn attach(
        &mut self,
        manager: Raw,
        owner: Raw,
        callback: unsafe fn(Raw, bool),
        require_manager: bool,
    ) {
        self.registration.attach(manager, require_manager);
        self.element = Box::into_raw(Box::new(Element {
            vtbl: &VTABLE,
            refs: AtomicU32::new(1),
            owner,
            callback,
            label: "英",
            context: None,
            shown: false,
        }))
        .cast();
        OBJECTS.fetch_add(1, Ordering::SeqCst);
    }

    // SAFETY: UI 元素及管理器喺通知期間仍有效，須容許宿主同步決定顯示方式。
    pub(crate) unsafe fn begin(this: *mut Self, label: &'static str, context: Raw) -> bool {
        Self::end(this);
        if (*this).element.is_null() {
            return (*this).registration.fallback_show();
        }
        let element = (*this).element as *mut Element;
        (*element).label = label;
        (*element).context = ((*this).registration.has_manager() && !context.is_null())
            .then(|| ComPtr::retain(context));
        let registration = ptr::addr_of_mut!((*this).registration);
        (*element).shown = Registration::begin(registration, (*this).element);
        if !(*element).shown {
            Registration::update(registration);
        }
        (*element).shown
    }

    // SAFETY: 結束通知期間保留註冊介面，通知後唔可重用已交還嘅 UI 識別碼。
    pub(crate) unsafe fn end(this: *mut Self) {
        Registration::end(ptr::addr_of_mut!((*this).registration));
        if !(*this).element.is_null() {
            let element = (*this).element as *mut Element;
            (*element).shown = false;
            drop((*element).context.take());
        }
    }

    // SAFETY: 先撤銷對擁有者嘅回呼，再交還仍持有嘅介面引用，喺原執行緒執行。
    pub(crate) unsafe fn detach(this: *mut Self) {
        if !(*this).element.is_null() {
            (*((*this).element as *mut Element)).owner = ptr::null_mut();
        }
        Self::end(this);
        let element = std::mem::replace(&mut (*this).element, ptr::null_mut());
        if !element.is_null() {
            ffi::release(element);
        }
        drop((*this).registration.manager.take());
    }
}

impl Drop for ToastUi {
    fn drop(&mut self) {
        // SAFETY: 提示介面仍由物件持有，先結束顯示再解除回呼。
        unsafe { Self::detach(self) }
    }
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("toast.query", ffi::E_FAIL, || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if iid.is_null() {
            return ffi::E_POINTER;
        }
        if *iid != ffi::IID_IUnknown
            && *iid != ffi::IID_ITfUIElement
            && *iid != ffi::IID_ITfReadingInformationUIElement
        {
            return ffi::E_NOINTERFACE;
        }
        *out = this;
        add_ref(this);
        ffi::S_OK
    })
}
// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("toast.add_ref", 0, || {
        (*(this as *mut Element))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("toast.release", 0, || {
        let element = this as *mut Element;
        let refs = (*element).refs.fetch_sub(1, Ordering::Release) - 1;
        if refs == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(element));
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        refs
    })
}
// SAFETY: this 指向仍由 TSF 持有嘅介面，回呼先確認擁有者仍連接。
unsafe fn element_callback(
    this: Raw,
    entry: &'static str,
    action: impl FnOnce() -> HResult,
) -> HResult {
    let owner = (*this.cast::<Element>()).owner;
    crate::tsf::service::guard_callback(owner, entry, action).unwrap_or(ffi::E_FAIL)
}

// SAFETY: 非空 out 可接收 BSTR，成功後由呼叫端釋放。
unsafe extern "system" fn description(this: Raw, out: *mut Raw) -> HResult {
    element_callback(this, "toast.description", || {
        ffi::write_bstr((*(this as *mut Element)).label, out)
    })
}
// SAFETY: out 須可寫入一個 GUID，元素本身由 TSF 保活。
unsafe extern "system" fn guid(this: Raw, out: *mut Guid) -> HResult {
    element_callback(this, "toast.guid", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = GUID;
        ffi::S_OK
    })
}
// SAFETY: this 係仍有效嘅 UI 介面，顯示通知期間擁有者可能同步重入。
unsafe extern "system" fn show(this: Raw, value: i32) -> HResult {
    element_callback(this, "toast.show", || {
        let element = this as *mut Element;
        (*element).shown = value != 0;
        let owner = (*element).owner;
        if !owner.is_null() {
            ((*element).callback)(owner, value != 0);
        }
        ffi::S_OK
    })
}
// SAFETY: this 係有效 UI 元素，非空 out 可寫入 BOOL。
unsafe extern "system" fn is_shown(this: Raw, out: *mut i32) -> HResult {
    element_callback(this, "toast.is_shown", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = (*(this as *mut Element)).shown as i32;
        ffi::S_OK
    })
}

// SAFETY: 非空 out 須可接收 DWORD，依目前 UI 元素狀態寫入。
unsafe extern "system" fn flags(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "toast.flags", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = 0x1f; // TF_RIUIE_*：新的提示可更新所有欄位。
        ffi::S_OK
    })
}

// SAFETY: 非空 out 可接收 context，返回前增加引用以獨立於提示視窗存活。
unsafe extern "system" fn get_context(this: Raw, out: *mut Raw) -> HResult {
    element_callback(this, "toast.get_context", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        let Some(context) = (*(this as *const Element)).context.as_ref() else {
            return ffi::S_FALSE;
        };
        *out = context.as_raw();
        ffi::add_ref(*out);
        ffi::S_OK
    })
}

// SAFETY: 提示文字由元素持有，輸出槽可接收 UTF-16 單元數。
unsafe extern "system" fn max_length(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "toast.max_length", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = (*(this as *const Element)).label.encode_utf16().count() as u32;
        ffi::S_OK
    })
}

// SAFETY: 非空 out 可寫入錯誤位置，介面喺回呼期間仍存活。
unsafe extern "system" fn error_index(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "toast.error_index", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = u32::MAX;
        ffi::S_OK
    })
}

// SAFETY: 非空 out 可寫入直排方向嘅 BOOL，介面由宿主持有。
unsafe extern "system" fn vertical(this: Raw, out: *mut i32) -> HResult {
    element_callback(this, "toast.vertical", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = 0;
        ffi::S_OK
    })
}
