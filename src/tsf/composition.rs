//! 使用原生 TSF composition 更新組字，並在單一編輯工作階段提交文字。
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;

use super::display_attribute::INPUT_ATTRIBUTE;
use super::ffi::{
    self, CategoryMgrVtbl, ComPtr, CompositionVtbl, ContextCompositionVtbl, ContextFullVtbl,
    ContextViewVtbl, HResult, InsertAtSelectionVtbl, PropertyVtbl, RangeVtbl, Raw, Rect, Selection,
    Variant, VariantData,
};
use crate::diagnostics::{self, Level};
use crate::engine::Edit;

const MAX_ORIGINAL_UTF16: usize = 8 * 1024 * 1024;
const MAX_DIAGNOSTIC_UTF16: usize = 32 * 1024;
pub(crate) const WRITE_UNCERTAIN: HResult = 0x8004a001u32 as i32;

struct ActiveComposition {
    object: ComPtr,
    context: ComPtr,
    text: CompositionText,
    display_applied: bool,
    panicked: bool,
}

impl ActiveComposition {
    fn cancellation(&self) -> Cancellation {
        Cancellation {
            context: self.context.clone(),
            object: self.object.clone(),
        }
    }
}

#[derive(Clone)]
struct CompositionText {
    original: Arc<[u16]>,
    preedit: Option<Rc<[u16]>>,
    writing: Option<CompositionWrite>,
}

#[derive(Clone)]
enum CompositionWrite {
    Preedit(Rc<[u16]>),
    Finish,
    // 宿主已接收文字，或回報結果未明。其後只可結束組字。
    Committed,
}

pub(super) struct Cancellation {
    pub context: ComPtr,
    pub object: ComPtr,
}

struct MultilineSelection {
    context: ComPtr,
    range: ComPtr,
    original: Arc<[u16]>,
}

pub(crate) struct CompositionState {
    active: Option<ActiveComposition>,
    cancelling: Vec<ActiveComposition>,
    multiline: Option<Rc<MultilineSelection>>,
    inserted: Option<ComPtr>,
    display_atom: u32,
}

impl CompositionState {
    pub(crate) fn new() -> Self {
        Self {
            active: None,
            cancelling: Vec::new(),
            multiline: None,
            inserted: None,
            display_atom: 0,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.is_some()
    }

    pub(crate) fn context(&self) -> Raw {
        self.active
            .as_ref()
            .map_or(ptr::null_mut(), |active| active.context.as_raw())
    }

    pub(crate) fn original(&self) -> Option<Arc<[u16]>> {
        self.active
            .as_ref()
            .map(|active| active.text.original.clone())
    }

    pub(crate) fn has_prepared_commit(&self) -> bool {
        self.multiline.is_some()
    }

    pub(crate) fn finish_multiline(&mut self) {
        self.multiline.take();
        self.inserted.take();
    }

    fn object(&self) -> Raw {
        self.active
            .as_ref()
            .map_or(ptr::null_mut(), |active| active.object.as_raw())
    }

    pub(super) fn begin_cancel(&mut self) -> Option<Cancellation> {
        let active = self.active.take()?;
        let target = active.cancellation();
        self.cancelling.push(active);
        Some(target)
    }

    pub(super) fn begin_panic_cancellation(
        &mut self,
        context: Option<Raw>,
    ) -> Option<Cancellation> {
        let matches = |active: &ActiveComposition| {
            context.is_none_or(|context| active.context.as_raw() == context)
        };
        self.finish_multiline();
        if self.active.as_ref().is_some_and(matches) {
            self.active.as_mut()?.panicked = true;
            return self.begin_cancel();
        }
        // SetText 可能同步失焦，將同一組字移到等待取消的清單。
        // 其他文件已排程的取消操作由原有的工作階段處理。
        let context = context?;
        let active = self.cancelling.iter_mut().rev().find(|active| {
            !active.panicked && active.context.as_raw() == context && active.text.writing.is_some()
        })?;
        active.panicked = true;
        Some(active.cancellation())
    }

    fn take_cancel(&mut self, object: Raw) -> Option<ActiveComposition> {
        let index = self
            .cancelling
            .iter()
            .position(|active| active.object.as_raw() == object)?;
        Some(self.cancelling.swap_remove(index))
    }

    fn writing_state(&mut self, object: Raw) -> Option<&mut CompositionText> {
        self.active
            .iter_mut()
            .chain(self.cancelling.iter_mut())
            .find(|active| active.object.as_raw() == object)
            .map(|active| &mut active.text)
    }

    pub(super) fn discard_cancel(&mut self, object: Raw) {
        self.take_cancel(object);
    }
}

// SAFETY: context 須係有效 ITfContext，cookie 來自該文件目前嘅編輯工作階段。
unsafe fn selection_range(context: Raw, cookie: u32) -> Result<ComPtr, HResult> {
    get_selection(context, cookie).map(|(range, _)| range)
}

// SAFETY: 讀鎖覆蓋 GetSelection，成功取得嘅範圍須接管一次引用。
unsafe fn get_selection(context: Raw, cookie: u32) -> Result<(ComPtr, Selection), HResult> {
    let mut selection = Selection {
        range: ptr::null_mut(),
        active_end: 0,
        interim: 0,
    };
    let mut fetched = 0;
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_selection)(
        context,
        cookie,
        u32::MAX,
        1,
        &mut selection,
        &mut fetched,
    );
    if hr < 0 {
        return Err(hr);
    }
    if fetched != 1 {
        return Err(ffi::E_UNEXPECTED);
    }
    Ok((ComPtr::from_out(hr, selection.range)?, selection))
}

