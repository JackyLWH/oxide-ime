//! 追蹤 TSF 文件及 context 堆疊。多個文件可共用同一視窗。
use std::{mem::offset_of, ptr};

use super::{lose_focus, processor_add_ref, processor_query, processor_release, TextService};
use crate::diagnostics::{self, Level};
use crate::tsf::ffi::{
    self, ComPtr, ContextFullVtbl, DocumentManagerVtbl, Guid, HResult, Raw, SourceVtbl,
    ThreadManagerSinkVtbl, ThreadManagerVtbl, UnknownVtbl,
};
use crate::win32::{GetCurrentThreadId, GetFocus, GetForegroundWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowThreadProcessId};

pub(super) const RECONCILE_DOCUMENT: usize = 5;

/// 只供即時查詢。跨回呼使用前須重新確認焦點同所屬執行緒。
pub(super) fn local_focus() -> Option<Raw> {
    // SAFETY: 只借用焦點 HWND 查詢執行緒，唔要求寫入程序編號。
    unsafe {
        let window = GetFocus();
        (!window.is_null()
            && GetWindowThreadProcessId(window, ptr::null_mut()) == GetCurrentThreadId())
        .then_some(window)
    }
}

pub(super) fn has_class(window: Raw, class: &str) -> bool {
    let mut name = [0; 32];
    // SAFETY: window 只借用作類別查詢，名稱陣列容量按 UTF-16 單元提供。
    let len = unsafe { GetClassNameW(window, name.as_mut_ptr(), name.len() as i32) };
    len > 0
        && name[..len as usize]
            .iter()
            .copied()
            .eq(class.encode_utf16())
}

#[derive(Default)]
pub(super) struct FocusState {
    manager: Option<ComPtr>,
    events: Option<SinkSubscription>,
    top: Option<ComPtr>,
}

pub(super) struct SinkSubscription {
    source: ComPtr,
    cookie: u32,
}

impl SinkSubscription {
    // SAFETY: 來源同 sink 須符合指定 IID，訂閱 cookie 由同一來源解除。
    pub(super) unsafe fn advise(object: Raw, iid: &Guid, sink: Raw) -> Option<Self> {
        let source = ComPtr::query(object, &ffi::IID_ITfSource).ok()?;
        let raw = source.as_raw();
        let mut cookie = 0;
        let hr = (ffi::vtable::<SourceVtbl>(raw).advise)(raw, iid, sink, &mut cookie);
        (hr >= 0).then(|| Self { source, cookie })
    }
}

