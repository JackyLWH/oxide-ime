//! 已安裝的 DLL、字庫服務及資料目錄共用的路徑規則。
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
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
