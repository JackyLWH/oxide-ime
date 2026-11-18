//! 使用原生 TSF composition 更新組字，並在單一編輯工作階段提交文字。
use std::ptr;
use std::sync::Arc;

use super::display_attribute::INPUT_ATTRIBUTE;
use super::ffi::{
    self, CategoryMgrVtbl, ComPtr, CompositionVtbl, ContextCompositionVtbl, ContextFullVtbl,
    ContextViewVtbl, HResult, InsertAtSelectionVtbl, PropertyVtbl, RangeVtbl, Raw, Rect, Selection,
    Variant, VariantData,
};
use crate::engine::Edit;

const MAX_ORIGINAL_UTF16: usize = 8 * 1024 * 1024;

struct ActiveComposition {
    object: ComPtr,
    context: ComPtr,
    original: Arc<[u16]>,
    display_applied: bool,
}

pub(crate) struct CompositionState {
    active: Option<ActiveComposition>,
    display_atom: u32,
}

impl CompositionState {
    pub(crate) fn new() -> Self {
        Self {
            active: None,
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

    fn object(&self) -> Raw {
        self.active
            .as_ref()
            .map_or(ptr::null_mut(), |active| active.object.as_raw())
    }
}

unsafe fn selection_range(context: Raw, cookie: u32) -> Result<ComPtr, HResult> {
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
    ComPtr::from_out(hr, selection.range)
}

unsafe fn clone_range(range: Raw) -> Result<ComPtr, HResult> {
    let mut result = ptr::null_mut();
    let hr = (ffi::vtable::<RangeVtbl>(range).clone_range)(range, &mut result);
    ComPtr::from_out(hr, result)
}

unsafe fn composition_range(composition: Raw) -> Result<ComPtr, HResult> {
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<CompositionVtbl>(composition).get_range)(composition, &mut range);
    ComPtr::from_out(hr, range)
}

unsafe fn read_original(range: Raw, cookie: u32) -> Result<Vec<u16>, HResult> {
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
        if count as usize > buffer.len() || text.len() + count as usize > MAX_ORIGINAL_UTF16 {
            return Err(ffi::E_FAIL);
        }
        text.extend_from_slice(&buffer[..count as usize]);
    }
    Ok(text)
}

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

unsafe fn attribute_property(context: Raw) -> Result<ComPtr, HResult> {
    let mut property = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_property)(
        context,
        &ffi::GUID_PROP_ATTRIBUTE,
        &mut property,
    );
    ComPtr::from_out(hr, property)
}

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

unsafe fn clear_display_attribute(context: Raw, cookie: u32, range: Raw) {
    if let Ok(property) = attribute_property(context) {
        let _ = (ffi::vtable::<PropertyVtbl>(property.as_raw()).clear)(
            property.as_raw(),
            cookie,
            range,
        );
    }
}

unsafe fn caret_at_end(range: Raw, cookie: u32) -> Option<ComPtr> {
    let caret = clone_range(range).ok()?;
    let hr = (ffi::vtable::<RangeVtbl>(caret.as_raw()).collapse)(caret.as_raw(), cookie, 1); // TF_ANCHOR_END
    (hr >= 0).then_some(caret)
}

unsafe fn set_caret(context: Raw, cookie: u32, caret: Raw) {
    let selection = Selection {
        range: caret,
        active_end: 0,
        interim: 0,
    };
    let _ = (ffi::vtable::<ContextFullVtbl>(context).set_selection)(context, cookie, 1, &selection);
}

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
    (hr >= 0 && rect != Rect::default()).then_some(rect)
}

unsafe fn caret_and_anchor(context: Raw, cookie: u32, range: Raw) -> Option<Rect> {
    let caret = caret_at_end(range, cookie)?;
    set_caret(context, cookie, caret.as_raw());
    text_anchor(context, cookie, caret.as_raw())
}

unsafe fn start(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    sink: Raw,
) -> Result<(), HResult> {
    let range = selection_range(context, cookie)?;
    let original = read_original(range.as_raw(), cookie)?;
    let manager = ComPtr::query(context, &ffi::IID_ITfContextComposition)?;
    let mut composition = ptr::null_mut();
    let hr = (ffi::vtable::<ContextCompositionVtbl>(manager.as_raw()).start)(
        manager.as_raw(),
        cookie,
        range.as_raw(),
        sink,
        &mut composition,
    );
    (*state).active = Some(ActiveComposition {
        object: ComPtr::from_out(hr, composition)?,
        context: ComPtr::retain(context),
        original: original.into(),
        display_applied: false,
    });
    Ok(())
}

unsafe fn finish(state: *mut CompositionState, object: Raw, cookie: u32) {
    if (*state).object() == object {
        // 先取走組字狀態，避免 TSF 同步結束回呼再次還原原文。
        if let Some(active) = (*state).active.take() {
            let _ = (ffi::vtable::<CompositionVtbl>(active.object.as_raw()).end)(
                active.object.as_raw(),
                cookie,
            );
        }
    }
}

