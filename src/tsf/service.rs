//! TSF 文字服務：按鍵、組字生命週期及原生候選窗。
mod edit;
mod keys;
mod mouse;
mod scintilla;

use std::collections::VecDeque;
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use super::candidate_window::CandidateWindow;
use super::composition::{self, CompositionState};
use super::display_attribute;
use super::ffi::{
    self, ComPtr, CompositionSinkVtbl, DisplayAttributeProviderVtbl, Guid, HResult,
    KeyEventSinkVtbl, KeyStrokeMgrVtbl, Raw, Rect, TextInputProcessorExVtbl, UnknownVtbl,
};
use super::language_bar::{mode_label, LanguageBar};
use super::ui_element::{Callbacks as UiCallbacks, CandidateUi, ToastUi};
use crate::broker::{self, ModeAction};
use crate::diagnostics::{self, Level};
use crate::dictionary::{Dictionary, DictionaryStore};
use crate::engine::{Edit, Key, Session, PAGE_SIZE};
use crate::win32::{GetFocus, GetForegroundWindow};
use crate::{project_files, MODULE, OBJECTS};
use edit::request_edit;
use keys::{modifiers, shift_key, translate_key};
use mouse::{install_mouse_hook, remove_mouse_hook};

const DISMISS_MENU: usize = 1;
const REPLAY_KEYS: usize = 2;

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
    menu_mouse_hook: Raw,
    deferred: Option<DeferredInput>,
    shift_pending: bool,
    eaten_keys: [bool; 256],
}

struct DeferredInput {
    id: u32,
    context: ComPtr,
    focus_epoch: u32,
    focus_window: Raw,
    foreground: Raw,
    transition: Option<(Key, Session, KeyState)>,
    keys: VecDeque<Key>,
}

impl DeferredInput {
    unsafe fn has_focus(&self, service: *const TextService) -> bool {
        self.focus_epoch == (*service).focus_epoch
            && self.focus_window == GetFocus()
            && self.foreground == GetForegroundWindow()
    }
}

struct KeyState {
    ascii: bool,
    simplified: bool,
    startup: bool,
    menu: bool,
    reverse: Option<bool>,
    composing: bool,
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
        menu_mouse_hook: ptr::null_mut(),
        deferred: None,
        shift_pending: false,
        eaten_keys: [false; 256],
    }));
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
    (*service).key_mgr = key_mgr;
    (*service).client_id = client_id;
    let sink = ptr::addr_of_mut!((*service).key_sink_vtbl).cast();
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).advise)(key_mgr, client_id, sink, 1);
    let ascii = synchronize_modes(service);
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
    cancel_pending(service);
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
    (*service)
        .mode_toast
        .reposition_toast((*service).window.visible_rect());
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

unsafe fn cancel_pending(service: *mut TextService) -> bool {
    let had_deferred = (*service).deferred.take().is_some();
    let context = (*service).composition.context();
    if (*service).composition.is_active()
        && request_edit(service, context, Edit::CancelExternal).is_none()
    {
        return false;
    }
    let had_menu = (*service).session.as_mut().is_some_and(|session| {
        session.reset_preedit();
        session.close_menu()
    });
    if !context.is_null() || had_menu || had_deferred {
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        (*service).window.reset();
    }
    true
}

unsafe fn cancel_from_click(service: *mut TextService) {
    let context = (*service).composition.context();
    let jyutping = !context.is_null()
        && (*service)
            .session
            .as_ref()
            .is_some_and(|session| session.reverse_exact().is_some());
    let context = jyutping.then(|| ComPtr::retain(context));
    if cancel_pending(service) {
        if let Some(context) = context {
            perform_key(service, context.as_raw(), Key::Escape);
        }
    }
}

