//! Windows 輸入指示器的原生中英文模式圖示。
use std::mem::offset_of;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::ffi::{
    self, Guid, HResult, LangBarButtonVtbl, LangBarInfo, LangBarMgrVtbl, LangBarSinkVtbl, Raw,
    Rect, SourceVtbl, UnknownVtbl,
};
use crate::{CLSID, OBJECTS};

const MODE_FACE: &str = "Microsoft YaHei";
const CONNECT_E_ADVISELIMIT: HResult = 0x80040201u32 as i32;
const CONNECT_E_NOCONNECTION: HResult = 0x80040200u32 as i32;
const CONNECT_E_CANNOTCONNECT: HResult = 0x80040202u32 as i32;

#[repr(C)]
struct Button {
    button_vtbl: *const LangBarButtonVtbl,
    source_vtbl: *const SourceVtbl,
    refs: AtomicU32,
    ascii: AtomicBool,
    owner: Raw,
    toggle: unsafe fn(Raw),
    sink: Raw,
}

static BUTTON_VTBL: LangBarButtonVtbl = LangBarButtonVtbl {
    base: UnknownVtbl {
        query,
        add_ref,
        release,
    },
    get_info,
    get_status,
    show,
    get_tooltip: get_text,
    on_click,
    init_menu,
    menu_select,
    get_icon,
    get_text,
};
static SOURCE_VTBL: SourceVtbl = SourceVtbl {
    base: UnknownVtbl {
        query: source_query,
        add_ref: source_add_ref,
        release: source_release,
    },
    advise,
    unadvise,
};

pub(crate) struct LanguageBar {
    manager: Raw,
    button: Raw,
}

impl LanguageBar {
    pub(crate) fn new() -> Self {
        Self {
            manager: ptr::null_mut(),
            button: ptr::null_mut(),
        }
    }

    pub(crate) unsafe fn attach(
        &mut self,
        thread_manager: Raw,
        owner: Raw,
        toggle: unsafe fn(Raw),
        ascii: bool,
    ) {
        if !self.button.is_null() {
            return;
        }
        let manager = match ffi::query(thread_manager, &ffi::IID_ITfLangBarItemMgr) {
            Ok(manager) => manager,
            Err(_) => return,
        };
        let button = Box::into_raw(Box::new(Button {
            button_vtbl: &BUTTON_VTBL,
            source_vtbl: &SOURCE_VTBL,
            refs: AtomicU32::new(1),
            ascii: AtomicBool::new(ascii),
            owner,
            toggle,
            sink: ptr::null_mut(),
        }));
        OBJECTS.fetch_add(1, Ordering::SeqCst);
        let hr = (ffi::vtable::<LangBarMgrVtbl>(manager).add_item)(manager, button.cast());
        if hr < 0 {
            release(button.cast());
            ffi::release(manager);
            return;
        }
        self.manager = manager;
        self.button = button.cast();
    }

    pub(crate) unsafe fn set_ascii(&mut self, ascii: bool) {
        if self.button.is_null() {
            return;
        }
        let button = self.button as *mut Button;
        if (*button).ascii.swap(ascii, Ordering::SeqCst) == ascii {
            return;
        }
        let sink = (*button).sink;
        if !sink.is_null() {
            ffi::add_ref(sink);
            let _ = (ffi::vtable::<LangBarSinkVtbl>(sink).on_update)(sink, 0x1 | 0x2 | 0x4);
            ffi::release(sink);
        }
    }

    pub(crate) unsafe fn detach(&mut self) {
        let button = std::mem::replace(&mut self.button, ptr::null_mut());
        let manager = std::mem::replace(&mut self.manager, ptr::null_mut());
        if !button.is_null() {
            (*(button as *mut Button)).owner = ptr::null_mut();
            if !manager.is_null() {
                let _ = (ffi::vtable::<LangBarMgrVtbl>(manager).remove_item)(manager, button);
            }
            release(button);
        }
        if !manager.is_null() {
            ffi::release(manager);
        }
    }
}

impl Drop for LanguageBar {
    fn drop(&mut self) {
        unsafe {
            self.detach();
        }
    }
}

