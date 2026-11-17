//! TSF 文字服務：按鍵、組字生命週期及原生候選窗。
use std::cell::Cell;
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::candidate_window::CandidateWindow;
use crate::composition::{self, CompositionState};
use crate::dictionary_store::DictionaryStore;
use crate::display_attribute;
use crate::engine::{Dictionary, Edit, Key, Session, Switch};
use crate::ffi::{
    self, CompositionSinkVtbl, ContextVtbl, DisplayAttributeProviderVtbl, EditSessionVtbl, Guid,
    HResult, KeyEventSinkVtbl, KeyStrokeMgrVtbl, Raw, Rect, TextInputProcessorExVtbl, UnknownVtbl,
};
use crate::language_bar::LanguageBar;
use crate::toast_element::ToastUi;
use crate::ui_element::{Callbacks as UiCallbacks, CandidateUi};
use crate::{registration, MODULE, OBJECTS};

enum DictionarySource {
    Local(Mutex<DictionaryStore>),
    Sandboxed(Arc<Dictionary>),
}

static DICTIONARY: OnceLock<Result<DictionarySource, String>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn set_test_dictionary(directory: PathBuf) {
    assert!(DICTIONARY
        .set(Ok(DictionarySource::Local(Mutex::new(
            DictionaryStore::new(directory)
        ))))
        .is_ok());
}

fn dictionary() -> Result<Arc<Dictionary>, HResult> {
    let loaded = DICTIONARY.get_or_init(|| {
        if crate::broker::is_appcontainer()? {
            return Ok(DictionarySource::Sandboxed(Arc::new(Dictionary::remote())));
        }
        let root = if MODULE.load(Ordering::Relaxed).is_null() {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        } else {
            let dll = unsafe { registration::module_path() }
                .map_err(|_| "無法取得 DLL 路徑".to_owned())?;
            PathBuf::from(dll)
                .parent()
                .and_then(|p| p.parent())
                .ok_or_else(|| "無法定位專案資料目錄".to_owned())?
                .to_path_buf()
        };
        Ok(DictionarySource::Local(Mutex::new(DictionaryStore::new(
            root.join("data"),
        ))))
    });
    match loaded.as_ref().map_err(|_| ffi::E_FAIL)? {
        DictionarySource::Local(cache) => cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .refresh()
            .map_err(|_| ffi::E_FAIL),
        DictionarySource::Sandboxed(dictionary) => Ok(dictionary.clone()),
    }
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
    session: Option<Session>,
    composition: CompositionState,
    window: CandidateWindow,
    mode_toast: CandidateWindow,
    language_bar: LanguageBar,
    candidate_ui: CandidateUi,
    toast_ui: ToastUi,
    ui_less: bool,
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
        // 僅監看目前 UI 執行緒已取出的訊息，並在組字結束時立即移除。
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
        session: None,
        composition: CompositionState::new(),
        window: CandidateWindow::new(),
        mode_toast: CandidateWindow::new(),
        language_bar: LanguageBar::new(),
        candidate_ui: CandidateUi::new(),
        toast_ui: ToastUi::new(),
        ui_less: false,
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
        Err(hr) => return hr,
    };
    let key_mgr = match ffi::query(manager, &ffi::IID_ITfKeystrokeMgr) {
        Ok(value) => value,
        Err(hr) => return hr,
    };
    (*service).session = Some(Session::new(dict));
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
        (*service).ui_less = flags & 0x4 != 0;
        (*service).candidate_ui.attach(
            manager,
            UiCallbacks {
                owner: service.cast(),
                set_selection: ui_set_selection,
                finalize: ui_finalize,
                abort: ui_abort,
                show: ui_show,
            },
            (*service).ui_less,
        );
        if (*service).ui_less && !(*service).candidate_ui.has_manager() {
            CandidateUi::detach(ptr::addr_of_mut!((*service).candidate_ui));
            let _ = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).unadvise)(key_mgr, client_id);
            (*service).session = None;
            (*service).key_mgr = ptr::null_mut();
            (*service).client_id = 0;
            ffi::release(key_mgr);
            return ffi::E_NOINTERFACE;
        }
        (*service)
            .toast_ui
            .attach(manager, service.cast(), toast_show, (*service).ui_less);
        (*service)
            .language_bar
            .attach(manager, service.cast(), mode_icon_clicked, true);
    }
    hr
}

