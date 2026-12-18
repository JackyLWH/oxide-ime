//! TSF 文字服務：按鍵、組字生命週期及原生候選窗。
mod edit;
mod focus;
mod input;
mod keys;
mod layout;
mod mouse;
mod npp_trace;
mod presentation;
mod recovery;
mod scintilla;
mod scope;

use std::mem::offset_of;
#[cfg(test)]
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use super::candidate_window::CandidateWindow;
use super::composition::{self, CompositionState};
use super::display_attribute;
use super::ffi::{
    self, CompositionSinkVtbl, DisplayAttributeProviderVtbl, Guid, HResult, KeyEventSinkVtbl,
    KeyStrokeMgrVtbl, Raw, Rect, TextInputProcessorExVtbl, TextLayoutSinkVtbl,
    ThreadManagerSinkVtbl, UnknownVtbl,
};
use super::language_bar::LanguageBar;
use super::ui_element::{Callbacks as UiCallbacks, CandidateUi, ToastUi};
#[cfg(test)]
use super::MODULE;
use super::OBJECTS;
use crate::diagnostics::{self, Level};
use crate::dictionary::{Dictionaries, DictionaryStore, InputMode};
use crate::engine::Session;
use crate::project_files;
use focus::FocusState;
use input::{cancel_pending, initialize_modes, synchronize_modes, window_event, DeferredInput};
use keys::{
    dispatch::{
        on_key_down, on_key_up, on_preserved_key, on_test_key_down, on_test_key_up, reset_shift,
        DeferredShiftTap,
    },
    ShiftTap,
};
use mouse::remove_mouse_hook;
use presentation::{
    candidate_clicked, mode_icon_clicked, toast_expired, toast_show, ui_abort, ui_finalize,
    ui_set_selection, ui_show,
};
pub(super) use recovery::guard_callback;

// AppContainer 透過字庫服務操作字典。一般宿主持有本機字庫快取。
static APP_CONTAINER: OnceLock<Result<bool, String>> = OnceLock::new();
static DICTIONARY: Mutex<Option<DictionaryStore>> = Mutex::new(None);

#[cfg(test)]
// SAFETY: 測試以 IUnknown 取得服務首個介面，由 ComPtr 接管初始引用。
pub(super) unsafe fn test_owner() -> ffi::ComPtr {
    let mut owner = ptr::null_mut();
    let hr = create(&ffi::IID_IUnknown, &mut owner);
    ffi::ComPtr::from_out(hr, owner).unwrap()
}

#[cfg(test)]
pub(crate) fn set_test_dictionary(directory: PathBuf) {
    let mut store = DICTIONARY.lock().unwrap();
    assert!(store.is_none());
    *store = Some(DictionaryStore::new(directory));
}

fn dictionaries(mode: InputMode) -> Result<Option<Dictionaries>, HResult> {
    if *APP_CONTAINER
        .get_or_init(crate::broker::is_appcontainer)
        .as_ref()
        .map_err(|_| ffi::E_FAIL)?
    {
        return Ok(None);
    }
    let mut loaded = DICTIONARY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if loaded.is_none() {
        let root = project_files::dll_root().map_err(|_| ffi::E_FAIL);
        #[cfg(test)]
        let root = if MODULE.load(Ordering::Relaxed).is_null() {
            Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")))
        } else {
            root
        };
        let root = root?;
        *loaded = Some(DictionaryStore::for_root(&root).map_err(|_| ffi::E_FAIL)?);
    }
    loaded
        .as_mut()
        .ok_or(ffi::E_FAIL)?
        .dictionaries(mode)
        .map(Some)
        .map_err(|_| ffi::E_FAIL)
}

