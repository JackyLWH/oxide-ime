//! 透過 TSF UIElement 與應用程式協商候選框顯示。
use std::ptr;
use std::sync::atomic::{AtomicU32, Ordering};

use super::Registration;
use crate::engine::Session;
use crate::tsf::ffi::{
    self, CandidateUiVtbl, ComPtr, ContextFullVtbl, Guid, HResult, Raw, UnknownVtbl,
};
use crate::tsf::OBJECTS;

const DOCUMENT_CHANGED: u32 = 0x01;
const COUNT_CHANGED: u32 = 0x02;
const SELECTION_CHANGED: u32 = 0x04;
const STRINGS_CHANGED: u32 = 0x08;
const PAGE_INDEX_CHANGED: u32 = 0x10;
const CURRENT_PAGE_CHANGED: u32 = 0x20;
const ALL_CHANGED: u32 = 0x3f;

const ELEMENT_GUID: Guid = Guid::new(
    0x4b8697e4,
    0x1a42,
    0x4f55,
    [0x84, 0xc7, 0xad, 0x9f, 0x33, 0xef, 0x1a, 0xa2],
);

#[derive(Clone, Copy)]
pub(crate) struct Callbacks {
    pub owner: Raw,
    // SAFETY: 四個回呼共用同一個 owner，解除連接後不可再經佢存取文字服務。
    pub set_selection: unsafe fn(Raw, usize) -> bool,
    pub finalize: unsafe fn(Raw) -> bool,
    pub abort: unsafe fn(Raw) -> bool,
    pub show: unsafe fn(Raw, bool),
}

#[repr(C)]
struct Element {
    vtbl: *const CandidateUiVtbl,
    refs: AtomicU32,
    callbacks: Callbacks,
    snapshot: Option<Session>,
    context: Option<ComPtr>,
    shown: bool,
    pages: Vec<u32>,
    changes: u32,
}

impl Element {
    fn context(&self) -> Raw {
        self.context
            .as_ref()
            .map_or(ptr::null_mut(), |context| context.as_raw())
    }

    fn page_of(&self, selected: Option<usize>) -> usize {
        let selected = selected.unwrap_or(0) as u32;
        self.pages
            .partition_point(|&start| start <= selected)
            .saturating_sub(1)
    }
}

static VTABLE: CandidateUiVtbl = CandidateUiVtbl {
    base: UnknownVtbl {
        query,
        add_ref,
        release,
    },
    description,
    guid,
    show,
    is_shown,
    flags,
    document,
    count,
    selection,
    string,
    page_index,
    set_page_index,
    current_page,
    set_selection,
    finalize,
    abort,
};

pub(crate) struct CandidateUi {
    registration: Registration,
    callbacks: Option<Callbacks>,
    element: Raw,
}

impl CandidateUi {
    pub(crate) fn new() -> Self {
        Self {
            registration: Registration::default(),
            callbacks: None,
            element: ptr::null_mut(),
        }
    }

    // SAFETY: 管理器同回呼擁有者喺連接期間有效，跨呼叫保留嘅 COM 介面須持有引用。
    pub(crate) unsafe fn attach(
        &mut self,
        manager: Raw,
        callbacks: Callbacks,
        require_manager: bool,
    ) {
        self.registration.attach(manager, require_manager);
        self.callbacks = Some(callbacks);
    }

    fn create_element(callbacks: Callbacks) -> Raw {
        let element = Box::into_raw(Box::new(Element {
            vtbl: &VTABLE,
            refs: AtomicU32::new(1),
            callbacks,
            snapshot: None,
            context: None,
            shown: false,
            pages: Vec::new(),
            changes: ALL_CHANGED,
        }));
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        element.cast()
    }

    pub(crate) fn has_manager(&self) -> bool {
        self.registration.has_manager()
    }

    // SAFETY: this 指向存活嘅候選 UI，非空 element 由註冊物件持有。
    pub(crate) unsafe fn show_allowed(this: *const Self) -> bool {
        if (*this).element.is_null() {
            (*this).registration.fallback_show()
        } else {
            (*((*this).element as *const Element)).shown
        }
    }

