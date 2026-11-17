//! 使用原生 TSF composition 更新組字，並在單一編輯工作階段提交文字。
use std::ptr;

use super::display_attribute::INPUT_ATTRIBUTE;
use super::ffi::{
    self, CategoryMgrVtbl, ComPtr, CompositionVtbl, ContextCompositionVtbl, ContextFullVtbl,
    ContextViewVtbl, HResult, InsertAtSelectionVtbl, PropertyVtbl, RangeVtbl, Raw, Rect, Selection,
    Variant, VariantData,
};
use crate::engine::Edit;

const MAX_ORIGINAL_UTF16: usize = 8 * 1024 * 1024;

pub(crate) struct CompositionState {
    active: Raw,
    context: Raw,
    original: Vec<u16>,
    display_atom: u32,
    display_applied: bool,
}

impl CompositionState {
    pub(crate) fn new() -> Self {
        Self {
            active: ptr::null_mut(),
            context: ptr::null_mut(),
            original: Vec::new(),
            display_atom: 0,
            display_applied: false,
        }
    }
    pub(crate) fn is_active(&self) -> bool {
        !self.active.is_null()
    }
    pub(crate) fn context(&self) -> Raw {
        self.context
    }
}

impl Drop for CompositionState {
    fn drop(&mut self) {
        unsafe {
            if !self.active.is_null() {
                ffi::release(self.active);
            }
            if !self.context.is_null() {
                ffi::release(self.context);
            }
        }
    }
}

unsafe fn checked_ptr(hr: HResult, object: Raw) -> Result<ComPtr, HResult> {
    if hr < 0 {
        Err(hr)
    } else if object.is_null() {
        Err(ffi::E_UNEXPECTED)
    } else {
        Ok(ComPtr(object))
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
    checked_ptr(hr, selection.range)
}

unsafe fn clone_range(range: Raw) -> Result<ComPtr, HResult> {
    let mut result = ptr::null_mut();
    let hr = (ffi::vtable::<RangeVtbl>(range).clone_range)(range, &mut result);
    checked_ptr(hr, result)
}

unsafe fn composition_range(composition: Raw) -> Result<ComPtr, HResult> {
    let mut range = ptr::null_mut();
    let hr = (ffi::vtable::<CompositionVtbl>(composition).get_range)(composition, &mut range);
    checked_ptr(hr, range)
}

unsafe fn read_original(range: Raw, cookie: u32) -> Result<Vec<u16>, HResult> {
    let copy = clone_range(range)?;
    let mut text = Vec::new();
    loop {
        let mut buffer = [0u16; 1024];
        let mut count = 0;
        let hr = (ffi::vtable::<RangeVtbl>(copy.0).get_text)(
            copy.0,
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
    checked_ptr(hr, property)
}

unsafe fn apply_display_attribute(
    state: *mut CompositionState,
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
        if (ffi::vtable::<CategoryMgrVtbl>(manager.0).register_guid)(
            manager.0,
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
        if (ffi::vtable::<PropertyVtbl>(property.0).set_value)(property.0, cookie, range, &value)
            >= 0
        {
            (*state).display_applied = true;
        }
    }
}

unsafe fn clear_display_attribute(context: Raw, cookie: u32, range: Raw) {
    if let Ok(property) = attribute_property(context) {
        let _ = (ffi::vtable::<PropertyVtbl>(property.0).clear)(property.0, cookie, range);
    }
}

unsafe fn caret_and_anchor(context: Raw, composition: Raw, cookie: u32) -> Option<Rect> {
    let range = composition_range(composition).ok()?;
    let caret = clone_range(range.0).ok()?;
    let hr = (ffi::vtable::<RangeVtbl>(caret.0).collapse)(caret.0, cookie, 1); // TF_ANCHOR_END
    if hr < 0 {
        return None;
    }
    let selection = Selection {
        range: caret.0,
        active_end: 0,
        interim: 0,
    };
    let _ = (ffi::vtable::<ContextFullVtbl>(context).set_selection)(context, cookie, 1, &selection);
    let mut view = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_active_view)(context, &mut view);
    let view = checked_ptr(hr, view).ok()?;
    let mut rect = Rect::default();
    let mut clipped = 0;
    let hr = (ffi::vtable::<ContextViewVtbl>(view.0).get_text_ext)(
        view.0,
        cookie,
        caret.0,
        &mut rect,
        &mut clipped,
    );
    if hr < 0 || rect == Rect::default() {
        None
    } else {
        Some(rect)
    }
}

unsafe fn selection_anchor(context: Raw, cookie: u32) -> Option<Rect> {
    let selection = selection_range(context, cookie).ok()?;
    let caret = clone_range(selection.0).ok()?;
    if (ffi::vtable::<RangeVtbl>(caret.0).collapse)(caret.0, cookie, 1) < 0 {
        return None;
    }
    let mut view = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context).get_active_view)(context, &mut view);
    let view = checked_ptr(hr, view).ok()?;
    let mut rect = Rect::default();
    let mut clipped = 0;
    let hr = (ffi::vtable::<ContextViewVtbl>(view.0).get_text_ext)(
        view.0,
        cookie,
        caret.0,
        &mut rect,
        &mut clipped,
    );
    if hr < 0 || rect == Rect::default() {
        None
    } else {
        Some(rect)
    }
}

