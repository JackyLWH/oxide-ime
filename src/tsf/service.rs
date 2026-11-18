//! TSF 文字服務：按鍵、組字生命週期及原生候選窗。
mod keys;
mod scintilla;

use std::cell::Cell;
use std::ffi::CString;
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use super::candidate_window::CandidateWindow;
use super::composition::{self, CompositionState};
use super::display_attribute;
use super::ffi::{
    self, CompositionSinkVtbl, ContextVtbl, DisplayAttributeProviderVtbl, EditSessionVtbl, Guid,
    HResult, KeyEventSinkVtbl, KeyStrokeMgrVtbl, Raw, Rect, TextInputProcessorExVtbl, UnknownVtbl,
};
use super::language_bar::{mode_label, LanguageBar};
use super::ui_element::{Callbacks as UiCallbacks, CandidateUi, ToastUi};
use crate::broker::{self, ModeAction};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::dictionary::{Dictionary, DictionaryStore};
use crate::engine::{Edit, Key, Session, PAGE_SIZE};
use crate::{project_files, MODULE, OBJECTS};
use keys::{modifiers, shift_key, translate_key};

// AppContainer 透過字庫服務操作字典。一般宿主持有本機字庫快取。
static APP_CONTAINER: OnceLock<Result<bool, String>> = OnceLock::new();
static DICTIONARY: Mutex<Option<DictionaryStore>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn set_test_dictionary(directory: PathBuf) {
    let mut store = DICTIONARY.lock().unwrap();
    assert!(store.is_none());
    *store = Some(DictionaryStore::new(directory));
}

fn dictionary() -> Result<Option<Arc<Dictionary>>, HResult> {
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
        let root = if MODULE.load(Ordering::Relaxed).is_null() {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        } else {
            project_files::dll_root().map_err(|_| ffi::E_FAIL)?
        };
        *loaded = Some(DictionaryStore::for_root(&root).map_err(|_| ffi::E_FAIL)?);
    }
    loaded
        .as_mut()
        .ok_or(ffi::E_FAIL)?
        .refresh()
        .map(Some)
        .map_err(|_| ffi::E_FAIL)
}

#[repr(C)]
struct TextService {
    processor_vtbl: *const TextInputProcessorExVtbl,
    key_sink_vtbl: *const KeyEventSinkVtbl,
    composition_sink_vtbl: *const CompositionSinkVtbl,
    attribute_provider_vtbl: *const DisplayAttributeProviderVtbl,
    refs: AtomicU32,
    key_mgr: Raw,
    client_id: u32,
    focus_epoch: u32,
    session: Option<Session>,
    composition: CompositionState,
    window: CandidateWindow,
    mode_toast: CandidateWindow,
    language_bar: LanguageBar,
    candidate_ui: CandidateUi,
    toast_ui: ToastUi,
    toast_label: &'static str,
    toast_anchor: Option<Rect>,
    sandbox_hint_shown: bool,
    mouse_hook: Raw,
    shift_pending: bool,
    eaten_keys: [bool; 256],
}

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

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThreadId() -> u32;
}

