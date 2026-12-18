//! 原樣顯示使用者資料目錄中的四張操作圖片。
use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;
use std::ptr;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::{
    Gdi::*,
    GdiPlus::{
        GdipCreateFromHDC, GdipDeleteGraphics, GdipDisposeImage, GdipDrawImageRectI,
        GdipGetImageHeight, GdipGetImageWidth, GdipLoadImageFromFile, GdipSetInterpolationMode,
        GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpImage,
        InterpolationModeHighQualityBicubic,
    },
};
use windows_sys::Win32::UI::{
    Controls::*,
    HiDpi::GetDpiForWindow,
    Input::KeyboardAndMouse::{EnableWindow, VK_LEFT, VK_RIGHT},
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
    WindowsAndMessaging::*,
};

use super::{native, windows};
use crate::win32::{wide, wide_os};

const GUIDE: u16 = 104;
const TABS: i32 = 140;
const IMAGE: i32 = 141;
const PREVIOUS: i32 = 142;
const NEXT: i32 = 143;
const PAGE: i32 = 144;
const ZOOM: i32 = 145;
const SUBCLASS: usize = 1;
const USER: i32 = (2 * std::mem::size_of::<isize>()) as i32; // DWLP_USER

fn initial_size(dpi: u32, (work_width, work_height): (i32, i32)) -> (i32, i32) {
    let dpi = if dpi == 0 { 96 } else { dpi as i32 };
    let fit = |size: i32, work: i32| ((size * dpi + 95) / 96).min((work - 32).max(1));
    (fit(1200, work_width), fit(852, work_height))
}

// SAFETY: 視窗由目前 UI 執行緒持有，座標及工作區結構按 SDK 大小配置。
unsafe fn size_initial_window(dialog: HWND) {
    let mut monitor = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if GetMonitorInfoW(
        MonitorFromWindow(dialog, MONITOR_DEFAULTTONEAREST),
        &mut monitor,
    ) == 0
    {
        return;
    }
    let work = monitor.rcWork;
    let available = (work.right - work.left, work.bottom - work.top);
    let (width, height) = initial_size(GetDpiForWindow(dialog), available);
    SetWindowPos(
        dialog,
        ptr::null_mut(),
        work.left + (available.0 - width) / 2,
        work.top + (available.1 - height) / 2,
        width,
        height,
        SWP_NOACTIVATE | SWP_NOZORDER,
    );
}

const PAGES: [(&str, &str); 4] = [
    ("通用操作", "通用操作.png"),
    ("倉頡／速成", "倉頡／速成操作.png"),
    ("筆劃", "筆劃操作.png"),
    ("粵拼", "粵拼操作.png"),
];

struct Imaging(usize);

impl Imaging {
    fn start() -> Result<Self, String> {
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            SuppressExternalCodecs: 1,
            ..Default::default()
        };
        // SAFETY: 啟動結構已填寫版本，輸出權杖成功後先交由守衛持有。
        let result = unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut()) };
        if result == 0 {
            Ok(Self(token))
        } else {
            Err(format!("無法初始化圖片顯示（{result}）"))
        }
    }
}

impl Drop for Imaging {
    fn drop(&mut self) {
        // SAFETY: 每個成功啟動嘅 GDI+ 權杖只關閉一次。
        unsafe { GdiplusShutdown(self.0) };
    }
}

struct Image {
    raw: *mut GpImage,
    width: i32,
    height: i32,
}

impl Image {
    fn open(path: &Path) -> Result<Self, String> {
        let mut raw = ptr::null_mut();
        let name = wide_os(path.as_os_str());
        // SAFETY: 圖片路徑以 NUL 結尾，輸出指標成功後由圖片物件管理。
        let status = unsafe { GdipLoadImageFromFile(name.as_ptr(), &mut raw) };
        if status != 0 {
            return Err(format!("無法載入說明圖片 {}（{status}）", path.display()));
        }
        let mut image = Self {
            raw,
            width: 0,
            height: 0,
        };
        let (mut width, mut height) = (0, 0);
        // SAFETY: 圖片尚未釋放，寬度輸出可寫。
        if unsafe { GdipGetImageWidth(raw, &mut width) } != 0
            // SAFETY: 高度輸出可寫，查詢期間圖片保持有效。
            || unsafe { GdipGetImageHeight(raw, &mut height) } != 0
            || !(1..=32_768).contains(&width)
            || !(1..=32_768).contains(&height)
        {
            return Err(format!("說明圖片的大小無效（{}）", path.display()));
        }
        image.width = width as i32;
        image.height = height as i32;
        Ok(image)
    }

