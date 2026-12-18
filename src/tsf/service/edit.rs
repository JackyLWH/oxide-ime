//! TSF 編輯工作階段、多行提交及 Notepad++ 長文上屏。
use std::cell::Cell;
use std::ffi::CString;
use std::ptr;
use std::rc::Rc;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    OnceLock,
};
use std::time::Instant;

use super::focus::FocusStamp;
use super::input::{begin_pending_edit, discard_pending_edit, finish_pending_edit, DispatchGuard};
use super::recovery::{self, WriteLock};
use super::{processor_add_ref, processor_release, scintilla, TextService};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::engine::{Edit, Session};
use crate::tsf::OBJECTS;
use crate::tsf::{
    composition,
    ffi::{self, ComPtr, ContextVtbl, EditSessionVtbl, Guid, HResult, Raw, Rect, UnknownVtbl},
};

#[repr(C)]
struct EditSession {
    vtbl: *const EditSessionVtbl,
    refs: AtomicU32,
    context: Raw,
    service: *mut TextService,
    action: Option<Action>,
    trace_id: u32,
    composition_anchor: bool,
    writable: bool,
    delivery: Delivery,
    may_run: bool,
    result: Option<Result<Option<Rect>, HResult>>,
}

enum Action {
    Text(InputEdit, FocusStamp),
    Pending(Rc<InputEdit>, FocusStamp),
    Cancel(ComPtr),
    ReadScope(ComPtr, Rc<Cell<bool>>),
}

impl Action {
    fn text(&self) -> Option<(&InputEdit, FocusStamp)> {
        match self {
            Self::Text(edit, focus) => Some((edit, *focus)),
            Self::Pending(edit, focus) => Some((edit, *focus)),
            Self::Cancel(_) | Self::ReadScope(..) => None,
        }
    }
}

pub(super) struct InputEdit {
    edit: Edit,
    first_candidates: Option<Box<Session>>,
}