// SAFETY: range 須係有效 ITfRange，Clone 成功後由 ComPtr 接管新引用。
unsafe fn clone_range(range: Raw) -> Result<ComPtr, HResult> {
    let mut result = ptr::null_mut();
    let hr = (ffi::vtable::<RangeVtbl>(range).clone_range)(range, &mut result);
    ComPtr::from_out(hr, result)
}

// SAFETY: 仍持有 ITfComposition 引用，取得範圍後以獨立引用維持生命週期。
unsafe fn composition_range(composition: Raw) -> Result<ComPtr, HResult> {
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<CompositionVtbl>(composition).get_range)(composition, &mut range);
    ComPtr::from_out(hr, range)
}

// SAFETY: 範圍同編輯鎖須屬同一文件，讀取上限以 UTF-16 單元計。
unsafe fn read_range(range: Raw, cookie: u32, limit: usize) -> Result<Vec<u16>, HResult> {
    read_range_within(range, cookie, limit)?.ok_or(ffi::E_FAIL)
}

// SAFETY: 在有效讀鎖下操作範圍複本，傳入嘅長度唔超過可寫陣列。
unsafe fn read_range_within(
    range: Raw,
    cookie: u32,
    limit: usize,
) -> Result<Option<Vec<u16>>, HResult> {
    let copy = clone_range(range)?;
    let mut text = Vec::new();
    loop {
        let mut buffer = [0u16; 1024];
        let mut count = 0;
        let hr = (ffi::vtable::<RangeVtbl>(copy.as_raw()).get_text)(
            copy.as_raw(),
            cookie,
            1,
            buffer.as_mut_ptr(),
            buffer.len() as u32,
            &mut count,
        );
        if hr < 0 {
            return Err(hr);
        }
        if count == 0 {
            break;
        }
        if count as usize > buffer.len() {
            return Err(ffi::E_FAIL);
        }
        if text.len() + count as usize > limit {
            return Ok(None);
        }
        text.extend_from_slice(&buffer[..count as usize]);
    }
    Ok(Some(text))
}

fn write_details(text: &[u16]) -> [(&'static str, i64); 5] {
    let mut newlines = 0;
    let mut carriage_returns = 0;
    let mut stops = 0;
    let mut line_stops = 0;
    for (index, &unit) in text.iter().enumerate() {
        match unit {
            0x000a => newlines += 1,
            0x000d => carriage_returns += 1,
            0x3002 => {
                stops += 1;
                if matches!(text.get(index + 1), Some(0x000a | 0x000d)) {
                    line_stops += 1;
                }
            }
            _ => {}
        }
    }
    [
        ("utf16", text.len() as i64),
        ("lf", newlines),
        ("cr", carriage_returns),
        ("ideographic_stops", stops),
        ("stops_before_break", line_stops),
    ]
}

// SAFETY: 寫入後仍持有同一範圍及編輯鎖，驗證只讀取受限長度。
unsafe fn inspect_write(range: Raw, cookie: u32, expected: &[u16], edit_id: u32) {
    if expected.len() > MAX_DIAGNOSTIC_UTF16 {
        return;
    }
    // 只讀本次寫入的範圍。文字留在記憶體，事件只保留比對結果及數量。
    match read_range(range, cookie, MAX_DIAGNOSTIC_UTF16) {
        Ok(actual) => {
            let mut fields = write_details(&actual).to_vec();
            fields.extend([
                ("edit_id", i64::from(edit_id)),
                ("exact", i64::from(actual == expected)),
            ]);
            diagnostics::event(Level::Detail, "edit", "readback", &fields);
        }
        Err(hr) => diagnostics::event(
            Level::Detail,
            "edit",
            "readback_failed",
            &[
                ("edit_id", i64::from(edit_id)),
                ("hresult", diagnostics::hresult(hr)),
            ],
        ),
    }
}

fn trace_write(operation: &'static str, text: &[u16], edit_id: u32, hr: HResult) {
    let mut fields = write_details(text).to_vec();
    fields.extend([
        ("edit_id", i64::from(edit_id)),
        ("hresult", diagnostics::hresult(hr)),
    ]);
    diagnostics::event(Level::Detail, "edit", operation, &fields);
}

// SAFETY: range 同寫入 cookie 必須匹配，文字切片保持至 SetText 返回。
unsafe fn set_range_text(range: Raw, cookie: u32, text: &[u16]) -> HResult {
    if text.len() > i32::MAX as usize {
        return ffi::E_FAIL;
    }
    let data = if text.is_empty() {
        ptr::null()
    } else {
        text.as_ptr()
    };
    (ffi::vtable::<RangeVtbl>(range).set_text)(range, cookie, 0, data, text.len() as i32)
}

// SAFETY: 須持有該 context 嘅寫鎖，插入文字同範圍輸出槽喺呼叫期間有效。
unsafe fn insert_at_selection(
    context: Raw,
    cookie: u32,
    encoded: &[u16],
    flags: u32,
    trace: Option<u32>,
    is_current: impl Fn() -> bool,
) -> Result<Option<ComPtr>, HResult> {
    let insert = ComPtr::query(context, &ffi::IID_ITfInsertAtSelection)?;
    let length = i32::try_from(encoded.len()).map_err(|_| ffi::E_FAIL)?;
    if !is_current() {
        return Err(ffi::E_FAIL);
    }
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<InsertAtSelectionVtbl>(insert.as_raw()).insert_text)(
        insert.as_raw(),
        cookie,
        flags,
        encoded.as_ptr(),
        length,
        &mut range,
    );
    if let Some(edit_id) = trace {
        trace_write("insert_at_selection", encoded, edit_id, hr);
    }
    if hr < 0 {
        return Err(hr);
    }
    // 寫入已成功；後續調整插入點失敗時不能把按鍵交回應用程式再輸入一次。
    let range = ComPtr::from_out(hr, range).ok();
    if let Some(range) = range.as_ref() {
        if let Some(edit_id) = trace {
            inspect_write(range.as_raw(), cookie, encoded, edit_id);
        }
        if is_current() {
            if let Some(caret) = caret_at_end(range.as_raw(), cookie) {
                let hr = set_caret(context, cookie, caret.as_raw());
                if hr < 0 {
                    diagnostics::result("edit", "set_inserted_caret", hr);
                }
            }
        }
    }
    Ok(range)
}