unsafe fn install_mouse_hook(service: *mut TextService) {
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

unsafe fn remove_mouse_hook(service: *mut TextService) {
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

pub unsafe fn create(iid: *const Guid, out: *mut Raw) -> HResult {
    let service = Box::into_raw(Box::new(TextService {
        processor_vtbl: &PROCESSOR_VTBL,
        key_sink_vtbl: &KEY_SINK_VTBL,
        composition_sink_vtbl: &COMPOSITION_SINK_VTBL,
        attribute_provider_vtbl: &ATTRIBUTE_PROVIDER_VTBL,
        refs: AtomicU32::new(1),
        key_mgr: ptr::null_mut(),
        client_id: 0,
        focus_epoch: 0,
        session: None,
        composition: CompositionState::new(),
        window: CandidateWindow::new(),
        mode_toast: CandidateWindow::new(),
        language_bar: LanguageBar::new(),
        candidate_ui: CandidateUi::new(),
        toast_ui: ToastUi::new(),
        toast_label: "英",
        toast_anchor: None,
        sandbox_hint_shown: false,
        mouse_hook: ptr::null_mut(),
        shift_pending: false,
        eaten_keys: [false; 256],
    }));
    (*service)
        .window
        .set_click_handler(service.cast(), candidate_clicked);
    (*service)
        .mode_toast
        .set_timer_handler(service.cast(), toast_expired);
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let hr = processor_query(service.cast(), iid, out);
    processor_release(service.cast());
    hr
}

unsafe fn key_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, key_sink_vtbl))
        .cast()
}
unsafe fn composition_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, composition_sink_vtbl))
        .cast()
}
unsafe fn attribute_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, attribute_provider_vtbl))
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
    if *iid == ffi::IID_IUnknown
        || *iid == ffi::IID_ITfTextInputProcessor
        || *iid == ffi::IID_ITfTextInputProcessorEx
    {
        *out = this;
    } else if *iid == ffi::IID_ITfKeyEventSink {
        *out = ptr::addr_of_mut!((*object).key_sink_vtbl).cast();
    } else if *iid == ffi::IID_ITfCompositionSink {
        *out = ptr::addr_of_mut!((*object).composition_sink_vtbl).cast();
    } else if *iid == ffi::IID_ITfDisplayAttributeProvider {
        *out = ptr::addr_of_mut!((*object).attribute_provider_vtbl).cast();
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
        remove_mouse_hook(object);
        drop(Box::from_raw(object));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn key_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    processor_query(key_owner(this).cast(), iid, out)
}
unsafe extern "system" fn key_add_ref(this: Raw) -> u32 {
    processor_add_ref(key_owner(this).cast())
}
unsafe extern "system" fn key_release(this: Raw) -> u32 {
    processor_release(key_owner(this).cast())
}
unsafe extern "system" fn composition_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    processor_query(composition_owner(this).cast(), iid, out)
}
unsafe extern "system" fn composition_add_ref(this: Raw) -> u32 {
    processor_add_ref(composition_owner(this).cast())
}
unsafe extern "system" fn composition_release(this: Raw) -> u32 {
    processor_release(composition_owner(this).cast())
}
unsafe extern "system" fn attribute_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    processor_query(attribute_owner(this).cast(), iid, out)
}
unsafe extern "system" fn attribute_add_ref(this: Raw) -> u32 {
    processor_add_ref(attribute_owner(this).cast())
}
unsafe extern "system" fn attribute_release(this: Raw) -> u32 {
    processor_release(attribute_owner(this).cast())
}
unsafe extern "system" fn attribute_enumerate(_this: Raw, out: *mut Raw) -> HResult {
    display_attribute::enumerate(out)
}
unsafe extern "system" fn attribute_get_info(
    _this: Raw,
    guid: *const Guid,
    out: *mut Raw,
) -> HResult {
    display_attribute::get_info(guid, out)
}

unsafe extern "system" fn activate(this: Raw, manager: Raw, client_id: u32) -> HResult {
    activate_with_flags(this, manager, client_id, 0)
}

unsafe extern "system" fn activate_ex(
    this: Raw,
    manager: Raw,
    client_id: u32,
    flags: u32,
) -> HResult {
    activate_with_flags(this, manager, client_id, flags)
}

unsafe fn activate_with_flags(this: Raw, manager: Raw, client_id: u32, flags: u32) -> HResult {
    if manager.is_null() {
        return ffi::E_POINTER;
    }
    let service = this as *mut TextService;
    if !(*service).key_mgr.is_null() || client_id == 0 {
        return ffi::E_UNEXPECTED;
    }
    let dict = match dictionary() {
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
    (*service).session = Some(dict.map_or_else(Session::sandboxed, Session::new));
    let ascii = synchronize_modes(service);
    (*service).key_mgr = key_mgr;
    (*service).client_id = client_id;
    let sink = ptr::addr_of_mut!((*service).key_sink_vtbl).cast();
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).advise)(key_mgr, client_id, sink, 1);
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