#[repr(C)]
struct TextService {
    processor_vtbl: *const TextInputProcessorExVtbl,
    key_sink_vtbl: *const KeyEventSinkVtbl,
    composition_sink_vtbl: *const CompositionSinkVtbl,
    thread_sink_vtbl: *const ThreadManagerSinkVtbl,
    layout_sink_vtbl: *const TextLayoutSinkVtbl,
    attribute_provider_vtbl: *const DisplayAttributeProviderVtbl,
    refs: AtomicU32,
    key_mgr: Raw,
    client_id: u32,
    focus_epoch: u32,
    focus: FocusState,
    layout: Option<layout::LayoutWatch>,
    next_mode_check: Option<Instant>,
    session: Option<Session>,
    composition: CompositionState,
    window: CandidateWindow,
    mode_toast: CandidateWindow,
    language_bar: LanguageBar,
    candidate_ui: CandidateUi,
    toast_ui: ToastUi,
    callbacks: recovery::CallbackState,
    toast_label: &'static str,
    toast_anchor: Option<Rect>,
    mouse_hook: Raw,
    menu_mouse_hook: Raw,
    deferred: Option<DeferredInput>,
    dispatching: bool,
    shift_tap: ShiftTap,
    deferred_shift: Option<DeferredShiftTap>,
    eaten_keys: [bool; 256],
}

static PROCESSOR_VTBL: TextInputProcessorExVtbl = TextInputProcessorExVtbl {
    base: UnknownVtbl {
        query: processor_query,
        add_ref: processor_add_ref,
        release: processor_release,
    },
    activate,
    deactivate,
    activate_ex,
};
static KEY_SINK_VTBL: KeyEventSinkVtbl = KeyEventSinkVtbl {
    base: UnknownVtbl {
        query: key_query,
        add_ref: key_add_ref,
        release: key_release,
    },
    on_set_focus,
    on_test_key_down,
    on_test_key_up,
    on_key_down,
    on_key_up,
    on_preserved_key,
};
static COMPOSITION_SINK_VTBL: CompositionSinkVtbl = CompositionSinkVtbl {
    base: UnknownVtbl {
        query: composition_query,
        add_ref: composition_add_ref,
        release: composition_release,
    },
    terminated: on_composition_terminated,
};
static ATTRIBUTE_PROVIDER_VTBL: DisplayAttributeProviderVtbl = DisplayAttributeProviderVtbl {
    base: UnknownVtbl {
        query: attribute_query,
        add_ref: attribute_add_ref,
        release: attribute_release,
    },
    enumerate: attribute_enumerate,
    get_info: attribute_get_info,
};

// SAFETY: iid 有效且 out 可寫，建立後以 QueryInterface 交出引用並歸還初始引用。
pub unsafe fn create(iid: *const Guid, out: *mut Raw) -> HResult {
    let service = Box::into_raw(Box::new(TextService {
        processor_vtbl: &PROCESSOR_VTBL,
        key_sink_vtbl: &KEY_SINK_VTBL,
        composition_sink_vtbl: &COMPOSITION_SINK_VTBL,
        thread_sink_vtbl: &focus::THREAD_SINK_VTBL,
        layout_sink_vtbl: &layout::LAYOUT_SINK_VTBL,
        attribute_provider_vtbl: &ATTRIBUTE_PROVIDER_VTBL,
        refs: AtomicU32::new(1),
        key_mgr: ptr::null_mut(),
        client_id: 0,
        focus_epoch: 0,
        focus: FocusState::default(),
        layout: None,
        next_mode_check: None,
        session: None,
        composition: CompositionState::new(),
        window: CandidateWindow::new(),
        mode_toast: CandidateWindow::new(),
        language_bar: LanguageBar::new(),
        candidate_ui: CandidateUi::new(),
        toast_ui: ToastUi::new(),
        callbacks: recovery::CallbackState::default(),
        toast_label: "英",
        toast_anchor: None,
        mouse_hook: ptr::null_mut(),
        menu_mouse_hook: ptr::null_mut(),
        deferred: None,
        dispatching: false,
        shift_tap: ShiftTap::default(),
        deferred_shift: None,
        eaten_keys: [false; 256],
    }));
    // SAFETY: 服務已配置喺固定地址，兩個視窗由服務持有，所有回呼均以同一個 TextService 指標作 owner。
    (*service)
        .window
        .set_click_handler(service.cast(), candidate_clicked);
    (*service).window.set_event_handler(window_event);
    (*service)
        .mode_toast
        .set_timer_handler(service.cast(), toast_expired);
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let hr = processor_query(service.cast(), iid, out);
    processor_release(service.cast());
    hr
}