// SAFETY: context 必須支援 ITfContext vtable，屬性引用只喺成功後接管。
unsafe fn attribute_property(context: Raw) -> Result<ComPtr, HResult> {
    let mut property = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_property)(
        context,
        &ffi::GUID_PROP_ATTRIBUTE,
        &mut property,
    );
    ComPtr::from_out(hr, property)
}

// SAFETY: 組字物件同屬性範圍屬於同一 context，寫入期間須有有效 cookie。
unsafe fn apply_display_attribute(
    state: *mut CompositionState,
    object: Raw,
    context: Raw,
    cookie: u32,
    range: Raw,
) {
    if (*state).display_atom == 0 {
        let Ok(manager) =
            ffi::create_instance(&ffi::CLSID_TF_CategoryMgr, &ffi::IID_ITfCategoryMgr)
        else {
            return;
        };
        let mut atom = 0;
        if (ffi::vtable::<CategoryMgrVtbl>(manager.as_raw()).register_guid)(
            manager.as_raw(),
            &INPUT_ATTRIBUTE,
            &mut atom,
        ) >= 0
        {
            (*state).display_atom = atom;
        }
    }
    if (*state).display_atom == 0 {
        return;
    }
    if let Ok(property) = attribute_property(context) {
        let value = Variant {
            kind: 3,
            reserved: [0; 3],
            data: VariantData {
                storage: [(*state).display_atom as usize, 0],
            },
        }; // VT_I4
        if (ffi::vtable::<PropertyVtbl>(property.as_raw()).set_value)(
            property.as_raw(),
            cookie,
            range,
            &value,
        ) >= 0
        {
            if let Some(active) = (*state)
                .active
                .as_mut()
                .filter(|active| active.object.as_raw() == object)
            {
                active.display_applied = true;
            }
        }
    }
}

// SAFETY: 清除範圍須屬於目前 context，並持有寫鎖。
unsafe fn clear_display_attribute(context: Raw, cookie: u32, range: Raw) {
    if let Ok(property) = attribute_property(context) {
        let _ = (ffi::vtable::<PropertyVtbl>(property.as_raw()).clear)(
            property.as_raw(),
            cookie,
            range,
        );
    }
}

// SAFETY: range 仍受有效編輯鎖保護，移動嘅係獨立範圍複本。
unsafe fn caret_at_end(range: Raw, cookie: u32) -> Option<ComPtr> {
    let caret = clone_range(range).ok()?;
    let hr = (ffi::vtable::<RangeVtbl>(caret.as_raw()).collapse)(caret.as_raw(), cookie, 1); // TF_ANCHOR_END
    (hr >= 0).then_some(caret)
}

// SAFETY: 由同一組字範圍嘅複本計算插入點，偏移以 UTF-16 單元表示。
unsafe fn preedit_caret(range: Raw, cookie: u32, from_end: usize) -> Option<ComPtr> {
    let caret = caret_at_end(range, cookie)?;
    if from_end == 0 {
        return Some(caret);
    }
    let move_by = -i32::try_from(from_end).ok()?;
    let mut moved = 0;
    let range = caret.as_raw();
    let vtable = ffi::vtable::<RangeVtbl>(range);
    let hr = (vtable.shift_start)(range, cookie, move_by, &mut moved, ptr::null());
    if hr < 0 || moved != move_by {
        return None;
    }
    let hr = (vtable.collapse)(range, cookie, 0); // TF_ANCHOR_START
    (hr >= 0).then_some(caret)
}

// SAFETY: caret 範圍同 cookie 屬於該 context，設定期間保持引用。
unsafe fn set_caret(context: Raw, cookie: u32, caret: Raw) -> HResult {
    set_selection(context, cookie, caret, 0) // TF_AE_NONE
}

