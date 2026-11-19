//! 已安裝的 DLL、字庫服務及資料目錄共用的路徑規則。
use crate::win32::{registry, wide};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::SystemTime;

use crate::tsf::ffi::{self, Guid, HResult, Raw};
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
    root.join("bin").is_dir()
}

pub(crate) fn binaries(root: &Path) -> PathBuf {
    root.join(if installed(root) { "bin" } else { "outputs" })
}

pub(crate) fn maintenance(root: &Path) -> PathBuf {
    let release = crate::diagnostics::RELEASE.trim();
    binaries(root).join(format!("oxide_ime_maintenance_{release}.exe"))
}

const DATA_KEY: &str = r"Software\OxideIME";
const LOCAL_APP_DATA: Guid = Guid::new(
    0xf1b32785,
    0x6fba,
    0x4fcf,
    [0x9d, 0x55, 0x7b, 0x8e, 0x7f, 0x15, 0x70, 0x91],
);

#[link(name = "shell32")]
extern "system" {
    fn SHGetKnownFolderPath(
        folder: *const Guid,
        flags: u32,
        token: Raw,
        path: *mut *mut u16,
    ) -> HResult;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: Raw);
}

pub(crate) fn user_root() -> Result<PathBuf, String> {
    unsafe {
        let mut path = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(&LOCAL_APP_DATA, 0, std::ptr::null_mut(), &mut path);
        if hr < 0 || path.is_null() {
            return Err(format!("找不到使用者資料目錄（0x{:08X}）", hr as u32));
        }
        let len = (0..).take_while(|index| *path.add(*index) != 0).count();
        let directory = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(path, len)));
        CoTaskMemFree(path.cast());
        Ok(directory.join("RustIme"))
    }
}

pub(crate) fn user_data(root: &Path) -> Result<PathBuf, String> {
    if !installed(root) {
        return Ok(root.join("data"));
    }
    if let Some(directory) = configured_data_directory() {
        return Ok(directory);
    }
    Ok(user_root()?.join("data"))
}

fn configured_data_directory() -> Option<PathBuf> {
    let key = wide(DATA_KEY);
    let name = wide("DataDirectory");
    let mut path = vec![0u16; 32768];
    let mut size = (path.len() * 2) as u32;
    let result = unsafe {
        registry::RegGetValueW(
            registry::HKCU,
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

pub(crate) fn configure_user_data(directory: &Path) -> Result<(), String> {
    let (key, _) = unsafe { registry::Key::create(registry::HKCU, DATA_KEY, 0, 2) }
        .map_err(|rc| format!("無法開啟資料目錄設定（{rc}）"))?;
    key.set_string("DataDirectory", directory.as_os_str())
}

pub(crate) fn update_settings(root: &Path) -> Result<PathBuf, String> {
    if installed(root) {
        user_data(root)
    } else {
        Ok(root.join("work"))
    }
}

pub(crate) fn public_data_directory(root: &Path) -> Result<PathBuf, String> {
    if installed(root) {
        user_data(root)
    } else {
        Ok(root.join("work/public-updates"))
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
