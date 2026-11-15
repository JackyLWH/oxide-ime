//! TSF 文字服務：F9 觸發一次同步編輯及固定文字上屏。
use std::mem::offset_of;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::ffi::{
    self, ComPtr, ContextVtbl, EditSessionVtbl, Guid, HResult, InsertAtSelectionVtbl,
    KeyEventSinkVtbl, KeyStrokeMgrVtbl, Raw, TextInputProcessorVtbl, UnknownVtbl,
};
use crate::OBJECTS;

const VK_F9: usize = 0x78;
const TEST_TEXT: &str = "測試：倉頡三代";

#[repr(C)]
struct TextService {
    processor_vtbl: *const TextInputProcessorVtbl,
    sink_vtbl: *const KeyEventSinkVtbl,
    refs: AtomicU32,
    key_mgr: Raw,
    client_id: u32,
    ate_f9: bool,
}

static PROCESSOR_VTBL: TextInputProcessorVtbl = TextInputProcessorVtbl {
    base: UnknownVtbl {
        query: processor_query,
        add_ref: processor_add_ref,
        release: processor_release,
    },
    activate,
    deactivate,
};
static SINK_VTBL: KeyEventSinkVtbl = KeyEventSinkVtbl {
    base: UnknownVtbl {
        query: sink_query,
        add_ref: sink_add_ref,
        release: sink_release,
    },
    on_set_focus,
    on_test_key_down,
    on_test_key_up,
    on_key_down,
    on_key_up,
    on_preserved_key,
};

pub unsafe fn create(iid: *const Guid, out: *mut Raw) -> HResult {
    let service = Box::into_raw(Box::new(TextService {
        processor_vtbl: &PROCESSOR_VTBL,
        sink_vtbl: &SINK_VTBL,
        refs: AtomicU32::new(1),
        key_mgr: ptr::null_mut(),
        client_id: 0,
        ate_f9: false,
    }));
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let hr = processor_query(service.cast(), iid, out);
    processor_release(service.cast());
    hr
}

unsafe fn sink_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, sink_vtbl))
        .cast()
}

unsafe extern "system" fn processor_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = ptr::null_mut();
    if iid.is_null() {
        return ffi::E_POINTER;
    }
    let object = this as *mut TextService;
    if *iid == ffi::IID_IUnknown || *iid == ffi::IID_ITfTextInputProcessor {
        *out = this;
    } else if *iid == ffi::IID_ITfKeyEventSink {
        *out = ptr::addr_of_mut!((*object).sink_vtbl).cast();
    } else {
        return ffi::E_NOINTERFACE;
    }
    processor_add_ref(this);
    ffi::S_OK
}

unsafe extern "system" fn processor_add_ref(this: Raw) -> u32 {
    (*(this as *mut TextService))
        .refs
        .fetch_add(1, Ordering::Relaxed)
        + 1
}

unsafe extern "system" fn processor_release(this: Raw) -> u32 {
    let object = this as *mut TextService;
    let refs = (*object).refs.fetch_sub(1, Ordering::Release) - 1;
    if refs == 0 {
        std::sync::atomic::fence(Ordering::Acquire);
        // 正常的 TSF 呼叫必須先 Deactivate，才能解除 manager 對 sink 的參考。
        drop(Box::from_raw(object));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}

unsafe extern "system" fn sink_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    processor_query(sink_owner(this).cast(), iid, out)
}
unsafe extern "system" fn sink_add_ref(this: Raw) -> u32 {
    processor_add_ref(sink_owner(this).cast())
}
unsafe extern "system" fn sink_release(this: Raw) -> u32 {
    processor_release(sink_owner(this).cast())
}

unsafe extern "system" fn activate(this: Raw, manager: Raw, client_id: u32) -> HResult {
    if manager.is_null() {
        return ffi::E_POINTER;
    }
    let service = this as *mut TextService;
    if !(*service).key_mgr.is_null() || client_id == 0 {
        return ffi::E_UNEXPECTED;
    }
    let key_mgr = match ffi::query(manager, &ffi::IID_ITfKeystrokeMgr) {
        Ok(value) => value,
        Err(hr) => return hr,
    };
    (*service).key_mgr = key_mgr;
    (*service).client_id = client_id;
    let sink = ptr::addr_of_mut!((*service).sink_vtbl).cast();
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).advise)(key_mgr, client_id, sink, 1);
    if hr < 0 {
        (*service).key_mgr = ptr::null_mut();
        (*service).client_id = 0;
        ffi::release(key_mgr);
    }
    hr
}

unsafe extern "system" fn deactivate(this: Raw) -> HResult {
    let service = this as *mut TextService;
    let key_mgr = (*service).key_mgr;
    let client_id = (*service).client_id;
    (*service).key_mgr = ptr::null_mut();
    (*service).client_id = 0;
    (*service).ate_f9 = false;
    if key_mgr.is_null() {
        return ffi::S_OK;
    }
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).unadvise)(key_mgr, client_id);
    ffi::release(key_mgr);
    hr
}