// SAFETY: 傳給 TSF 嘅選區結構及其範圍保持到同步設定完畢，cookie 必須可寫。
unsafe fn set_selection(context: Raw, cookie: u32, range: Raw, active_end: i32) -> HResult {
    let selection = Selection {
        range,
        active_end,
        interim: 0,
    };
    (ffi::vtable::<ContextFullVtbl>(context).set_selection)(context, cookie, 1, &selection)
}

// SAFETY: 當前寫鎖及選區必須屬於同一份多行提交文件。
unsafe fn confirm_multiline_caret(context: Raw, cookie: u32, inserted: Raw) -> Result<(), HResult> {
    let selection = selection_range(context, cookie)?;
    let raw = selection.as_raw();
    let vtbl = ffi::vtable::<RangeVtbl>(raw);
    let mut collapsed = 0;
    let mut start = 0;
    let mut end = 0;
    if (vtbl.is_empty)(raw, cookie, &mut collapsed) < 0
        || collapsed == 0
        || (vtbl.compare_start)(raw, cookie, inserted, 0, &mut start) < 0
        || (vtbl.compare_start)(raw, cookie, inserted, 1, &mut end) < 0
        || start < 0
        || end >= 0
    {
        return Ok(());
    }
    // 有些宿主在前一次編輯鎖釋放後才更新游標。只修正仍在本次
    // 插入範圍內的單一插入點，保留宿主在範圍之外的新選取。
    let caret = caret_at_end(inserted, cookie).ok_or(ffi::E_FAIL)?;
    let hr = set_caret(context, cookie, caret.as_raw());
    diagnostics::result("edit", "confirm_inserted_caret", hr);
    if hr < 0 {
        Err(hr)
    } else {
        Ok(())
    }
}

// SAFETY: 在有效讀鎖下查詢同一個 context 嘅範圍，view 引用涵蓋座標查詢。
unsafe fn text_anchor(context: Raw, cookie: u32, caret: Raw) -> Option<Rect> {
    let mut view = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_active_view)(context, &mut view);
    let view = ComPtr::from_out(hr, view).ok()?;
    let mut rect = Rect::default();
    let mut clipped = 0;
    let hr = (ffi::vtable::<ContextViewVtbl>(view.as_raw()).get_text_ext)(
        view.as_raw(),
        cookie,
        caret,
        &mut rect,
        &mut clipped,
    );
    (hr >= 0 && clipped == 0 && rect.bottom > rect.top && rect.right >= rect.left).then_some(rect)
}

// SAFETY: 目前工作階段可寫入選區，讀座標時保留插入點引用。
unsafe fn caret_and_anchor(context: Raw, cookie: u32, range: Raw) -> Option<Rect> {
    let caret = caret_at_end(range, cookie)?;
    set_caret(context, cookie, caret.as_raw());
    text_anchor(context, cookie, caret.as_raw())
}

// SAFETY: range 屬於目前文件，在編輯鎖內只收合範圍複本。
unsafe fn anchor_at_start(context: Raw, cookie: u32, range: Raw) -> Option<Rect> {
    let anchor = clone_range(range).ok()?;
    let raw = anchor.as_raw();
    let hr = (ffi::vtable::<RangeVtbl>(raw).collapse)(raw, cookie, 0); // TF_ANCHOR_START
    (hr >= 0)
        .then(|| text_anchor(context, cookie, raw))
        .flatten()
}

// SAFETY: state 由當前服務持有，先確認組字 context，再喺同一讀鎖查詢範圍。
pub(crate) unsafe fn inspect_anchor(
    state: *const CompositionState,
    context: Raw,
    cookie: u32,
) -> Option<Rect> {
    if !(*state).is_active() || (*state).context() != context {
        return None;
    }
    let range = composition_range((*state).object()).ok()?;
    anchor_at_start(context, cookie, range.as_raw())
}

// SAFETY: 須喺同一個 context 嘅編輯工作階段比較保留範圍同目前選區。
unsafe fn matches_selection(
    prepared: &MultilineSelection,
    context: Raw,
    cookie: u32,
    selected: bool,
) -> Result<bool, HResult> {
    if prepared.context.as_raw() != context {
        return Ok(false);
    }
    let selection = selection_range(context, cookie)?;
    let current = selection.as_raw();
    let original_range = prepared.range.as_raw();
    let vtbl = ffi::vtable::<RangeVtbl>(current);
    let mut start = 0;
    let mut end = 0;
    let start_anchor = if selected { 0 } else { 1 }; // TF_ANCHOR_START / TF_ANCHOR_END
    if (vtbl.compare_start)(current, cookie, original_range, start_anchor, &mut start) < 0
        || (vtbl.compare_end)(current, cookie, original_range, 1, &mut end) < 0
        || start != 0
        || end != 0
    {
        return Ok(false);
    }
    let current_text = read_range(original_range, cookie, prepared.original.len())?;
    Ok(current_text.as_slice() == prepared.original.as_ref())
}

// SAFETY: 選區及替換範圍由同一文件提供，設定時仍持有寫鎖。
unsafe fn select_replacement(
    prepared: &MultilineSelection,
    context: Raw,
    cookie: u32,
    is_current: &impl Fn() -> bool,
) -> Result<(), HResult> {
    if !matches_selection(prepared, context, cookie, false)? || !is_current() {
        return Err(ffi::E_FAIL);
    }
    if !prepared.original.is_empty() {
        let hr = set_selection(context, cookie, prepared.range.as_raw(), 2); // TF_AE_END
        if hr < 0 {
            return Err(hr);
        }
    }
    Ok(())
}