impl From<Edit> for InputEdit {
    fn from(edit: Edit) -> Self {
        Self {
            edit,
            first_candidates: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Delivery {
    Immediate,
    Queue,
    Resume,
}

pub(super) enum EditResult {
    Applied(Option<Rect>),
    Retry(DeferredEdit),
    Rejected,
    Uncertain,
}

pub(super) struct DeferredEdit {
    pub id: u32,
    pub edit: InputEdit,
    pub continuation: Option<CommitContinuation>,
}

pub(super) enum CommitContinuation {
    Multiline(String),
    Scintilla(scintilla::Selection, CString),
    ConfirmCaret,
}

struct Attempt {
    invoked: Option<Result<Option<Rect>, HResult>>,
    retry: Option<Action>,
    queued: bool,
}

static EDIT_ID: AtomicU32 = AtomicU32::new(1);

static EDIT_VTBL: EditSessionVtbl = EditSessionVtbl {
    base: UnknownVtbl {
        query: edit_query,
        add_ref: edit_add_ref,
        release: edit_release,
    },
    do_edit_session,
};

// SAFETY: service 同 context 喺送出要求期間有效，延期操作須自行持有文件引用。
pub(super) unsafe fn request_edit(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
) -> Option<Option<Rect>> {
    match request_session(service, context, edit, FocusStamp::capture(service), false) {
        EditResult::Applied(anchor) => Some(anchor),
        _ => None,
    }
}

// SAFETY: 當前文字服務持有焦點狀態，交畀 TSF 嘅工作階段須持有獨立引用。
pub(super) unsafe fn request_action(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
    focus: FocusStamp,
    first_candidates: Option<Box<Session>>,
) -> EditResult {
    let batch = matches!(edit, Edit::CommitCandidate(_));
    let text = match edit {
        Edit::Commit(text) | Edit::CommitCandidate(text) => text,
        edit => {
            return request_session(
                service,
                context,
                InputEdit {
                    edit,
                    first_candidates,
                },
                focus,
                true,
            )
        }
    };
    if (*service).composition.has_prepared_commit() {
        return continue_commit(service, context, focus, CommitContinuation::Multiline(text));
    }
    let scintilla = if batch
        && text.len() >= scintilla::MIN_BATCH_BYTES
        && (*service).composition.context() == context
        && (*service)
            .composition
            .original()
            .is_some_and(|text| text.is_empty())
    {
        scintilla::Selection::focused().zip(CString::new(text.as_str()).ok())
    } else {
        None
    };
    let continuation = if let Some((target, text)) = scintilla {
        CommitContinuation::Scintilla(target, text)
    } else if text.contains(['\n', '\r'])
        && !is_notepad_plus_plus()
        && (*service).composition.context() == context
        && !context.is_null()
    {
        // 富文字宿主要在 compositionend 完成後才插入多行，避免重排段落。
        CommitContinuation::Multiline(text)
    } else {
        return request_session(service, context, Edit::Commit(text), focus, true);
    };
    match request_session(service, context, Edit::PrepareMultiline, focus, true) {
        EditResult::Applied(_) => continue_commit(service, context, focus, continuation),
        EditResult::Retry(mut pending) => {
            pending.continuation = Some(continuation);
            EditResult::Retry(pending)
        }
        result => result,
    }
}

// SAFETY: 跨編輯階段保留原文件引用，提交前重新核對焦點及工作階段。
pub(super) unsafe fn continue_commit(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
    continuation: CommitContinuation,
) -> EditResult {
    if !focus.is_current(service, context) {
        return EditResult::Rejected;
    }
    match continuation {
        CommitContinuation::Multiline(text) => {
            match request_session(service, context, Edit::InsertMultiline(text), focus, true) {
                EditResult::Applied(_) => confirm_multiline(service, context, focus),
                EditResult::Retry(mut pending) => {
                    pending.continuation = Some(CommitContinuation::ConfirmCaret);
                    EditResult::Retry(pending)
                }
                result => result,
            }
        }
        CommitContinuation::Scintilla(target, text) => {
            if scintilla::Selection::focused() != Some(target)
                || !focus.is_current(service, context)
            {
                return EditResult::Rejected;
            }
            if target.replace(&text) {
                (*service).composition.finish_multiline();
                EditResult::Applied(None)
            } else {
                EditResult::Uncertain
            }
        }
        CommitContinuation::ConfirmCaret => confirm_multiline(service, context, focus),
    }
}

// SAFETY: 只喺原 context 仍有效時要求後續編輯，延期操作持有獨立引用。
unsafe fn confirm_multiline(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
) -> EditResult {
    let _ = request_session(service, context, Edit::ConfirmMultilineCaret, focus, false);
    (*service).composition.finish_multiline();
    EditResult::Applied(None)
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

// SAFETY: context 支援 ITfContext，編輯物件及 HRESULT 輸出須涵蓋同步回呼。
unsafe fn request_session(
    service: *mut TextService,
    context: Raw,
    edit: impl Into<InputEdit>,
    focus: FocusStamp,
    retry: bool,
) -> EditResult {
    if context.is_null() || (*service).client_id == 0 {
        return EditResult::Rejected;
    }
    let id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    let attempt = submit(
        service,
        context,
        Action::Text(edit.into(), focus),
        id,
        Delivery::Immediate,
        false,
    );
    match (attempt.invoked, attempt.retry) {
        (Some(result), _) => edit_result(result),
        (None, Some(Action::Text(edit, _))) if retry => EditResult::Retry(DeferredEdit {
            id,
            edit,
            continuation: None,
        }),
        _ => EditResult::Rejected,
    }
}

pub(super) fn edit_result(result: Result<Option<Rect>, HResult>) -> EditResult {
    match result {
        Ok(anchor) => EditResult::Applied(anchor),
        Err(composition::WRITE_UNCERTAIN) => EditResult::Uncertain,
        Err(_) => EditResult::Rejected,
    }
}

// SAFETY: 服務及 context 有效至同步唯讀編輯返回，位置查詢只使用該次獲授嘅鎖。
pub(super) unsafe fn inspect_anchor(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
) -> Option<Rect> {
    let id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    submit(
        service,
        context,
        Action::Text(Edit::Inspect.into(), focus),
        id,
        Delivery::Immediate,
        true,
    )
    .invoked?
    .ok()
    .flatten()
}

// SAFETY: context 同輸入範圍屬性喺要求讀鎖期間有效，唔可保存借用嘅輸出指標。
pub(super) unsafe fn read_scope(service: *mut TextService, context: Raw) -> bool {
    let Some(property) = super::scope::property(context) else {
        return false;
    };
    let password = Rc::new(Cell::new(false));
    submit(
        service,
        context,
        Action::ReadScope(property, Rc::clone(&password)),
        0,
        Delivery::Immediate,
        false,
    );
    password.get()
}

// SAFETY: 只對仍有效嘅原文件提出延期編輯，要求物件必須持有獨立引用。
pub(super) unsafe fn retry_edit(
    service: *mut TextService,
    context: Raw,
    edit: Rc<InputEdit>,
    trace_id: u32,
    focus: FocusStamp,
) -> bool {
    let attempt = submit(
        service,
        context,
        Action::Pending(edit, focus),
        trace_id,
        Delivery::Queue,
        false,
    );
    attempt.queued || attempt.invoked.is_some()
}

// SAFETY: 用原服務及持有嘅文件引用恢復工作，進入編輯前核對焦點。
pub(super) unsafe fn resume_edit(
    service: *mut TextService,
    context: Raw,
    edit: Rc<InputEdit>,
    trace_id: u32,
    focus: FocusStamp,
) -> bool {
    submit(
        service,
        context,
        Action::Pending(edit, focus),
        trace_id,
        Delivery::Resume,
        false,
    )
    .invoked
    .is_some()
}

// SAFETY: 由服務持有取消目標同原文件引用，跨工作階段唔沿用舊 cookie。
pub(super) unsafe fn cancel_external(service: *mut TextService, target: composition::Cancellation) {
    let context = target.context.as_raw();
    if (*service).client_id == 0 {
        return;
    }
    let id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    let attempt = submit(
        service,
        context,
        Action::Cancel(target.object),
        id,
        Delivery::Immediate,
        false,
    );
    if let Some(action) = attempt.retry {
        submit(service, context, action, id, Delivery::Queue, false);
    }
}

// SAFETY: 介面同輸出槽覆蓋 RequestEditSession，同步回呼可以重入，釋放前讀取結果。
unsafe fn submit(
    service: *mut TextService,
    context: Raw,
    action: Action,
    trace_id: u32,
    delivery: Delivery,
    composition_anchor: bool,
) -> Attempt {
    static FAILED_EDIT: WarningLimit = WarningLimit::new();
    let reading_scope = matches!(action, Action::ReadScope(..));
    let text = action.text().map(|(input, _)| &input.edit);
    let operation = match text {
        Some(Edit::None | Edit::CandidatesRefreshed(_)) => "none",
        Some(Edit::Inspect) => "inspect",
        Some(Edit::Preedit(_)) => "preedit",
        Some(Edit::Insert(_)) => "insert",
        Some(Edit::Commit(_) | Edit::CommitCandidate(_)) => "commit",
        Some(Edit::PrepareMultiline) => "prepare_multiline",
        Some(Edit::InsertMultiline(_)) => "insert_multiline",
        Some(Edit::ConfirmMultilineCaret) => "confirm_multiline_caret",
        Some(Edit::Cancel) => "cancel",
        Some(Edit::Discard) => "discard",
        None => "cancel_external",
    };
    let access = if reading_scope || text == Some(&Edit::Inspect) {
        ffi::TF_ES_READ
    } else {
        ffi::TF_ES_READWRITE
    };
    let deferred = delivery == Delivery::Queue;
    let started = Instant::now();
    ffi::add_ref(context);
    processor_add_ref(service.cast());
    OBJECTS.fetch_add(1, Ordering::SeqCst);
    let session = Box::into_raw(Box::new(EditSession {
        vtbl: &EDIT_VTBL,
        refs: AtomicU32::new(1),
        context,
        service,
        action: Some(action),
        trace_id,
        composition_anchor,
        writable: access == ffi::TF_ES_READWRITE,
        delivery,
        may_run: true,
        result: None,
    }));
    let mut session_hr = ffi::E_FAIL;
    let hr = (ffi::vtable::<ContextVtbl>(context).request_edit_session)(
        context,
        (*service).client_id,
        session.cast(),
        (if deferred {
            ffi::TF_ES_ASYNC
        } else {
            ffi::TF_ES_SYNC
        }) | access,
        &mut session_hr,
    );
    let invoked = (*session).result;
    if invoked.is_none() && (hr == ffi::TF_E_DISCONNECTED || session_hr == ffi::TF_E_DISCONNECTED) {
        if let Some(Action::Cancel(object)) = (*session).action.as_ref() {
            // 文件已離開 TSF 堆疊，沒有可用的編輯工作階段。
            (*service).composition.discard_cancel(object.as_raw());
        }
    }
    let queued = deferred && hr >= 0 && session_hr == ffi::TF_S_ASYNC;
    // 宿主意外延後同步要求時，丟棄舊回呼，只接受明確排程的非同步重試。
    (*session).may_run = queued && invoked.is_none();
    let retry = (delivery == Delivery::Immediate
        && invoked.is_none()
        && (matches!(
            hr,
            ffi::E_UNEXPECTED | ffi::TF_E_SYNCHRONOUS | ffi::TF_E_LOCKED
        ) || matches!(
            session_hr,
            ffi::TF_S_ASYNC | ffi::TF_E_SYNCHRONOUS | ffi::TF_E_LOCKED
        )))
    .then(|| (*session).action.take())
    .flatten();
    ffi::release(session.cast());
    let ok = hr >= 0 && (queued || invoked.is_some_and(|result| result.is_ok()));
    let elapsed = started.elapsed();
    let slow = elapsed.as_millis() >= 250;
    if !reading_scope && (ok || FAILED_EDIT.ready()) {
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
                ("session_hr", diagnostics::hresult(session_hr)),
                ("callback_ran", i64::from(invoked.is_some())),
                ("async", i64::from(deferred)),
                (
                    "anchor",
                    i64::from(invoked.is_some_and(|result| matches!(result, Ok(Some(_))))),
                ),
                ("elapsed_ms", diagnostics::millis(elapsed)),
            ],
        );
    }
    Attempt {
        invoked,
        retry,
        queued,
    }
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn edit_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("edit.edit_query", ffi::E_FAIL, || {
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
    })
}
// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn edit_add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("edit.edit_add_ref", 0, || {
        (*(this as *mut EditSession))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    })
}
// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn edit_release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("edit.edit_release", 0, || {
        let edit = this as *mut EditSession;
        let refs = (*edit).refs.fetch_sub(1, Ordering::Release) - 1;
        if refs == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            if (*edit).delivery == Delivery::Queue
                && (*edit).result.is_none()
                && matches!((*edit).action, Some(Action::Pending(..)))
            {
                let service = (*edit).service;
                let id = (*edit).trace_id;
                recovery::guard_callback(service.cast(), "DiscardPendingEdit", || {
                    if discard_pending_edit(service, id) {
                        diagnostics::event(
                            Level::Warning,
                            "edit",
                            "edit_retry_discarded",
                            &[("edit_id", i64::from(id))],
                        );
                    }
                });
            }
            drop((*edit).action.take());
            ffi::release((*edit).context);
            processor_release((*edit).service.cast());
            drop(Box::from_raw(edit));
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        refs
    })
}
// SAFETY: this 係 TSF 持有嘅編輯介面，cookie 只喺本次回呼及對應 context 有效。
unsafe extern "system" fn do_edit_session(this: Raw, cookie: u32) -> HResult {
    let edit = this as *mut EditSession;
    let lock = (*edit).writable.then_some(WriteLock {
        context: (*edit).context,
        cookie,
    });
    recovery::guard((*edit).service.cast(), "DoEditSession", lock, || {
        apply_edit_session(edit, cookie)
    })
    .unwrap_or_else(|| {
        // submit 已呼叫過本次工作階段，唔可以將原編輯排入重試。
        (*edit).may_run = false;
        (*edit).result = Some(Err(ffi::E_FAIL));
        ffi::E_FAIL
    })
}