unsafe fn source_owner(this: Raw) -> Raw {
    (this as *mut u8)
        .sub(offset_of!(Button, source_vtbl))
        .cast()
}
unsafe extern "system" fn query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    if out.is_null() {
        return ffi::E_POINTER;
    }
    *out = ptr::null_mut();
    if iid.is_null() {
        return ffi::E_POINTER;
    }
    if *iid == ffi::IID_IUnknown
        || *iid == ffi::IID_ITfLangBarItem
        || *iid == ffi::IID_ITfLangBarItemButton
    {
        *out = this;
    } else if *iid == ffi::IID_ITfSource {
        *out = ptr::addr_of_mut!((*(this as *mut Button)).source_vtbl).cast();
    } else {
        return ffi::E_NOINTERFACE;
    }
    add_ref(this);
    ffi::S_OK
}
unsafe extern "system" fn add_ref(this: Raw) -> u32 {
    (*(this as *mut Button))
        .refs
        .fetch_add(1, Ordering::Relaxed)
        + 1
}
unsafe extern "system" fn release(this: Raw) -> u32 {
    let button = this as *mut Button;
    let refs = (*button).refs.fetch_sub(1, Ordering::Release) - 1;
    if refs == 0 {
        std::sync::atomic::fence(Ordering::Acquire);
        if !(*button).sink.is_null() {
            ffi::release((*button).sink);
        }
        drop(Box::from_raw(button));
        OBJECTS.fetch_sub(1, Ordering::SeqCst);
    }
    refs
}
unsafe extern "system" fn source_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
    query(source_owner(this), iid, out)
}
unsafe extern "system" fn source_add_ref(this: Raw) -> u32 {
    add_ref(source_owner(this))
}
unsafe extern "system" fn source_release(this: Raw) -> u32 {
    release(source_owner(this))
}

unsafe extern "system" fn get_info(_this: Raw, info: *mut LangBarInfo) -> HResult {
    if info.is_null() {
        return ffi::E_POINTER;
    }
    let mut description = [0u16; 32];
    for (slot, ch) in description.iter_mut().zip("Rust IME 中英文".encode_utf16()) {
        *slot = ch;
    }
    *info = LangBarInfo {
        service: CLSID,
        item: ffi::GUID_LBI_INPUTMODE,
        style: 0x0001_0000,
        sort: 0,
        description,
    };
    ffi::S_OK
}
unsafe extern "system" fn get_status(_this: Raw, status: *mut u32) -> HResult {
    if status.is_null() {
        return ffi::E_POINTER;
    }
    *status = 0;
    ffi::S_OK
}
unsafe extern "system" fn show(_this: Raw, _show: i32) -> HResult {
    ffi::S_OK
}
unsafe extern "system" fn on_click(
    this: Raw,
    click: i32,
    _point: i64,
    _rect: *const Rect,
) -> HResult {
    let button = this as *mut Button;
    if click == 2 && !(*button).owner.is_null() {
        ((*button).toggle)((*button).owner);
    }
    ffi::S_OK
}
unsafe extern "system" fn init_menu(_this: Raw, _menu: Raw) -> HResult {
    ffi::E_NOTIMPL
}
unsafe extern "system" fn menu_select(_this: Raw, _id: u32) -> HResult {
    ffi::E_NOTIMPL
}
unsafe extern "system" fn get_icon(this: Raw, icon: *mut Raw) -> HResult {
    if icon.is_null() {
        return ffi::E_POINTER;
    }
    *icon = make_icon((*(this as *mut Button)).ascii.load(Ordering::SeqCst));
    if (*icon).is_null() {
        ffi::E_FAIL
    } else {
        ffi::S_OK
    }
}
unsafe extern "system" fn get_text(this: Raw, result: *mut Raw) -> HResult {
    if result.is_null() {
        return ffi::E_POINTER;
    }
    let text: Vec<u16> = if (*(this as *mut Button)).ascii.load(Ordering::SeqCst) {
        "英"
    } else {
        "中"
    }
    .encode_utf16()
    .collect();
    *result = SysAllocStringLen(text.as_ptr(), text.len() as u32);
    if (*result).is_null() {
        ffi::E_FAIL
    } else {
        ffi::S_OK
    }
}
unsafe extern "system" fn advise(
    this: Raw,
    iid: *const Guid,
    sink: Raw,
    cookie: *mut u32,
) -> HResult {
    if iid.is_null() || cookie.is_null() || sink.is_null() {
        return ffi::E_POINTER;
    }
    if *iid != ffi::IID_ITfLangBarItemSink {
        return CONNECT_E_CANNOTCONNECT;
    }
    let button = source_owner(this) as *mut Button;
    if !(*button).sink.is_null() {
        return CONNECT_E_ADVISELIMIT;
    }
    let sink = match ffi::query(sink, &ffi::IID_ITfLangBarItemSink) {
        Ok(sink) => sink,
        Err(_) => return CONNECT_E_CANNOTCONNECT,
    };
    (*button).sink = sink;
    *cookie = 1;
    ffi::S_OK
}
unsafe extern "system" fn unadvise(this: Raw, cookie: u32) -> HResult {
    let button = source_owner(this) as *mut Button;
    if cookie != 1 || (*button).sink.is_null() {
        return CONNECT_E_NOCONNECTION;
    }
    let sink = std::mem::replace(&mut (*button).sink, ptr::null_mut());
    ffi::release(sink);
    ffi::S_OK
}