    fn draw(&self, dc: HDC, x: i32, y: i32, width: i32, height: i32) {
        let mut graphics = ptr::null_mut();
        // SAFETY: HDC 只借用至繪製完畢，建立嘅 Graphics 喺返回前釋放。
        unsafe {
            if GdipCreateFromHDC(dc, &mut graphics) == 0 {
                GdipSetInterpolationMode(graphics, InterpolationModeHighQualityBicubic);
                GdipDrawImageRectI(graphics, self.raw, x, y, width, height);
                GdipDeleteGraphics(graphics);
            }
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: 此物件獨佔成功載入嘅 GDI+ 圖片，析構時只釋放一次。
        unsafe { GdipDisposeImage(self.raw) };
    }
}

fn fit(image: (i32, i32), available: (i32, i32)) -> (i32, i32) {
    let (width, height) = image;
    let (area_width, area_height) = available;
    let scale =
        (f64::from(area_width) / f64::from(width)).min(f64::from(area_height) / f64::from(height));
    (
        (f64::from(width) * scale).round() as i32,
        (f64::from(height) * scale).round() as i32,
    )
}

struct Guide {
    images: Vec<Image>,
    page: Cell<usize>,
    original: Cell<bool>,
    init_error: RefCell<Option<String>>,
}

impl Guide {
    fn page(&self) -> &Image {
        &self.images[self.page.get()]
    }

    fn choose(&self, dialog: HWND, index: usize) {
        if index >= self.images.len() {
            return;
        }
        self.page.set(index);
        // SAFETY: 頁籤文字及描述保持至同步訊息返回。
        unsafe {
            SendDlgItemMessageW(dialog, TABS, TCM_SETCURSEL, index, 0);
            SetDlgItemTextW(
                dialog,
                PAGE,
                wide(&format!("{} / {}", index + 1, PAGES.len())).as_ptr(),
            );
            EnableWindow(GetDlgItem(dialog, PREVIOUS), i32::from(index > 0));
            EnableWindow(GetDlgItem(dialog, NEXT), i32::from(index + 1 < PAGES.len()));
            let canvas = GetDlgItem(dialog, IMAGE);
            SetScrollPos(canvas, SB_HORZ, 0, 0);
            SetScrollPos(canvas, SB_VERT, 0, 0);
            self.layout(dialog);
        }
    }

    // SAFETY: 佈局期間對話框同子控制項仍有效，移動視窗可能同步觸發訊息。
    unsafe fn layout(&self, dialog: HWND) {
        let mut client = RECT::default();
        GetClientRect(dialog, &mut client);
        let mut units = RECT {
            left: 10,
            top: 10,
            right: 50,
            bottom: 18,
        };
        MapDialogRect(dialog, &mut units);
        let width = client.right;
        let height = client.bottom;
        let mx = units.left;
        let my = units.top;
        let button_width = units.right;
        let button_height = units.bottom;
        let footer = height - my - button_height;
        let tab_height = button_height + 2 * my;
        let preview_top = my + tab_height;
        for (id, x, y, w, h) in [
            (TABS, mx, my, width - 2 * mx, tab_height),
            (
                IMAGE,
                mx,
                preview_top,
                width - 2 * mx,
                footer - preview_top - my,
            ),
            (PREVIOUS, mx, footer, button_width, button_height),
            (
                PAGE,
                2 * mx + button_width,
                footer + my / 3,
                button_width,
                button_height,
            ),
            (
                NEXT,
                3 * mx + 2 * button_width,
                footer,
                button_width,
                button_height,
            ),
            (
                ZOOM,
                width - 2 * button_width - mx,
                footer,
                2 * button_width,
                button_height,
            ),
        ] {
            MoveWindow(GetDlgItem(dialog, id), x, y, w.max(0), h.max(0), 1);
        }
        let canvas = GetDlgItem(dialog, IMAGE);
        ShowScrollBar(canvas, SB_BOTH, i32::from(self.original.get()));
        if self.original.get() {
            let mut area = RECT::default();
            GetClientRect(canvas, &mut area);
            for (bar, size, available) in [
                (SB_HORZ, self.page().width, area.right),
                (SB_VERT, self.page().height, area.bottom),
            ] {
                let info = SCROLLINFO {
                    cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
                    fMask: SIF_RANGE | SIF_PAGE | SIF_DISABLENOSCROLL,
                    nMax: size - 1,
                    nPage: available.max(0) as u32,
                    ..Default::default()
                };
                SetScrollInfo(canvas, bar, &info, 1);
            }
        }
        InvalidateRect(canvas, ptr::null(), 0);
    }

