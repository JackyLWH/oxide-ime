//! 「中／英」右鍵選單。維護視窗及更新在宿主之外執行。
use crate::win32::{wide, GetFocus};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;

use super::ffi::{
    self, ComPtr, ContextFullVtbl, ContextViewVtbl, HResult, Raw, ThreadManagerVtbl, UnknownVtbl,
};
use crate::{diagnostics, project_files};

struct Item {
    label: &'static str,
    action: &'static str,
}

const ITEMS: [Item; 9] = [
    Item {
        label: "開啟資料目錄",
        action: "OpenData",
    },
    Item {
        label: "檢查詞庫更新",
        action: "CheckUpdates",
    },
    Item {
        label: "定期更新設定",
        action: "UpdateSettings",
    },
    Item {
        label: "匯出日誌…",
        action: "ExportLogs",
    },
    Item {
        label: "詳細日誌",
        action: "Diagnostics",
    },
    Item {
        label: "清空 Oxide IME 日誌…",
        action: "ClearLogs",
    },
    Item {
        label: "重新啟動輸入法",
        action: "Restart",
    },
    Item {
        label: "關於 Oxide IME",
        action: "About",
    },
    Item {
        label: "LoL 入場自動重啟",
        action: "WatchLoL",
    },
];

fn checked(item: &Item) -> bool {
    match item.action {
        "Diagnostics" => diagnostics::detailed(),
        "WatchLoL" => project_files::lol_restart_enabled(),
        _ => false,
    }
}

#[repr(C)]
struct MenuVtbl {
    base: UnknownVtbl,
    add_menu_item:
        unsafe extern "system" fn(Raw, u32, u32, Raw, Raw, *const u16, u32, *mut Raw) -> HResult,
}

#[repr(C)]
struct DocumentManagerVtbl {
    base: UnknownVtbl,
    before_top: [usize; 3],
    get_top: unsafe extern "system" fn(Raw, *mut Raw) -> HResult,
}

#[link(name = "user32")]
extern "system" {
    fn CreatePopupMenu() -> Raw;
    fn AppendMenuW(menu: Raw, flags: u32, command: usize, label: *const u16) -> i32;
    fn DestroyMenu(menu: Raw) -> i32;
    fn TrackPopupMenuEx(menu: Raw, flags: u32, x: i32, y: i32, owner: Raw, params: Raw) -> u32;
    fn GetActiveWindow() -> Raw;
    fn AllowSetForegroundWindow(process_id: u32) -> i32;
}

pub(super) unsafe fn initialize(menu: Raw) -> HResult {
    if menu.is_null() {
        return ffi::E_POINTER;
    }
    let add = ffi::vtable::<MenuVtbl>(menu).add_menu_item;
    for (index, item) in ITEMS.iter().enumerate() {
        let label = wide(item.label);
        let flags = u32::from(checked(item));
        let hr = add(
            menu,
            index as u32 + 1,
            flags,
            ptr::null_mut(),
            ptr::null_mut(),
            label.as_ptr(),
            label.len() as u32 - 1,
            ptr::null_mut(),
        );
        if hr < 0 {
            return hr;
        }
    }
    ffi::S_OK
}

unsafe fn focused_context_window(thread_manager: Raw) -> Result<Raw, HResult> {
    let mut document = ptr::null_mut();
    let hr =
        (ffi::vtable::<ThreadManagerVtbl>(thread_manager).get_focus)(thread_manager, &mut document);
    let document = ComPtr::from_out(hr, document)?;
    let mut context = ptr::null_mut();
    let hr = (ffi::vtable::<DocumentManagerVtbl>(document.as_raw()).get_top)(
        document.as_raw(),
        &mut context,
    );
    let context = ComPtr::from_out(hr, context)?;
    let mut view = ptr::null_mut();
    let hr = (ffi::vtable::<ContextFullVtbl>(context.as_raw()).get_active_view)(
        context.as_raw(),
        &mut view,
    );
    let view = ComPtr::from_out(hr, view)?;
    let mut window = ptr::null_mut();
    let hr = (ffi::vtable::<ContextViewVtbl>(view.as_raw()).get_window)(view.as_raw(), &mut window);
    if hr >= 0 && !window.is_null() {
        Ok(window)
    } else {
        Err(hr)
    }
}

pub(super) unsafe fn popup(point: i64, thread_manager: Raw) -> HResult {
    let owner = focused_context_window(thread_manager).unwrap_or_else(|_| {
        let focus = GetFocus();
        if focus.is_null() {
            GetActiveWindow()
        } else {
            focus
        }
    });
    if owner.is_null() {
        return ffi::E_FAIL;
    }
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return ffi::E_FAIL;
    }
    for (index, item) in ITEMS.iter().enumerate() {
        let flags = if checked(item) { 8 } else { 0 };
        if AppendMenuW(menu, flags, index + 1, wide(item.label).as_ptr()) == 0 {
            DestroyMenu(menu);
            return ffi::E_FAIL;
        }
    }
    const RETURN_COMMAND: u32 = 0x0100;
    const NO_NOTIFY: u32 = 0x0080;
    const BOTTOM_ALIGN: u32 = 0x0020;
    let command = TrackPopupMenuEx(
        menu,
        RETURN_COMMAND | NO_NOTIFY | BOTTOM_ALIGN,
        point as i32,
        (point >> 32) as i32,
        owner,
        ptr::null_mut(),
    );
    DestroyMenu(menu);
    if command == 0 {
        ffi::S_OK
    } else {
        select(command)
    }
}

pub(super) fn select(id: u32) -> HResult {
    let Some(item) = id
        .checked_sub(1)
        .and_then(|index| ITEMS.get(index as usize))
    else {
        return ffi::E_INVALIDARG;
    };
    let result = launch(item);
    if let Err(error) = result {
        diagnostics::event(
            diagnostics::Level::Warning,
            "language_bar",
            "maintenance_start",
            &[
                ("command", i64::from(id)),
                ("win32", i64::from(error.raw_os_error().unwrap_or(0))),
            ],
        );
        return ffi::E_FAIL;
    }
    ffi::S_OK
}

fn launch(item: &Item) -> std::io::Result<()> {
    let script = project_files::dll_root()
        .map_err(std::io::Error::other)?
        .join("scripts/maintenance.ps1");
    if !script.is_file() {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or(std::io::ErrorKind::NotFound)?;
    let sysnative = windows.join("Sysnative");
    let system = if cfg!(target_arch = "x86") && sysnative.is_dir() {
        sysnative
    } else {
        windows.join("System32")
    };
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let child = Command::new(system.join("WindowsPowerShell/v1.0/powershell.exe"))
        .args(["-NoProfile", "-STA", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(script)
        .args([
            "-Action",
            item.action,
            "-LoadedRelease",
            diagnostics::RELEASE.trim(),
            "-Architecture",
            if cfg!(target_arch = "x86") {
                "x86"
            } else {
                "x64"
            },
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    // 使用者剛從輸入法選單啟動維護工具，交予該程序前景啟用權限。
    unsafe {
        AllowSetForegroundWindow(child.id());
    }
    Ok(())
}