unsafe extern "system" fn deactivate(this: Raw) -> HResult {
    let service = this as *mut TextService;
    cancel_pending(service, false);
    remove_mouse_hook(service);
    CandidateUi::detach(ptr::addr_of_mut!((*service).candidate_ui));
    ToastUi::detach(ptr::addr_of_mut!((*service).toast_ui));
    (*service).window.reset();
    (*service).mode_toast.reset();
    (*service).language_bar.detach();
    if (*service).composition.is_active() {
        composition::abandon(ptr::addr_of_mut!((*service).composition));
    }
    (*service).session = None;
    (*service).shift_pending = false;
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

unsafe fn render_window(service: *mut TextService, anchor: Option<Rect>) {
    let Some(session) = (*service).session.as_ref() else {
        (*service).window.reset();
        return;
    };
    if session.menu_open {
        (*service)
            .window
            .update_switches(&session.switch_items(), anchor);
    } else {
        (*service)
            .window
            .update(&session.candidates(), session.page(), anchor);
    }
}

unsafe fn update_window(service: *mut TextService, anchor: Option<Rect>, context: Raw) {
    let Some(snapshot) = (*service).session.clone() else {
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        (*service).window.reset();
        return;
    };
    let show = CandidateUi::update(
        ptr::addr_of_mut!((*service).candidate_ui),
        snapshot,
        context,
    );
    if show {
        render_window(service, anchor);
    } else {
        (*service).window.hide();
    }
}

unsafe fn reset_session_composition(service: *mut TextService) -> bool {
    let Some(session) = (*service).session.as_mut() else {
        return false;
    };
    let was_jyutping = session.reverse_exact().is_some();
    session.reset_composition();
    was_jyutping
}

unsafe fn cancel_pending(service: *mut TextService, show_return: bool) -> bool {
    let context = (*service).composition.context();
    if (*service).composition.is_active()
        && request_edit(service, context, Edit::CancelExternal).is_none()
    {
        return false;
    }
    let was_jyutping = reset_session_composition(service);
    let had_menu = (*service).session.as_mut().is_some_and(|session| {
        let open = session.menu_open;
        session.close_menu();
        open
    });
    if !context.is_null() || had_menu {
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        (*service).window.reset();
    }
    if show_return && was_jyutping {
        show_mode_toast(service, "倉頡模式", None);
    }
    true
}

unsafe fn perform_key(service: *mut TextService, context: Raw, key: Key) -> bool {
    if !context.is_null()
        && (*service).composition.is_active()
        && (*service).composition.context() != context
        && !cancel_pending(service, false)
    {
        return false;
    }
    if key == Key::ToggleMode {
        synchronize_modes(service);
    }
    let Some(mut next) = (*service).session.clone() else {
        return false;
    };
    if !next.is_composing() {
        next.refresh_converter();
    }
    // 選字時先提交使用者已看見的候選；下一次輸入再採用新版字庫。
    if !next.is_composing() || !matches!(key, Key::Select(_) | Key::Space) {
        if let Ok(Some(updated)) = dictionary() {
            next.update_dictionary(updated);
        }
    }
    if next.needs_local_phonetics(key) {
        let mut cache = DICTIONARY.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(store) = cache.as_mut() {
            next.set_fuzzy(store.fuzzy());
        }
    }
    let old_reverse = next.reverse_exact();
    let old_ascii = next.ascii_mode;
    let old_simplification = next.simplification;
    let old_startup = next.startup_ascii;
    let old_menu = next.menu_open;
    let outcome = next.handle(key);
    if !outcome.handled {
        return false;
    }
    let was_composing = (*service).composition.is_active();
    let mut anchor = if outcome.edit == Edit::None {
        if next.menu_open && !context.is_null() {
            request_edit(service, context, Edit::Inspect).flatten()
        } else {
            None
        }
    } else {
        if context.is_null() {
            return false;
        }
        match request_edit(service, context, outcome.edit) {
            Some(value) => value,
            None => return false,
        }
    };
    if !was_composing && next.is_composing() {
        (*service).window.reset();
    }
    if !old_menu && next.menu_open {
        (*service).window.reset();
    }
    let shared_change = if old_ascii != next.ascii_mode {
        Some(ModeAction::ToggleAscii)
    } else if old_simplification != next.simplification {
        Some(ModeAction::ToggleSimplification)
    } else if old_startup != next.startup_ascii {
        Some(ModeAction::ToggleStartup)
    } else {
        None
    };
    if let Some(action) = shared_change {
        let result = broker::modes(action);
        let shared = result.is_ok();
        if let Ok(modes) = result {
            next.set_modes(modes);
        }
        diagnostics::event(
            if shared { Level::Info } else { Level::Warning },
            "tsf",
            "mode_change",
            &[
                ("action", action as i64),
                ("ascii_mode", i64::from(next.ascii_mode)),
                ("simplified", i64::from(next.simplification)),
                ("startup_ascii", i64::from(next.startup_ascii)),
                ("shared", i64::from(shared)),
            ],
        );
    }
    let reverse = next.reverse_exact();
    let returned_to_cangjie = old_reverse.is_some() && reverse.is_none() && !next.ascii_mode;
    let new_ascii = next.ascii_mode;
    let new_simplification = next.simplification;
    let sandbox_hint =
        next.is_sandboxed() && !(*service).sandbox_hint_shown && matches!(key, Key::Letter(_));
    (*service).session = Some(next);
    if old_ascii != new_ascii {
        (*service).language_bar.set_ascii(new_ascii);
    }
    let toast_label = if old_ascii != new_ascii && key == Key::ToggleMode {
        Some(mode_label(new_ascii))
    } else if old_simplification != new_simplification && key == Key::ToggleSimplification {
        Some(if new_simplification { "簡" } else { "繁" })
    } else if key == Key::ToggleJyutping && old_reverse.is_none() && reverse.is_some() {
        Some("粵拼模式")
    } else if returned_to_cangjie {
        Some("倉頡模式")
    } else if key == Key::ToggleReverseExact && old_reverse != reverse {
        Some(if reverse == Some(true) {
            "精確拼音"
        } else {
            "模糊拼音"
        })
    } else if sandbox_hint {
        (*service).sandbox_hint_shown = true;
        Some("沙盒應用")
    } else {
        None
    };
    if let Some(label) = toast_label {
        if anchor.is_none() && !context.is_null() {
            anchor = request_edit(service, context, Edit::Inspect).flatten();
        }
        show_mode_toast(service, label, anchor);
    }
    update_window(service, anchor, context);
    if (*service).session.as_ref().is_some_and(|session| {
        session.is_composing()
            || (session.menu_open
                && CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui)))
    }) {
        install_mouse_hook(service);
    } else {
        remove_mouse_hook(service);
    }
    true
}