    // SAFETY: DRAWITEMSTRUCT 同借用嘅 HDC 只喺 WM_DRAWITEM 期間有效。
    unsafe fn draw(&self, item: &DRAWITEMSTRUCT) {
        FillRect(item.hDC, &item.rcItem, GetSysColorBrush(COLOR_WINDOW));
        let image = self.page();
        let w = item.rcItem.right - item.rcItem.left;
        let h = item.rcItem.bottom - item.rcItem.top;
        if self.original.get() {
            image.draw(
                item.hDC,
                item.rcItem.left + ((w - image.width) / 2).max(0)
                    - GetScrollPos(item.hwndItem, SB_HORZ),
                item.rcItem.top + ((h - image.height) / 2).max(0)
                    - GetScrollPos(item.hwndItem, SB_VERT),
                image.width,
                image.height,
            );
        } else {
            let (width, height) = fit((image.width, image.height), (w, h));
            if width > 0 && height > 0 {
                image.draw(
                    item.hDC,
                    item.rcItem.left + (w - width) / 2,
                    item.rcItem.top + (h - height) / 2,
                    width,
                    height,
                );
            }
        }
    }
}

// SAFETY: 子類別回呼嘅參照資料須保持至解除 subclass，訊息參數只喺回呼內使用。
unsafe extern "system" fn canvas_event(
    canvas: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    let bar = match message {
        WM_HSCROLL => SB_HORZ,
        WM_VSCROLL | WM_MOUSEWHEEL => SB_VERT,
        WM_NCDESTROY => {
            RemoveWindowSubclass(canvas, Some(canvas_event), SUBCLASS);
            return DefSubclassProc(canvas, message, wparam, lparam);
        }
        _ => return DefSubclassProc(canvas, message, wparam, lparam),
    };
    let mut info = SCROLLINFO {
        cbSize: std::mem::size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        ..Default::default()
    };
    GetScrollInfo(canvas, bar, &mut info);
    let current = info.nPos;
    info.nPos = if message == WM_MOUSEWHEEL {
        current - 48 * i32::from((wparam >> 16) as i16) / 120
    } else {
        match (wparam & 0xffff) as i32 {
            SB_LINEUP => current - 24,
            SB_LINEDOWN => current + 24,
            SB_PAGEUP => current - info.nPage as i32,
            SB_PAGEDOWN => current + info.nPage as i32,
            SB_TOP => 0,
            SB_BOTTOM => info.nMax,
            SB_THUMBTRACK | SB_THUMBPOSITION => info.nTrackPos,
            _ => return 0,
        }
    };
    info.fMask = SIF_POS;
    SetScrollInfo(canvas, bar, &info, 1);
    InvalidateRect(canvas, ptr::null(), 0);
    0
}

// SAFETY: 視窗初始化參數同視窗保存嘅狀態必須屬於同一次對話框，銷毀後不可再存取。
unsafe extern "system" fn event(
    dialog: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> isize {
    if message == WM_INITDIALOG {
        SetWindowLongPtrW(dialog, USER, lparam as _);
    }
    let Some(guide) = (GetWindowLongPtrW(dialog, USER) as *const Guide).as_ref() else {
        return 0;
    };
    match message {
        WM_INITDIALOG => {
            native::set_icon(dialog);
            let canvas = GetDlgItem(dialog, IMAGE);
            if SetWindowSubclass(canvas, Some(canvas_event), SUBCLASS, 0) == 0 {
                guide
                    .init_error
                    .replace(Some("無法建立說明圖片的預覽視窗。".into()));
                return 0;
            }
            for (index, (label, _)) in PAGES.iter().enumerate() {
                let mut label = wide(label);
                let item = TCITEMW {
                    mask: TCIF_TEXT,
                    pszText: label.as_mut_ptr(),
                    ..Default::default()
                };
                if SendDlgItemMessageW(
                    dialog,
                    TABS,
                    TCM_INSERTITEMW,
                    index,
                    ptr::from_ref(&item) as isize,
                ) < 0
                {
                    guide
                        .init_error
                        .replace(Some("無法建立使用說明頁籤。".into()));
                    return 0;
                }
            }
            guide.choose(dialog, 0);
        }
        WM_SIZE => guide.layout(dialog),
        WM_GETMINMAXINFO if lparam != 0 => {
            let track = &mut *(lparam as *mut MINMAXINFO);
            let mut minimum = RECT {
                right: 302,
                bottom: 195,
                ..Default::default()
            };
            MapDialogRect(dialog, &mut minimum);
            track.ptMinTrackSize.x = minimum.right;
            track.ptMinTrackSize.y = minimum.bottom;
        }
        WM_NOTIFY if lparam != 0 => {
            let notification = &*(lparam as *const NMHDR);
            if notification.idFrom == TABS as usize && notification.code == TCN_SELCHANGE {
                let index = SendDlgItemMessageW(dialog, TABS, TCM_GETCURSEL, 0, 0);
                guide.choose(dialog, index as usize);
            }
        }
        WM_DRAWITEM if wparam == IMAGE as usize && lparam != 0 => {
            guide.draw(&*(lparam as *const DRAWITEMSTRUCT));
        }
        WM_COMMAND => match (wparam & 0xffff) as i32 {
            PREVIOUS => guide.choose(dialog, guide.page.get().saturating_sub(1)),
            NEXT => guide.choose(dialog, guide.page.get() + 1),
            ZOOM => {
                let original = !guide.original.get();
                guide.original.set(original);
                let label = if original {
                    "符合視窗"
                } else {
                    "原始大小"
                };
                SetDlgItemTextW(dialog, ZOOM, wide(label).as_ptr());
                guide.layout(dialog);
            }
            IDCANCEL => {
                DestroyWindow(dialog);
            }
            _ => return 0,
        },
        WM_CLOSE => {
            DestroyWindow(dialog);
        }
        _ => return 0,
    }
    1
}

pub(super) fn show(assets: &Path) -> Result<(), String> {
    let Some(_lock) = windows::Lock::acquire("Help")? else {
        return Ok(());
    };
    let _imaging = Imaging::start()?;
    let images = PAGES
        .iter()
        .map(|(_, name)| Image::open(&assets.join(name)))
        .collect::<Result<_, _>>()?;
    let controls = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_TAB_CLASSES,
    };
    let state = Guide {
        images,
        page: Cell::new(0),
        original: Cell::new(false),
        init_error: RefCell::new(None),
    };
    // SAFETY: 控制項初始化結構大小正確，對話框存活期間保留說明狀態同資源。
    unsafe {
        if InitCommonControlsEx(&controls) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let dialog = CreateDialogParamW(
            native::module(),
            native::resource(GUIDE),
            ptr::null_mut(),
            Some(event),
            ptr::from_ref(&state) as isize,
        );
        if dialog.is_null() {
            return Err(format!(
                "無法開啟使用說明（{}）",
                io::Error::last_os_error()
            ));
        }
        if let Some(error) = state.init_error.borrow_mut().take() {
            DestroyWindow(dialog);
            return Err(error);
        }
        size_initial_window(dialog);
        ShowWindow(dialog, SW_SHOWNORMAL);
        native::message_loop(dialog, |message| {
            if message.message == WM_KEYDOWN
                && (message.hwnd == dialog || IsChild(dialog, message.hwnd) != 0)
                && (message.wParam == VK_LEFT as usize || message.wParam == VK_RIGHT as usize)
            {
                let command = if message.wParam == VK_LEFT as usize {
                    PREVIOUS
                } else {
                    NEXT
                };
                SendMessageW(dialog, WM_COMMAND, command as usize, 0);
                true
            } else {
                false
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{fit, initial_size};

    #[test]
    fn guide_uses_the_requested_default_and_fits_the_work_area() {
        assert_eq!(initial_size(96, (2560, 1392)), (1200, 852));
        assert_eq!(initial_size(144, (2560, 1368)), (1800, 1278));
        assert_eq!(initial_size(192, (1920, 1032)), (1888, 1000));
    }

    #[test]
    fn guide_fits_without_cropping_or_stretching() {
        assert_eq!(fit((1672, 941), (836, 1000)), (836, 471));
        assert_eq!(fit((1672, 941), (3000, 941)), (1672, 941));
        assert_eq!(fit((1672, 941), (3344, 1882)), (3344, 1882));
    }
}