// SAFETY: 啟動時 context 同 sink 必須仍有效，組字物件成功後由服務持有。
unsafe fn start(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    sink: Raw,
    is_current: &impl Fn() -> bool,
) -> Result<(), HResult> {
    let range = selection_range(context, cookie)?;
    let original = read_range(range.as_raw(), cookie, MAX_ORIGINAL_UTF16)?;
    let manager = ComPtr::query(context, &ffi::IID_ITfContextComposition)?;
    if !is_current() {
        return Err(ffi::E_FAIL);
    }
    let mut composition = ptr::null_mut();
    let hr = (ffi::vtable::<ContextCompositionVtbl>(manager.as_raw()).start)(
        manager.as_raw(),
        cookie,
        range.as_raw(),
        sink,
        &mut composition,
    );
    let object = ComPtr::from_out(hr, composition)?;
    if !is_current() {
        (ffi::vtable::<CompositionVtbl>(object.as_raw()).end)(object.as_raw(), cookie);
        return Err(ffi::E_FAIL);
    }
    (*state).active = Some(ActiveComposition {
        object,
        context: ComPtr::retain(context),
        text: CompositionText {
            original: original.into(),
            preedit: None,
            writing: None,
        },
        display_applied: false,
        panicked: false,
    });
    Ok(())
}

// SAFETY: 當前組字相關引用須保持至 EndComposition，同步回呼期間可能結束組字。
unsafe fn finish(state: *mut CompositionState, object: Raw, cookie: u32) {
    if (*state).object() == object {
        // 先取走組字狀態，避免 TSF 同步結束回呼再次還原原文。
        if let Some(active) = (*state).active.take() {
            end_composition(active.object.as_raw(), cookie);
        }
    }
}

// SAFETY: 呼叫時須持有有效嘅 ITfComposition 同該 context 嘅寫鎖。
unsafe fn end_composition(object: Raw, cookie: u32) {
    let hr = (ffi::vtable::<CompositionVtbl>(object).end)(object, cookie);
    if hr < 0 {
        diagnostics::result("edit", "end_composition", hr);
    }
}

// SAFETY: 取消目標持有原組字同 context 嘅引用，只能用對應編輯鎖更新。
pub(super) unsafe fn cancel_external(
    state: *mut CompositionState,
    object: Raw,
    cookie: u32,
) -> Result<Option<Rect>, HResult> {
    let Some(active) = (*state)
        .cancelling
        .iter()
        .find(|active| active.object.as_raw() == object)
    else {
        return Ok(None);
    };
    if matches!(
        active.text.writing,
        Some(CompositionWrite::Preedit(_) | CompositionWrite::Finish)
    ) && !active.panicked
    {
        // SetText 可以同步通知失焦。由持鎖的寫入方判定結果及收尾。
        return Err(ffi::TF_E_LOCKED);
    }
    let context = active.context.as_raw();
    let text = active.text.clone();
    let panicked = active.panicked;
    let owns = || {
        (*state)
            .cancelling
            .iter()
            .any(|active| active.object.as_raw() == object)
    };
    if let Err(hr) = restore_cancelled(context, object, cookie, &text, owns) {
        if !panicked || !owns() {
            return Err(hr);
        }
        // 宿主有機會拒絕第一次清理。重新核對原有範圍及字根，只准再還原
        // 一次原文。此處沒有失敗的按鍵、候選或待送文字。
        diagnostics::result("tsf_panic", "restore_declined", hr);
        restore_cancelled(context, object, cookie, &text, owns)?;
    }
    finish_cancelled(state, object, cookie);
    Ok(None)
}

// SAFETY: 取消期間須保留目標組字引用，結束回呼後不可再沿用舊狀態。
unsafe fn finish_cancelled(state: *mut CompositionState, object: Raw, cookie: u32) {
    if let Some(active) = (*state).take_cancel(object) {
        clear_cancelled_attribute(&active, cookie);
        end_composition(object, cookie);
    }
}

// SAFETY: 屬性、取消範圍同編輯 cookie 須屬同一文件。
unsafe fn clear_cancelled_attribute(active: &ActiveComposition, cookie: u32) {
    if active.display_applied {
        if let Ok(range) = composition_range(active.object.as_raw()) {
            clear_display_attribute(active.context.as_raw(), cookie, range.as_raw());
        }
    }
}

