//! 候選窗及工作列圖示共用的 Windows 繪字及 32 位元點陣圖。
use std::mem::size_of;
use std::ptr;

pub(super) use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateFontW, DeleteDC, DeleteObject, GdiFlush, SelectObject, SetBkMode,
    SetTextColor,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDIBSection, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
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

pub(super) struct Dib {
    pub(super) handle: Raw,
    bits: *mut u32,
    len: usize,
}

impl Dib {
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
    pub(super) unsafe fn pixels(&self) -> &[u32] {
        std::slice::from_raw_parts(self.bits, self.len)
    }

    pub(super) unsafe fn pixels_mut(&mut self) -> &mut [u32] {
        std::slice::from_raw_parts_mut(self.bits, self.len)
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.handle) };
    }
}

pub(super) struct Surface {
    pub(super) dc: Raw,
    pub(super) bitmap: Dib,
    previous: Raw,
}

impl Surface {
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
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteDC(self.dc);
        }
    }
}