#[repr(C)]
struct BitmapInfoHeader {
    size: u32,
    width: i32,
    height: i32,
    planes: u16,
    bits: u16,
    compression: u32,
    image_size: u32,
    x_ppm: i32,
    y_ppm: i32,
    used: u32,
    important: u32,
}
#[repr(C)]
struct BitmapInfo {
    header: BitmapInfoHeader,
    colors: [u32; 1],
}

#[repr(C)]
struct IconInfo {
    is_icon: i32,
    hotspot_x: u32,
    hotspot_y: u32,
    mask: Raw,
    color: Raw,
}

#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocStringLen(text: *const u16, length: u32) -> Raw;
}
#[link(name = "gdi32")]
extern "system" {
    fn CreateCompatibleDC(dc: Raw) -> Raw;
    fn DeleteDC(dc: Raw) -> i32;
    fn CreateDIBSection(
        dc: Raw,
        info: *const std::ffi::c_void,
        usage: u32,
        bits: *mut Raw,
        section: Raw,
        offset: u32,
    ) -> Raw;
    fn CreateFontW(
        height: i32,
        width: i32,
        escapement: i32,
        orientation: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strikeout: u32,
        charset: u32,
        out_precision: u32,
        clip_precision: u32,
        quality: u32,
        pitch_and_family: u32,
        face: *const u16,
    ) -> Raw;
    fn SelectObject(dc: Raw, object: Raw) -> Raw;
    fn DeleteObject(object: Raw) -> i32;
    fn CreateBitmap(width: i32, height: i32, planes: u32, bits: u32, pixels: *const u8) -> Raw;
    fn SetTextColor(dc: Raw, color: u32) -> u32;
    fn SetBkMode(dc: Raw, mode: i32) -> i32;
    fn GdiFlush() -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn DrawTextW(dc: Raw, text: *const u16, len: i32, rect: *mut Rect, format: u32) -> i32;
    fn CreateIconIndirect(info: *const IconInfo) -> Raw;
    fn GetSysColor(index: i32) -> u32;
}
#[link(name = "advapi32")]
extern "system" {
    fn RegGetValueW(
        key: Raw,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        value_type: *mut u32,
        data: Raw,
        size: *mut u32,
    ) -> i32;
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

unsafe fn light_taskbar() -> bool {
    let mut light = 1u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = RegGetValueW(
        0x8000_0001u32 as i32 as isize as Raw, // HKEY_CURRENT_USER
        wide("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize").as_ptr(),
        wide("SystemUsesLightTheme").as_ptr(),
        0x10, // RRF_RT_REG_DWORD
        ptr::null_mut(),
        (&mut light as *mut u32).cast(),
        &mut size,
    );
    if status == 0 && size == 4 {
        return light != 0;
    }
    let text = GetSysColor(8); // COLOR_WINDOWTEXT：讀取設定失敗時採用系統文字對比。
    (text & 255) + ((text >> 8) & 255) + ((text >> 16) & 255) < 3 * 128
}

unsafe fn make_icon(ascii: bool) -> Raw {
    let Some(pixels) = icon_pixels(ascii, light_taskbar()) else {
        return ptr::null_mut();
    };
    icon_from_pixels(&pixels)
}

unsafe fn icon_from_pixels(pixels: &[u32; 256]) -> Raw {
    let dc = CreateCompatibleDC(ptr::null_mut());
    if dc.is_null() {
        return ptr::null_mut();
    }
    let mut bits = ptr::null_mut();
    let info = bitmap_info();
    let color = CreateDIBSection(
        dc,
        (&info as *const BitmapInfo).cast(),
        0,
        &mut bits,
        ptr::null_mut(),
        0,
    );
    if color.is_null() || bits.is_null() {
        if !color.is_null() {
            DeleteObject(color);
        }
        DeleteDC(dc);
        return ptr::null_mut();
    }
    ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast(), pixels.len());
    let mut mask = [0u8; 32];
    for y in 0..16 {
        for x in 0..16 {
            if pixels[y * 16 + x] >> 24 == 0 {
                mask[y * 2 + x / 8] |= 0x80 >> (x % 8);
            }
        }
    }
    let mask = CreateBitmap(16, 16, 1, 1, mask.as_ptr());
    let icon = if mask.is_null() {
        ptr::null_mut()
    } else {
        CreateIconIndirect(&IconInfo {
            is_icon: 1,
            hotspot_x: 0,
            hotspot_y: 0,
            mask,
            color,
        })
    };
    if !mask.is_null() {
        DeleteObject(mask);
    }
    DeleteObject(color);
    DeleteDC(dc);
    icon
}

