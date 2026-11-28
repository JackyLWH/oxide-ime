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
    focus::{is_current_context, same_object, FocusStamp},
    keys::{modifiers, shift_key, translate_key},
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
    unsafe fn new(context: Raw, focus: FocusStamp) -> Self {
        Self {
            id: 0,
            context: ComPtr::retain(context),
            focus,
            waiting: None,
            ready: VecDeque::new(),
        }
    }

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
}

enum Work {
    Edit(Edit),
    Commit(CommitContinuation),
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyState {
    ascii: bool,
    simplified: bool,
    startup: bool,
    input_mode: InputMode,
    menu: bool,
    fuzzy: bool,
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
    pub(super) unsafe fn enter(service: *mut TextService) -> Self {
        let previous = std::mem::replace(&mut (*service).dispatching, true);
        Self { service, previous }
    }
}

impl Drop for DispatchGuard {
    fn drop(&mut self) {
        unsafe { (*self.service).dispatching = self.previous }
    }
}

pub(super) unsafe fn cancel_pending(service: *mut TextService) {
    clear_input(service, false);
}

pub(super) unsafe fn finish_on_focus_loss(service: *mut TextService) {
    clear_input(service, has_confirmation(service));
}

pub(super) unsafe fn has_confirmation(service: *const TextService) -> bool {
    (*service)
        .session
        .as_ref()
        .is_some_and(Session::is_pending_confirmation)
}

unsafe fn clear_input(service: *mut TextService, keep_preedit: bool) {
    let _dispatch = DispatchGuard::enter(service);
    let had_deferred = (*service).deferred.take().is_some();
    let had_prepared = (*service).composition.has_prepared_commit();
    let target = (*service).composition.begin_cancel(keep_preedit);
    (*service).composition.finish_multiline();
    let had_menu = (*service).session.as_mut().is_some_and(|session| {
        session.reset_preedit();
        session.close_menu()
    });
    let had_candidates = !CandidateUi::context(ptr::addr_of!((*service).candidate_ui)).is_null();
    if target.is_some() || had_menu || had_deferred || had_prepared || had_candidates {
        super::layout::stop(service);
        remove_mouse_hook(service);
        CandidateUi::end(ptr::addr_of_mut!((*service).candidate_ui));
        (*service).window.reset();
    }
    if let Some(target) = target {
        edit::cancel_external(service, target);
    }
}

pub(super) unsafe fn cancel_from_click(service: *mut TextService) {
    // 點擊仍由宿主處理。原組字範圍已含預覽文字時，直接結束該組字。
    finish_on_focus_loss(service);
}

pub(super) unsafe fn perform_key(service: *mut TextService, context: Raw, key: Key) -> KeyResult {
    perform_key_at_boundary(service, context, key, false)
}

unsafe fn perform_key_at_boundary(
    service: *mut TextService,
    context: Raw,
    key: Key,
    after_confirmation: bool,
) -> KeyResult {
    if (*service).dispatching || (*service).client_id == 0 {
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
    let Some(transition) = source.and_then(|source| prepare_key(source, key)) else {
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
        let mut pending = DeferredInput::new(context, focus);
        // IMM 相容宿主會合併同一按鍵回呼中的上屏和新組字。
        // 下一筆組字在回到訊息迴圈後開始，讓宿主先收到上一筆的結果。
        if after_confirmation
            && matches!(transition.work, Some(Work::Edit(Edit::Preedit(_))))
            && (*service).window.ensure_window()
            && (*service)
                .window
                .post_event(REPLAY_KEYS, pending.id as isize)
        {
            pending.ready.push_back(transition);
            (*service).deferred = Some(pending);
            update_mouse_watch(service);
            KeyResult::Queued
        } else {
            run_transition(service, pending, transition)
        }
    }
}

fn prepare_key(source: &Session, key: Key) -> Option<Transition> {
    let mut next = source.clone();
    if !next.is_composing() {
        next.refresh_converter();
    }
    // 選字使用已顯示的快照，新組字再採用新版字庫。
    if !next.is_composing() || !matches!(key, Key::Select(_) | Key::SelectCandidate(_) | Key::Space)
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
    outcome.handled.then(|| Transition {
        key,
        next,
        previous,
        refreshed: outcome.edit == Edit::CandidatesRefreshed,
        commits_candidate: previous.composing
            && matches!(outcome.edit, Edit::Commit(_) | Edit::CommitCandidate(_)),
        work: Some(Work::Edit(outcome.edit)),
    })
}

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
    let transition = Transition {
        key: Key::SelectCandidate(index),
        next,
        previous,
        refreshed: edit == Edit::CandidatesRefreshed,
        commits_candidate: false,
        work: Some(Work::Edit(edit)),
    };
    // SetSelection 要同步回報結果。暫時取不到鎖時，由宿主重新選取，
    // 避免使用先前索引的 Finalize 先於這次選取。
    run_transition_with_retry(service, pending, transition, false).ui_accepted()
}

unsafe fn run_transition(
    service: *mut TextService,
    pending: DeferredInput,
    transition: Transition,
) -> KeyResult {
    run_transition_with_retry(service, pending, transition, true)
}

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
        Work::Edit(Edit::None | Edit::CandidatesRefreshed) => EditResult::Applied(None),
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

unsafe fn resolve_transition(
    service: *mut TextService,
    pending: DeferredInput,
    transition: Transition,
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
        _ => {}
    }
}