// SAFETY: 傳入指標須指向 repr(C) 擁有者內對應嘅介面欄位，按欄位偏移還原仍存活嘅物件。
unsafe fn key_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, key_sink_vtbl))
        .cast()
}
// SAFETY: 傳入指標須指向 repr(C) 擁有者內對應嘅介面欄位，按欄位偏移還原仍存活嘅物件。
unsafe fn composition_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, composition_sink_vtbl))
        .cast()
}
// SAFETY: 傳入指標須指向 repr(C) 擁有者內對應嘅介面欄位，按欄位偏移還原仍存活嘅物件。
unsafe fn attribute_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, attribute_provider_vtbl))
        .cast()
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn processor_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("service.processor_query", ffi::E_FAIL, || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if iid.is_null() {
            return ffi::E_POINTER;
        }
        let object = this as *mut TextService;
        if *iid == ffi::IID_IUnknown
            || *iid == ffi::IID_ITfTextInputProcessor
            || *iid == ffi::IID_ITfTextInputProcessorEx
        {
            *out = this;
        } else if *iid == ffi::IID_ITfKeyEventSink {
            *out = ptr::addr_of_mut!((*object).key_sink_vtbl).cast();
        } else if *iid == ffi::IID_ITfCompositionSink {
            *out = ptr::addr_of_mut!((*object).composition_sink_vtbl).cast();
        } else if *iid == ffi::IID_ITfThreadMgrEventSink {
            *out = ptr::addr_of_mut!((*object).thread_sink_vtbl).cast();
        } else if *iid == ffi::IID_ITfTextLayoutSink {
            *out = ptr::addr_of_mut!((*object).layout_sink_vtbl).cast();
        } else if *iid == ffi::IID_ITfDisplayAttributeProvider {
            *out = ptr::addr_of_mut!((*object).attribute_provider_vtbl).cast();
        } else {
            return ffi::E_NOINTERFACE;
        }
        processor_add_ref(this);
        ffi::S_OK
    })
}

// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn processor_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.processor_add_ref", 0, || {
        (*(this as *mut TextService))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn processor_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.processor_release", 0, || {
        let object = this as *mut TextService;
        let refs = (*object).refs.fetch_sub(1, Ordering::Release) - 1;
        if refs == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            (*object).callbacks.finalizing = true;
            remove_mouse_hook(object);
            drop(Box::from_raw(object));
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        refs
    })
}
// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn key_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("service.key_query", ffi::E_FAIL, || {
        processor_query(key_owner(this).cast(), iid, out)
    })
}
// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn key_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.key_add_ref", 0, || {
        processor_add_ref(key_owner(this).cast())
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn key_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.key_release", 0, || {
        processor_release(key_owner(this).cast())
    })
}
// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn composition_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("service.composition_query", ffi::E_FAIL, || {
        processor_query(composition_owner(this).cast(), iid, out)
    })
}
// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn composition_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.composition_add_ref", 0, || {
        processor_add_ref(composition_owner(this).cast())
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn composition_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.composition_release", 0, || {
        processor_release(composition_owner(this).cast())
    })
}
// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn attribute_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("service.attribute_query", ffi::E_FAIL, || {
        processor_query(attribute_owner(this).cast(), iid, out)
    })
}
// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn attribute_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.attribute_add_ref", 0, || {
        processor_add_ref(attribute_owner(this).cast())
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn attribute_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("service.attribute_release", 0, || {
        processor_release(attribute_owner(this).cast())
    })
}
// SAFETY: out 須可接收一個新列舉介面，呼叫端負責 Release。
unsafe extern "system" fn attribute_enumerate(_this: Raw, out: *mut Raw) -> HResult {
    crate::tsf::service::guard_callback(
        attribute_owner(_this).cast(),
        "service.attribute_enumerate",
        || display_attribute::enumerate(out),
    )
    .unwrap_or(ffi::E_FAIL)
}
// SAFETY: 有效 GUID 同可寫輸出槽由 TSF 提供，成功先轉交屬性介面。
unsafe extern "system" fn attribute_get_info(
    _this: Raw,
    guid: *const Guid,
    out: *mut Raw,
) -> HResult {
    crate::tsf::service::guard_callback(
        attribute_owner(_this).cast(),
        "service.attribute_get_info",
        || display_attribute::get_info(guid, out),
    )
    .unwrap_or(ffi::E_FAIL)
}

