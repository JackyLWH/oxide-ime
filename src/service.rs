//! TSF 文字服務：按鍵、組字生命週期及原生候選窗。
use std::mem::offset_of;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use crate::candidate_window::CandidateWindow;
use crate::composition::{self, CompositionState};
use crate::engine::{Dictionary, Edit, Key, Session};
use crate::ffi::{
    self, CompositionSinkVtbl, ContextVtbl, EditSessionVtbl, Guid, HResult, KeyEventSinkVtbl,
    KeyStrokeMgrVtbl, Raw, Rect, TextInputProcessorVtbl, UnknownVtbl,
};
use crate::language_bar::LanguageBar;
use crate::{registration, MODULE, OBJECTS};

static DICTIONARY: OnceLock<Result<Arc<Dictionary>, String>> = OnceLock::new();

fn dictionary() -> Result<Arc<Dictionary>, HResult> {
    let loaded = DICTIONARY.get_or_init(|| {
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
        Dictionary::load(&root.join("data")).map(Arc::new)
    });
    loaded.clone().map_err(|_| ffi::E_FAIL)
}

#[repr(C)]
struct TextService {
    processor_vtbl: *const TextInputProcessorVtbl,
    key_sink_vtbl: *const KeyEventSinkVtbl,
    composition_sink_vtbl: *const CompositionSinkVtbl,
    refs: AtomicU32,
    key_mgr: Raw,
    client_id: u32,
    session: Option<Session>,
    composition: CompositionState,
    window: CandidateWindow,
    mode_toast: CandidateWindow,
    language_bar: LanguageBar,
    shift_pending: bool,
    eaten_keys: [bool; 256],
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

pub unsafe fn create(iid: *const Guid, out: *mut Raw) -> HResult {
    let service = Box::into_raw(Box::new(TextService {
        processor_vtbl: &PROCESSOR_VTBL,
        key_sink_vtbl: &KEY_SINK_VTBL,
        composition_sink_vtbl: &COMPOSITION_SINK_VTBL,
        refs: AtomicU32::new(1),
        key_mgr: ptr::null_mut(),
        client_id: 0,
        session: None,
        composition: CompositionState::new(),
        window: CandidateWindow::new(),
        mode_toast: CandidateWindow::new(),
        language_bar: LanguageBar::new(),
        shift_pending: false,
        eaten_keys: [false; 256],
    }));
    (*service)
        .window
        .set_click_handler(service.cast(), candidate_clicked);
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
        *out = ptr::addr_of_mut!((*object).key_sink_vtbl).cast();
    } else if *iid == ffi::IID_ITfCompositionSink {
        *out = ptr::addr_of_mut!((*object).composition_sink_vtbl).cast();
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

unsafe extern "system" fn activate(this: Raw, manager: Raw, client_id: u32) -> HResult {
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
        (*service)
            .language_bar
            .attach(manager, service.cast(), mode_icon_clicked, true);
    }
    hr
}

unsafe extern "system" fn deactivate(this: Raw) -> HResult {
    let service = this as *mut TextService;
    finish_pending(service);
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
    if ctrl && shift && !alt && !win && key == 0x32 {
        return Some(Key::ToggleMode);
    }
    if ctrl && shift && !alt && !win && key == 0x33 {
        return Some(Key::ToggleOption(4));
    }
    if ctrl && shift && !alt && !win && key == 0x34 {
        return Some(Key::ToggleOption(2));
    }
    if ctrl && !shift && !alt && !win && key == 0xbf {
        return Some(Key::ToggleOption(2));
    }
    if win {
        return None;
    }
    if !ctrl && !alt && !shift && key == 0x73 {
        return Some(Key::Menu);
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
    if composing && ctrl && !alt && !shift {
        return match key {
            0x50 | 0x42 => Some(Key::Previous), // Ctrl+P / Ctrl+B
            0x4e | 0x46 => Some(Key::Next),     // Ctrl+N / Ctrl+F
            0x48 => Some(Key::Backspace),       // Ctrl+H
            0x47 | 0xdb => Some(Key::Escape),   // Ctrl+G / Ctrl+[
            0x59 => Some(Key::PreviousPage),
            0x56 => Some(Key::NextPage),
            _ => None,
        };
    }
    if composing && alt && !ctrl && !shift && key == 0x56 {
        return Some(Key::PreviousPage);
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
    if !composing {
        return if key == 0x20 {
            Some(Key::Space)
        } else {
            symbol_for_key(key, shift).map(Key::Symbol)
        };
    }
    if shift {
        return Some(Key::Block);
    }
    match key {
        0x08 => Some(Key::Backspace),
        0x1b => Some(Key::Escape),
        0x0d => Some(Key::Enter),
        0x20 => Some(Key::Space),
        0x31 => Some(Key::Select(0)),
        0x32 => Some(Key::Select(1)),
        0x25 | 0x26 => Some(Key::Previous),
        0x27 | 0x28 => Some(Key::Next),
        0x21 => Some(Key::PreviousPage),
        0x22 => Some(Key::NextPage),
        0x30 | 0x33..=0x39 | 0x61 | 0x62 | 0xba..=0xc0 | 0xdb..=0xde => Some(Key::Block),
        _ => None,
    }
}

unsafe fn update_window(service: *mut TextService, anchor: Option<Rect>) {
    let Some(session) = (*service).session.as_ref() else {
        (*service).window.reset();
        return;
    };
    let candidates = session.candidates();
    let page = session.page();
    let has_next = session.has_next_page();
    if session.menu_open {
        (*service)
            .window
            .update_switches(&session.switch_items(), anchor);
    } else {
        (*service)
            .window
            .update(&candidates, page, has_next, anchor);
    }
}

unsafe fn finish_pending(service: *mut TextService) -> bool {
    if !(*service).composition.is_active() {
        return true;
    }
    let Some(session) = (*service).session.as_ref() else {
        return false;
    };
    let raw = session.raw_text();
    let context = (*service).composition.context();
    let result = request_edit(service, context, Edit::Commit(raw));
    if result.is_some() {
        if let Some(session) = (*service).session.as_mut() {
            session.reset_composition();
        }
        (*service).window.reset();
        true
    } else {
        false
    }
}

unsafe fn perform_key(service: *mut TextService, context: Raw, key: Key) -> bool {
    if !context.is_null()
        && (*service).composition.is_active()
        && (*service).composition.context() != context
        && !finish_pending(service)
    {
        return false;
    }
    let Some(mut next) = (*service).session.clone() else {
        return false;
    };
    let old_ascii = next.ascii_mode;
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
    let new_ascii = next.ascii_mode;
    (*service).session = Some(next);
    if old_ascii != new_ascii {
        (*service).language_bar.set_ascii(new_ascii);
        if key == Key::ToggleMode {
            if anchor.is_none() && !context.is_null() {
                anchor = request_edit(service, context, Edit::Inspect).flatten();
            }
            (*service).mode_toast.show_mode(new_ascii, anchor);
        }
    }
    update_window(service, anchor);
    true
}

unsafe fn mode_icon_clicked(owner: Raw) {
    let service = owner as *mut TextService;
    let context = (*service).composition.context();
    let _ = perform_key(service, context, Key::ToggleMode);
}

unsafe fn candidate_clicked(owner: Raw, index: usize) {
    let service = owner as *mut TextService;
    let context = (*service).composition.context();
    let _ = perform_key(service, context, Key::Select(index));
}

unsafe extern "system" fn on_set_focus(this: Raw, foreground: i32) -> HResult {
    if foreground == 0 {
        let service = key_owner(this);
        finish_pending(service);
        (*service).window.reset();
        (*service).mode_toast.reset();
        if let Some(session) = (*service).session.as_mut() {
            session.close_menu();
        }
        (*service).shift_pending = false;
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
        if let Some(action) = translate_key(key, mods, session.is_composing(), session.menu_open) {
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
    let Some(action) = translate_key(key, mods, session.is_composing(), session.menu_open) else {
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
    _cookie: u32,
    composition_ptr: Raw,
) -> HResult {
    let service = composition_owner(this);
    if composition::terminated(ptr::addr_of_mut!((*service).composition), composition_ptr) {
        if let Some(session) = (*service).session.as_mut() {
            session.reset_composition();
        }
        (*service).window.reset();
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
    fn shortcuts_and_case_match_rime_settings() {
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
            Some(Key::NextPage)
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
            translate_key(0x36, Modifiers::default(), false, true),
            Some(Key::Select(5))
        );
        assert_eq!(
            translate_key(0xbf, Modifiers::default(), false, false),
            Some(Key::Symbol('/'))
        );
    }
}