unsafe fn notice_input_cancelled(service: *mut TextService, pending: &DeferredInput) {
    if pending.has_focus(service) && (*service).window.ensure_window() {
        // 回呼有時仍持有編輯鎖，待離開回呼後才顯示提示。
        (*service)
            .window
            .post_event(PREEDIT_CANCELLED, pending.focus.epoch as isize);
    }
    update_mouse_watch(service);
}

unsafe fn process_ready(service: *mut TextService) {
    while (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| pending.waiting.is_none())
    {
        let mut pending = (*service).deferred.take().expect("已檢查等候中的動作");
        let Some(transition) = pending.ready.pop_front() else {
            break;
        };
        run_transition(service, pending, transition);
    }
}

unsafe fn is_pending_edit(service: *const TextService, id: u32) -> bool {
    (*service)
        .deferred
        .as_ref()
        .is_some_and(|pending| id == pending.id && pending.waiting.is_some())
}

pub(super) unsafe fn begin_pending_edit(service: *mut TextService, id: u32) -> bool {
    (*service)
        .deferred
        .as_mut()
        .filter(|pending| id == pending.id)
        .and_then(|pending| pending.waiting.as_mut())
        .is_some_and(|waiting| !std::mem::replace(&mut waiting.started, true))
}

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

unsafe fn before_host_edit(service: *mut TextService, context: Raw, show_retry: bool) -> bool {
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
            if show_retry && focus.is_current(service, context) {
                show_mode_toast(service, "等待上屏，請再按一次", None, context);
            }
            return true;
        }
    }
}

pub(super) unsafe fn synchronize_modes(service: *mut TextService) -> bool {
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
            Err(_) => MODE_RETRY,
        };
        (*service).next_mode_check = Some(Instant::now() + delay);
    }
    let ascii = session.ascii_mode;
    (*service).language_bar.set_ascii(ascii);
    ascii
}

pub(super) enum KeyInput {
    Execute(Key),
    ConfirmThenDeliver,
}

pub(super) unsafe fn observe_key_down(
    service: *mut TextService,
    context: Raw,
    key: usize,
) -> Option<KeyInput> {
    if (*service).dispatching || context.is_null() || !is_current_context(service, context) {
        return None;
    }
    let mods = modifiers();
    if effective_session(service, context).is_some_and(Session::is_pending_confirmation) {
        return Some(match key {
            0x31..=0x32 if mods.plain() => KeyInput::Execute(Key::Select(key - 0x31)),
            _ => KeyInput::ConfirmThenDeliver,
        });
    }
    if shift_key(key) {
        (*service).shift_pending = mods.can_toggle_shift();
        return None;
    }
    (*service).shift_pending = false;
    // 多數宿主先試探再執行同一按鍵，兩個回呼共用剛取得的模式。
    if (*service)
        .next_mode_check
        .is_none_or(|next| Instant::now() >= next)
    {
        synchronize_modes(service);
    }
    let session = effective_session(service, context)?;
    let action = translate_key(
        key,
        mods,
        session.is_composing(),
        session.menu_open,
        session.stroke_input(),
    )?;
    if let Key::Select(row) = action {
        if let Some(choice) =
            CandidateUi::index_for_host_row(ptr::addr_of!((*service).candidate_ui), session, row)
        {
            let action = choice.map_or(Key::Block, Key::SelectCandidate);
            return session.accepts(action).then_some(KeyInput::Execute(action));
        }
    }
    session.accepts(action).then_some(KeyInput::Execute(action))
}