unsafe fn start(
    state: *mut CompositionState,
    context: Raw,
    cookie: u32,
    sink: Raw,
) -> Result<(), HResult> {
    let range = selection_range(context, cookie)?;
    let original = read_original(range.0, cookie)?;
    let manager = ComPtr(ffi::query(context, &ffi::IID_ITfContextComposition)?);
    let mut composition = ptr::null_mut();
    let hr = (ffi::vtable::<ContextCompositionVtbl>(manager.0).start)(
        manager.0,
        cookie,
        range.0,
        sink,
        &mut composition,
    );
    if hr < 0 {
        return Err(hr);
    }
    if composition.is_null() {
        return Err(ffi::E_UNEXPECTED);
    }
    ffi::add_ref(context);
    (*state).active = composition;
    (*state).context = context;
    (*state).original = original;
    Ok(())
}

unsafe fn finish(state: *mut CompositionState, cookie: u32) -> HResult {
    let composition = std::mem::replace(&mut (*state).active, ptr::null_mut());
    let context = std::mem::replace(&mut (*state).context, ptr::null_mut());
    (*state).original.clear();
    (*state).display_applied = false;
    if composition.is_null() {
        return ffi::E_UNEXPECTED;
    }
    let hr = (ffi::vtable::<CompositionVtbl>(composition).end)(composition, cookie);
    ffi::release(composition);
    if !context.is_null() {
        ffi::release(context);
    }
    hr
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
    if !(*state).active.is_null() && (*state).context != context {
        return Err(ffi::E_UNEXPECTED);
    }
    match edit {
        Edit::None => Ok(None),
        Edit::Inspect => Ok(selection_anchor(context, cookie)),
        Edit::Insert(text) => {
            if !(*state).active.is_null() {
                return Err(ffi::E_UNEXPECTED);
            }
            let insert = ComPtr(ffi::query(context, &ffi::IID_ITfInsertAtSelection)?);
            let encoded: Vec<u16> = text.encode_utf16().collect();
            if encoded.len() > i32::MAX as usize {
                return Err(ffi::E_FAIL);
            }
            let mut range = ptr::null_mut();
            let hr = (ffi::vtable::<InsertAtSelectionVtbl>(insert.0).insert_text)(
                insert.0,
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
            if !range.is_null() {
                let range = ComPtr(range);
                if let Ok(caret) = clone_range(range.0) {
                    let hr = (ffi::vtable::<RangeVtbl>(caret.0).collapse)(caret.0, cookie, 1);
                    if hr >= 0 {
                        let selection = Selection {
                            range: caret.0,
                            active_end: 0,
                            interim: 0,
                        };
                        let _ = (ffi::vtable::<ContextFullVtbl>(context).set_selection)(
                            context, cookie, 1, &selection,
                        );
                    }
                }
            }
            Ok(None)
        }
        Edit::Preedit(text) => {
            let fresh = (*state).active.is_null();
            if fresh {
                start(state, context, cookie, sink)?;
            }
            let range = match composition_range((*state).active) {
                Ok(range) => range,
                Err(hr) => {
                    if fresh {
                        let _ = finish(state, cookie);
                    }
                    return Err(hr);
                }
            };
            let encoded: Vec<u16> = text.encode_utf16().collect();
            let hr = set_range_text(range.0, cookie, &encoded);
            if hr < 0 {
                if fresh {
                    let _ = finish(state, cookie);
                }
                return Err(hr);
            }
            if let Ok(updated_range) = composition_range((*state).active) {
                // 屬性只影響顯示；即使宿主不支援，也不能重複送出已寫入的字根。
                apply_display_attribute(state, context, cookie, updated_range.0);
            }
            Ok(caret_and_anchor(context, (*state).active, cookie))
        }
        Edit::Commit(text) => {
            if (*state).active.is_null() {
                return Err(ffi::E_UNEXPECTED);
            }
            let range = composition_range((*state).active)?;
            let encoded: Vec<u16> = text.encode_utf16().collect();
            let hr = set_range_text(range.0, cookie, &encoded);
            if hr < 0 {
                return Err(hr);
            }
            if (*state).display_applied {
                if let Ok(updated_range) = composition_range((*state).active) {
                    clear_display_attribute(context, cookie, updated_range.0);
                }
            }
            let anchor = caret_and_anchor(context, (*state).active, cookie);
            let _ = finish(state, cookie);
            Ok(anchor)
        }
        Edit::Cancel | Edit::CancelExternal => {
            if (*state).active.is_null() {
                return Ok(None);
            }
            let range = composition_range((*state).active)?;
            let original = (*state).original.clone();
            let hr = set_range_text(range.0, cookie, &original);
            if hr < 0 {
                return Err(hr);
            }
            if (*state).display_applied {
                if let Ok(updated_range) = composition_range((*state).active) {
                    clear_display_attribute(context, cookie, updated_range.0);
                }
            }
            let anchor = if *edit == Edit::Cancel {
                caret_and_anchor(context, (*state).active, cookie)
            } else {
                None
            };
            let _ = finish(state, cookie);
            Ok(anchor)
        }
    }
}

/// 應用程式終止 composition 時，在其寫入鎖內還原原文並清除本服務的參考。
pub(crate) unsafe fn terminated(
    state: *mut CompositionState,
    composition: Raw,
    cookie: u32,
) -> bool {
    if composition.is_null() || (*state).active != composition {
        return false;
    }
    let active = std::mem::replace(&mut (*state).active, ptr::null_mut());
    let context = std::mem::replace(&mut (*state).context, ptr::null_mut());
    let original = std::mem::take(&mut (*state).original);
    let display_applied = std::mem::replace(&mut (*state).display_applied, false);
    if let Ok(range) = composition_range(active) {
        let _ = set_range_text(range.0, cookie, &original);
        if display_applied && !context.is_null() {
            clear_display_attribute(context, cookie, range.0);
        }
    }
    ffi::release(active);
    if !context.is_null() {
        ffi::release(context);
    }
    true
}

/// 無法取得編輯鎖時放棄本服務的持有參考；TSF 仍可自行終止剩餘組字。
pub(crate) unsafe fn abandon(state: *mut CompositionState) {
    let active = std::mem::replace(&mut (*state).active, ptr::null_mut());
    let context = std::mem::replace(&mut (*state).context, ptr::null_mut());
    (*state).original.clear();
    (*state).display_applied = false;
    if !active.is_null() {
        ffi::release(active);
    }
    if !context.is_null() {
        ffi::release(context);
    }
}
