//! 由按鍵決定組字狀態、編輯鎖重試及共用模式。
use std::collections::VecDeque;
use std::ptr;
use std::rc::Rc;
use std::time::{Duration, Instant};

use super::super::{
    ffi::{ComPtr, Raw, Rect},
    language_bar::mode_label,
    ui_element::CandidateUi,
};
use super::{
    dictionaries,
    edit::{self, request_edit, CommitContinuation, EditResult},
    focus::{same_object, FocusStamp},
    keys::{dispatch, modifiers},
    mouse::{install_mouse_hook, remove_mouse_hook},
    presentation::{show_mode_toast, update_window},
    TextService, DICTIONARY,
};
use crate::broker::{self, ModeAction};
use crate::diagnostics::{self, Level};
use crate::dictionary::InputMode;
use crate::engine::{Edit, Key, Session};

pub(super) const DISMISS_MENU: usize = 1;
pub(super) const CANDIDATES_REFRESHED: &str = "候選已更新，請再選一次";
const REPLAY_KEYS: usize = 2;
const PREEDIT_CANCELLED: usize = 3;
const MAX_DEFERRED_KEYS: usize = 64;
const MODE_REFRESH: Duration = Duration::from_millis(25);
const MODE_RETRY: Duration = Duration::from_millis(150);

pub(super) struct DeferredInput {
    id: u32,
    context: ComPtr,
    focus: FocusStamp,
    waiting: Option<WaitingTransition>,
    ready: VecDeque<Transition>,
}

struct WaitingTransition {
    transition: Transition,
    edit: Rc<edit::InputEdit>,
    started: bool,
}

impl DeferredInput {
    // SAFETY: context 係有效 ITfContext，延期佇列會以 AddRef 保留獨立引用。
    unsafe fn new(context: Raw, focus: FocusStamp) -> Self {
        Self {
            id: 0,
            context: ComPtr::retain(context),
            focus,
            waiting: None,
            ready: VecDeque::new(),
        }
    }

    // SAFETY: 延期工作持有 context，service 由同一執行緒保活至焦點查詢完成。
    unsafe fn has_focus(&self, service: *const TextService) -> bool {
        self.focus.is_current(service, self.context.as_raw())
    }
}

struct Transition {
    key: Key,
    next: Session,
    previous: KeyState,
    work: Option<Work>,
    refreshed: bool,
    commits_candidate: bool,
    reprepare: bool,
}

enum Work {
    Edit(Edit),
    Commit(CommitContinuation),
}