unsafe fn show_mode_toast(service: *mut TextService, label: &'static str, anchor: Option<Rect>) {
    (*service).mode_toast.hide();
    (*service).toast_label = label;
    (*service).toast_anchor = anchor;
    if ToastUi::begin(ptr::addr_of_mut!((*service).toast_ui), label) {
        (*service).mode_toast.show_toast(label, anchor);
    } else {
        (*service).mode_toast.start_mode_timer();
    }
}

unsafe fn mode_icon_clicked(owner: Raw) {
    let service = owner as *mut TextService;
    let context = current_context(service);
    let _ = perform_key(service, context, Key::ToggleMode);
}

unsafe fn candidate_clicked(owner: Raw, index: usize) {
    let service = owner as *mut TextService;
    let context = current_context(service);
    let _ = perform_key(service, context, Key::Select(index));
}

unsafe fn current_context(service: *mut TextService) -> Raw {
    let context = (*service).composition.context();
    if context.is_null() {
        CandidateUi::context(ptr::addr_of!((*service).candidate_ui))
    } else {
        context
    }
}

unsafe fn ui_set_selection(owner: Raw, index: usize) -> bool {
    let service = owner as *mut TextService;
    let Some(mut next) = (*service).session.clone() else {
        return false;
    };
    let Some(edit) = next.ui_set_selection(index) else {
        return false;
    };
    let mut anchor = None;
    if edit != Edit::None {
        let context = (*service).composition.context();
        let Some(result) = request_edit(service, context, edit) else {
            return false;
        };
        anchor = result;
    }
    (*service).session = Some(next.clone());
    CandidateUi::replace_snapshot(ptr::addr_of_mut!((*service).candidate_ui), next);
    if CandidateUi::show_allowed(ptr::addr_of!((*service).candidate_ui)) {
        render_window(service, anchor);
    }
    true
}