// SAFETY: TSF 提供有效處理器及執行緒管理器，跨回呼保存前須增加引用。
unsafe extern "system" fn activate(this: Raw, manager: Raw, client_id: u32) -> HResult {
    guarded_activate(this, manager, client_id, 0)
}

// SAFETY: 處理器同管理器須屬目前 TSF 執行緒，啟用期間由宿主保活。
unsafe extern "system" fn activate_ex(
    this: Raw,
    manager: Raw,
    client_id: u32,
    flags: u32,
) -> HResult {
    guarded_activate(this, manager, client_id, flags)
}

// SAFETY: 處理器已完整建立，啟用回呼期間由守衛保留其引用。
unsafe fn guarded_activate(this: Raw, manager: Raw, client_id: u32, flags: u32) -> HResult {
    guard_callback(this, "Activate", || {
        activate_with_flags(this, manager, client_id, flags)
    })
    .unwrap_or_else(|| {
        // 釋放已成功取得的訂閱及資源，避免留下半啟用的服務。
        deactivate(this);
        ffi::E_FAIL
    })
}

// SAFETY: 服務同執行緒管理器保持有效，成功建立嘅訂閱須喺停用時配對解除。
unsafe fn activate_with_flags(this: Raw, manager: Raw, client_id: u32, flags: u32) -> HResult {
    if manager.is_null() {
        return ffi::E_POINTER;
    }
    let service = this as *mut TextService;
    if !(*service).key_mgr.is_null() || client_id == 0 {
        return ffi::E_UNEXPECTED;
    }
    let dict = match dictionaries(InputMode::Cangjie) {
        Ok(value) => value,
        Err(hr) => {
            diagnostics::result("tsf", "activate_dictionary", hr);
            return hr;
        }
    };
    let sandboxed = dict.is_none();
    let key_mgr = match ffi::query(manager, &ffi::IID_ITfKeystrokeMgr) {
        Ok(value) => value,
        Err(hr) => {
            diagnostics::result("tsf", "activate_keystroke_manager", hr);
            return hr;
        }
    };
    (*service).session = Some(dict.map_or_else(Session::sandboxed, Session::local));
    (*service).key_mgr = key_mgr;
    (*service).client_id = client_id;
    let sink = ptr::addr_of_mut!((*service).key_sink_vtbl).cast();
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).advise)(key_mgr, client_id, sink, 1);
    let ascii = initialize_modes(service);
    if hr < 0 {
        (*service).session = None;
        (*service).key_mgr = ptr::null_mut();
        (*service).client_id = 0;
        ffi::release(key_mgr);
    } else {
        let ui_less = flags & ffi::TF_TMAE_UIELEMENTENABLEDONLY != 0;
        (*service).candidate_ui.attach(
            manager,
            UiCallbacks {
                owner: service.cast(),
                set_selection: ui_set_selection,
                finalize: ui_finalize,
                abort: ui_abort,
                show: ui_show,
            },
            ui_less,
        );
        if ui_less && !(*service).candidate_ui.has_manager() {
            CandidateUi::detach(ptr::addr_of_mut!((*service).candidate_ui));
            let _ = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).unadvise)(key_mgr, client_id);
            (*service).session = None;
            (*service).key_mgr = ptr::null_mut();
            (*service).client_id = 0;
            ffi::release(key_mgr);
            diagnostics::result("tsf", "activate_ui_element_manager", ffi::E_NOINTERFACE);
            return ffi::E_NOINTERFACE;
        }
        (*service)
            .toast_ui
            .attach(manager, service.cast(), toast_show, ui_less);
        (*service)
            .language_bar
            .attach(manager, service.cast(), mode_icon_clicked, ascii);
        focus::attach(service, manager);
    }
    diagnostics::event(
        if hr < 0 { Level::Error } else { Level::Info },
        "tsf",
        "activate",
        &[
            ("flags", i64::from(flags)),
            ("sandboxed", i64::from(sandboxed)),
            ("ascii_mode", i64::from(ascii)),
            ("hresult", diagnostics::hresult(hr)),
        ],
    );
    hr
}