unsafe fn rewrite_and_finish(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    text: &[u16],
    move_caret: bool,
) -> Result<Option<Rect>, HResult> {
    let object = (*state).object();
    let range = composition_range(object)?;
    let hr = set_range_text(range.as_raw(), cookie, text);
    if hr < 0 {
        return Err(hr);
    }
    // SetText 可同步觸發宿主終止組字。只處理本次寫入所屬的範圍。
    let mut anchor = None;
    if let Some(applied) = (*state)
        .active
        .as_ref()
        .filter(|active| active.object.as_raw() == object)
        .map(|active| active.display_applied)
    {
        if applied || move_caret {
            if let Ok(updated) = composition_range(object) {
                if applied {
                    clear_display_attribute(context, cookie, updated.as_raw());
                }
                if move_caret {
                    anchor = caret_and_anchor(context, cookie, updated.as_raw());
                }
            }
        }
        finish(state, object, cookie);
    }
    Ok(anchor)
}

/// `state` 由同一 TSF apartment 的文字服務擁有；不跨 COM 呼叫保留 Rust 可變參考。
pub(crate) unsafe fn apply(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    sink: Raw,
    edit: &Edit,
) -> Result<Option<Rect>, HResult> {
    if context.is_null() {
        return Err(ffi::E_POINTER);
    }
    if (*state).is_active() && (*state).context() != context {
        return Err(ffi::E_UNEXPECTED);
    }
    match edit {
        Edit::None => Ok(None),
        Edit::Inspect => Ok(selection_range(context, cookie)
            .ok()
            .and_then(|range| caret_at_end(range.as_raw(), cookie))
            .and_then(|caret| text_anchor(context, cookie, caret.as_raw()))),
        Edit::Insert(text) => {
            if (*state).is_active() {
                return Err(ffi::E_UNEXPECTED);
            }
            let insert = ComPtr::query(context, &ffi::IID_ITfInsertAtSelection)?;
            let encoded: Vec<u16> = text.encode_utf16().collect();
            if encoded.len() > i32::MAX as usize {
                return Err(ffi::E_FAIL);
            }
            let mut range = ptr::null_mut();
            let hr = (ffi::vtable::<InsertAtSelectionVtbl>(insert.as_raw()).insert_text)(
                insert.as_raw(),
                cookie,
                0,
                encoded.as_ptr(),
                encoded.len() as i32,
                &mut range,
            );
            if hr < 0 {
                return Err(hr);
            }
            // 寫入已成功；後續調整插入點失敗時不能把按鍵交回應用程式再輸入一次。
            if let Ok(range) = ComPtr::from_out(hr, range) {
                if let Some(caret) = caret_at_end(range.as_raw(), cookie) {
                    set_caret(context, cookie, caret.as_raw());
                }
            }
            Ok(None)
        }
        Edit::Preedit(text) => {
            let fresh = !(*state).is_active();
            if fresh {
                start(state, context, cookie, sink)?;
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
            let encoded: Vec<u16> = text.encode_utf16().collect();
            let hr = set_range_text(range.as_raw(), cookie, &encoded);
            if hr < 0 {
                if fresh {
                    finish(state, object, cookie);
                }
                return Err(hr);
            }
            if (*state).object() == object {
                if let Ok(updated_range) = composition_range(object) {
                    // 屬性只影響顯示；已寫入的字根仍然只送出一次。
                    apply_display_attribute(state, object, context, cookie, updated_range.as_raw());
                    return Ok(caret_and_anchor(context, cookie, updated_range.as_raw()));
                }
            }
            Ok(None)
        }
        Edit::Commit(text) => {
            if !(*state).is_active() {
                return Err(ffi::E_UNEXPECTED);
            }
            let encoded: Vec<u16> = text.encode_utf16().collect();
            rewrite_and_finish(state, context, cookie, &encoded, true)
        }
        Edit::Cancel | Edit::CancelExternal => {
            let Some(original) = (*state)
                .active
                .as_ref()
                .map(|active| active.original.clone())
            else {
                return Ok(None);
            };
            rewrite_and_finish(state, context, cookie, &original, *edit == Edit::Cancel)
        }
    }
}

/// 應用程式終止 composition 時，在其寫入鎖內還原原文並清除本服務的參考。
pub(crate) unsafe fn terminated(
    state: *mut CompositionState,
    composition: Raw,
    cookie: u32,
) -> bool {
    if composition.is_null() || (*state).object() != composition {
        return false;
    }
    let Some(active) = (*state).active.take() else {
        return false;
    };
    if let Ok(range) = composition_range(active.object.as_raw()) {
        let _ = set_range_text(range.as_raw(), cookie, &active.original);
        if active.display_applied {
            clear_display_attribute(active.context.as_raw(), cookie, range.as_raw());
        }
    }
    true
}

/// 無法取得編輯鎖時放棄本服務的持有參考；TSF 仍可自行終止剩餘組字。
pub(crate) unsafe fn abandon(state: *mut CompositionState) {
    drop((*state).active.take());
}
