//! 已安裝的 DLL、字庫服務及資料目錄共用的路徑規則。
use crate::win32::{
    registry::{RegGetValueW, HKCU},
    wide,
};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::SystemTime;

use crate::tsf::ffi::{self, HResult};
use crate::MODULE;

pub(crate) fn dll_path() -> Result<String, HResult> {
    let module = MODULE.load(Ordering::Relaxed);
    if module.is_null() {
        return Err(ffi::E_UNEXPECTED);
    }
    let mut path = vec![0u16; 32768];
    let len = unsafe { ffi::GetModuleFileNameW(module, path.as_mut_ptr(), path.len() as u32) };
    let len = len as usize;
    if len == 0 || len >= path.len() {
        return Err(ffi::E_FAIL);
    }
    String::from_utf16(&path[..len]).map_err(|_| ffi::E_FAIL)
}

fn root_from_binary(path: &Path) -> Result<PathBuf, String> {
    path.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "無法定位輸入法專案".into())
}

pub(crate) fn dll_root() -> Result<PathBuf, String> {
    let path = dll_path().map_err(|_| "無法取得 DLL 路徑".to_owned())?;
    root_from_binary(Path::new(&path))
}

pub(crate) fn executable_root() -> Result<PathBuf, String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    root_from_binary(&executable)
}

pub(crate) fn runtime_root() -> Option<&'static Path> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    ROOT.get_or_init(|| {
        if MODULE.load(Ordering::Relaxed).is_null() {
            executable_root().ok()
        } else {
            dll_root().ok()
        }
    })
    .as_deref()
}

pub(crate) fn installed(root: &Path) -> bool {
    root.join("data/update-policy.txt").is_file()
}

pub(crate) fn user_data(root: &Path) -> Result<PathBuf, String> {
    if !installed(root) {
        return Ok(root.join("data"));
    }
    if let Some(directory) = configured_data_directory() {
        return Ok(directory);
    }
    // 使用實際登入者的本機目錄，與 Program Files 的公用資料分開。
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|app_data| {
            let current = app_data.join("OxideIme/data");
            let legacy = app_data.join("RustIme/data");
            // 其他登入者可能尚未執行新版安裝程式的資料遷移。
            if !current.is_dir() && legacy.is_dir() {
                legacy
            } else {
                current
            }
        })
        .ok_or_else(|| "找不到使用者資料目錄".into())
}

fn configured_data_directory() -> Option<PathBuf> {
    let key = wide(r"Software\RustIme");
    let name = wide("DataDirectory");
    let mut path = vec![0u16; 32768];
    let mut size = (path.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            HKCU,
            key.as_ptr(),
            name.as_ptr(),
            2, // RRF_RT_REG_SZ
            std::ptr::null_mut(),
            path.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result != 0 {
        return None;
    }
    let directory = PathBuf::from(std::ffi::OsString::from_wide(
        path.split(|unit| *unit == 0).next()?,
    ));
    directory.is_absolute().then_some(directory)
}

pub(crate) fn update_settings(root: &Path) -> PathBuf {
    root.join(if installed(root) { "data" } else { "work" })
}

pub(crate) fn public_updates(root: &Path) -> PathBuf {
    if installed(root) {
        root.join(crate::public_data::DIRECTORY)
    } else {
        root.join("work").join(crate::public_data::DIRECTORY)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    pub size: u64,
    modified: SystemTime,
}

impl FileStamp {
    pub(crate) fn read(path: &Path) -> std::io::Result<Self> {
        let metadata = std::fs::metadata(path)?;
        Ok(Self {
            size: metadata.len(),
            modified: metadata.modified()?,
        })
    }
}