    // SAFETY: 候選介面仍然有效，取得嘅文件指標只可喺引用仍存活時使用。
    pub(crate) unsafe fn context(this: *const Self) -> Raw {
        if (*this).element.is_null() {
            ptr::null_mut()
        } else {
            (*((*this).element as *const Element)).context()
        }
    }

    /// 外部宿主繪製時，數字鍵使用該宿主分頁後的可見列。
    // SAFETY: 由服務持有候選物件，按宿主頁面範圍核對列號先存取。
    pub(crate) unsafe fn index_for_host_row(
        this: *const Self,
        session: &Session,
        row: usize,
    ) -> Option<Option<usize>> {
        let element = ((*this).element as *const Element).as_ref()?;
        if element.shown || (*this).registration.id.is_none() {
            return None;
        }
        if !element.snapshot.as_ref()?.same_ui_strings(session) {
            return None;
        }
        let index = session.ui_selection()?;
        let count = session.ui_count();
        let page = element
            .pages
            .partition_point(|&start| start as usize <= index)
            .checked_sub(1)?;
        let start = element.pages[page] as usize;
        let end = element.pages.get(page + 1).map_or(count, |&n| n as usize);
        Some((row < end - start).then_some(start + row))
    }

    /// 傳入原始指標，避免 TSF 同步回呼時保留跨 COM 呼叫的 Rust 可變參考。
    // SAFETY: 註冊物件及管理器由服務持有，宿主同步重入時唔可沿用未保護嘅可變引用。
    pub(crate) unsafe fn update(this: *mut Self, snapshot: Session, context: Raw) -> bool {
        let count = snapshot.ui_count();
        if count == 0 {
            Self::end(this);
            return false;
        }
        let fresh = (*this).element.is_null();
        if fresh {
            let Some(callbacks) = (*this).callbacks else {
                return (*this).registration.fallback_show();
            };
            (*this).element = Self::create_element(callbacks);
        }
        let element = (*this).element as *mut Element;
        let _keep = ComPtr::retain(element.cast());
        let registration = ptr::addr_of_mut!((*this).registration);
        let previous = (*element).snapshot.as_ref();
        let selection = snapshot.ui_selection();
        let old_selection = previous.and_then(Session::ui_selection);
        let old_page = (*element).page_of(old_selection);
        let context_changed = (*element).context() != context;
        let mut changes = if context_changed { DOCUMENT_CHANGED } else { 0 };
        if previous.is_none_or(|previous| previous.ui_count() != count) {
            changes |= COUNT_CHANGED;
        }
        if old_selection != selection {
            changes |= SELECTION_CHANGED;
        }
        if previous.is_none_or(|previous| !previous.same_ui_strings(&snapshot)) {
            changes |= STRINGS_CHANGED;
        }
        let unchanged = previous.is_some_and(|previous| {
            previous.ui_count() == count
                && previous.menu_open == snapshot.menu_open
                && previous.page_size() == snapshot.page_size()
        });
        if !unchanged || (*element).pages.is_empty() {
            let step = if snapshot.menu_open {
                count
            } else {
                snapshot.page_size()
            };
            (*element).pages.clear();
            (*element)
                .pages
                .extend((0..count).step_by(step).map(|n| n as u32));
            changes |= PAGE_INDEX_CHANGED;
        }
        if old_page != (*element).page_of(selection) {
            changes |= PAGE_INDEX_CHANGED | CURRENT_PAGE_CHANGED;
        }
        (*element).changes = if fresh { ALL_CHANGED } else { changes };
        if (*registration).has_manager()
            && (!(*registration).fallback_show() || (!fresh && !(*element).shown))
        {
            snapshot.prepare_ui_candidates();
        }
        (*element).snapshot = Some(snapshot);
        if context_changed {
            let context = (!context.is_null()).then(|| ComPtr::retain(context));
            drop(std::mem::replace(&mut (*element).context, context));
        }
        if !fresh {
            if changes != 0 {
                Registration::update(registration);
            }
        } else if let Some(manager) = (*registration).manager() {
            let manager = ComPtr::retain(manager);
            let (show, id) = Registration::begin_request(
                manager.as_raw(),
                element.cast(),
                (*registration).fallback_show(),
            );
            if (*this).element != element.cast() {
                if let Some(id) = id {
                    let manager = manager.as_raw();
                    (ffi::vtable::<ffi::UiElementMgrVtbl>(manager).end)(manager, id);
                }
                return false;
            }
            (*registration).id = id;
            (*element).shown = show;
            if !show {
                // 由宿主繪製時，首次 Begin 後也要通知宿主讀取候選內容。
                if let Some(snapshot) = &(*element).snapshot {
                    snapshot.prepare_ui_candidates();
                }
                Registration::update(registration);
            }
        } else {
            (*element).shown = (*registration).fallback_show();
        }
        (*this).element == element.cast() && (*element).shown
    }