unsafe fn ui_finalize(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    let Some(session) = (*service).session.as_ref() else {
        return false;
    };
    let Some(index) = session.ui_selection() else {
        return false;
    };
    let position = if session.menu_open {
        index
    } else {
        index % PAGE_SIZE
    };
    let context = current_context(service);
    perform_key(service, context, Key::Select(position))
}

unsafe fn ui_abort(owner: Raw) -> bool {
    let service = owner as *mut TextService;
    let context = current_context(service);
    perform_key(service, context, Key::Escape)
}

unsafe fn ui_show(owner: Raw, show: bool) {
    let service = owner as *mut TextService;
    if show {
        render_window(service, None);
    } else {
        (*service).window.hide();
    }
}

unsafe fn toast_show(owner: Raw, show: bool) {
    let service = owner as *mut TextService;
    if show {
        (*service)
            .mode_toast
            .show_toast((*service).toast_label, (*service).toast_anchor);
    } else {
        (*service).mode_toast.hide();
        (*service).mode_toast.start_mode_timer();
    }
}

unsafe fn toast_expired(owner: Raw) {
    let service = owner as *mut TextService;
    ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
}

unsafe extern "system" fn on_set_focus(this: Raw, foreground: i32) -> HResult {
    let service = key_owner(this);
    (*service).focus_epoch = (*service).focus_epoch.wrapping_add(1);
    diagnostics::event(
        Level::Detail,
        "tsf",
        "focus",
        &[("foreground", i64::from(foreground != 0))],
    );
    if foreground == 0 {
        cancel_pending(service, false);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
        (*service).window.reset();
        (*service).mode_toast.reset();
        (*service).shift_pending = false;
        (*service).sandbox_hint_shown = false;
        (*service).eaten_keys.fill(false);
    } else {
        synchronize_modes(service);
    }
    ffi::S_OK
}

unsafe fn synchronize_modes(service: *mut TextService) -> bool {
    let Some(session) = (*service).session.as_mut() else {
        return true;
    };
    // 已顯示的候選跟組字保留一組模式。新焦點及下一次組字採用共用狀態。
    if !session.is_composing() {
        if let Ok(modes) = broker::modes(ModeAction::Read) {
            session.set_modes(modes);
        }
    }
    let ascii = session.ascii_mode;
    (*service).language_bar.set_ascii(ascii);
    ascii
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
    *eaten = 0;
    let service = key_owner(this);
    // 只預判按鍵。真正修改文件的工作由 OnKeyDown 執行。
    let action = observe_key_down(service, key);
    if !context.is_null() && (*service).client_id != 0 {
        if let (Some(action), Some(session)) = (action, (*service).session.as_ref()) {
            *eaten = session.accepts(action) as i32;
        }
    }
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
    let service = key_owner(this);
    *eaten = if shift_key(key) {
        ((*service).shift_pending && modifiers().can_toggle_shift()) as i32
    } else {
        (key < 256 && (*service).eaten_keys[key]) as i32
    };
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
    let service = key_owner(this);
    // 有些 TSF 宿主直接呼叫 OnKeyDown／OnKeyUp，不會先試探按鍵。
    let Some(action) = observe_key_down(service, key) else {
        return ffi::S_OK;
    };
    if perform_key(service, context, action) {
        *eaten = 1;
        if key < 256 {
            (*service).eaten_keys[key] = true;
        }
    }
    ffi::S_OK
}

unsafe fn observe_key_down(service: *mut TextService, key: usize) -> Option<Key> {
    let mods = modifiers();
    if shift_key(key) {
        (*service).shift_pending = mods.can_toggle_shift();
        return None;
    }
    (*service).shift_pending = false;
    synchronize_modes(service);
    let session = (*service).session.as_ref()?;
    translate_key(
        key,
        mods,
        session.is_composing() || (session.reverse_exact().is_some() && !session.menu_open),
        session.menu_open,
    )
}

