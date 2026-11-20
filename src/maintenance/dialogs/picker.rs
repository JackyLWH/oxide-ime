//! Windows 檔案與資料夾對話框。回傳原生路徑，毋須經文字命令傳遞。
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::{
    Shell::{
        SHCreateItemFromParsingName, FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
        FOS_OVERWRITEPROMPT, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
    },
    WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, ShowWindow, SW_SHOWNORMAL, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_POPUP,
    },
};

use crate::tsf::ffi::{self, ComPtr, Guid, HResult, Raw, UnknownVtbl};
use crate::win32::{wide, wide_os};

const OPEN_DIALOG: Guid = Guid::new(
    0xdc1c5a9c,
    0xe88a,
    0x4dde,
    [0xa5, 0xa1, 0x60, 0xf8, 0x2a, 0x20, 0xae, 0xf7],
);
const SAVE_DIALOG: Guid = Guid::new(
    0xc0b4e2f3,
    0xba21,
    0x4773,
    [0x8d, 0xba, 0x33, 0x5e, 0xc9, 0x46, 0xeb, 0x8b],
);
const FILE_DIALOG: Guid = Guid::new(
    0x42f85136,
    0xdb7e,
    0x439c,
    [0x85, 0xf1, 0xe4, 0x07, 0x5d, 0x13, 0x5f, 0xc8],
);
const SHELL_ITEM: Guid = Guid::new(
    0x43826d1e,
    0xe718,
    0x42ee,
    [0xbc, 0x55, 0xa1, 0xe2, 0x61, 0xc3, 0x7b, 0xfe],
);

#[repr(C)]
struct Filter {
    name: *const u16,
    pattern: *const u16,
}

#[repr(C)]
struct FileDialogVtbl {
    base: UnknownVtbl,
    show: unsafe extern "system" fn(Raw, HWND) -> HResult,
    set_file_types: unsafe extern "system" fn(Raw, u32, *const Filter) -> HResult,
    _file_type_index_and_events: [usize; 4],
    set_options: unsafe extern "system" fn(Raw, u32) -> HResult,
    get_options: unsafe extern "system" fn(Raw, *mut u32) -> HResult,
    _set_default_folder: usize,
    set_folder: unsafe extern "system" fn(Raw, Raw) -> HResult,
    _get_folder_and_selection: [usize; 2],
    set_file_name: unsafe extern "system" fn(Raw, *const u16) -> HResult,
    _get_file_name: usize,
    set_title: unsafe extern "system" fn(Raw, *const u16) -> HResult,
    _set_labels: [usize; 2],
    get_result: unsafe extern "system" fn(Raw, *mut Raw) -> HResult,
    _add_place: usize,
    set_default_extension: unsafe extern "system" fn(Raw, *const u16) -> HResult,
}

#[repr(C)]
struct ShellItemVtbl {
    base: UnknownVtbl,
    _bind_to_handler_and_get_parent: [usize; 2],
    get_display_name: unsafe extern "system" fn(Raw, i32, *mut *mut u16) -> HResult,
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: Raw);
}

struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, String> {
        check(unsafe { ffi::CoInitializeEx(ptr::null_mut(), 2) })?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { ffi::CoUninitialize() };
    }
}

struct Owner(HWND);

impl Owner {
    fn create() -> Result<Self, String> {
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                wide("Static").as_ptr(),
                ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null(),
            )
        };
        if window.is_null() {
            return Err(format!(
                "無法開啟檔案選擇視窗（{}）",
                io::Error::last_os_error()
            ));
        }
        unsafe { ShowWindow(window, SW_SHOWNORMAL) };
        Ok(Self(window))
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

fn error(hr: HResult) -> String {
    format!("Windows 檔案選擇操作失敗（0x{:08X}）", hr as u32)
}

fn check(hr: HResult) -> Result<(), String> {
    if hr < 0 {
        Err(error(hr))
    } else {
        Ok(())
    }
}

enum Selection<'a> {
    Directory(&'a Path),
    Executable,
    Log { folder: &'a Path, filename: &'a str },
}

pub(super) fn directory(initial: &Path) -> Result<Option<PathBuf>, String> {
    choose(ptr::null_mut(), Selection::Directory(initial))
}