    // SAFETY: 結束通知期間保留註冊介面，通知後唔可重用已交還嘅 UI 識別碼。
    pub(crate) unsafe fn end(this: *mut Self) {
        let element = std::mem::replace(&mut (*this).element, ptr::null_mut()) as *mut Element;
        let context = if element.is_null() {
            None
        } else {
            (*element).callbacks.owner = ptr::null_mut();
            (*element).snapshot = None;
            (*element).shown = false;
            (*element).pages.clear();
            (*element).context.take()
        };
        Registration::end(ptr::addr_of_mut!((*this).registration));
        drop(context);
        if !element.is_null() {
            ffi::release(element.cast());
        }
    }

    // SAFETY: 先撤銷對擁有者嘅回呼，再交還仍持有嘅介面引用，喺原執行緒執行。
    pub(crate) unsafe fn detach(this: *mut Self) {
        (*this).callbacks = None;
        Self::end(this);
        drop((*this).registration.manager.take());
    }
}

impl Drop for CandidateUi {
    fn drop(&mut self) {
        // SAFETY: 候選介面仍由物件持有，先結束 TSF 顯示再解除回呼。
        unsafe { Self::detach(self) }
    }
}

// SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
unsafe extern "system" fn query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    crate::tsf::panic_boundary::run("candidates.query", ffi::E_FAIL, || {
        if iid.is_null() || out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if *iid != ffi::IID_IUnknown
            && *iid != ffi::IID_ITfUIElement
            && *iid != ffi::IID_ITfCandidateListUIElement
            && *iid != ffi::IID_ITfCandidateListUIElementBehavior
        {
            return ffi::E_NOINTERFACE;
        }
        *out = this;
        add_ref(this);
        ffi::S_OK
    })
}

// SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("candidates.add_ref", 0, || {
        (*(this as *mut Element))
            .refs
            .fetch_add(1, Ordering::Relaxed)
            + 1
    })
}

// SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
unsafe extern "system" fn release(this: Raw) -> u32 {
    crate::tsf::panic_boundary::run("candidates.release", 0, || {
        let element = this as *mut Element;
        let refs = (*element).refs.fetch_sub(1, Ordering::Release) - 1;
        if refs == 0 {
            std::sync::atomic::fence(Ordering::Acquire);
            drop(Box::from_raw(element));
            OBJECTS.fetch_sub(1, Ordering::SeqCst);
        }
        refs
    })
}

// SAFETY: this 指向仍由 TSF 持有嘅介面，回呼先確認擁有者仍連接。
unsafe fn element_callback(
    this: Raw,
    entry: &'static str,
    action: impl FnOnce() -> HResult,
) -> HResult {
    let owner = (*this.cast::<Element>()).callbacks.owner;
    crate::tsf::service::guard_callback(owner, entry, action).unwrap_or(ffi::E_FAIL)
}