// SAFETY: 只喺取消目標嘅工作階段內操作，所用原始範圍須保持有效。
unsafe fn restore_cancelled(
    context: Raw,
    object: Raw,
    cookie: u32,
    text: &CompositionText,
    owns: impl Fn() -> bool,
) -> Result<(), HResult> {
    let previous = text.preedit.as_deref();
    let pending = match text.writing.as_ref() {
        Some(CompositionWrite::Preedit(text)) => Some(text.as_ref()),
        Some(CompositionWrite::Finish | CompositionWrite::Committed) => return Ok(()),
        None => None,
    };
    let Some(limit) = previous.iter().chain(&pending).map(|text| text.len()).max() else {
        return Ok(());
    };
    let range = composition_range(object)?;
    let selection = get_selection(context, cookie).ok();
    // 宿主可以在等待寫鎖時修改原組字的範圍。只有內容仍屬於本次組字才還原。
    let Some(current) = read_range_within(range.as_raw(), cookie, limit)? else {
        return Ok(());
    };
    if current == text.original.as_ref()
        || !(previous == Some(current.as_slice()) || pending == Some(current.as_slice()))
        || !owns()
    {
        return Ok(());
    }
    let hr = set_range_text(range.as_raw(), cookie, &text.original);
    if hr < 0 {
        return Err(hr);
    }
    if let Some((_range, selection)) = selection.filter(|_| owns()) {
        let hr =
            (ffi::vtable::<ContextFullVtbl>(context).set_selection)(context, cookie, 1, &selection);
        if hr < 0 {
            diagnostics::result("edit", "restore_cancelled_selection", hr);
        }
    }
    Ok(())
}

// SAFETY: 寫鎖涵蓋整次替換，跨宿主回呼保留組字引用，唔跨回呼持有獨佔借用。
unsafe fn rewrite_and_finish(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    text: &[u16],
    trace: Option<u32>,
    is_current: &impl Fn() -> bool,
) -> Result<Option<Rect>, HResult> {
    let object = (*state).object();
    let range = composition_range(object)?;
    let before = trace.and_then(|_| read_range(range.as_raw(), cookie, MAX_ORIGINAL_UTF16).ok());
    if !is_current() || (*state).object() != object {
        return Err(ffi::E_FAIL);
    }
    #[cfg(feature = "integration-fixtures")]
    if trace.is_some() {
        super::panic_fixture::inject(super::panic_fixture::Point::BeforeCommitWrite);
    }
    let _hold = ComPtr::retain(object);
    if let Some(state) = (*state).writing_state(object) {
        state.writing = Some(CompositionWrite::Finish);
    }
    let hr = set_range_text(range.as_raw(), cookie, text);
    let uncertain = hr < 0
        && trace.is_some()
        && before.as_ref().is_none_or(|before| {
            read_range(range.as_raw(), cookie, before.len())
                .ok()
                .as_ref()
                != Some(before)
        });
    if let Some(state) = (*state).writing_state(object) {
        state.writing = (hr >= 0 || uncertain).then_some(CompositionWrite::Committed);
    }
    let detailed_trace = trace.filter(|_| diagnostics::detailed());
    if let Some(edit_id) = detailed_trace {
        trace_write("set_text", text, edit_id, hr);
    }
    if (*state).object() != object {
        if hr >= 0 || uncertain {
            // 已提交或寫入結果不確定時，取消不能再覆寫該次內容。
            finish_cancelled(state, object, cookie);
        } else if let Err(error) = cancel_external(state, object, cookie) {
            diagnostics::result("edit", "cancel_rejected_write", error);
        }
    }
    if hr < 0 {
        if uncertain {
            if (*state).object() == object {
                clear_display_attribute(context, cookie, range.as_raw());
                finish(state, object, cookie);
            }
            return Err(WRITE_UNCERTAIN);
        }
        return Err(hr);
    }
    #[cfg(feature = "integration-fixtures")]
    if trace.is_some() {
        super::panic_fixture::inject(super::panic_fixture::Point::AfterCommitWrite);
    }
    // SetText 可同步觸發宿主終止組字。只處理本次寫入所屬的範圍。
    let mut anchor = None;
    if let Some(applied) = (*state)
        .active
        .as_ref()
        .filter(|active| active.object.as_raw() == object)
        .map(|active| active.display_applied)
    {
        if let Ok(updated) = composition_range(object) {
            if let Some(edit_id) = detailed_trace {
                inspect_write(updated.as_raw(), cookie, text, edit_id);
            }
            if applied {
                clear_display_attribute(context, cookie, updated.as_raw());
            }
            if is_current() && (*state).object() == object {
                anchor = caret_and_anchor(context, cookie, updated.as_raw());
            }
        }
        finish(state, object, cookie);
    }
    Ok(anchor)
}

// SAFETY: state 由服務持有，預備替換時鎖定嘅範圍同 context 一致。
unsafe fn prepare_multiline(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    is_current: &impl Fn() -> bool,
) -> Result<Option<Rect>, HResult> {
    let object = (*state).object();
    let original = (*state).original().ok_or(ffi::E_UNEXPECTED)?;
    if !is_current() || (*state).object() != object {
        return Err(ffi::E_FAIL);
    }
    // 先還原原選取文字，再離開組字。若後續插入遭拒或宿主已移動選取，
    // 文件已包含原文，毋須用另一個編輯工作階段補寫。
    if (*state)
        .active
        .as_ref()
        .is_some_and(|active| active.text.preedit.is_some())
    {
        let range = composition_range(object)?;
        if !is_current() || (*state).object() != object {
            return Err(ffi::E_FAIL);
        }
        let hr = set_range_text(range.as_raw(), cookie, &original);
        if hr < 0 {
            return Err(hr);
        }
        if !is_current() || (*state).object() != object {
            return Err(ffi::E_FAIL);
        }
        if let Some(active) = (*state).active.as_mut() {
            active.text.preedit = None;
        }
    }
    let range = composition_range(object)?;
    let caret = caret_at_end(range.as_raw(), cookie).ok_or(ffi::E_FAIL)?;
    if !is_current() || (*state).object() != object {
        return Err(ffi::E_FAIL);
    }
    // 尚未設定插入範圍時保留組字，讓同一候選可重新準備。
    // 結束組字時，讓宿主與 TSF 都停在原文末端。下一個寫鎖才選取保存的範圍，
    // 讓 Chromium 以原插入點至取代範圍開端的距離處理刪除。
    let hr = set_caret(context, cookie, caret.as_raw());
    if hr < 0 {
        return Err(hr);
    }
    if !is_current() || (*state).object() != object {
        return Err(ffi::E_FAIL);
    }
    clear_display_attribute(context, cookie, range.as_raw());
    if !is_current() || (*state).object() != object {
        return Err(ffi::E_FAIL);
    }
    (*state).multiline = Some(Rc::new(MultilineSelection {
        context: ComPtr::retain(context),
        range,
        original,
    }));
    finish(state, object, cookie);
    Ok(None)
}

