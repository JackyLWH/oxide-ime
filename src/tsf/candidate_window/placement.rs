//! 以組字起點定位候選窗及狀態提示，並限制在目前螢幕的工作區。
use super::{Point, Rect};
use crate::win32::GetCurrentThreadId;
use windows_sys::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetGUIThreadInfo, GUITHREADINFO};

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
                return Some(Rect {
                    left: top.x,
                    top: top.y,
                    right: bottom.x,
                    bottom: bottom.y,
                });
            }
        }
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
