//! 維護程式共用的 Windows 對話框、圖標及連結。
use std::ptr;
use std::{ffi::OsStr, io};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT, SIZE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{CreateFontIndirectW, DeleteObject, CLEARTYPE_QUALITY};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::{
    Controls::*,
    HiDpi::{
        AdjustWindowRectExForDpi, GetDpiForSystem, GetSystemMetricsForDpi,
        SystemParametersInfoForDpi,
    },
    Shell::ShellExecuteW,
    WindowsAndMessaging::*,
};

use crate::win32::{wide, wide_os};

#[derive(Default)]
pub(super) struct Task<'a> {
    pub owner: HWND,
    pub heading: &'a str,
    pub body: &'a str,
    pub footer: &'a str,
    pub buttons: i32,
    pub flags: i32,
    pub width: u32,
    pub default_button: i32,
}

impl Task<'_> {
    pub(super) fn show<F>(&self, action: F) -> Result<i32, String>
    where
        F: Fn(HWND, i32, WPARAM, LPARAM) -> i32,
    {
        // SAFETY: 回呼資料須指向啟動模態視窗時傳入嘅同型別狀態，直至模態函數返回。
        unsafe extern "system" fn callback<F>(
            window: HWND,
            event: u32,
            wparam: WPARAM,
            lparam: LPARAM,
            state: isize,
        ) -> i32
        where
            F: Fn(HWND, i32, WPARAM, LPARAM) -> i32,
        {
            (*(state as *const F))(window, event as i32, wparam, lparam)
        }

        let title = wide(crate::PRODUCT_NAME);
        let heading = wide(self.heading);
        let body = wide(self.body);
        let footer = wide(self.footer);
        let config = TASKDIALOGCONFIG {
            cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
            hwndParent: self.owner,
            hInstance: module(),
            dwFlags: self.flags,
            dwCommonButtons: self.buttons,
            pszWindowTitle: title.as_ptr(),
            Anonymous1: TASKDIALOGCONFIG_0 {
                pszMainIcon: resource(1),
            },
            pszMainInstruction: heading.as_ptr(),
            pszContent: body.as_ptr(),
            pszFooter: if self.footer.is_empty() {
                ptr::null()
            } else {
                footer.as_ptr()
            },
            pfCallback: Some(callback::<F>),
            lpCallbackData: ptr::from_ref(&action) as isize,
            cxWidth: self.width,
            nDefaultButton: self.default_button,
            ..Default::default()
        };
        let mut button = 0;
        let result =
            // SAFETY: 設定、字串同回呼資料均維持到同步 TaskDialogIndirect 返回。
            unsafe { TaskDialogIndirect(&config, &mut button, ptr::null_mut(), ptr::null_mut()) };
        if result < 0 {
            Err(format!(
                "無法開啟 Oxide IME 視窗（0x{:08X}）",
                result as u32
            ))
        } else {
            Ok(button)
        }
    }
}

/// 依無擁有者的原生對話框所在的主螢幕量度含連結的正文。
pub(super) fn linked_content_width(body: &str) -> Option<u32> {
    let body = wide(body);
    // SAFETY: DPI 同字體查詢喺對話框執行緒進行，GDI 物件按選入次序還原。
    unsafe {
        let dpi = GetDpiForSystem();
        let units = (GetDialogBaseUnits() & 0xffff) as u32;
        let mut work = RECT::default();
        let mut frame = RECT::default();
        if dpi == 0
            || units == 0
            || SystemParametersInfoW(SPI_GETWORKAREA, 0, ptr::from_mut(&mut work).cast(), 0) == 0
            || AdjustWindowRectExForDpi(
                &mut frame,
                WS_CAPTION | WS_SYSMENU,
                0,
                WS_EX_DLGMODALFRAME | WS_EX_WINDOWEDGE,
                dpi,
            ) == 0
        {
            return None;
        }
        let max_client_width =
            u32::try_from(work.right - work.left - (frame.right - frame.left)).ok()?;
        let max_units = max_client_width * 4 / units;
        if max_units == 0 {
            return None;
        }

        let mut metrics = NONCLIENTMETRICSW {
            cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let controls = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LINK_CLASS,
        };
        if SystemParametersInfoForDpi(
            SPI_GETNONCLIENTMETRICS,
            metrics.cbSize,
            ptr::from_mut(&mut metrics).cast(),
            0,
            dpi,
        ) == 0
            || InitCommonControlsEx(&controls) == 0
        {
            return None;
        }
        let link = CreateWindowExW(
            0,
            windows_sys::w!("SysLink"),
            body.as_ptr(),
            WS_POPUP | LWS_TRANSPARENT,
            0,
            0,
            0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            module(),
            ptr::null(),
        );
        if link.is_null() {
            return None;
        }
        metrics.lfMessageFont.lfQuality = CLEARTYPE_QUALITY;
        let font = CreateFontIndirectW(&metrics.lfMessageFont);
        let mut size = SIZE::default();
        if !font.is_null() {
            SendMessageW(link, WM_SETFONT, font as usize, 0);
            SendMessageW(
                link,
                LM_GETIDEALSIZE,
                usize::from(u16::MAX),
                ptr::from_mut(&mut size) as isize,
            );
        }
        DestroyWindow(link);
        if !font.is_null() {
            DeleteObject(font);
        }
        if size.cx <= 0 {
            return None;
        }

        // 原生版面在圖示前、圖示與正文間、正文後各留十個邏輯像素。
        let padding = 3 * (10 * dpi).div_ceil(96) + GetSystemMetricsForDpi(SM_CXICON, dpi) as u32;
        let ideal_width = size.cx as u32 + padding;
        Some((ideal_width * 4).div_ceil(units).min(max_units))
    }
}