unsafe fn perform_key(service: *mut TextService, context: Raw, key: Key) -> bool {
    // 滑鼠選字或 TSF UI 回呼提供的 context 也必須跨過候選與組字結束。
    let _context = (!context.is_null()).then(|| ComPtr::retain(context));
    if let Some(pending) = (*service).deferred.as_mut() {
        if pending.context.as_raw() != context || !pending.has_focus(service) {
            (*service).deferred.take();
        } else if pending.transition.is_some() {
            // 組字寫入排隊時，保留同一文件後續的選字或按鍵順序。
            if pending.keys.len() < 64 {
                pending.keys.push_back(key);
                return true;
            }
            (*service).deferred.take();
            diagnostics::event(Level::Warning, "edit", "preedit_queue_full", &[]);
        } else {
            let id = pending.id;
            replay_keys(service, id);
            if (*service).deferred.is_some() {
                return perform_key(service, context, key);
            }
        }
    }
    if !context.is_null()
        && (*service).composition.is_active()
        && (*service).composition.context() != context
        && !cancel_pending(service)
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
    let previous = KeyState {
        reverse: next.reverse_exact(),
        ascii: next.ascii_mode,
        simplified: next.simplification,
        startup: next.startup_ascii,
        menu: next.menu_open,
        composing: (*service).composition.is_active(),
    };
    let outcome = next.handle(key);
    if !outcome.handled {
        return false;
    }
    let anchor = if outcome.edit == Edit::None {
        if next.menu_open && !context.is_null() {
            request_edit(service, context, Edit::Inspect).flatten()
        } else {
            None
        }
    } else {
        if context.is_null() {
            return false;
        }
        if matches!(outcome.edit, Edit::Preedit(_)) {
            let focus_epoch = (*service).focus_epoch;
            let focus_window = GetFocus();
            let foreground = GetForegroundWindow();
            match edit::request_preedit(service, context, outcome.edit.clone()) {
                edit::Preedit::Applied(anchor) => anchor,
                edit::Preedit::Retry(id)
                    if (*service).focus_epoch == focus_epoch
                        && GetFocus() == focus_window
                        && GetForegroundWindow() == foreground =>
                {
                    (*service).deferred = Some(DeferredInput {
                        id,
                        context: ComPtr::retain(context),
                        focus_epoch,
                        focus_window,
                        foreground,
                        transition: Some((key, next, previous)),
                        keys: VecDeque::new(),
                    });
                    let accepted = edit::retry_preedit(service, context, outcome.edit, id);
                    update_mouse_watch(service);
                    return accepted;
                }
                _ => return false,
            }
        } else {
            let Some(anchor) = request_edit(service, context, outcome.edit) else {
                return false;
            };
            anchor
        }
    };
    complete_key(service, context, key, next, previous, anchor, true);
    true
}

unsafe fn complete_key(
    service: *mut TextService,
    context: Raw,
    key: Key,
    mut next: Session,
    previous: KeyState,
    mut anchor: Option<Rect>,
    inspect_anchor: bool,
) {
    if (!previous.composing && next.is_composing()) || (!previous.menu && next.menu_open) {
        (*service).window.reset();
    }
    let shared_change = if previous.ascii != next.ascii_mode {
        Some(ModeAction::ToggleAscii)
    } else if previous.simplified != next.simplification {
        Some(ModeAction::ToggleSimplification)
    } else if previous.startup != next.startup_ascii {
        Some(ModeAction::ToggleStartup)
    } else if previous.reverse != next.reverse_exact() {
        Some(ModeAction::for_reverse_mode(next.reverse_exact()))
    } else {
        None
    };
    let mut shared_ascii_changed = false;
    if let Some(action) = shared_change {
        let result = broker::modes(action);
        let shared = result.is_ok();
        shared_ascii_changed = shared && matches!(action, ModeAction::ToggleAscii);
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
                ("jyutping", i64::from(next.reverse_exact().is_some())),
                ("shared", i64::from(shared)),
            ],
        );
    }
    let reverse = next.reverse_exact();
    let returned_to_cangjie = previous.reverse.is_some() && reverse.is_none() && !next.ascii_mode;
    let new_ascii = next.ascii_mode;
    let new_simplification = next.simplification;
    let sandbox_hint =
        next.is_sandboxed() && !(*service).sandbox_hint_shown && matches!(key, Key::Letter(_));
    (*service).session = Some(next);
    if previous.ascii != new_ascii {
        (*service).language_bar.set_ascii(new_ascii);
    }
    if shared_ascii_changed {
        (*service)
            .language_bar
            .broadcast_ascii((*service).client_id, new_ascii);
    }
    let toast_label = if previous.ascii != new_ascii && key == Key::ToggleMode {
        Some(mode_label(new_ascii))
    } else if previous.simplified != new_simplification && key == Key::ToggleSimplification {
        Some(if new_simplification { "簡" } else { "繁" })
    } else if key == Key::ToggleJyutping && previous.reverse.is_none() && reverse.is_some() {
        Some("粵拼模式")
    } else if returned_to_cangjie {
        Some("倉頡模式")
    } else if key == Key::ToggleReverseExact && previous.reverse != reverse {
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
    if toast_label.is_some() && anchor.is_none() && inspect_anchor && !context.is_null() {
        anchor = request_edit(service, context, Edit::Inspect).flatten();
    }
    update_window(service, anchor, context);
    if let Some(label) = toast_label {
        show_mode_toast(service, label, anchor, context);
    }
    update_mouse_watch(service);
}