fn unmodified_f9(key: usize) -> bool {
    key == VK_F9
        && [0x10, 0x11, 0x12, 0x5b, 0x5c]
            .iter()
            .all(|key| unsafe { ffi::GetKeyState(*key) >= 0 })
}

unsafe extern "system" fn on_set_focus(this: Raw, foreground: i32) -> HResult {
    if foreground == 0 {
        (*sink_owner(this)).ate_f9 = false;
    }
    ffi::S_OK
}

unsafe extern "system" fn on_test_key_down(
    this: Raw,
    context: Raw,
    key: usize,
    _flags: isize,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    *eaten =
        (!context.is_null() && (*sink_owner(this)).client_id != 0 && unmodified_f9(key)) as i32;
    ffi::S_OK
}

unsafe extern "system" fn on_test_key_up(
    this: Raw,
    _context: Raw,
    key: usize,
    _flags: isize,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    *eaten = (key == VK_F9 && (*sink_owner(this)).ate_f9) as i32;
    ffi::S_OK
}

unsafe extern "system" fn on_key_down(
    this: Raw,
    context: Raw,
    key: usize,
    _flags: isize,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    *eaten = 0;
    let service = sink_owner(this);
    if context.is_null() || (*service).client_id == 0 || !unmodified_f9(key) {
        return ffi::S_OK;
    }
    let edit = EditSession::create(context);
    let mut session_result = ffi::E_FAIL;
    let hr = (ffi::vtable::<ContextVtbl>(context).request_edit_session)(
        context,
        (*service).client_id,
        edit,
        ffi::TF_ES_SYNC | ffi::TF_ES_READWRITE,
        &mut session_result,
    );
    ffi::release(edit);
    if hr >= 0 && session_result >= 0 {
        *eaten = 1;
        (*service).ate_f9 = true;
    }
    ffi::S_OK
}

unsafe extern "system" fn on_key_up(
    this: Raw,
    _context: Raw,
    key: usize,
    _flags: isize,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    let service = sink_owner(this);
    *eaten = (key == VK_F9 && (*service).ate_f9) as i32;
    if key == VK_F9 {
        (*service).ate_f9 = false;
    }
    ffi::S_OK
}

unsafe extern "system" fn on_preserved_key(
    _this: Raw,
    _context: Raw,
    _guid: *const Guid,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    *eaten = 0;
    ffi::S_OK
}

#[repr(C)]
struct EditSession {
    vtbl: *const EditSessionVtbl,
    refs: AtomicU32,
    context: Raw,
}

static EDIT_VTBL: EditSessionVtbl = EditSessionVtbl {
    base: UnknownVtbl {
        query: edit_query,
        add_ref: edit_add_ref,
        release: edit_release,
    },
    do_edit_session,
};

impl EditSession {
    unsafe fn create(context: Raw) -> Raw {
        ffi::add_ref(context);
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        Box::into_raw(Box::new(Self {
            vtbl: &EDIT_VTBL,
            refs: AtomicU32::new(1),
            context,
        }))
        .cast()
    }
}

unsafe extern "system" fn edit_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = ptr::null_mut();
    if iid.is_null() {
        return ffi::E_POINTER;
    }
    if *iid != ffi::IID_IUnknown && *iid != ffi::IID_ITfEditSession {
        return ffi::E_NOINTERFACE;
    }
    *out = this;
    edit_add_ref(this);
    ffi::S_OK
}
unsafe extern "system" fn edit_add_ref(this: Raw) -> u32 {
    (*(this as *mut EditSession))
        .refs
        .fetch_add(1, Ordering::Relaxed)
        + 1
}
unsafe extern "system" fn edit_release(this: Raw) -> u32 {
    let edit = this as *mut EditSession;
    let refs = (*edit).refs.fetch_sub(1, Ordering::Release) - 1;
    if refs == 0 {
        std::sync::atomic::fence(Ordering::Acquire);
        ffi::release((*edit).context);
        drop(Box::from_raw(edit));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn do_edit_session(this: Raw, cookie: u32) -> HResult {
    let context = (*(this as *mut EditSession)).context;
    let insert = match ffi::query(context, &ffi::IID_ITfInsertAtSelection) {
        Ok(value) => ComPtr(value),
        Err(hr) => return hr,
    };
    let text: Vec<u16> = TEST_TEXT.encode_utf16().collect();
    let mut inserted_range = ptr::null_mut();
    let hr = (ffi::vtable::<InsertAtSelectionVtbl>(insert.0).insert_text)(
        insert.0,
        cookie,
        0,
        text.as_ptr(),
        text.len() as i32,
        &mut inserted_range,
    );
    if !inserted_range.is_null() {
        ffi::release(inserted_range);
    }
    hr
}