pub(super) fn module() -> windows_sys::Win32::Foundation::HMODULE {
    // SAFETY: 空名稱取得當前模組嘅借用控制代碼，毋須釋放。
    unsafe { GetModuleHandleW(ptr::null()) }
}

pub(super) fn resource(id: u16) -> *const u16 {
    id as usize as *const u16
}

pub(super) fn set_icon(window: HWND) {
    // SAFETY: 圖標識別碼對應模組資源，LoadIconW 回傳共用圖標。
    let icon = unsafe { LoadIconW(module(), resource(1)) };
    if !icon.is_null() {
        // SAFETY: WM_SETICON 使用共用圖標，視窗唔會取得釋放責任。
        unsafe {
            SendMessageW(window, WM_SETICON, ICON_SMALL as usize, icon as isize);
            SendMessageW(window, WM_SETICON, ICON_BIG as usize, icon as isize);
        }
    }
}

/// 視窗存續期間處理原生對話框訊息。額外鍵盤操作由視窗本身決定。
// SAFETY: 本執行緒擁有目標視窗，只有成功讀到嘅 MSG 先可派送。
pub(super) unsafe fn message_loop(
    window: HWND,
    handle: impl Fn(&MSG) -> bool,
) -> Result<(), String> {
    let mut message = MSG::default();
    while IsWindow(window) != 0 {
        match GetMessageW(&mut message, ptr::null_mut(), 0, 0) {
            -1 => {
                let error = io::Error::last_os_error();
                DestroyWindow(window);
                return Err(error.to_string());
            }
            0 => {
                DestroyWindow(window);
                PostQuitMessage(message.wParam as i32);
                break;
            }
            _ if !handle(&message) && IsDialogMessageW(window, &message) == 0 => {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            _ => (),
        }
    }
    Ok(())
}

pub(in crate::maintenance) fn message(window: HWND, text: &str, flags: u32) -> i32 {
    let confirm = flags & 0xf == MB_YESNO;
    let (buttons, default_button) = if confirm {
        (TDCBF_YES_BUTTON | TDCBF_NO_BUTTON, IDNO)
    } else {
        (TDCBF_OK_BUTTON, IDOK)
    };
    let heading = match flags & 0xf0 {
        MB_ICONERROR => "操作未完成",
        MB_ICONWARNING if confirm => "確認操作",
        MB_ICONWARNING => "請留意",
        _ => crate::PRODUCT_NAME,
    };
    let task = Task {
        owner: window,
        heading,
        body: text,
        buttons,
        flags: TDF_ALLOW_DIALOG_CANCELLATION,
        default_button,
        ..Default::default()
    };
    // SAFETY: 訊息及標題係存活至對話框返回嘅 NUL 結尾字串。
    task.show(|_, _, _, _| 0).unwrap_or_else(|_| unsafe {
        MessageBoxW(
            window,
            wide(text).as_ptr(),
            wide(crate::PRODUCT_NAME).as_ptr(),
            flags,
        )
    })
}

pub(super) fn open(target: &OsStr) -> Result<(), String> {
    // SAFETY: 動作同目標字串保持至 ShellExecuteW 返回，選用參數可傳空。
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            wide("open").as_ptr(),
            wide_os(target).as_ptr(),
            ptr::null(),
            ptr::null(),
            SW_SHOWNORMAL,
        )
    } as isize;
    if result <= 32 {
        Err(format!("無法開啟目標（Windows 錯誤 {result}）"))
    } else {
        Ok(())
    }
}

pub(super) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}