unsafe fn update_mouse_watch(service: *mut TextService) {
    let menu = (*service)
        .session
        .as_ref()
        .is_some_and(|session| session.menu_open)
        && (*service).window.visible_rect().is_some();
    if menu || (*service).composition.is_active() || (*service).deferred.is_some() {
        install_mouse_hook(service, menu);
    } else {
        remove_mouse_hook(service);
    }
}

unsafe fn window_event(owner: Raw, kind: usize, token: isize) {
    let service = owner as *mut TextService;
    match kind {
        DISMISS_MENU if (*service).menu_mouse_hook == token as Raw && token != 0 => {
            cancel_pending(service);
        }
        REPLAY_KEYS => replay_keys(service, token as u32),
        _ => {}
    }
}

unsafe fn replay_keys(service: *mut TextService, id: u32) {
    if (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| id == pending.id && pending.transition.is_none())
    {
        let pending = (*service).deferred.take().expect("已檢查等候中的按鍵");
        for &key in &pending.keys {
            if !pending.has_focus(service) {
                break;
            }
            perform_key(service, pending.context.as_raw(), key);
        }
    }
}

unsafe fn is_pending_preedit(service: *mut TextService, id: u32) -> bool {
    (*service).deferred.as_ref().is_some_and(|pending| {
        id == pending.id && pending.transition.is_some() && pending.has_focus(service)
    })
}

unsafe fn discard_pending_preedit(service: *mut TextService, id: u32) -> bool {
    if (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| id == pending.id && pending.transition.is_some())
    {
        (*service).deferred.take();
        update_mouse_watch(service);
        true
    } else {
        false
    }
}

unsafe fn finish_pending_preedit(
    service: *mut TextService,
    context: Raw,
    id: u32,
    result: Result<Option<Rect>, HResult>,
) {
    if !is_pending_preedit(service, id) {
        return;
    }
    let mut pending = (*service).deferred.take().expect("已檢查等候中的組字");
    let (key, next, previous) = pending.transition.take().expect("等候中的組字");
    if let Ok(anchor) = result {
        complete_key(service, context, key, next, previous, anchor, false);
        if !pending.keys.is_empty() && pending.has_focus(service) {
            (*service).deferred = Some(pending);
            if (*service).window.ensure_window() {
                (*service).window.post_event(REPLAY_KEYS, id as isize);
            }
        }
    } else {
        update_mouse_watch(service);
    }
}

unsafe fn show_mode_toast(
    service: *mut TextService,
    label: &'static str,
    anchor: Option<Rect>,
    context: Raw,
) {
    (*service).mode_toast.hide();
    (*service).toast_label = label;
    (*service).toast_anchor = anchor;
    if ToastUi::begin(ptr::addr_of_mut!((*service).toast_ui), label, context) {
        (*service)
            .mode_toast
            .show_toast(label, anchor, (*service).window.visible_rect());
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
        (*service).mode_toast.show_toast(
            (*service).toast_label,
            (*service).toast_anchor,
            (*service).window.visible_rect(),
        );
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
        cancel_pending(service);
        remove_mouse_hook(service);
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
        if let (Some(action), Some(session)) = (action, session_for_keys(service)) {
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
    let session = session_for_keys(service)?;
    translate_key(
        key,
        mods,
        session.is_composing() || (session.reverse_exact().is_some() && !session.menu_open),
        session.menu_open,
    )
}

unsafe fn session_for_keys<'a>(service: *mut TextService) -> Option<&'a Session> {
    (*service)
        .deferred
        .as_ref()
        .and_then(|pending| pending.transition.as_ref().map(|(_, next, _)| next))
        .or((*service).session.as_ref())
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
        (*service).deferred.take();
        if let Some(session) = (*service).session.as_mut() {
            session.reset_preedit();
        }
        (*service).window.reset();
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
    }
    ffi::S_OK
}
