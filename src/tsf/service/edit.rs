//! TSF 編輯工作階段、多行提交及 Notepad++ 長文上屏。
use std::ffi::CString;
use std::ptr;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    OnceLock,
};
use std::time::Instant;

use super::focus::FocusStamp;
use super::input::{discard_pending_edit, finish_pending_edit, is_pending_edit};
use super::{processor_add_ref, processor_release, scintilla, TextService};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::engine::Edit;
use crate::tsf::OBJECTS;
use crate::tsf::{
    composition,
    ffi::{self, ContextVtbl, EditSessionVtbl, Guid, HResult, Raw, Rect, UnknownVtbl},
};

#[repr(C)]
struct EditSession {
    vtbl: *const EditSessionVtbl,
    refs: AtomicU32,
    context: Raw,
    service: *mut TextService,
    edit: Edit,
    trace_id: u32,
    focus: FocusStamp,
    composition_anchor: bool,
    deferred: bool,
    may_run: bool,
    result: Option<Result<Option<Rect>, HResult>>,
}

pub(super) enum EditResult {
    Applied(Option<Rect>),
    Retry(DeferredEdit),
    Rejected,
    Uncertain,
}

pub(super) struct DeferredEdit {
    pub id: u32,
    pub edit: Edit,
    pub continuation: Option<CommitContinuation>,
}

pub(super) enum CommitContinuation {
    Multiline(String),
    Scintilla(scintilla::Selection, CString),
    ConfirmCaret,
}

struct Attempt {
    invoked: Option<Result<Option<Rect>, HResult>>,
    retry: Option<Edit>,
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

pub(super) unsafe fn request_action(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
    focus: FocusStamp,
) -> EditResult {
    let batch = matches!(edit, Edit::CommitCandidate(_));
    let text = match edit {
        Edit::Commit(text) | Edit::CommitCandidate(text) => text,
        edit => return request_session(service, context, edit, focus, true),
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

unsafe fn confirm_multiline(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
) -> EditResult {
    let _ = request_session(service, context, Edit::ConfirmMultilineCaret, focus, false);
    let correction = (*service).composition.finish_multiline();
    if focus.is_current(service, context) {
        if let (Some(correction), Ok(root)) = (correction, crate::project_files::dll_root()) {
            correction.apply(&root);
        }
    }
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

unsafe fn request_session(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
    focus: FocusStamp,
    retry: bool,
) -> EditResult {
    if context.is_null() || (*service).client_id == 0 {
        return EditResult::Rejected;
    }
    let id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    let attempt = submit(service, context, edit, id, focus, false, false);
    match (attempt.invoked, attempt.retry) {
        (Some(result), _) => edit_result(result),
        (None, Some(edit)) if retry => EditResult::Retry(DeferredEdit {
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

pub(super) unsafe fn inspect_anchor(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
) -> Option<Rect> {
    let id = EDIT_ID.fetch_add(1, Ordering::Relaxed);
    submit(service, context, Edit::Inspect, id, focus, false, true)
        .invoked?
        .ok()
        .flatten()
}

pub(super) unsafe fn retry_edit(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
    trace_id: u32,
    focus: FocusStamp,
) -> bool {
    let attempt = submit(service, context, edit, trace_id, focus, true, false);
    attempt.queued || attempt.invoked.is_some()
}

unsafe fn submit(
    service: *mut TextService,
    context: Raw,
    edit: Edit,
    trace_id: u32,
    focus: FocusStamp,
    deferred: bool,
    composition_anchor: bool,
) -> Attempt {
    static FAILED_EDIT: WarningLimit = WarningLimit::new();
    let operation = match edit {
        Edit::None | Edit::CandidatesRefreshed => "none",
        Edit::Inspect => "inspect",
        Edit::Preedit(_) => "preedit",
        Edit::Insert(_) => "insert",
        Edit::Commit(_) | Edit::CommitCandidate(_) => "commit",
        Edit::PrepareMultiline => "prepare_multiline",
        Edit::InsertMultiline(_) => "insert_multiline",
        Edit::ConfirmMultilineCaret => "confirm_multiline_caret",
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
        focus,
        composition_anchor,
        deferred,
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
        }) | if (*session).edit == Edit::Inspect {
            ffi::TF_ES_READ
        } else {
            ffi::TF_ES_READWRITE
        },
        &mut session_hr,
    );
    let invoked = (*session).result;
    let queued = deferred && hr >= 0 && session_hr == ffi::TF_S_ASYNC;
    // 宿主意外延後同步要求時，丟棄舊回呼，只接受明確排程的非同步重試。
    (*session).may_run = queued && invoked.is_none();
    let retry = (!deferred
        && invoked.is_none()
        && (matches!(
            hr,
            ffi::E_UNEXPECTED | ffi::TF_E_SYNCHRONOUS | ffi::TF_E_LOCKED
        ) || matches!(
            session_hr,
            ffi::TF_S_ASYNC | ffi::TF_E_SYNCHRONOUS | ffi::TF_E_LOCKED
        )))
    .then(|| std::mem::replace(&mut (*session).edit, Edit::None));
    ffi::release(session.cast());
    let ok = hr >= 0 && (queued || invoked.is_some_and(|result| result.is_ok()));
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
        if (*edit).deferred && (*edit).result.is_none() {
            let service = (*edit).service;
            let id = (*edit).trace_id;
            if discard_pending_edit(service, id) {
                diagnostics::event(
                    Level::Warning,
                    "edit",
                    "edit_retry_discarded",
                    &[("edit_id", i64::from(id))],
                );
            }
        }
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
    let id = (*edit).trace_id;
    if !(*edit).may_run || ((*edit).deferred && !is_pending_edit(service, id)) {
        return ffi::S_OK;
    }
    (*edit).may_run = false;
    if (*edit).edit != Edit::CancelExternal && !(*edit).focus.is_current(service, (*edit).context) {
        if (*edit).deferred {
            discard_pending_edit(service, id);
            return ffi::S_OK;
        }
        (*edit).result = Some(Err(ffi::E_FAIL));
        return ffi::E_FAIL;
    }
    let sink = ptr::addr_of_mut!((*service).composition_sink_vtbl).cast();
    let state = ptr::addr_of_mut!((*service).composition);
    let result = if (*edit).composition_anchor {
        Ok(composition::inspect_anchor(state, (*edit).context, cookie))
    } else {
        composition::apply(
            state,
            (*edit).context,
            cookie,
            sink,
            &(*edit).edit,
            id,
            || {
                (*edit).edit == Edit::CancelExternal
                    || (*edit).focus.is_current(service, (*edit).context)
            },
        )
    };
    (*edit).result = Some(result);
    let hr = result.err().unwrap_or(ffi::S_OK);
    if (*edit).deferred {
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