pub(super) fn executable(owner: HWND) -> Result<Option<PathBuf>, String> {
    choose(owner, Selection::Executable)
}

pub(super) fn save_log(folder: &Path, filename: &str) -> Result<Option<PathBuf>, String> {
    choose(ptr::null_mut(), Selection::Log { folder, filename })
}

fn choose(owner: HWND, selection: Selection<'_>) -> Result<Option<PathBuf>, String> {
    let _apartment = Apartment::enter()?;
    let generated_owner = owner.is_null().then(Owner::create).transpose()?;
    let owner = generated_owner.as_ref().map_or(owner, |window| window.0);

    let (class, flags, title, folder, filter) = match &selection {
        Selection::Directory(path) => (
            &OPEN_DIALOG,
            FOS_PICKFOLDERS | FOS_PATHMUSTEXIST,
            "選擇直接存放 Oxide IME 詞庫和設定的資料夾",
            Some(*path),
            None,
        ),
        Selection::Executable => (
            &OPEN_DIALOG,
            FOS_FILEMUSTEXIST | FOS_PATHMUSTEXIST,
            "選擇開啟後要重啟 Oxide IME 的程式",
            None,
            Some(("Windows 執行檔 (*.exe)", "*.exe")),
        ),
        Selection::Log { folder, .. } => (
            &SAVE_DIALOG,
            FOS_PATHMUSTEXIST | FOS_OVERWRITEPROMPT,
            "匯出 Oxide IME 日誌",
            Some(*folder),
            Some(("JSON Lines 日誌 (*.jsonl)", "*.jsonl")),
        ),
    };
    unsafe {
        let dialog = ffi::create_instance(class, &FILE_DIALOG).map_err(error)?;
        let this = dialog.as_raw();
        let api = ffi::vtable::<FileDialogVtbl>(this);
        let mut options = 0;
        check((api.get_options)(this, &mut options))?;
        check((api.set_options)(
            this,
            options | flags | FOS_FORCEFILESYSTEM | FOS_DONTADDTORECENT,
        ))?;
        check((api.set_title)(this, wide(title).as_ptr()))?;
        if let Some(path) = folder.filter(|path| path.is_dir()) {
            let mut item = ptr::null_mut();
            let path = wide_os(path.as_os_str());
            let hr = SHCreateItemFromParsingName(
                path.as_ptr(),
                ptr::null_mut(),
                (&SHELL_ITEM as *const Guid).cast(),
                &mut item,
            );
            let item = ComPtr::from_out(hr, item).map_err(error)?;
            check((api.set_folder)(this, item.as_raw()))?;
        }
        if let Some((name, pattern)) = filter {
            let name = wide(name);
            let pattern = wide(pattern);
            let filter = Filter {
                name: name.as_ptr(),
                pattern: pattern.as_ptr(),
            };
            check((api.set_file_types)(this, 1, &filter))?;
        }
        if let Selection::Log { filename, .. } = selection {
            check((api.set_default_extension)(this, wide("jsonl").as_ptr()))?;
            check((api.set_file_name)(this, wide(filename).as_ptr()))?;
        }
        let status = (api.show)(this, owner);
        if status as u32 == 0x8007_04c7 {
            // HRESULT_FROM_WIN32(ERROR_CANCELLED)
            return Ok(None);
        }
        check(status)?;
        let mut item = ptr::null_mut();
        let item = ComPtr::from_out((api.get_result)(this, &mut item), item).map_err(error)?;
        let mut value = ptr::null_mut();
        check((ffi::vtable::<ShellItemVtbl>(item.as_raw())
            .get_display_name)(
            item.as_raw(),
            SIGDN_FILESYSPATH,
            &mut value,
        ))?;
        if value.is_null() {
            return Err("檔案選擇器無法取得檔案系統路徑".into());
        }
        let length = (0..).take_while(|offset| *value.add(*offset) != 0).count();
        let path = OsString::from_wide(std::slice::from_raw_parts(value, length));
        CoTaskMemFree(value.cast());
        Ok(Some(PathBuf::from(path)))
    }
}