unsafe extern "system" fn on_key_up(
    this: Raw,
    context: Raw,
    key: usize,
    _flags: isize,
    eaten: *mut i32,
) -> HResult {
    if eaten.is_null() {
        return ffi::E_POINTER;
    }
    let service = key_owner(this);
    *eaten = 0;
    if shift_key(key) {
        let pending = std::mem::replace(&mut (*service).shift_pending, false);
        if pending {
            let _ = perform_key(service, context, Key::ToggleMode);
        }
        // Shift down 已交給應用程式，release 也必須交還，避免黏鍵。
    } else if key < 256 && (*service).eaten_keys[key] {
        (*service).eaten_keys[key] = false;
        *eaten = 1;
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

unsafe extern "system" fn on_composition_terminated(
    this: Raw,
    cookie: u32,
    composition_ptr: Raw,
) -> HResult {
    let service = composition_owner(this);
    if composition::terminated(
        ptr::addr_of_mut!((*service).composition),
        composition_ptr,
        cookie,
    ) {
        let was_jyutping = reset_session_composition(service);
        (*service).window.reset();
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        if was_jyutping {
            show_mode_toast(service, "倉頡模式", None);
        }
    }
    ffi::S_OK
}

#[repr(C)]
struct EditSession {
    vtbl: *const EditSessionVtbl,
    refs: AtomicU32,
    context: Raw,
    service: *mut TextService,
    edit: Edit,
    trace_id: u32,
    anchor: Option<Rect>,
}

static EDIT_VTBL: EditSessionVtbl = EditSessionVtbl {
    base: UnknownVtbl {
        query: edit_query,
        add_ref: edit_add_ref,
        release: edit_release,
    },
    do_edit_session,
};

unsafe fn request_edit(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
) -> Option<Option<Rect>> {
    let text = match edit {
        Edit::Commit(text) => text,
        Edit::CommitCandidate(text) => {
            if text.len() >= scintilla::MIN_BATCH_BYTES
                && replace_in_notepad_plus_plus(service, context, &text)
            {
                return Some(None);
            }
            text
        }
        edit => return request_edit_session(service, context, edit),
    };
    if text.contains(['\n', '\r'])
        && !is_notepad_plus_plus()
        && (*service).composition.context() == context
        && !context.is_null()
    {
        let original = (*service).composition.original()?;
        let _context = ffi::ComPtr::retain(context);
        let focus_epoch = (*service).focus_epoch;
        // 結束組字後再整段插入。富文字網頁的 DOM 在 IME compositionend 期間
        // 重新整理多個段落時，可能把換行前的字元移到文字末尾。
        if request_edit_session(service, context, Edit::PrepareMultiline).is_some() {
            let same_focus = focus_epoch == (*service).focus_epoch;
            if same_focus {
                if let Some(anchor) = request_edit_session(service, context, Edit::Insert(text)) {
                    if focus_epoch == (*service).focus_epoch {
                        let _ = request_edit_session(service, context, Edit::ConfirmMultilineCaret);
                    }
                    (*service).composition.forget_inserted_range();
                    return Some(anchor);
                }
            }
            let restored = original.is_empty()
                || request_edit_session(service, context, Edit::RestoreSelection(original))
                    .is_some();
            diagnostics::event(
                if restored {
                    Level::Warning
                } else {
                    Level::Error
                },
                "edit",
                "multiline_interrupted",
                &[
                    ("same_focus", i64::from(same_focus)),
                    ("restored", i64::from(restored)),
                ],
            );
            // 準備階段已離開組字。吸收選字按鍵，避免數字漏入文件。
            return Some(None);
        }
    }
    request_edit_session(service, context, Edit::Commit(text))
}

unsafe fn replace_in_notepad_plus_plus(
    service: *mut TextService,
    context: Raw,
    text: &str,
) -> bool {
    let composition = &(*service).composition;
    if composition.context() != context
        || !composition.original().is_some_and(|text| text.is_empty())
    {
        return false;
    }
    let Some(target) = scintilla::Selection::focused() else {
        return false;
    };
    let Ok(text) = CString::new(text) else {
        return false;
    };
    let focus_epoch = (*service).focus_epoch;
    let prepared = request_edit_session(service, context, Edit::Cancel).is_some();
    let same_focus = focus_epoch == (*service).focus_epoch;
    let same_target = scintilla::Selection::focused() == Some(target);
    if !prepared && same_focus && same_target && (*service).composition.context() == context {
        return false; // 原組字仍可使用一般 TSF 提交。
    }
    if prepared && same_focus && same_target {
        target.replace(&text);
    } else {
        diagnostics::event(
            Level::Warning,
            "edit",
            "scintilla_interrupted",
            &[
                ("prepared", i64::from(prepared)),
                ("same_focus", i64::from(same_focus)),
                ("same_target", i64::from(same_target)),
            ],
        );
    }
    true
}

// Scintilla 可原樣替換組字範圍；單次編輯避免額外的文字更新。
fn is_notepad_plus_plus() -> bool {
    static MATCHES: OnceLock<bool> = OnceLock::new();
    *MATCHES.get_or_init(|| {
        std::env::current_exe().ok().is_some_and(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("notepad++.exe"))
        })
    })
}