/// `state` 由同一 TSF apartment 的文字服務擁有；不跨 COM 呼叫保留 Rust 可變參考。
// SAFETY: 由 TSF 編輯工作階段傳入有效 cookie，涉及修改時須有寫鎖，state 存活至回呼完結。
pub(crate) unsafe fn apply(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    sink: Raw,
    edit: &Edit,
    trace_id: u32,
    is_current: impl Fn() -> bool,
) -> Result<Option<Rect>, HResult> {
    if context.is_null() {
        return Err(ffi::E_POINTER);
    }
    if (*state).is_active() && (*state).context() != context {
        return Err(ffi::E_UNEXPECTED);
    }
    if matches!(edit, Edit::Preedit(_) | Edit::Insert(_)) {
        let cancelled = (*state)
            .cancelling
            .iter()
            .find(|active| active.context.as_raw() == context)
            .map(|active| active.object.as_raw());
        if let Some(object) = cancelled {
            let _hold = ComPtr::retain(object);
            cancel_external(state, object, cookie)?;
            if !is_current() {
                return Err(ffi::E_FAIL);
            }
        }
    }
    match edit {
        Edit::None | Edit::CandidatesRefreshed(_) => Ok(None),
        Edit::Inspect => Ok(selection_range(context, cookie)
            .ok()
            .and_then(|range| caret_at_end(range.as_raw(), cookie))
            .and_then(|caret| text_anchor(context, cookie, caret.as_raw()))),
        Edit::Insert(text) | Edit::InsertMultiline(text) => {
            if (*state).is_active() {
                return Err(ffi::E_UNEXPECTED);
            }
            let prepared = if matches!(edit, Edit::InsertMultiline(_)) {
                let prepared = (*state).multiline.clone().ok_or(ffi::E_UNEXPECTED)?;
                select_replacement(&prepared, context, cookie, &is_current)?;
                Some(prepared)
            } else {
                None
            };
            let encoded: Vec<u16> = text.encode_utf16().collect();
            let flags = if text.contains(['\n', '\r']) {
                // 瀏覽器在這裡重新建立預設組字，可能令富文字編輯器重複套用多行內容。
                ffi::TF_IAS_NO_DEFAULT_COMPOSITION
            } else {
                0
            };
            #[cfg(feature = "integration-fixtures")]
            if prepared.is_some() {
                super::panic_fixture::inject(super::panic_fixture::Point::BeforeMultilineInsert);
            }
            let result = insert_at_selection(
                context,
                cookie,
                &encoded,
                flags,
                diagnostics::detailed().then_some(trace_id),
                &is_current,
            );
            let inserted = match result {
                Ok(inserted) => inserted,
                Err(hr) => {
                    if let Some(prepared) = prepared {
                        if !matches!(
                            matches_selection(&prepared, context, cookie, true),
                            Ok(true)
                        ) {
                            return Err(WRITE_UNCERTAIN);
                        }
                        if is_current() {
                            if let Some(caret) = caret_at_end(prepared.range.as_raw(), cookie) {
                                set_caret(context, cookie, caret.as_raw());
                            }
                        }
                    }
                    return Err(hr);
                }
            };
            #[cfg(feature = "integration-fixtures")]
            if prepared.is_some() {
                super::panic_fixture::inject(super::panic_fixture::Point::AfterMultilineInsert);
            }
            if prepared.is_some() {
                drop((*state).multiline.take());
            }
            if flags == ffi::TF_IAS_NO_DEFAULT_COMPOSITION && !(*state).is_active() && is_current()
            {
                (*state).inserted = inserted;
            }
            Ok(None)
        }
        Edit::ConfirmMultilineCaret => {
            if let Some(inserted) = (*state).inserted.take().filter(|_| !(*state).is_active()) {
                confirm_multiline_caret(context, cookie, inserted.as_raw())?;
            }
            Ok(None)
        }
        Edit::Preedit(preedit) => {
            let fresh = !(*state).is_active();
            if fresh {
                if let Some(prepared) = (*state).multiline.clone() {
                    select_replacement(&prepared, context, cookie, &is_current)?;
                }
                start(state, context, cookie, sink, &is_current)?;
            }
            let object = (*state).object();
            let range = match composition_range(object) {
                Ok(range) => range,
                Err(hr) => {
                    if fresh {
                        finish(state, object, cookie);
                    }
                    return Err(hr);
                }
            };
            let encoded: Rc<[u16]> = preedit.text.encode_utf16().collect();
            if !is_current() || (*state).object() != object {
                if fresh {
                    finish(state, object, cookie);
                }
                return Err(ffi::E_FAIL);
            }
            let _hold = ComPtr::retain(object);
            let unchanged = (*state)
                .writing_state(object)
                .and_then(|text| text.preedit.as_deref())
                .is_some_and(|previous| previous == encoded.as_ref());
            if !unchanged {
                if let Some(state) = (*state).writing_state(object) {
                    state.writing = Some(CompositionWrite::Preedit(Rc::clone(&encoded)));
                }
                let hr = set_range_text(range.as_raw(), cookie, &encoded);
                #[cfg(feature = "integration-fixtures")]
                super::panic_fixture::inject(super::panic_fixture::Point::AfterPreeditWrite);
                if let Some(state) = (*state).writing_state(object) {
                    state.writing = None;
                    if hr >= 0 {
                        state.preedit = Some(encoded);
                    }
                }
                if (*state).object() != object {
                    if let Err(error) = cancel_external(state, object, cookie) {
                        diagnostics::result("edit", "cancel_after_preedit", error);
                    }
                }
                if hr < 0 {
                    if fresh {
                        finish(state, object, cookie);
                    }
                    return Err(hr);
                }
            }
            drop((*state).multiline.take());
            if (*state).object() == object {
                if let Ok(updated_range) = composition_range(object) {
                    // 屬性只影響顯示；已寫入的字根仍然只送出一次。
                    if !unchanged {
                        apply_display_attribute(
                            state,
                            object,
                            context,
                            cookie,
                            updated_range.as_raw(),
                        );
                    }
                    if is_current() && (*state).object() == object {
                        let hr =
                            preedit_caret(updated_range.as_raw(), cookie, preedit.caret_from_end)
                                .map_or(ffi::E_FAIL, |caret| {
                                    let place = || set_caret(context, cookie, caret.as_raw());
                                    let hr = place();
                                    if hr < 0
                                        && !unchanged
                                        && preedit.caret_from_end != 0
                                        && is_current()
                                        && (*state).object() == object
                                    {
                                        // 已寫入新文字，喺同一 edit session 再試設定插入點。
                                        place()
                                    } else {
                                        hr
                                    }
                                });
                        if hr < 0 {
                            diagnostics::result("edit", "set_preedit_caret", hr);
                            if unchanged {
                                // 沒有寫入文字時，保留上一個已套用的引擎狀態。
                                return Err(hr);
                            }
                        }
                        return Ok(anchor_at_start(context, cookie, updated_range.as_raw()));
                    }
                }
            }
            Ok(None)
        }
        Edit::Commit(text) | Edit::CommitCandidate(text) => {
            if !(*state).is_active() {
                return Err(ffi::E_UNEXPECTED);
            }
            let encoded: Vec<u16> = text.encode_utf16().collect();
            rewrite_and_finish(
                state,
                context,
                cookie,
                &encoded,
                Some(trace_id),
                &is_current,
            )
        }
        Edit::PrepareMultiline => prepare_multiline(state, context, cookie, &is_current),
        Edit::Discard => {
            drop((*state).multiline.take());
            if !(*state).is_active() {
                return Ok(None);
            }
            rewrite_and_finish(state, context, cookie, &[], None, &is_current)
        }
        Edit::Cancel => {
            drop((*state).multiline.take());
            let Some(original) = (*state)
                .active
                .as_ref()
                .map(|active| active.text.original.clone())
            else {
                return Ok(None);
            };
            rewrite_and_finish(state, context, cookie, &original, None, &is_current)
        }
    }
}