impl Drop for SinkSubscription {
    fn drop(&mut self) {
        // SAFETY: source 持有訂閱來源，cookie 屬於該來源；先解除訂閱再釋放。
        unsafe {
            let raw = self.source.as_raw();
            (ffi::vtable::<SourceVtbl>(raw).unadvise)(raw, self.cookie);
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct FocusStamp {
    pub epoch: u32,
    window: Raw,
    foreground: Raw,
}

impl FocusStamp {
    // SAFETY: 服務由當前回呼保活，視窗及焦點代號只喺同一 UI 執行緒比較。
    pub(super) unsafe fn capture(service: *const TextService) -> Self {
        Self {
            epoch: (*service).focus_epoch,
            window: GetFocus(),
            foreground: GetForegroundWindow(),
        }
    }

    // SAFETY: 服務仍存活，非空 context 須可查詢 IUnknown；COM 呼叫前後均重新核對視窗。
    pub(super) unsafe fn is_current(self, service: *const TextService, context: Raw) -> bool {
        self.matches_windows(service)
            && is_current_context(service, context)
            && self.matches_windows(service)
    }

    // SAFETY: service 喺當前執行緒有效，視窗只用作身分比較。
    pub(super) unsafe fn matches_windows(self, service: *const TextService) -> bool {
        !(*service).callbacks.blocked
            && self.epoch == (*service).focus_epoch
            && self.window == GetFocus()
            && self.foreground == GetForegroundWindow()
    }
}

// SAFETY: 非空介面均須可查詢 IUnknown，兩份臨時引用喺比較後釋放。
pub(super) unsafe fn same_object(first: Raw, second: Raw) -> bool {
    if first == second {
        return true;
    }
    if first.is_null() || second.is_null() {
        return false;
    }
    match (
        ComPtr::query(first, &ffi::IID_IUnknown),
        ComPtr::query(second, &ffi::IID_IUnknown),
    ) {
        (Ok(first), Ok(second)) => first.as_raw() == second.as_raw(),
        _ => false,
    }
}

// SAFETY: 持有服務引用，透過同一 TSF 管理器取得焦點文件同頂層 context。
pub(super) unsafe fn is_current_context(service: *const TextService, context: Raw) -> bool {
    let Some(manager) = (*service).focus.manager.as_ref().map(ComPtr::as_raw) else {
        // 只有不提供 ITfThreadMgr 的測試替身會走此路徑。
        return cfg!(test) || context.is_null();
    };
    let manager = ComPtr::retain(manager);
    let top = focused_document(manager.as_raw()).and_then(|doc| top_context(doc.as_raw()));
    same_object(
        top.as_ref().map_or(ptr::null_mut(), ComPtr::as_raw),
        context,
    )
}

// SAFETY: service 指向當前回呼保活嘅 TextService，僅檢查所持有嘅管理器。
pub(super) unsafe fn has_manager(service: *const TextService) -> bool {
    (*service).focus.manager.is_some()
}

// SAFETY: 當前服務同管理器仍有效，返回文件頂層時須維持相應引用。
pub(super) unsafe fn current_context(service: *const TextService) -> Option<ComPtr> {
    let manager = (*service).focus.manager.as_ref()?;
    let manager = manager.clone();
    focused_document(manager.as_raw()).and_then(|document| top_context(document.as_raw()))
}

// SAFETY: manager 須係有效 ITfThreadMgr，成功取得嘅文件由 ComPtr 接管。
unsafe fn focused_document(manager: Raw) -> Option<ComPtr> {
    let mut doc = ptr::null_mut();
    let hr = (ffi::vtable::<ThreadManagerVtbl>(manager).get_focus)(manager, &mut doc);
    ComPtr::from_out(hr, doc).ok()
}

// SAFETY: document 須係 ITfDocumentMgr，GetTop 成功後接管 context。
unsafe fn top_context(document: Raw) -> Option<ComPtr> {
    if document.is_null() {
        return None;
    }
    let mut context = ptr::null_mut();
    let hr = (ffi::vtable::<DocumentManagerVtbl>(document).get_top)(document, &mut context);
    ComPtr::from_out(hr, context).ok()
}

// SAFETY: 管理器同回呼擁有者喺連接期間有效，跨呼叫保留嘅 COM 介面須持有引用。
pub(super) unsafe fn attach(service: *mut TextService, manager: Raw) {
    let Ok(manager) = ComPtr::query(manager, &ffi::IID_ITfThreadMgr) else {
        return;
    };
    let raw = manager.as_raw();
    (*service).focus.top = focused_document(raw).and_then(|doc| top_context(doc.as_raw()));
    (*service).focus.manager = Some(manager);
    let sink = ptr::addr_of_mut!((*service).thread_sink_vtbl).cast();
    (*service).focus.events = SinkSubscription::advise(raw, &ffi::IID_ITfThreadMgrEventSink, sink);
}

// SAFETY: 先撤銷對擁有者嘅回呼，再交還仍持有嘅介面引用，喺原執行緒執行。
pub(super) unsafe fn detach(service: *mut TextService) {
    drop(std::mem::take(&mut (*service).focus));
}

pub(super) static THREAD_SINK_VTBL: ThreadManagerSinkVtbl = ThreadManagerSinkVtbl {
    base: UnknownVtbl {
        query: thread_query,
        add_ref: thread_add_ref,
        release: thread_release,
    },
    on_init_document: ignore_document,
    on_uninit_document: ignore_document,
    on_set_focus: document_focus,
    on_push_context: push_context,
    on_pop_context: pop_context,
};

// SAFETY: 傳入指標須指向 repr(C) 擁有者內對應嘅介面欄位，按欄位偏移還原仍存活嘅物件。
unsafe fn thread_owner(this: Raw) -> *mut TextService {
    (this as *mut u8)
        .sub(offset_of!(TextService, thread_sink_vtbl))
        .cast()
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn thread_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("focus.thread_query", ffi::E_FAIL, || {
        processor_query(thread_owner(this).cast(), iid, out)
    })
}

// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn thread_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("focus.thread_add_ref", 0, || {
        processor_add_ref(thread_owner(this).cast())
    })
}

// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn thread_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("focus.thread_release", 0, || {
        processor_release(thread_owner(this).cast())
    })
}

extern "system" fn ignore_document(_this: Raw, _document: Raw) -> HResult {
    crate::tsf::panic_boundary::run("focus.ignore_document", ffi::E_FAIL, || ffi::S_OK)
}