// SAFETY: 編輯物件持有服務同文件引用，所有範圍操作限於當前 cookie 權限。
unsafe fn apply_edit_session(edit: *mut EditSession, cookie: u32) -> HResult {
    let service = (*edit).service;
    let id = (*edit).trace_id;
    if !(*edit).may_run {
        return ffi::S_OK;
    }
    (*edit).may_run = false;
    let state = ptr::addr_of_mut!((*service).composition);
    let action = (*edit).action.as_ref().expect("有效的編輯工作階段");
    if let Action::ReadScope(property, password) = action {
        password.set(super::scope::read_property(
            (*edit).context,
            cookie,
            property.as_raw(),
        ));
        (*edit).result = Some(Ok(None));
        return ffi::S_OK;
    }
    let pending = matches!(action, Action::Pending(_, _));
    let result = if let Action::Cancel(object) = action {
        let _dispatch = DispatchGuard::enter(service);
        composition::cancel_external(state, object.as_raw(), cookie)
    } else {
        let (input, focus) = action.text().expect("文字編輯工作階段");
        if !focus.is_current(service, (*edit).context) {
            if pending {
                discard_pending_edit(service, id);
                return ffi::S_OK;
            }
            (*edit).result = Some(Err(ffi::E_FAIL));
            return ffi::E_FAIL;
        }
        if pending {
            if !begin_pending_edit(service, id) {
                return ffi::S_OK;
            }
            // 宿主等待寫入鎖時，可能在同一份 context 改用密碼範圍。
            if !super::scope::can_write_deferred(service, (*edit).context, cookie) {
                super::cancel_pending(service);
                (*edit).result = Some(Err(ffi::E_FAIL));
                return ffi::E_FAIL;
            }
        }
        if (*edit).composition_anchor {
            Ok(composition::inspect_anchor(state, (*edit).context, cookie))
        } else {
            let sink = ptr::addr_of_mut!((*service).composition_sink_vtbl).cast();
            let result = composition::apply(
                state,
                (*edit).context,
                cookie,
                sink,
                &input.edit,
                id,
                || focus.is_current(service, (*edit).context),
            );
            if result.is_ok() && focus.is_current(service, (*edit).context) {
                if let Some(snapshot) = input.first_candidates.as_deref() {
                    // 文字已寫入但 TSF 尚未釋放鎖。讓宿主在處理 OnEndEdit 前知道候選是否開啟。
                    super::presentation::begin_candidates(service, (*edit).context, snapshot);
                }
            }
            result
        }
    };
    (*edit).result = Some(result);
    let hr = result.err().unwrap_or(ffi::S_OK);
    if pending {
        diagnostics::event(
            if hr >= 0 { Level::Info } else { Level::Warning },
            "edit",
            "edit_retry_complete",
            &[
                ("edit_id", i64::from(id)),
                ("hresult", diagnostics::hresult(hr)),
                ("anchor", i64::from(matches!(result, Ok(Some(_))))),
            ],
        );
        finish_pending_edit(service, id, edit_result(result));
    }
    if hr == composition::WRITE_UNCERTAIN {
        ffi::E_FAIL
    } else {
        hr
    }
}
