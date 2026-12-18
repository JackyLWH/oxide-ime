//! 候選窗及工作列圖示共用的 Windows 繪字及 32 位元點陣圖。
use std::mem::size_of;
use std::ptr;

pub(super) use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GdiFlush, SelectObject, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, DEFAULT_QUALITY,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDIBSection, CreateFontW, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DEFAULT_CHARSET,
    DIB_RGB_COLORS, FONT_QUALITY, FW_NORMAL,
};

use super::ffi::{Raw, Rect};

#[link(name = "user32")]
extern "system" {
    pub(super) fn DrawTextW(
        dc: Raw,
        text: *const u16,
        len: i32,
        rect: *mut Rect,
        format: u32,
    ) -> i32;
}

/// 成功後由呼叫端還原 DC 原字體，再用 DeleteObject 釋放。
pub(super) fn create_font(height: i32, quality: FONT_QUALITY, face: &[u16]) -> Raw {
    if !face.contains(&0) {
        return ptr::null_mut();
    }
    // SAFETY: 字型名稱包含 NUL 結尾，整個 UTF-16 緩衝區喺同步呼叫期間可讀。
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            0,
            0,
            quality.into(),
            0,
            face.as_ptr(),
        )
    }
}

pub(super) struct Dib {
    pub(super) handle: Raw,
    bits: *mut u32,
    len: usize,
}

impl Dib {
    // SAFETY: DC 喺建立 DIB 時須有效，尺寸檢查確保 32 位元像素數量同配置相符。
    pub(super) unsafe fn new(dc: Raw, width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 32_000_000 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        let handle = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
        if handle.is_null() || bits.is_null() {
            if !handle.is_null() {
                DeleteObject(handle);
            }
            return None;
        }
        let len = (width * height) as usize;
        let bits = bits.cast::<u32>();
        ptr::write_bytes(bits, 0, len);
        Some(Self { handle, bits, len })
    }

    /// 呼叫端須先以 GdiFlush 完成所有繪圖，再讀寫像素。
    // SAFETY: 32 位元 DIB 已初始化，先 GdiFlush，借用期間禁止任何 GDI 或其他寫入。
    pub(super) unsafe fn pixels(&self) -> &[u32] {
        std::slice::from_raw_parts(self.bits, self.len)
    }

    // SAFETY: 呼叫前須 GdiFlush，獨佔借用期間唔可再經 DC 或其他指標讀寫。
    pub(super) unsafe fn pixels_mut(&mut self) -> &mut [u32] {
        std::slice::from_raw_parts_mut(self.bits, self.len)
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        // SAFETY: DIB 由目前物件獨佔，Surface 先解除 DC 選取。
        unsafe { DeleteObject(self.handle) };
    }
}

pub(super) struct Surface {
    pub(super) dc: Raw,
    pub(super) bitmap: Dib,
    previous: Raw,
}

impl Surface {
    // SAFETY: 於繪圖執行緒建立相容 DC，先解除 DIB 選取先可釋放點陣圖。
    pub(super) unsafe fn new(width: i32, height: i32) -> Option<Self> {
        let dc = CreateCompatibleDC(ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let Some(bitmap) = Dib::new(dc, width, height) else {
            DeleteDC(dc);
            return None;
        };
        let previous = SelectObject(dc, bitmap.handle);
        if previous.is_null() || previous as isize == -1 {
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            previous,
        })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: DC 仍有效，先還原舊物件，再刪除 DC，最後由欄位釋放 DIB。
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
        }
    }
}