fn bitmap_info() -> BitmapInfo {
    BitmapInfo {
        header: BitmapInfoHeader {
            size: 40,
            width: 16,
            height: -16,
            planes: 1,
            bits: 32,
            compression: 0,
            image_size: 16 * 16 * 4,
            x_ppm: 0,
            y_ppm: 0,
            used: 0,
            important: 0,
        },
        colors: [0],
    }
}

unsafe fn icon_pixels(ascii: bool, light: bool) -> Option<[u32; 256]> {
    let dc = CreateCompatibleDC(ptr::null_mut());
    if dc.is_null() {
        return None;
    }
    let info = bitmap_info();
    let mut bits = ptr::null_mut();
    let bitmap = CreateDIBSection(
        dc,
        (&info as *const BitmapInfo).cast(),
        0,
        &mut bits,
        ptr::null_mut(),
        0,
    );
    if bitmap.is_null() || bits.is_null() {
        if !bitmap.is_null() {
            DeleteObject(bitmap);
        }
        DeleteDC(dc);
        return None;
    }
    ptr::write_bytes(bits, 0, 16 * 16 * 4);
    let old_bitmap = SelectObject(dc, bitmap);
    let font = CreateFontW(
        -14,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        1,
        0,
        0,
        4,
        0,
        wide(MODE_FACE).as_ptr(),
    );
    if font.is_null() {
        SelectObject(dc, old_bitmap);
        DeleteObject(bitmap);
        DeleteDC(dc);
        return None;
    }
    let old_font = SelectObject(dc, font);
    SetTextColor(dc, 0x00ff_ffff);
    SetBkMode(dc, 1);
    let label: Vec<u16> = if ascii { "英" } else { "中" }.encode_utf16().collect();
    let mut rect = Rect {
        left: 0,
        top: 0,
        right: 16,
        bottom: 16,
    };
    DrawTextW(
        dc,
        label.as_ptr(),
        label.len() as i32,
        &mut rect,
        0x1 | 0x4 | 0x20 | 0x800,
    );
    GdiFlush();
    let pixels = std::slice::from_raw_parts(bits as *const u32, 16 * 16);
    let mut result = [0u32; 256];
    for (out, pixel) in result.iter_mut().zip(pixels.iter().copied()) {
        let alpha = pixel & 0xff;
        // HICON 的色彩須預乘 alpha；淺色工作列畫黑字，深色則畫白字。
        *out = (alpha << 24) | if light { 0 } else { alpha * 0x0001_0101 };
    }
    if !old_font.is_null() {
        SelectObject(dc, old_font);
    }
    DeleteObject(font);
    SelectObject(dc, old_bitmap);
    DeleteObject(bitmap);
    DeleteDC(dc);
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[repr(C)]
    struct Sink {
        vtbl: *const LangBarSinkVtbl,
        refs: AtomicU32,
        calls: AtomicU32,
        flags: AtomicU32,
    }
    static SINK_VTBL: LangBarSinkVtbl = LangBarSinkVtbl {
        base: UnknownVtbl {
            query: sink_query,
            add_ref: sink_add_ref,
            release: sink_release,
        },
        on_update: sink_update,
    };
    unsafe extern "system" fn sink_query(this: Raw, iid: *const Guid, out: *mut Raw) -> HResult {
        if out.is_null() || iid.is_null() {
            return ffi::E_POINTER;
        }
        *out = ptr::null_mut();
        if *iid != ffi::IID_IUnknown && *iid != ffi::IID_ITfLangBarItemSink {
            return ffi::E_NOINTERFACE;
        }
        *out = this;
        sink_add_ref(this);
        ffi::S_OK
    }
    unsafe extern "system" fn sink_add_ref(this: Raw) -> u32 {
        (*(this as *mut Sink)).refs.fetch_add(1, Ordering::SeqCst) + 1
    }
    unsafe extern "system" fn sink_release(this: Raw) -> u32 {
        (*(this as *mut Sink)).refs.fetch_sub(1, Ordering::SeqCst) - 1
    }
    unsafe extern "system" fn sink_update(this: Raw, flags: u32) -> HResult {
        let sink = &*(this as *mut Sink);
        sink.calls.fetch_add(1, Ordering::SeqCst);
        sink.flags.store(flags, Ordering::SeqCst);
        ffi::S_OK
    }
    #[link(name = "user32")]
    extern "system" {
        fn DestroyIcon(icon: Raw) -> i32;
        fn DrawIconEx(
            dc: Raw,
            x: i32,
            y: i32,
            icon: Raw,
            width: i32,
            height: i32,
            step: u32,
            brush: Raw,
            flags: u32,
        ) -> i32;
    }

    #[test]
    fn mode_icons_have_distinct_visible_glyphs() {
        unsafe {
            let chinese = icon_pixels(false, true).unwrap();
            let english = icon_pixels(true, true).unwrap();
            assert_ne!(chinese, english);
            for ascii in [false, true] {
                let light = icon_pixels(ascii, true).unwrap();
                let dark = icon_pixels(ascii, false).unwrap();
                assert!(light.contains(&0));
                assert!(light.iter().any(|pixel| *pixel >> 24 > 0));
                for (black, white) in light.iter().zip(dark) {
                    let alpha = black >> 24;
                    assert_eq!(black & 0x00ff_ffff, 0, "淺色背景只顯示黑色文字");
                    assert_eq!(white, (alpha << 24) | (alpha * 0x0001_0101));
                }
                for (pixels, background) in [(light, 0x00e8_e8e8), (dark, 0x0022_2222)] {
                    let icon = icon_from_pixels(&pixels);
                    assert!(!icon.is_null());
                    let dc = CreateCompatibleDC(ptr::null_mut());
                    let mut bits = ptr::null_mut();
                    let bitmap = CreateDIBSection(
                        dc,
                        (&bitmap_info() as *const BitmapInfo).cast(),
                        0,
                        &mut bits,
                        ptr::null_mut(),
                        0,
                    );
                    assert!(!dc.is_null() && !bitmap.is_null() && !bits.is_null());
                    let previous = SelectObject(dc, bitmap);
                    let result = std::slice::from_raw_parts_mut(bits.cast::<u32>(), 256);
                    result.fill(background);
                    assert_ne!(DrawIconEx(dc, 0, 0, icon, 16, 16, 0, ptr::null_mut(), 3), 0);
                    GdiFlush();
                    assert_eq!(result[0] & 0x00ff_ffff, background, "背景應保持透明");
                    assert!(result.iter().any(|pixel| pixel & 0x00ff_ffff != background));
                    SelectObject(dc, previous);
                    DeleteObject(bitmap);
                    DeleteDC(dc);
                    assert_ne!(DestroyIcon(icon), 0);
                }
            }
            let icon = make_icon(false);
            assert!(!icon.is_null());
            assert_ne!(DestroyIcon(icon), 0);
        }
    }

    #[test]
    fn mode_change_notifies_registered_language_bar_sink() {
        unsafe fn noop(_: Raw) {}
        unsafe {
            let button = Box::into_raw(Box::new(Button {
                button_vtbl: &BUTTON_VTBL,
                source_vtbl: &SOURCE_VTBL,
                refs: AtomicU32::new(1),
                ascii: AtomicBool::new(true),
                owner: ptr::null_mut(),
                toggle: noop,
                sink: ptr::null_mut(),
            }));
            OBJECTS.fetch_add(1, Ordering::SeqCst);
            let mut bar = LanguageBar {
                manager: ptr::null_mut(),
                button: button.cast(),
            };
            let mut sink = Sink {
                vtbl: &SINK_VTBL,
                refs: AtomicU32::new(1),
                calls: AtomicU32::new(0),
                flags: AtomicU32::new(0),
            };
            let source = ffi::query(button.cast(), &ffi::IID_ITfSource).unwrap();
            let mut cookie = 0;
            assert_eq!(
                (ffi::vtable::<SourceVtbl>(source).advise)(
                    source,
                    &ffi::IID_ITfLangBarItemSink,
                    (&mut sink as *mut Sink).cast(),
                    &mut cookie
                ),
                ffi::S_OK
            );
            assert_eq!(cookie, 1);
            assert_eq!(sink.refs.load(Ordering::SeqCst), 2);
            bar.set_ascii(false);
            bar.set_ascii(false);
            assert_eq!(sink.calls.load(Ordering::SeqCst), 1);
            assert_eq!(sink.flags.load(Ordering::SeqCst), 7);
            assert_eq!(
                (ffi::vtable::<SourceVtbl>(source).unadvise)(source, cookie),
                ffi::S_OK
            );
            assert_eq!(sink.refs.load(Ordering::SeqCst), 1);
            ffi::release(source);
            bar.detach();
        }
    }
}