unsafe extern "system" fn deactivate(this: Raw) -> HResult {
    let service = this as *mut TextService;
    cancel_pending(service, false);
    remove_mouse_hook(service);
    CandidateUi::detach(ptr::addr_of_mut!((*service).candidate_ui));
    ToastUi::detach(ptr::addr_of_mut!((*service).toast_ui));
    (*service).ui_less = false;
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
    let hr = (ffi::vtable::<KeyStrokeMgrVtbl>(key_mgr).unadvise)(key_mgr, client_id);
    ffi::release(key_mgr);
    hr
}

#[derive(Clone, Copy, Default)]
struct Modifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    win: bool,
    caps: bool,
}

fn modifiers() -> Modifiers {
    unsafe {
        Modifiers {
            shift: ffi::GetKeyState(0x10) < 0,
            ctrl: ffi::GetKeyState(0x11) < 0,
            alt: ffi::GetKeyState(0x12) < 0,
            win: ffi::GetKeyState(0x5b) < 0 || ffi::GetKeyState(0x5c) < 0,
            caps: ffi::GetKeyState(0x14) & 1 != 0,
        }
    }
}

fn shift_key(key: usize) -> bool {
    matches!(key, 0x10 | 0xa0 | 0xa1)
}

fn symbol_for_key(key: usize, shift: bool) -> Option<char> {
    let (plain, shifted) = match key {
        0x30..=0x39 => {
            let index = key - 0x30;
            return Some(if shift {
                b")!@#$%^&*("[index]
            } else {
                b'0' + index as u8
            } as char);
        }
        0x60..=0x69 => return Some((b'0' + (key - 0x60) as u8) as char),
        0xba => (';', ':'),
        0xbb => ('=', '+'),
        0xbc => (',', '<'),
        0xbd => ('-', '_'),
        0xbe => ('.', '>'),
        0xbf => ('/', '?'),
        0xc0 => ('`', '~'),
        0xdb => ('[', '{'),
        0xdc => ('\\', '|'),
        0xdd => (']', '}'),
        0xde => ('\'', '"'),
        0x6a => ('*', '*'),
        0x6b => ('+', '+'),
        0x6d => ('-', '-'),
        0x6e => ('.', '.'),
        0x6f => ('/', '/'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}

fn translate_key(
    key: usize,
    modifiers: Modifiers,
    composing: bool,
    menu_open: bool,
) -> Option<Key> {
    let Modifiers {
        shift,
        ctrl,
        alt,
        win,
        caps,
    } = modifiers;
    // 繁簡快捷鍵在組字中也要先於其他組字按鍵限制處理。
    if ctrl && !shift && !alt && !win && key == 0xbf {
        return Some(Key::ToggleSimplification);
    }
    if !shift && !alt && !win && key == 0xc0 {
        if ctrl {
            return Some(Key::ToggleReverseExact);
        }
        if !menu_open {
            return Some(Key::ToggleJyutping);
        }
    }
    if !ctrl && !shift && !alt && !win && key == 0x73 && !composing {
        return Some(Key::Menu);
    }
    if composing {
        // Caps Lock 必須交給系統切換狀態；單獨 Shift 由 key sink 處理。
        if key == 0x14 || shift_key(key) {
            return None;
        }
        if ctrl || alt || win {
            return Some(Key::Block);
        }
        if (0x41..=0x5a).contains(&key) {
            let lower = (key as u8 + (b'a' - b'A')) as char;
            return Some(Key::Letter(if shift ^ caps {
                lower.to_ascii_uppercase()
            } else {
                lower
            }));
        }
        if shift {
            return Some(Key::Block);
        }
        return Some(match key {
            0x08 => Key::Backspace,
            0x1b => Key::Escape,
            0x0d => Key::Enter,
            0x20 => Key::Space,
            0x31 => Key::Select(0),
            0x32 => Key::Select(1),
            0x25 | 0x26 => Key::Previous,
            0x27 | 0x28 => Key::Next,
            _ => Key::Block,
        });
    }
    if ctrl && shift && !alt && !win && key == 0x32 {
        return Some(Key::ToggleMode);
    }
    if ctrl && shift && !alt && !win && key == 0x33 {
        return Some(Key::ToggleOption(Switch::FullShape));
    }
    if ctrl && shift && !alt && !win && key == 0x34 {
        return Some(Key::ToggleOption(Switch::Simplification));
    }
    if win {
        return None;
    }
    if menu_open {
        if ctrl || alt || shift {
            return None;
        }
        return Some(match key {
            0x31..=0x36 => Key::Select(key - 0x31),
            0x61..=0x66 => Key::Select(key - 0x61),
            0x1b => Key::Escape,
            0x0d => Key::Enter,
            0x20 => Key::Space,
            0x25 | 0x26 => Key::Previous,
            0x27 | 0x28 => Key::Next,
            0x21 => Key::PreviousPage,
            0x22 => Key::NextPage,
            _ => Key::Block,
        });
    }
    if ctrl || alt {
        return None;
    }
    if (0x41..=0x5a).contains(&key) {
        let lower = (key as u8 + (b'a' - b'A')) as char;
        return Some(Key::Letter(if shift ^ caps {
            lower.to_ascii_uppercase()
        } else {
            lower
        }));
    }
    if key == 0x20 {
        Some(Key::Space)
    } else {
        symbol_for_key(key, shift).map(Key::Symbol)
    }
}

unsafe fn render_window(service: *mut TextService, anchor: Option<Rect>) {
    let Some(session) = (*service).session.as_ref() else {
        (*service).window.reset();
        return;
    };
    let candidates = session.candidates();
    let page = session.page();
    if session.menu_open {
        (*service)
            .window
            .update_switches(&session.switch_items(), anchor);
    } else {
        (*service).window.update(&candidates, page, anchor);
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
    if !context.is_null() {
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
    let Some(mut next) = (*service).session.clone() else {
        return false;
    };
    // 選字時先提交使用者已看見的候選；下一次輸入再採用新版字庫。
    if !next.is_composing() || !matches!(key, Key::Select(_) | Key::Space) {
        if let Ok(updated) = dictionary() {
            next.update_dictionary(updated);
        }
    }
    if next.needs_local_phonetics(key) {
        if let Some(Ok(DictionarySource::Local(store))) = DICTIONARY.get() {
            next.set_fuzzy(
                store
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .fuzzy(),
            );
        }
    }
    let old_reverse = next.reverse_exact();
    let old_ascii = next.ascii_mode;
    let old_simplification = next.simplification;
    let old_menu = next.menu_open;
    let outcome = next.handle(key);
    if !outcome.handled {
        return false;
    }
    let reverse = next.reverse_exact();
    let returned_to_cangjie = old_reverse.is_some() && reverse.is_none() && !next.ascii_mode;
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
    let new_ascii = next.ascii_mode;
    let new_simplification = next.simplification;
    let sandbox_hint =
        next.is_sandboxed() && !(*service).sandbox_hint_shown && matches!(key, Key::Letter(_));
    let composing = next.is_composing();
    (*service).session = Some(next);
    if composing {
        install_mouse_hook(service);
    } else {
        remove_mouse_hook(service);
    }
    if old_ascii != new_ascii {
        (*service).language_bar.set_ascii(new_ascii);
    }
    let toast_label = if old_ascii != new_ascii && key == Key::ToggleMode {
        Some(if new_ascii { "英" } else { "中" })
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
    let position = if session.menu_open { index } else { index % 2 };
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
    if foreground == 0 {
        let service = key_owner(this);
        cancel_pending(service, false);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
        (*service).window.reset();
        (*service).mode_toast.reset();
        if let Some(session) = (*service).session.as_mut() {
            session.close_menu();
        }
        (*service).shift_pending = false;
        (*service).sandbox_hint_shown = false;
        (*service).eaten_keys.fill(false);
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
    *eaten = 0;
    let service = key_owner(this);
    let mods = modifiers();
    if shift_key(key) {
        (*service).shift_pending = !mods.ctrl && !mods.alt && !mods.win;
        return ffi::S_OK;
    }
    (*service).shift_pending = false;
    if context.is_null() || (*service).client_id == 0 {
        return ffi::S_OK;
    }
    if let Some(session) = (*service).session.as_ref() {
        if let Some(action) = translate_key(
            key,
            mods,
            session.is_composing() || (session.reverse_exact().is_some() && !session.menu_open),
            session.menu_open,
        ) {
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
    let mods = modifiers();
    *eaten = if shift_key(key) {
        ((*service).shift_pending && !mods.ctrl && !mods.alt && !mods.win) as i32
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
    let mods = modifiers();
    // 有些 TSF 宿主直接呼叫 OnKeyDown／OnKeyUp，不會先試探按鍵。
    if shift_key(key) {
        (*service).shift_pending = !mods.ctrl && !mods.alt && !mods.win;
        return ffi::S_OK;
    }
    (*service).shift_pending = false;
    let Some(session) = (*service).session.as_ref() else {
        return ffi::S_OK;
    };
    let Some(action) = translate_key(
        key,
        mods,
        session.is_composing() || (session.reverse_exact().is_some() && !session.menu_open),
        session.menu_open,
    ) else {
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
    if context.is_null() || (*service).client_id == 0 {
        return None;
    }
    ffi::add_ref(context);
    processor_add_ref(service.cast());
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let session = Box::into_raw(Box::new(EditSession {
        vtbl: &EDIT_VTBL,
        refs: AtomicU32::new(1),
        context,
        service,
        edit,
        anchor: None,
    }));
    let mut result = ffi::E_FAIL;
    let hr = (ffi::vtable::<ContextVtbl>(context).request_edit_session)(
        context,
        (*service).client_id,
        session.cast(),
        ffi::TF_ES_SYNC
            | if (*session).edit == Edit::Inspect {
                0x2
            } else {
                ffi::TF_ES_READWRITE
            },
        &mut result,
    );
    let anchor = (*session).anchor;
    ffi::release(session.cast());
    if hr >= 0 && result >= 0 {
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
    ) {
        Ok(anchor) => {
            (*edit).anchor = anchor;
            ffi::S_OK
        }
        Err(hr) => hr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn control_slash_toggles_simplification_during_and_outside_composition() {
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (composing, menu_open) in [(false, false), (true, false), (false, true)] {
            assert_eq!(
                translate_key(0xbf, control, composing, menu_open),
                Some(Key::ToggleSimplification)
            );
        }
        assert_eq!(
            translate_key(
                0xbf,
                Modifiers {
                    alt: true,
                    ..control
                },
                true,
                false
            ),
            Some(Key::Block)
        );
        assert_eq!(
            translate_key(
                0x33,
                Modifiers {
                    shift: true,
                    ..control
                },
                false,
                false
            ),
            Some(Key::ToggleOption(Switch::FullShape))
        );
        assert_eq!(
            translate_key(
                0x34,
                Modifiers {
                    shift: true,
                    ..control
                },
                false,
                false
            ),
            Some(Key::ToggleOption(Switch::Simplification))
        );
    }

    #[test]
    fn composing_keys_are_limited_without_changing_inactive_shortcuts() {
        assert_eq!(
            translate_key(0x41, Modifiers::default(), false, false),
            Some(Key::Letter('a'))
        );
        assert_eq!(
            translate_key(
                0x41,
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                false,
                false
            ),
            Some(Key::Letter('A'))
        );
        assert_eq!(
            translate_key(
                0x32,
                Modifiers {
                    shift: true,
                    ctrl: true,
                    ..Modifiers::default()
                },
                false,
                false
            ),
            Some(Key::ToggleMode)
        );
        assert_eq!(
            translate_key(
                0x56,
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                true,
                false
            ),
            Some(Key::Block)
        );
        assert_eq!(
            translate_key(0x1b, Modifiers::default(), true, false),
            Some(Key::Escape)
        );
        assert_eq!(
            translate_key(0x31, Modifiers::default(), true, false),
            Some(Key::Select(0))
        );
        assert_eq!(
            translate_key(0x70, Modifiers::default(), false, false),
            None
        );
        assert_eq!(
            translate_key(0x73, Modifiers::default(), false, false),
            Some(Key::Menu)
        );
        assert_eq!(
            translate_key(0x35, Modifiers::default(), false, true),
            Some(Key::Select(4))
        );
        assert_eq!(
            translate_key(0x36, Modifiers::default(), false, true),
            Some(Key::Select(5))
        );
        assert_eq!(
            translate_key(0xbf, Modifiers::default(), false, false),
            Some(Key::Symbol('/'))
        );
        for key in [
            0x09, 0x21, 0x22, 0x30, 0x33, 0x60, 0x61, 0x69, 0x6a, 0x6b, 0x6d, 0x6e, 0x6f, 0x73,
            0xbe, 0xbf,
        ] {
            assert_eq!(
                translate_key(key, Modifiers::default(), true, false),
                Some(Key::Block),
                "{key:#x}"
            );
        }
        assert_eq!(translate_key(0x14, Modifiers::default(), true, false), None);
        assert_eq!(
            translate_key(0x08, Modifiers::default(), true, false),
            Some(Key::Backspace)
        );
        assert_eq!(
            translate_key(0x28, Modifiers::default(), true, false),
            Some(Key::Next)
        );
    }
}