unsafe fn request_edit_session(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
) -> Option<Option<Rect>> {
    if context.is_null() || (*service).client_id == 0 {
        return None;
    }
    static EDIT_ID: AtomicU32 = AtomicU32::new(1);
    static FAILED_EDIT: WarningLimit = WarningLimit::new();
    let trace_id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    let operation = match edit {
        Edit::None => "none",
        Edit::Inspect => "inspect",
        Edit::Preedit(_) => "preedit",
        Edit::Insert(_) => "insert",
        Edit::Commit(_) | Edit::CommitCandidate(_) => "commit",
        Edit::PrepareMultiline => "prepare_multiline",
        Edit::ConfirmMultilineCaret => "confirm_multiline_caret",
        Edit::RestoreSelection(_) => "restore_selection",
        Edit::Cancel => "cancel",
        Edit::CancelExternal => "cancel_external",
    };
    let started = Instant::now();
    ffi::add_ref(context);
    processor_add_ref(service.cast());
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let session = Box::into_raw(Box::new(EditSession {
        vtbl: &EDIT_VTBL,
        refs: AtomicU32::new(1),
        context,
        service,
        edit,
        trace_id,
        anchor: None,
    }));
    let mut result = ffi::E_FAIL;
    let hr = (ffi::vtable::<ContextVtbl>(context).request_edit_session)(
        context,
        (*service).client_id,
        session.cast(),
        ffi::TF_ES_SYNC
            | if (*session).edit == Edit::Inspect {
                ffi::TF_ES_READ
            } else {
                ffi::TF_ES_READWRITE
            },
        &mut result,
    );
    let anchor = (*session).anchor;
    ffi::release(session.cast());
    let ok = hr >= 0 && result >= 0;
    let elapsed = started.elapsed();
    let slow = elapsed.as_millis() >= 250;
    if ok || FAILED_EDIT.ready() {
        diagnostics::event(
            if ok && !slow {
                Level::Detail
            } else {
                Level::Warning
            },
            "edit",
            operation,
            &[
                ("edit_id", i64::from(trace_id)),
                ("request_hr", diagnostics::hresult(hr)),
                ("session_hr", diagnostics::hresult(result)),
                ("anchor", i64::from(anchor.is_some())),
                ("elapsed_ms", diagnostics::millis(elapsed)),
            ],
        );
    }
    if ok {
        Some(anchor)
    } else {
        None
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
        processor_release((*edit).service.cast());
        drop(Box::from_raw(edit));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn do_edit_session(this: Raw, cookie: u32) -> HResult {
    let edit = this as *mut EditSession;
    let service = (*edit).service;
    let sink = ptr::addr_of_mut!((*service).composition_sink_vtbl).cast();
    match composition::apply(
        ptr::addr_of_mut!((*service).composition),
        (*edit).context,
        cookie,
        sink,
        &(*edit).edit,
        (*edit).trace_id,
    ) {
        Ok(anchor) => {
            (*edit).anchor = anchor;
            ffi::S_OK
        }
        Err(hr) => hr,
    }
}