/// 應用程式終止 composition 時，在其寫入鎖內還原原文並清除本服務的參考。
// SAFETY: TSF 傳入仍在終止通知期間有效嘅組字介面，服務狀態由回呼守衛保持。
pub(crate) unsafe fn terminated(
    state: *mut CompositionState,
    composition: Raw,
    cookie: u32,
) -> bool {
    if composition.is_null() || (*state).object() != composition {
        if let Some(active) = (*state).take_cancel(composition) {
            let result = restore_cancelled(
                active.context.as_raw(),
                active.object.as_raw(),
                cookie,
                &active.text,
                || true,
            );
            if let Err(hr) = result {
                diagnostics::result("edit", "host_terminated_cancelled_composition", hr);
            }
            clear_cancelled_attribute(&active, cookie);
        }
        return false;
    }
    let Some(active) = (*state).active.take() else {
        return false;
    };
    if let Ok(range) = composition_range(active.object.as_raw()) {
        let hr = if matches!(
            active.text.writing,
            Some(CompositionWrite::Finish | CompositionWrite::Committed)
        ) {
            ffi::S_OK
        } else {
            set_range_text(range.as_raw(), cookie, &active.text.original)
        };
        diagnostics::event(
            if hr < 0 {
                Level::Warning
            } else {
                Level::Detail
            },
            "edit",
            "host_terminated_composition",
            &[("hresult", diagnostics::hresult(hr))],
        );
        if active.display_applied {
            clear_display_attribute(active.context.as_raw(), cookie, range.as_raw());
        }
    }
    true
}