impl Work {
    fn for_edit(edit: Edit) -> (Self, bool) {
        match edit {
            Edit::CandidatesRefreshed(preedit) => {
                (Self::Edit(preedit.map_or(Edit::None, Edit::Preedit)), true)
            }
            edit => (Self::Edit(edit), false),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyState {
    ascii: bool,
    simplified: bool,
    startup: bool,
    input_mode: InputMode,
    menu: bool,
    fuzzy: bool,
    prediction: crate::broker::Prediction,
    composing: bool,
}

impl KeyState {
    fn of(session: &Session) -> Self {
        Self {
            ascii: session.ascii_mode,
            simplified: session.simplification,
            startup: session.startup_ascii,
            input_mode: session.input_mode,
            menu: session.menu_open,
            fuzzy: session.fuzzy_enabled,
            prediction: session.prediction,
            composing: session.is_composing(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyResult {
    Pass,
    Applied,
    Queued,
    Refreshed,
    Interrupted,
}

impl KeyResult {
    pub(super) fn eaten(self) -> bool {
        self != Self::Pass
    }

    pub(super) fn ui_accepted(self) -> bool {
        matches!(self, Self::Applied | Self::Queued)
    }
}

pub(super) struct DispatchGuard {
    service: *mut TextService,
    previous: bool,
}

impl DispatchGuard {
    // SAFETY: 守衛借用服務嘅派送狀態，析構還原之前 TextService 必須仍存活。
    pub(super) unsafe fn enter(service: *mut TextService) -> Self {
        let previous = std::mem::replace(&mut (*service).dispatching, true);
        Self { service, previous }
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        // SAFETY: 守衛只喺文字服務回呼期間存活，退出時還原原有派送狀態。
        unsafe { (*self.service).dispatching = self.previous }
    }
}

// SAFETY: 須喺持有服務引用時取消，先移出延期狀態再呼叫可重入嘅 TSF 介面。
pub(super) unsafe fn cancel_pending(service: *mut TextService) {
    let _dispatch = DispatchGuard::enter(service);
    let had_deferred = (*service).deferred.take().is_some();
    let had_prepared = (*service).composition.has_prepared_commit();
    let target = (*service).composition.begin_cancel();
    (*service).composition.finish_multiline();
    let had_menu = reset_session(service);
    let had_candidates = !CandidateUi::context(ptr::addr_of!((*service).candidate_ui)).is_null();
    remove_mouse_hook(service);
    if target.is_some() || had_menu || had_deferred || had_prepared || had_candidates {
        super::layout::stop(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        (*service).window.reset();
    }
    if let Some(target) = target {
        edit::cancel_external(service, target);
    }
}

// SAFETY: 僅喺服務執行緒借用 session，呼叫端不可同時持有其可變引用。
unsafe fn reset_session(service: *mut TextService) -> bool {
    (*service).session.as_mut().is_some_and(|session| {
        session.clear_candidate_context();
        session.reset_preedit();
        session.close_menu()
    })
}

// SAFETY: 服務仍由最外層回呼持有，清理前已退出失敗操作嘅借用。
pub(super) unsafe fn reset_after_panic(service: *mut TextService) {
    let _dispatch = DispatchGuard::enter(service);
    (*service).deferred.take();
    (*service).next_mode_check = None;
    reset_session(service);
    super::reset_shift(service);
    (*service).eaten_keys.fill(false);
    (*service).window.reset();
    (*service).mode_toast.reset();
    super::layout::stop(service);
    remove_mouse_hook(service);
    CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
    super::ToastUi::end(ptr::addr_of_mut!((*service).toast_ui));
}

// SAFETY: 只喺掛鈎仍綁定有效文字服務時取消組字，唔保留滑鼠事件指標。
pub(super) unsafe fn cancel_from_click(service: *mut TextService) {
    // 點擊仍由宿主處理。
    if (*service).composition.is_active() {
        diagnostics::event(Level::Detail, "tsf", "composition_click_cancel", &[]);
    }
    cancel_pending(service);
}

// SAFETY: service 由目前回呼持有，清理前文期間無其他 session 借用。
pub(super) unsafe fn clear_candidate_context(service: *mut TextService) {
    if let Some(session) = (*service)
        .session
        .as_mut()
        .filter(|session| session.has_candidate_context())
    {
        session.clear_candidate_context();
        update_mouse_watch(service);
    }
    if let Some(pending) = (*service).deferred.as_mut() {
        if let Some(waiting) = &mut pending.waiting {
            waiting.transition.next.clear_candidate_context();
        }
        for transition in &mut pending.ready {
            transition.next.clear_candidate_context();
        }
    }
}

// SAFETY: service 同非空 context 必須喺按鍵回呼期間有效，延期前另持引用。
pub(super) unsafe fn perform_key(service: *mut TextService, context: Raw, key: Key) -> KeyResult {
    if (*service).dispatching || (*service).callbacks.blocked || (*service).client_id == 0 {
        return KeyResult::Pass;
    }
    let _dispatch = DispatchGuard::enter(service);
    // 候選和組字可在宿主回呼期間結束；持有本次動作使用的 context。
    let _context = (!context.is_null()).then(|| ComPtr::retain(context));
    let focus = FocusStamp::capture(service);
    if !context.is_null() && !focus.is_current(service, context) {
        return KeyResult::Pass;
    }
    let mut pending = (*service).deferred.take().filter(|pending| {
        same_object(pending.context.as_raw(), context) && pending.has_focus(service)
    });
    if let Some(queued) = pending.as_ref() {
        if queued.ready.len() >= MAX_DEFERRED_KEYS {
            notice_input_cancelled(service, queued);
            diagnostics::event(Level::Warning, "edit", "input_queue_full", &[]);
            return KeyResult::Interrupted;
        }
    } else {
        let active = (*service).composition.context();
        let ui_context = CandidateUi::context(ptr::addr_of!((*service).candidate_ui));
        let stale_composition = !active.is_null()
            && (!same_object(active, context)
                || (*service)
                    .session
                    .as_ref()
                    .is_none_or(|session| !session.is_composing()));
        let stale_ui = !ui_context.is_null() && !same_object(ui_context, context);
        if !context.is_null() && (stale_composition || stale_ui) {
            cancel_pending(service);
        }
        if key == Key::ToggleMode {
            synchronize_modes(service);
        }
    }
    let source = pending
        .as_ref()
        .and_then(projected_session)
        .or((*service).session.as_ref());
    let Some(transition) = source.and_then(|source| prepare_key(source, key, pending.is_some()))
    else {
        (*service).deferred = pending;
        return KeyResult::Pass;
    };
    if let Some(mut queued) = pending.take() {
        queued.ready.push_back(transition);
        (*service).deferred = Some(queued);
        process_ready(service);
        KeyResult::Queued
    } else if context.is_null() {
        if matches!(transition.work, Some(Work::Edit(Edit::None))) {
            finish_transition(service, context, focus, transition, None, false);
            KeyResult::Applied
        } else {
            KeyResult::Pass
        }
    } else {
        run_transition(service, DeferredInput::new(context, focus), transition)
    }
}

fn prepare_key(source: &Session, key: Key, queued: bool) -> Option<Transition> {
    let mut next = source.clone();
    let reprepare = queued && next.prediction.uses_context();
    if reprepare {
        // 等候編輯鎖的提交尚未上屏。此處只推進按鍵狀態，輪到執行時才採用實際前文。
        next.clear_candidate_context();
    }
    if !next.is_composing() {
        next.refresh_converter();
    }
    // 選字、瀏覽及分隔沿用畫面上的候選，輸入下一個碼鍵才採用新版字庫。
    if !next.is_composing()
        || !matches!(
            key,
            Key::Select(_)
                | Key::SelectCandidate(_)
                | Key::FinalizeCandidate(_)
                | Key::Space
                | Key::Previous
                | Key::Next
                | Key::MoveCaret(_)
                | Key::MoveBoundary(_)
                | Key::MovePage(_)
                | Key::Symbol('\'')
        )
    {
        if let Ok(Some(updated)) = dictionaries(next.input_mode) {
            next.update_dictionaries(updated);
        }
    }
    if next.needs_local_phonetics(key) {
        let mut cache = DICTIONARY.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(store) = cache.as_mut() {
            next.set_fuzzy(store.fuzzy());
        }
    }
    let previous = KeyState::of(&next);
    let outcome = next.handle(key);
    outcome.handled.then(|| {
        let commits_candidate = previous.composing
            && matches!(outcome.edit, Edit::Commit(_) | Edit::CommitCandidate(_));
        let (work, refreshed) = Work::for_edit(outcome.edit);
        Transition {
            key,
            next,
            previous,
            refreshed,
            commits_candidate,
            reprepare,
            work: Some(work),
        }
    })
}

// SAFETY: UI 回呼擁有者仍然有效，選字時核對候選快照及文件狀態。
pub(super) unsafe fn perform_ui_selection(
    service: *mut TextService,
    context: Raw,
    index: usize,
) -> bool {
    if (*service).dispatching || (*service).deferred.is_some() || context.is_null() {
        return false;
    }
    let _dispatch = DispatchGuard::enter(service);
    let pending = DeferredInput::new(context, FocusStamp::capture(service));
    if !pending.has_focus(service) {
        return false;
    }
    let Some(mut next) = (*service).session.clone() else {
        return false;
    };
    let previous = KeyState::of(&next);
    let Some(edit) = next.ui_set_selection(index) else {
        return false;
    };
    let (work, refreshed) = Work::for_edit(edit);
    let transition = Transition {
        key: Key::SelectCandidate(index),
        next,
        previous,
        refreshed,
        commits_candidate: false,
        reprepare: false,
        work: Some(work),
    };
    // SetSelection 要同步回報結果。暫時取不到鎖時，由宿主重新選取，
    // 避免使用先前索引的 Finalize 先於這次選取。
    run_transition_with_retry(service, pending, transition, false).ui_accepted()
}

// SAFETY: 服務及目標 context 須有效至編輯要求建立，延期時另持引用。
unsafe fn run_transition(
    service: *mut TextService,
    pending: DeferredInput,
    transition: Transition,
) -> KeyResult {
    run_transition_with_retry(service, pending, transition, true)
}

// SAFETY: 原服務同文件嘅生命週期涵蓋編輯要求，延期分支自行持有引用。
unsafe fn run_transition_with_retry(
    service: *mut TextService,
    mut pending: DeferredInput,
    mut transition: Transition,
    retry: bool,
) -> KeyResult {
    let context = pending.context.as_raw();
    if !pending.has_focus(service) {
        return KeyResult::Pass;
    }
    let result = match transition.work.take().expect("等候的動作尚未執行") {
        Work::Edit(Edit::None) if transition.next.menu_open && !transition.previous.menu => {
            EditResult::Applied(request_edit(service, context, Edit::Inspect).flatten())
        }
        Work::Edit(Edit::None) => EditResult::Applied(None),
        Work::Edit(edit) => {
            let first_candidates = (matches!(edit, Edit::Preedit(_))
                && CandidateUi::context(ptr::addr_of!((*service).candidate_ui)).is_null()
                && (*service).candidate_ui.has_manager()
                && transition.next.ui_count() != 0)
                .then(|| Box::new(transition.next.clone()));
            edit::request_action(service, context, edit, pending.focus, first_candidates)
        }
        Work::Commit(continuation) => {
            edit::continue_commit(service, context, pending.focus, continuation)
        }
    };
    if (*service).callbacks.blocked {
        return KeyResult::Interrupted;
    }
    if !pending.has_focus(service) {
        return if transition.commits_candidate
            || matches!(result, EditResult::Applied(_) | EditResult::Uncertain)
        {
            KeyResult::Interrupted
        } else {
            KeyResult::Pass
        };
    }
    if let EditResult::Retry(work) = result {
        if !retry {
            return KeyResult::Pass;
        }
        let focus = pending.focus;
        let commits_candidate = transition.commits_candidate;
        pending.id = work.id;
        transition.work = work.continuation.map(Work::Commit);
        let operation = Rc::new(work.edit);
        pending.waiting = Some(WaitingTransition {
            transition,
            edit: Rc::clone(&operation),
            started: false,
        });
        (*service).deferred = Some(pending);
        let accepted = edit::retry_edit(service, context, operation, work.id, focus);
        update_mouse_watch(service);
        return if accepted {
            KeyResult::Queued
        } else if commits_candidate {
            KeyResult::Interrupted
        } else {
            KeyResult::Pass
        };
    }
    resolve_transition(service, pending, transition, result, false)
}

// SAFETY: 在原有文字服務執行緒處理結果，使用 context 前須核對焦點。
unsafe fn resolve_transition(
    service: *mut TextService,
    pending: DeferredInput,
    mut transition: Transition,
    result: EditResult,
    was_deferred: bool,
) -> KeyResult {
    let context = pending.context.as_raw();
    match result {
        EditResult::Applied(anchor) => {
            let refreshed = transition.refreshed;
            let expected = KeyState::of(&transition.next);
            finish_transition(
                service,
                context,
                pending.focus,
                transition,
                anchor,
                !was_deferred,
            );
            if !pending.ready.is_empty() && pending.has_focus(service) {
                if (*service)
                    .session
                    .as_ref()
                    .is_some_and(|session| KeyState::of(session) == expected)
                {
                    (*service).deferred = Some(pending);
                } else {
                    notice_input_cancelled(service, &pending);
                }
            }
            if refreshed {
                KeyResult::Refreshed
            } else {
                KeyResult::Applied
            }
        }
        EditResult::Rejected => {
            if transition.commits_candidate
                || (*service).composition.has_prepared_commit()
                || (transition.previous.composing && !(*service).composition.is_active())
            {
                show_mode_toast(service, "未能上屏，請再選一次", None, context);
                KeyResult::Interrupted
            } else {
                if was_deferred || !pending.ready.is_empty() {
                    notice_input_cancelled(service, &pending);
                }
                KeyResult::Pass
            }
        }
        EditResult::Uncertain => {
            transition.next.clear_candidate_context();
            (*service).composition.finish_multiline();
            finish_transition(service, context, pending.focus, transition, None, false);
            if pending.has_focus(service) {
                show_mode_toast(service, "上屏結果不確定", None, context);
            }
            KeyResult::Interrupted
        }
        EditResult::Retry(_) => unreachable!(),
    }
}

// SAFETY: 完成編輯前仍持有目標文件同服務，呼叫 UI 時不可保留互斥借用。
unsafe fn finish_transition(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
    transition: Transition,
    anchor: Option<Rect>,
    inspect_anchor: bool,
) {
    if transition.refreshed {
        // 失效快照的宿主仍可能緊接 SetSelection 呼叫 Finalize。
        // 結束舊 COM 元素，要求宿主在新元素上重新選取。
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
    }
    if !context.is_null() && !focus.is_current(service, context) {
        return;
    }
    if transition.next.is_composing()
        && !(*service).composition.is_active()
        && !(*service).composition.has_prepared_commit()
    {
        return;
    }
    let refreshed = transition.refreshed;
    complete_key(service, context, focus, transition, anchor, inspect_anchor);
    if refreshed && focus.is_current(service, context) {
        show_mode_toast(service, CANDIDATES_REFRESHED, anchor, context);
    }
}

// SAFETY: 文字服務喺回呼期間存活，提交 session 後先透過宿主介面更新畫面。
unsafe fn complete_key(
    service: *mut TextService,
    context: Raw,
    focus: FocusStamp,
    transition: Transition,
    mut anchor: Option<Rect>,
    inspect_anchor: bool,
) {
    let Transition {
        key,
        mut next,
        previous,
        ..
    } = transition;
    if (!previous.composing && next.is_composing()) || (!previous.menu && next.menu_open) {
        (*service).window.reset();
    }
    let shared_change = if previous.ascii != next.ascii_mode {
        Some(ModeAction::ToggleAscii)
    } else if previous.simplified != next.simplification {
        Some(ModeAction::ToggleSimplification)
    } else if previous.startup != next.startup_ascii {
        Some(ModeAction::ToggleStartup)
    } else if previous.input_mode != next.input_mode {
        Some(ModeAction::for_input_mode(next.input_mode))
    } else if previous.fuzzy != next.fuzzy_enabled {
        Some(ModeAction::ToggleFuzzy)
    } else if previous.prediction.quick_candidates() != next.prediction.quick_candidates() {
        Some(ModeAction::ToggleQuickPrediction)
    } else if previous.prediction.context_enabled(InputMode::Jyutping)
        != next.prediction.context_enabled(InputMode::Jyutping)
    {
        Some(ModeAction::ToggleJyutpingPrediction)
    } else if previous.prediction != next.prediction {
        Some(ModeAction::for_prediction(next.input_mode))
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
                ("fuzzy", i64::from(next.fuzzy_enabled)),
                (
                    "prediction",
                    i64::from(next.prediction.enabled(next.input_mode)),
                ),
                ("input_mode", next.input_mode as i64),
                ("shared", i64::from(shared)),
            ],
        );
    }
    let changed_input_mode = previous.input_mode != next.input_mode;
    let input_mode = next.input_mode;
    let new_ascii = next.ascii_mode;
    let new_simplification = next.simplification;
    let new_fuzzy = next.fuzzy_enabled;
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
    } else if changed_input_mode {
        Some(input_mode.toast())
    } else if previous.fuzzy != new_fuzzy {
        Some(if new_fuzzy {
            "模糊拼音"
        } else {
            "精確拼音"
        })
    } else {
        None
    };
    if toast_label.is_some() && anchor.is_none() && inspect_anchor && !context.is_null() {
        anchor = request_edit(service, context, Edit::Inspect).flatten();
    }
    if !context.is_null() && !focus.is_current(service, context) {
        return;
    }
    update_window(service, anchor, context);
    if let Some(label) = toast_label.filter(|_| focus.matches_windows(service)) {
        show_mode_toast(service, label, anchor, context);
    }
    update_mouse_watch(service);
}

// SAFETY: 掛鈎只可喺服務所屬執行緒管理，服務銷毀前須解除。
unsafe fn update_mouse_watch(service: *mut TextService) {
    let session = (*service).session.as_ref();
    let menu = session.is_some_and(|session| session.menu_open)
        && (*service).window.visible_rect().is_some();
    if menu
        || session.is_some_and(Session::has_candidate_context)
        || (*service).composition.is_active()
        || (*service).deferred.is_some()
    {
        install_mouse_hook(service, menu);
    } else {
        remove_mouse_hook(service);
    }
}

// SAFETY: owner 由視窗建立時綁定，須指向存活嘅文字服務，張貼事件只帶數值。
pub(super) unsafe fn window_event(owner: Raw, kind: usize, token: isize) {
    let service = owner as *mut TextService;
    match kind {
        DISMISS_MENU if (*service).menu_mouse_hook == token as Raw && token != 0 => {
            cancel_pending(service);
        }
        REPLAY_KEYS
            if (*service)
                .deferred
                .as_ref()
                .is_some_and(|pending| pending.id == token as u32) =>
        {
            if !(*service).dispatching {
                let _dispatch = DispatchGuard::enter(service);
                process_ready(service);
            }
        }
        PREEDIT_CANCELLED if token as u32 == (*service).focus_epoch => {
            let context = (*service).composition.context();
            show_mode_toast(service, "輸入已取消", None, context);
        }
        super::layout::REFRESH_LAYOUT => super::layout::refresh(service, token as u32),
        super::focus::RECONCILE_DOCUMENT => super::focus::reconcile_document(service, token as u32),
        super::layout::INITIAL_LAYOUT_TIMEOUT => super::layout::initial_timeout(service),
        super::layout::RECHECK_LAYOUT => {
            (*service).window.cancel_event_timer(kind);
            super::layout::refresh(service, (*service).focus_epoch);
        }
        dispatch::PROXY_BACKSPACE => dispatch::proxy_backspace(service, token),
        dispatch::FINISH_SHIFT_TAP => dispatch::shift_timer(service),
        _ => {}
    }
}

// SAFETY: 延期操作持有 context，訊息傳遞期間服務同視窗關聯仍有效。
unsafe fn notice_input_cancelled(service: *mut TextService, pending: &DeferredInput) {
    if pending.has_focus(service) && (*service).window.ensure_window() {
        // 回呼有時仍持有編輯鎖，待離開回呼後才顯示提示。
        (*service)
            .window
            .post_event(PREEDIT_CANCELLED, pending.focus.epoch as isize);
    }
    update_mouse_watch(service);
}

// SAFETY: 服務由派送守衛保活，逐次取出待處理工作再進入可重入回呼。
unsafe fn process_ready(service: *mut TextService) {
    while (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| pending.waiting.is_none())
    {
        let mut pending = (*service).deferred.take().expect("已檢查等候中的動作");
        let Some(mut transition) = pending.ready.pop_front() else {
            break;
        };
        if transition.reprepare {
            let Some(replayed) = (*service)
                .session
                .as_ref()
                .and_then(|source| prepare_key(source, transition.key, false))
            else {
                notice_input_cancelled(service, &pending);
                break;
            };
            transition = replayed;
        }
        run_transition(service, pending, transition);
    }
}

// SAFETY: 服務仍由編輯回呼持有，只讀取目前延期要求嘅識別資料。
unsafe fn is_pending_edit(service: *const TextService, id: u32) -> bool {
    (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| id == pending.id && pending.waiting.is_some())
}

// SAFETY: 由同一 TSF 執行緒更新待處理要求，寫入期間不得重複借用。
pub(super) unsafe fn begin_pending_edit(service: *mut TextService, id: u32) -> bool {
    (*service)
        .deferred
        .as_mut()
        .filter(|pending| id == pending.id)
        .and_then(|pending| pending.waiting.as_mut())
        .is_some_and(|waiting| !std::mem::replace(&mut waiting.started, true))
}

// SAFETY: 只喺現有服務上移除相符嘅延期狀態，釋放引用時須容許重入。
pub(super) unsafe fn discard_pending_edit(service: *mut TextService, id: u32) -> bool {
    if !(*service).deferred.as_ref().is_some_and(|pending| {
        id == pending.id
            && pending
                .waiting
                .as_ref()
                .is_some_and(|waiting| !waiting.started)
    }) {
        return false;
    }
    let pending = (*service).deferred.take().expect("已檢查等候中的編輯");
    notice_input_cancelled(service, &pending);
    true
}

// SAFETY: 由持有服務引用嘅編輯工作階段完成，結果只交畀對應要求。
pub(super) unsafe fn finish_pending_edit(service: *mut TextService, id: u32, result: EditResult) {
    if !is_pending_edit(service, id) {
        return;
    }
    let _dispatch = DispatchGuard::enter(service);
    let mut pending = (*service).deferred.take().expect("已檢查等候中的編輯");
    if !pending.has_focus(service) {
        update_mouse_watch(service);
        return;
    }
    let transition = pending.waiting.take().expect("等候中的編輯").transition;
    if transition.work.is_some() && matches!(result, EditResult::Applied(_)) {
        pending.ready.push_front(transition);
        (*service).deferred = Some(pending);
    } else {
        resolve_transition(service, pending, transition, result, true);
    }
    if (*service).deferred.is_some() && (*service).window.ensure_window() {
        (*service).window.post_event(REPLAY_KEYS, id as isize);
    }
}

pub(super) fn edits_host_text(key: usize) -> bool {
    matches!(key, 0x08 | 0x0d | 0x2e)
}

// SAFETY: 文字服務由回呼保活，檢查狀態時不得同時修改延期佇列。
pub(super) unsafe fn host_edit_waits(
    service: *const TextService,
    context: Raw,
    key: usize,
) -> bool {
    // 只處理會直接改寫文字的單鍵，保留宿主及系統快捷鍵。
    edits_host_text(key)
        && !(*service).dispatching
        && !context.is_null()
        && modifiers().plain()
        && (*service).deferred.as_ref().is_some_and(|pending| {
            same_object(pending.context.as_raw(), context) && pending.has_focus(service)
        })
}

// SAFETY: 須喺原文字服務執行緒上處理宿主編輯，context 喺回呼期間有效。
pub(super) unsafe fn before_host_edit(service: *mut TextService, context: Raw) -> bool {
    let _dispatch = DispatchGuard::enter(service);
    let focus = FocusStamp::capture(service);
    loop {
        process_ready(service);
        let Some(pending) = (*service).deferred.as_ref() else {
            // 前一筆上屏遭拒時，避免宿主直接修改仍在文件中的組字。
            return !focus.is_current(service, context) || (*service).composition.is_active();
        };
        let Some(waiting) = pending.waiting.as_ref() else {
            return true;
        };
        // 若宿主已可給出同步鎖，先完成上一鍵。同步和非同步回呼共用同一編輯編號。
        let id = pending.id;
        let resumed = !waiting.started
            && edit::resume_edit(
                service,
                pending.context.as_raw(),
                Rc::clone(&waiting.edit),
                id,
                pending.focus,
            );
        // 請求同步鎖時，宿主也可能先送達原非同步回呼。
        if !resumed && is_pending_edit(service, id) {
            if focus.is_current(service, context) {
                show_mode_toast(service, "等待上屏，請再按一次", None, context);
            }
            return true;
        }
    }
}

// SAFETY: 目前服務仍有效，通知語言列前須結束 session 嘅可變借用。
pub(super) unsafe fn synchronize_modes(service: *mut TextService) -> bool {
    read_modes(service, false)
}

// SAFETY: 由服務啟用流程呼叫，初始化期間 TextService 已完整配置。
pub(super) unsafe fn initialize_modes(service: *mut TextService) -> bool {
    read_modes(service, true)
}

// SAFETY: 收到模式後只更新當前執行緒嘅服務，通知宿主時須容許重入。
unsafe fn read_modes(service: *mut TextService, starting: bool) -> bool {
    let may_refresh = (*service).deferred.is_none();
    let Some(session) = (*service).session.as_mut() else {
        return true;
    };
    // 已顯示的候選跟組字保留一組模式。新焦點及下一次組字採用共用狀態。
    if may_refresh && !session.is_composing() {
        let delay = match broker::modes(ModeAction::Read) {
            Ok(modes) => {
                session.set_modes(modes);
                MODE_REFRESH
            }
            Err(_) => {
                if starting && !session.is_sandboxed() {
                    if let Some(root) = crate::project_files::runtime_root() {
                        if let Ok(modes) = broker::startup_modes(root) {
                            session.set_modes(modes);
                            diagnostics::event(
                                Level::Detail,
                                "tsf",
                                "initial_modes",
                                &[("ascii_mode", i64::from(modes.ascii))],
                            );
                        }
                    }
                }
                MODE_RETRY
            }
        };
        (*service).next_mode_check = Some(Instant::now() + delay);
    }
    let ascii = session.ascii_mode;
    (*service).language_bar.set_ascii(ascii);
    ascii
}

// SAFETY: service 仍然有效，返回嘅 session 狀態不得借用已釋放嘅延期資料。
pub(super) unsafe fn effective_session<'a>(
    service: *const TextService,
    context: Raw,
) -> Option<&'a Session> {
    (*service)
        .deferred
        .as_ref()
        .filter(|pending| {
            pending.focus.matches_windows(service) && same_object(pending.context.as_raw(), context)
        })
        .and_then(projected_session)
        .or((*service).session.as_ref())
}

fn projected_session(pending: &DeferredInput) -> Option<&Session> {
    pending
        .ready
        .back()
        .or(pending.waiting.as_ref().map(|waiting| &waiting.transition))
        .map(|transition| &transition.next)
}
