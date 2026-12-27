//! 以組字起點定位候選窗及狀態提示，並限制在目前螢幕的工作區。
use super::{Point, Rect};
use crate::win32::GetCurrentThreadId;
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};

// 代理視窗可以有實際大小，但整個位於宿主以外。負座標本身唔代表無效。
pub(in crate::tsf) fn detached_root() -> Option<(crate::tsf::ffi::Raw, Rect)> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindowRect, GA_ROOT};
    let mut child = Default::default();
    let mut root = windows_sys::Win32::Foundation::RECT::default();
    // SAFETY: 只喺目前執行緒查詢焦點同父系，可寫矩形只借用至 API 返回。
    unsafe {
        let focus = crate::win32::GetFocus();
        let hwnd = GetAncestor(focus, GA_ROOT);
        if hwnd.is_null()
            || focus == hwnd
            || GetWindowRect(focus, &mut child) == 0
            || GetWindowRect(hwnd, &mut root) == 0
            || child.right <= child.left
            || child.bottom <= child.top
            || root.right <= root.left
            || root.bottom <= root.top
            || (child.right > root.left
                && child.left < root.right
                && child.bottom > root.top
                && child.top < root.bottom)
        {
            return None;
        }
        Some((
            hwnd,
            Rect {
                left: root.left,
                top: root.top,
                right: root.right,
                bottom: root.bottom,
            },
        ))
    }
}

fn proxy_fallback(hwnd: crate::tsf::ffi::Raw, bounds: Rect) -> Rect {
    use windows_sys::Win32::UI::Input::Ime::*;
    let mut form = COMPOSITIONFORM::default();
    let mut point = Point::default();
    // SAFETY: 同執行緒嘅視窗，只讀 IMM 位置。借用嘅 HIMC 經同一 HWND 歸還。
    unsafe {
        let imc = ImmGetContext(hwnd);
        if !imc.is_null() {
            let valid = ImmGetCompositionWindow(imc, &mut form) != 0;
            ImmReleaseContext(hwnd, imc);
            if valid
                && form.dwStyle & (CFS_POINT | CFS_FORCE_POSITION) != 0
                && ClientToScreen(hwnd, &mut form.ptCurrentPos) != 0
            {
                point = form.ptCurrentPos;
            } else {
                point.x = bounds.right;
            }
        } else {
            point.x = bounds.right;
        }
    }
    if point.x < bounds.left
        || point.x >= bounds.right
        || point.y < bounds.top
        || point.y >= bounds.bottom
    {
        // 冇可用文字位置時只作可見後備，唔將代理座標當成真實插入點。
        point.x = bounds.left.midpoint(bounds.right);
        point.y = bounds.top.midpoint(bounds.bottom);
    }
    Rect {
        left: point.x,
        top: point.y,
        right: point.x,
        bottom: point.y.saturating_add(1),
    }
}

pub(super) fn fallback_rect() -> Option<Rect> {
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 查詢本執行緒，輸出結構已設定尺寸，系統唔保留指標。
    if unsafe { GetGUIThreadInfo(GetCurrentThreadId(), &mut info) } == 0 {
        return None;
    }
    let to_screen = |window, mut point: Point| {
        // SAFETY: 只借用本執行緒剛取得嘅視窗，座標喺呼叫期間獨佔可寫。
        (unsafe { ClientToScreen(window, &mut point) } != 0).then_some(point)
    };
    let proxy = detached_root();
    if !info.hwndCaret.is_null() {
        let rect = info.rcCaret;
        let top = Point {
            x: rect.left,
            y: rect.top,
        };
        let bottom = Point {
            x: rect.right,
            y: rect.bottom,
        };
        if let Some(top) = to_screen(info.hwndCaret, top) {
            if let Some(bottom) = to_screen(info.hwndCaret, bottom) {
                if let Some((hwnd, bounds)) = proxy {
                    if top.x < bounds.left
                        || top.x >= bounds.right
                        || top.y < bounds.top
                        || top.y >= bounds.bottom
                    {
                        return Some(proxy_fallback(hwnd, bounds));
                    }
                }
                return Some(Rect {
                    left: top.x,
                    top: top.y,
                    right: bottom.x,
                    bottom: bottom.y,
                });
            }
        }
    }
    if let Some((hwnd, bounds)) = proxy {
        return Some(proxy_fallback(hwnd, bounds));
    }
    // 部分應用程式沒有傳回 TSF 文字座標，也不使用系統插入點。
    // 至少將候選窗放在取得焦點的控制項內，避免候選完全無法顯示。
    if info.hwndFocus.is_null() {
        return None;
    }
    let top = to_screen(info.hwndFocus, Point { x: 8, y: 8 })?;
    Some(Rect {
        left: top.x,
        top: top.y,
        right: top.x + 1,
        bottom: top.y + 24,
    })
}

fn fit_vertical(anchor: Rect, height: i32, gap: i32, work: Rect) -> i32 {
    let below = anchor.bottom.saturating_add(gap);
    let above = anchor.top.saturating_sub(height).saturating_sub(gap);
    let max_top = (work.bottom - height).max(work.top);
    if below >= work.top && below <= max_top {
        below
    } else if above >= work.top && above <= max_top {
        above
    } else {
        below.clamp(work.top, max_top)
    }
}

pub(super) fn monitor_work_area(anchor: Rect) -> Option<Rect> {
    let point = Point {
        x: anchor.left,
        y: anchor.bottom,
    };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: 只傳座標，借用系統傳回嘅顯示器控制代碼，輸出結構已設定尺寸。
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
    }
    Some(Rect {
        left: info.rcWork.left,
        top: info.rcWork.top,
        right: info.rcWork.right,
        bottom: info.rcWork.bottom,
    })
}

pub(super) fn fit_to_monitor(
    anchor: Rect,
    width: i32,
    height: i32,
    gap: i32,
    work: Option<Rect>,
) -> (i32, i32) {
    let Some(work) = work else {
        return (anchor.left, anchor.bottom.saturating_add(gap));
    };
    let x = anchor
        .left
        .clamp(work.left, (work.right - width).max(work.left));
    (x, fit_vertical(anchor, height, gap, work))
}

pub(super) fn fit_toast(
    anchor: Rect,
    width: i32,
    height: i32,
    work: Option<Rect>,
    avoid: Option<Rect>,
) -> Option<(i32, i32)> {
    const GAP: i32 = 4;
    let x = anchor.right + GAP;
    let above = anchor.top - height - GAP;
    let y = if work.is_none_or(|work| above >= work.top) {
        above
    } else {
        anchor.bottom + GAP
    };
    let fit = |(x, y): (i32, i32)| {
        if let Some(work) = work {
            (
                x.clamp(work.left, (work.right - width).max(work.left)),
                y.clamp(work.top, (work.bottom - height).max(work.top)),
            )
        } else {
            (x, y)
        }
    };
    let preferred = fit((x, y));
    let Some(avoid) = avoid else {
        return Some(preferred);
    };
    [
        preferred,
        fit((avoid.right + GAP, y)),
        fit((avoid.left - width - GAP, y)),
        fit((x, avoid.bottom + GAP)),
        fit((x, avoid.top - height - GAP)),
    ]
    .into_iter()
    .find(|&(x, y)| {
        x + width <= avoid.left || x >= avoid.right || y + height <= avoid.top || y >= avoid.bottom
    })
}