// SAFETY: this 係持有有效引用嘅文字處理器，停用期間須容許取消訂閱引致重入。
unsafe extern "system" fn deactivate(this: Raw) -> HResult {
    guard_callback(this, "Deactivate", || deactivate_service(this.cast())).unwrap_or(ffi::E_FAIL)
}

// SAFETY: 服務仍有效，先清除視窗回呼同訂閱再釋放管理器。
unsafe fn deactivate_service(service: *mut TextService) -> HResult {
    layout::stop(service);
    focus::detach(service);
    cancel_pending(service);
    remove_mouse_hook(service);
    CandidateUi::detach(ptr::addr_of_mut!((*service).candidate_ui));
    ToastUi::detach(ptr::addr_of_mut!((*service).toast_ui));
    (*service).window.reset();
    (*service).mode_toast.reset();
    (*service).language_bar.detach();
    (*service).session = None;
    reset_shift(service);
    (*service).eaten_keys.fill(false);
    let key_mgr = std::mem::replace(&mut (*service).key_mgr, ptr::null_mut());
    let client_id = std::mem::replace(&mut (*service).client_id, 0);
    if key_mgr.is_null() {
        return ffi::S_OK;
    }
    // 即使宿主的 COM 仍快取 DLL，重新啟用也會重新建立本機字庫。
    #[cfg(not(test))]
    DICTIONARY
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take();
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).unadvise)(key_mgr, client_id);
    ffi::release(key_mgr);
    diagnostics::result("tsf", "deactivate", hr);
    hr
}

// SAFETY: this 係 ITfKeyEventSink 子介面，原文字服務仍由 TSF 保活。
unsafe extern "system" fn on_set_focus(this: Raw, foreground: i32) -> HResult {
    guard_callback(
        key_owner(this).cast(),
        "ITfKeyEventSink::OnSetFocus",
        || set_focus(key_owner(this), foreground),
    )
    .unwrap_or(ffi::E_FAIL)
}

// SAFETY: 喺原執行緒修改焦點，跨語言列同模式回呼唔持有可變借用。
unsafe fn set_focus(service: *mut TextService, foreground: i32) -> HResult {
    diagnostics::event(
        Level::Detail,
        "tsf",
        "focus",
        &[("foreground", i64::from(foreground != 0))],
    );
    if foreground == 0 {
        lose_focus(service);
    } else {
        (*service).next_mode_check = None;
        synchronize_modes(service);
    }
    ffi::S_OK
}

// SAFETY: 清理前服務仍有效，先停止視窗監察再釋放文件引用。
unsafe fn lose_focus(service: *mut TextService) {
    (*service).focus_epoch = (*service).focus_epoch.wrapping_add(1);
    (*service).next_mode_check = None;
    layout::stop(service);
    cancel_pending(service);
    remove_mouse_hook(service);
    CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
    ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
    (*service).window.reset();
    (*service).mode_toast.reset();
    reset_shift(service);
    (*service).eaten_keys.fill(false);
}

// SAFETY: this 係服務嘅組字通知子介面，組字指標只喺回呼期間借用。
unsafe extern "system" fn on_composition_terminated(
    this: Raw,
    cookie: u32,
    composition_ptr: Raw,
) -> HResult {
    let service = composition_owner(this);
    guard_callback(service.cast(), "OnCompositionTerminated", || {
        composition_terminated(service, cookie, composition_ptr)
    })
    .unwrap_or(ffi::E_FAIL)
}

// SAFETY: 服務仍然有效，只處理同目前組字相符嘅終止通知。
unsafe fn composition_terminated(
    service: *mut TextService,
    cookie: u32,
    composition_ptr: Raw,
) -> HResult {
    if composition::terminated(
        ptr::addr_of_mut!((*service).composition),
        composition_ptr,
        cookie,
    ) {
        diagnostics::event(Level::Detail, "tsf", "composition_terminated", &[]);
        (*service).deferred.take();
        if let Some(session) = (*service).session.as_mut() {
            session.clear_candidate_context();
            session.reset_preedit();
        }
        (*service).window.reset();
        layout::stop(service);
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
    }
    ffi::S_OK
}