unsafe fn effective_session<'a>(service: *const TextService, context: Raw) -> Option<&'a Session> {
    (*service)
        .deferred
        .as_ref()
        .filter(|pending| {
            pending.focus.matches_windows(service) && same_object(pending.context.as_raw(), context)
        })
        .and_then(projected_session)
        .or((*service).session.as_ref())
}

unsafe fn settle_confirmation(service: *mut TextService, context: Raw) {
    match perform_key(service, context, Key::SelectCandidate(0)) {
        KeyResult::Applied => {}
        KeyResult::Queued => {
            // 先嘗試完成上屏。宿主仍不給寫鎖時，不能吞掉原生按鍵。
            before_host_edit(service, context, false);
        }
        _ => keep_confirmation_preview(service, context),
    }
}

unsafe fn keep_confirmation_preview(service: *mut TextService, context: Raw) {
    if is_current_context(service, context) && has_confirmation(service) {
        // 預覽已在文件中。若原生鍵先改了文字或選取，延後只結束組字。
        finish_on_focus_loss(service);
    }
}

pub(super) unsafe fn confirm_before_native_key(
    service: *mut TextService,
    context: Raw,
    key: usize,
) -> bool {
    let Some(session) =
        effective_session(service, context).filter(|session| session.is_pending_confirmation())
    else {
        return false;
    };
    let mods = modifiers();
    if (0x31..=0x32).contains(&key) && mods.plain() {
        return false;
    }
    if key != 0x20 {
        let mut idle = session.clone();
        idle.reset_preedit();
        if translate_key(key, mods, false, idle.menu_open, idle.stroke_input())
            .is_some_and(|action| idle.accepts(action))
        {
            return false;
        }
    }
    // IMM 在預判接管時已把原鍵替換成 VK_PROCESSKEY，之後放行亦不能還原。
    // 在預判階段結束上一筆組字，這次按鍵由宿主自行處理。
    settle_confirmation(service, context);
    keep_confirmation_preview(service, context);
    if is_current_context(service, context) && !(*service).composition.is_active() {
        (*service).scintilla_confirmation =
            super::scintilla::ConfirmationOrder::before_key(service as usize, key);
    }
    (*service).shift_pending = shift_key(key) && mods.can_toggle_shift();
    true
}

pub(super) unsafe fn deliver_key_down(service: *mut TextService, context: Raw, key: usize) -> bool {
    let mut input = observe_key_down(service, context, key);
    let after_confirmation = matches!(input, Some(KeyInput::ConfirmThenDeliver));
    if after_confirmation {
        settle_confirmation(service, context);
        input = observe_key_down(service, context, key);
        if key == 0x20 {
            keep_confirmation_preview(service, context);
            return false;
        }
    }
    match input {
        Some(KeyInput::Execute(action)) => {
            perform_key_at_boundary(service, context, action, after_confirmation).eaten()
        }
        Some(KeyInput::ConfirmThenDeliver) | None if after_confirmation => {
            keep_confirmation_preview(service, context);
            false
        }
        Some(KeyInput::ConfirmThenDeliver) => false,
        None => host_edit_waits(service, context, key) && before_host_edit(service, context, true),
    }
}

fn projected_session(pending: &DeferredInput) -> Option<&Session> {
    pending
        .ready
        .back()
        .or(pending.waiting.as_ref().map(|waiting| &waiting.transition))
        .map(|transition| &transition.next)
}
