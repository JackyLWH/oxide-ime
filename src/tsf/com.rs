//! COM 類別工廠及 DLL 的物件生命週期。
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use super::ffi::{self, ClassFactoryVtbl, Guid, HResult, Raw, UnknownVtbl};
use super::{service, OBJECTS};

#[repr(C)]
struct Factory {
    vtbl: *const ClassFactoryVtbl,
    refs: AtomicU32,
}

static FACTORY_VTBL: ClassFactoryVtbl = ClassFactoryVtbl {
    base: UnknownVtbl {
        query,
        add_ref,
        release,
    },
    create_instance,
    lock_server,
};

// SAFETY: iid 可讀、out 可寫，工廠初始引用喺 QueryInterface 後釋放。
pub unsafe fn create_factory(iid: *const Guid, out: *mut Raw) -> HResult {
    let factory = Box::into_raw(Box::new(Factory {
        vtbl: &FACTORY_VTBL,
        refs: AtomicU32::new(1),
    }));
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let hr = query(factory.cast(), iid, out);
    release(factory.cast());
    hr
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("com.query", ffi::E_FAIL, || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if iid.is_null() {
            return ffi::E_POINTER;
        }
        if *iid == ffi::IID_IUnknown || *iid == ffi::IID_IClassFactory {
            *out = this;
            add_ref(this);
            ffi::S_OK
        } else {
            ffi::E_NOINTERFACE
        }
    })
}

// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("com.add_ref", 0, || {
        (*(this as *mut Factory))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    })
}

// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("com.release", 0, || {
        let factory = this as *mut Factory;
        let refs = (*factory).refs.fetch_sub(1, Ordering::Release) - 1;
        if refs == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(factory));
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        refs
    })
}

// SAFETY: 外層未知介面只作聚合檢查，要求嘅 IID 可讀且輸出槽可寫。
unsafe extern "system" fn create_instance(
    _this: Raw,
    outer: Raw,
    iid: *const Guid,
    out: *mut Raw,
) -> HResult {
    crate::tsf::panic_boundary::run("com.create_instance", ffi::E_FAIL, || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if iid.is_null() {
            return ffi::E_POINTER;
        }
        if !outer.is_null() {
            return ffi::CLASS_E_NOAGGREGATION;
        }
        service::create(iid, out)
    })
}

extern "system" fn lock_server(_this: *mut c_void, lock: i32) -> HResult {
    crate::tsf::panic_boundary::run("com.lock_server", ffi::E_FAIL, || {
        if lock != 0 {
            OBJECTS.fetch_add(1, Ordering::SeqCst);
        } else {
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        ffi::S_OK
    })
}