// SAFETY: 非空 out 可接收 BSTR，成功後由呼叫端釋放。
unsafe extern "system" fn description(this: Raw, out: *mut Raw) -> HResult {
    element_callback(this, "candidates.description", || {
        ffi::write_bstr("Oxide IME 候選", out)
    })
}
// SAFETY: out 須可寫入一個 GUID，元素本身由 TSF 保活。
unsafe extern "system" fn guid(this: Raw, out: *mut Guid) -> HResult {
    element_callback(this, "candidates.guid", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ELEMENT_GUID;
        ffi::S_OK
    })
}
// SAFETY: this 係仍有效嘅 UI 介面，顯示通知期間擁有者可能同步重入。
unsafe extern "system" fn show(this: Raw, value: i32) -> HResult {
    element_callback(this, "candidates.show", || {
        let element = this as *mut Element;
        let owner = (*element).callbacks.owner;
        if owner.is_null() {
            return ffi::E_FAIL;
        }
        (*element).shown = value != 0;
        ((*element).callbacks.show)(owner, value != 0);
        ffi::S_OK
    })
}
// SAFETY: this 係有效 UI 元素，非空 out 可寫入 BOOL。
unsafe extern "system" fn is_shown(this: Raw, out: *mut i32) -> HResult {
    element_callback(this, "candidates.is_shown", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = (*(this as *mut Element)).shown as i32;
        ffi::S_OK
    })
}
// SAFETY: 非空 out 須可接收 DWORD，依目前 UI 元素狀態寫入。
unsafe extern "system" fn flags(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "candidates.flags", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = (*(this as *mut Element)).changes;
        ffi::S_OK
    })
}
// SAFETY: this 所持有嘅 context 喺查詢期間存活，成功後將文件引用交畀宿主。
unsafe extern "system" fn document(this: Raw, out: *mut Raw) -> HResult {
    element_callback(this, "candidates.document", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        let context = (*(this as *mut Element)).context();
        if context.is_null() {
            return ffi::E_FAIL;
        }
        (ffi::vtable::<ContextFullVtbl>(context).get_document_mgr)(context, out)
    })
}
// SAFETY: 存活嘅候選快照提供數量，非空輸出槽可寫入 u32。
unsafe extern "system" fn count(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "candidates.count", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = (*(this as *mut Element))
            .snapshot
            .as_ref()
            .map_or(0, |s| s.ui_count() as u32);
        ffi::S_OK
    })
}
// SAFETY: 由候選介面讀取選取狀態，非空 out 可接收索引。
unsafe extern "system" fn selection(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "candidates.selection", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        let selected = (*(this as *mut Element))
            .snapshot
            .as_ref()
            .and_then(Session::ui_selection);
        if let Some(selected) = selected {
            *out = selected as u32;
            ffi::S_OK
        } else {
            ffi::S_FALSE
        }
    })
}
// SAFETY: 候選快照喺索引查詢期間存活，輸出 BSTR 成功後交畀宿主。
unsafe extern "system" fn string(this: Raw, index: u32, out: *mut Raw) -> HResult {
    element_callback(this, "candidates.string", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        #[cfg(feature = "integration-fixtures")]
        crate::tsf::panic_fixture::inject(crate::tsf::panic_fixture::Point::CandidateString);
        match (*(this as *mut Element))
            .snapshot
            .as_ref()
            .and_then(|s| s.ui_text(index as usize))
        {
            Some(value) => ffi::write_bstr(&value, out),
            None => ffi::E_INVALIDARG,
        }
    })
}
// SAFETY: 輸出陣列必須容納所報容量，寫入上限取實際頁數同容量較小者。
unsafe extern "system" fn page_index(
    this: Raw,
    out: *mut u32,
    size: u32,
    count: *mut u32,
) -> HResult {
    element_callback(this, "candidates.page_index", || {
        if count.is_null() || (size > 0 && out.is_null()) {
            return ffi::E_POINTER;
        }
        let pages = &(*(this as *mut Element)).pages;
        *count = pages.len() as u32;
        for (i, page) in pages.iter().take(size as usize).enumerate() {
            *out.add(i) = *page;
        }
        ffi::S_OK
    })
}
// SAFETY: 非空 pages 須可讀 count 個 u32，先核對數目同排序，複製後唔保存宿主指標。
unsafe extern "system" fn set_page_index(this: Raw, pages: *const u32, count: u32) -> HResult {
    element_callback(this, "candidates.set_page_index", || {
        if pages.is_null() || count == 0 {
            return ffi::E_INVALIDARG;
        }
        let element = this as *mut Element;
        let total = (*element).snapshot.as_ref().map_or(0, |s| s.ui_count());
        if count as usize > total {
            return ffi::E_INVALIDARG;
        }
        let pages = std::slice::from_raw_parts(pages, count as usize);
        if pages[0] != 0
            || pages.iter().any(|p| *p as usize >= total)
            || pages.windows(2).any(|p| p[0] >= p[1])
        {
            return ffi::E_INVALIDARG;
        }
        pages.clone_into(&mut (*element).pages);
        ffi::S_OK
    })
}
// SAFETY: 候選介面須存活至讀完分頁狀態，非空 out 可寫入 u32。
unsafe extern "system" fn current_page(this: Raw, out: *mut u32) -> HResult {
    element_callback(this, "candidates.current_page", || {
        if out.is_null() {
            return ffi::E_POINTER;
        }
        let element = &*(this as *mut Element);
        *out = element.page_of(element.snapshot.as_ref().and_then(Session::ui_selection)) as u32;
        ffi::S_OK
    })
}
// SAFETY: this 係仍有效嘅候選介面，驗證索引後先通知服務，通知可同步重入。
unsafe extern "system" fn set_selection(this: Raw, index: u32) -> HResult {
    element_callback(this, "candidates.set_selection", || {
        let element = this as *mut Element;
        let owner = (*element).callbacks.owner;
        if owner.is_null() || !((*element).callbacks.set_selection)(owner, index as usize) {
            ffi::E_FAIL
        } else {
            ffi::S_OK
        }
    })
}
// SAFETY: 宿主持有候選介面，轉交選字前須確認 owner 仍連接。
unsafe extern "system" fn finalize(this: Raw) -> HResult {
    element_callback(this, "candidates.finalize", || {
        let element = this as *mut Element;
        let owner = (*element).callbacks.owner;
        if owner.is_null() || !((*element).callbacks.finalize)(owner) {
            ffi::E_FAIL
        } else {
            ffi::S_OK
        }
    })
}
// SAFETY: 宿主持有候選介面，取消回呼可能同步結束本次 UI。
unsafe extern "system" fn abort(this: Raw) -> HResult {
    element_callback(this, "candidates.abort", || {
        let element = this as *mut Element;
        let owner = (*element).callbacks.owner;
        if owner.is_null() || !((*element).callbacks.abort)(owner) {
            ffi::E_FAIL
        } else {
            ffi::S_OK
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::Dictionary;
    use crate::engine::Key;
    use crate::tsf::ffi::UiElementMgrVtbl;
    use std::sync::Arc;

    #[repr(C)]
    struct Manager {
        vtbl: *const UiElementMgrVtbl,
        refs: AtomicU32,
        element: Raw,
        begins: u32,
        updates: u32,
        ends: u32,
    }

    static MANAGER_VTABLE: UiElementMgrVtbl = UiElementMgrVtbl {
        base: UnknownVtbl {
            query: manager_query,
            add_ref: manager_add_ref,
            release: manager_release,
        },
        begin: manager_begin,
        update: manager_update,
        end: manager_end,
    };

    // SAFETY: 輸入介面須持有 COM 引用，IID 可讀，成功時將增加引用嘅介面交畀呼叫端。
    unsafe extern "system" fn manager_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
        if iid.is_null() || out.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if *iid != ffi::IID_IUnknown && *iid != ffi::IID_ITfUIElementMgr {
            return ffi::E_NOINTERFACE;
        }
        *out = this;
        manager_add_ref(this);
        ffi::S_OK
    }
    // SAFETY: 介面必須仍有有效引用，透過所屬物件增加引用，唔可復活已釋放物件。
    unsafe extern "system" fn manager_add_ref(this: Raw) -> u32 {
        (*(this as *mut Manager))
            .refs
            .fetch_add(1, Ordering::SeqCst)
            + 1
    }
    // SAFETY: 呼叫端交還一個有效引用；可能觸發最終釋放，返回後不可再經該引用存取。
    unsafe extern "system" fn manager_release(this: Raw) -> u32 {
        (*(this as *mut Manager))
            .refs
            .fetch_sub(1, Ordering::SeqCst)
            - 1
    }
    // SAFETY: 測試管理器持有元素引用，show 同 id 指向獨立可寫槽。
    unsafe extern "system" fn manager_begin(
        this: Raw,
        element: Raw,
        show: *mut i32,
        id: *mut u32,
    ) -> HResult {
        let manager = &mut *(this as *mut Manager);
        manager.begins += 1;
        manager.element = element;
        ffi::add_ref(element);
        *show = 0;
        *id = 17;
        ffi::S_OK
    }
    // SAFETY: this 係測試配置嘅 Manager，測試串行派送更新通知。
    unsafe extern "system" fn manager_update(this: Raw, id: u32) -> HResult {
        assert_eq!(id, 17);
        (*(this as *mut Manager)).updates += 1;
        ffi::S_OK
    }
    // SAFETY: 測試管理器仍存活，取出元素並交還開始時取得嘅引用。
    unsafe extern "system" fn manager_end(this: Raw, id: u32) -> HResult {
        assert_eq!(id, 17);
        let manager = &mut *(this as *mut Manager);
        manager.ends += 1;
        let element = std::mem::replace(&mut manager.element, ptr::null_mut());
        ffi::release(element);
        ffi::S_OK
    }

    #[derive(Default)]
    struct Calls {
        selection: usize,
        finalized: usize,
        aborted: usize,
        shown: bool,
    }
    thread_local! {
        static CALLS: std::cell::RefCell<Calls> = std::cell::RefCell::default();
    }
    fn selected(_: Raw, index: usize) -> bool {
        CALLS.with_borrow_mut(|calls| calls.selection = index);
        true
    }
    fn finalized(_: Raw) -> bool {
        CALLS.with_borrow_mut(|calls| calls.finalized += 1);
        true
    }
    fn aborted(_: Raw) -> bool {
        CALLS.with_borrow_mut(|calls| calls.aborted += 1);
        true
    }
    fn shown(_: Raw, value: bool) {
        CALLS.with_borrow_mut(|calls| calls.shown = value);
    }

    #[link(name = "oleaut32")]
    extern "system" {
        fn SysStringLen(value: Raw) -> u32;
        fn SysFreeString(value: Raw);
    }

    #[test]
    fn uiless_host_can_read_and_control_candidates_without_forcing_a_window() {
        let root = crate::tests::fixture_dir("uielement-test");
        std::fs::write(
            root.join("cangjie3.dict.yaml"),
            "---\n...\n日\ta\n曰\ta\n昌\ta\n",
        )
        .unwrap();
        std::fs::write(root.join("custom.dict.yaml"), "---\n...\n").unwrap();
        let mut session = Session::new(Arc::new(
            Dictionary::load(&root.join("cangjie3.dict.yaml"), None).unwrap(),
        ));
        session.handle(Key::ToggleMode);
        session.handle(Key::Letter('a'));
        // SAFETY: 測試擁有者由 COM 引用保持至模擬介面釋放。
        let owner = unsafe { crate::tsf::service::test_owner() };
        let mut manager = Manager {
            vtbl: &MANAGER_VTABLE,
            refs: AtomicU32::new(1),
            element: ptr::null_mut(),
            begins: 0,
            updates: 0,
            ends: 0,
        };
        let mut ui = CandidateUi::new();
        // SAFETY: 模擬管理器同擁有者喺 UI 回呼及解除訂閱期間保持有效。
        unsafe {
            ui.attach(
                (&mut manager as *mut Manager).cast(),
                Callbacks {
                    owner: owner.as_raw(),
                    set_selection: selected,
                    finalize: finalized,
                    abort: aborted,
                    show: shown,
                },
                true,
            );
            assert!(!CandidateUi::update(
                &mut ui,
                session.clone(),
                ptr::null_mut()
            ));
            assert_eq!(manager.begins, 1);
            assert_eq!(manager.updates, 1);
            let element = manager.element;
            let table = ffi::vtable::<CandidateUiVtbl>(element);
            let mut value = 0;
            assert_eq!((table.flags)(element, &mut value), ffi::S_OK);
            assert_eq!(value, ALL_CHANGED);
            assert_eq!((table.count)(element, &mut value), ffi::S_OK);
            assert_eq!(value, 3);
            assert_eq!((table.selection)(element, &mut value), ffi::S_OK);
            assert_eq!(value, 0);
            let mut text = ptr::null_mut();
            assert_eq!((table.string)(element, 2, &mut text), ffi::S_OK);
            assert!(!text.is_null());
            // SAFETY: 成功取得非空 BSTR，SysStringLen 回傳 UTF-16 長度，釋放前完成比較。
            let slice = std::slice::from_raw_parts(text.cast::<u16>(), SysStringLen(text) as usize);
            assert_eq!(String::from_utf16_lossy(slice), "昌");
            SysFreeString(text);
            let mut pages = [0u32; 2];
            assert_eq!(
                (table.page_index)(element, pages.as_mut_ptr(), 2, &mut value),
                ffi::S_OK
            );
            assert_eq!((pages, value), ([0, 2], 2));
            assert_eq!((table.current_page)(element, &mut value), ffi::S_OK);
            assert_eq!(value, 0);
            assert_eq!((table.set_selection)(element, 2), ffi::S_OK);
            assert_eq!(CALLS.with_borrow(|calls| calls.selection), 2);
            assert_eq!((table.finalize)(element), ffi::S_OK);
            assert_eq!((table.abort)(element), ffi::S_OK);
            assert_eq!(
                CALLS.with_borrow(|calls| (calls.finalized, calls.aborted)),
                (1, 1)
            );
            assert_eq!((table.show)(element, 1), ffi::S_OK);
            assert!(CALLS.with_borrow(|calls| calls.shown) && CandidateUi::show_allowed(&ui));
            session.handle(Key::Next);
            assert!(CandidateUi::update(
                &mut ui,
                session.clone(),
                ptr::null_mut()
            ));
            assert_eq!((table.flags)(element, &mut value), ffi::S_OK);
            assert_eq!(value, SELECTION_CHANGED);
            session.handle(Key::Next);
            assert!(CandidateUi::update(&mut ui, session, ptr::null_mut()));
            assert_eq!(manager.updates, 3);
            assert_eq!((table.flags)(element, &mut value), ffi::S_OK);
            assert_eq!(
                value,
                SELECTION_CHANGED | PAGE_INDEX_CHANGED | CURRENT_PAGE_CHANGED
            );
            assert_eq!((table.current_page)(element, &mut value), ffi::S_OK);
            assert_eq!(value, 1);
            assert_eq!(
                (table.set_page_index)(element, pages.as_ptr(), 1),
                ffi::S_OK
            );
            assert_eq!((table.current_page)(element, &mut value), ffi::S_OK);
            assert_eq!(value, 0);
            CandidateUi::end(&mut ui);
            assert_eq!(manager.ends, 1);
            CandidateUi::detach(&mut ui);
            assert_eq!(manager.refs.load(Ordering::SeqCst), 1);
        }
        crate::tests::remove_fixture(&root);
    }
}