// SAFETY: 只喺服務嘅 TSF 執行緒更新頂層文件，取消舊組字時須容許同步回呼。
unsafe fn change_top(service: *mut TextService, top: Option<ComPtr>) {
    let raw = |context: Option<&ComPtr>| context.map_or(ptr::null_mut(), ComPtr::as_raw);
    let active = (*service).composition.context();
    let previous = if active.is_null() {
        raw((*service).focus.top.as_ref())
    } else {
        active
    };
    let changed = !same_object(previous, raw(top.as_ref()));
    (*service).focus.top = top;
    if changed {
        lose_focus(service);
    }
}

// SAFETY: 張貼事件唔持有文件借用，服務仍存活先可按當前焦點重新查詢。
pub(super) unsafe fn reconcile_document(service: *mut TextService, epoch: u32) {
    if (*service).focus_epoch == epoch {
        let top = current_context(service);
        change_top(service, top);
    }
}

// SAFETY: this 來自文字服務嘅執行緒事件介面，文件指標只喺通知期間借用。
unsafe extern "system" fn document_focus(this: Raw, document: Raw, previous: Raw) -> HResult {
    crate::tsf::service::guard_callback(thread_owner(this).cast(), "focus.document_focus", || {
        if !same_object(document, previous) {
            let service = thread_owner(this);
            let top = top_context(document);
            let unchanged = top
                .as_ref()
                .is_some_and(|top| same_object(top.as_raw(), (*service).composition.context()));
            diagnostics::event(
                Level::Detail,
                "tsf",
                "document_focus",
                &[
                    ("has_document", i64::from(!document.is_null())),
                    (
                        "had_composition",
                        i64::from((*service).composition.is_active()),
                    ),
                    ("same_composition_context", i64::from(unchanged)),
                ],
            );
            // 宿主可能先清除 TSF 焦點，再把同一個 context 設回來。
            // 鍵盤失焦仍會即時取消。等這輪通知完成後再核對文件。
            if document.is_null()
                && (*service).composition.is_active()
                && (*service).window.ensure_window()
                && (*service)
                    .window
                    .post_event(RECONCILE_DOCUMENT, (*service).focus_epoch as isize)
            {
                return ffi::S_OK;
            }
            change_top(service, top);
        }
        ffi::S_OK
    })
    .unwrap_or(ffi::E_FAIL)
}

// SAFETY: this 屬於已訂閱嘅文字服務，跨通知保存 context 前須增加引用。
unsafe extern "system" fn push_context(this: Raw, context: Raw) -> HResult {
    crate::tsf::service::guard_callback(thread_owner(this).cast(), "focus.push_context", || {
        let service = thread_owner(this);
        if let Some(manager) = (*service).focus.manager.as_ref().map(ComPtr::as_raw) {
            let manager = ComPtr::retain(manager);
            let mut document = ptr::null_mut();
            let hr =
                (ffi::vtable::<ContextFullVtbl>(context).get_document_mgr)(context, &mut document);
            if let (Ok(document), Some(focused)) = (
                ComPtr::from_out(hr, document),
                focused_document(manager.as_raw()),
            ) {
                if same_object(document.as_raw(), focused.as_raw()) {
                    diagnostics::event(
                        Level::Detail,
                        "tsf",
                        "push_context",
                        &[(
                            "had_composition",
                            i64::from((*service).composition.is_active()),
                        )],
                    );
                    (*service).focus.top = Some(ComPtr::retain(context));
                    lose_focus(service);
                }
            }
        }
        ffi::S_OK
    })
    .unwrap_or(ffi::E_FAIL)
}

// SAFETY: 服務保持至通知返回，移除文件後唔再借用已彈出嘅 context。
unsafe extern "system" fn pop_context(this: Raw, context: Raw) -> HResult {
    crate::tsf::service::guard_callback(thread_owner(this).cast(), "focus.pop_context", || {
        let service = thread_owner(this);
        if let (Some(top), Some(manager)) = (
            (*service).focus.top.as_ref().map(ComPtr::as_raw),
            (*service).focus.manager.as_ref().map(ComPtr::as_raw),
        ) {
            if same_object(top, context) {
                diagnostics::event(
                    Level::Detail,
                    "tsf",
                    "pop_context",
                    &[(
                        "had_composition",
                        i64::from((*service).composition.is_active()),
                    )],
                );
                (*service).focus.top = focused_document(manager)
                    .and_then(|doc| top_context(doc.as_raw()))
                    .filter(|top| !same_object(top.as_raw(), context));
                lose_focus(service);
            }
        }
        ffi::S_OK
    })
    .unwrap_or(ffi::E_FAIL)
}
