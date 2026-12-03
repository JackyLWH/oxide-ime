//! 已安裝的 DLL、字庫服務及資料目錄共用的路徑規則。
use crate::win32::{registry, wide, wide_os};
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::OnceLock;
use std::time::SystemTime;
use std::{
    fs,
    io::{self, Read, Write},
};
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, GENERIC_READ};
use windows_sys::Win32::Storage::FileSystem::{
    FileIdInfo, FileRenameInfo, GetFileInformationByHandleEx, GetVolumeInformationByHandleW,
    MoveFileExW, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_READONLY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_INFO, FILE_RENAME_INFO,
    FILE_SHARE_DELETE, FILE_SHARE_READ, MOVEFILE_WRITE_THROUGH, SYNCHRONIZE,
};
use windows_sys::Win32::System::Threading::OpenMutexW;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_Fonts, FOLDERID_LocalAppData, FOLDERID_ProgramFilesX64,
    SHGetKnownFolderPath,
};

use crate::tsf::ffi::{self, HResult, Raw};
use crate::tsf::MODULE;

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

pub(crate) fn valid_release(release: &str) -> bool {
    let Some(version) = release.strip_prefix('v') else {
        return false;
    };
    let mut parts = version.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    !major.starts_with('0')
        && numeric(major)
        && numeric(minor)
        && parts.next().is_none_or(numeric)
        && parts.next().is_none()
}

pub(crate) fn binaries(root: &Path) -> PathBuf {
    root.join(if installed(root) { "bin" } else { "outputs" })
}

pub(crate) fn maintenance(root: &Path) -> PathBuf {
    let release = crate::diagnostics::RELEASE.trim();
    let bin = binaries(root);
    if installed(root) {
        // 應用程式仍可能載入上一版 DLL。維護操作一律使用已登錄的正式版。
        let key = unsafe {
            registry::Key::open(registry::HKLM, crate::tsf::registration::SERVER_KEY, 0x0101)
        };
        if let Ok(Some(server)) = key.and_then(|key| key.string(None)) {
            if let Some(active) = registered_release(Path::new(&server), &bin) {
                let executable = bin.join(format!("oxide_ime_maintenance_{active}.exe"));
                if executable.is_file() {
                    return executable;
                }
            }
        }
    }
    bin.join(format!("oxide_ime_maintenance_{release}.exe"))
}

fn registered_release<'a>(dll: &'a Path, bin: &Path) -> Option<&'a str> {
    if !dll
        .parent()?
        .as_os_str()
        .eq_ignore_ascii_case(bin.as_os_str())
    {
        return None;
    }
    let version = dll
        .file_name()?
        .to_str()?
        .strip_prefix("oxide_ime_")?
        .strip_suffix(".dll")?;
    valid_release(version).then_some(version)
}

pub(crate) const DATA_KEY: &str = r"Software\OxideIME";
#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: Raw);
}

pub(crate) fn user_root() -> Result<PathBuf, String> {
    user_root_for(std::ptr::null_mut())
}

pub(crate) fn user_root_for(token: Raw) -> Result<PathBuf, String> {
    known_folder(&FOLDERID_LocalAppData, token).map(|folder| folder.join("OxideIME"))
}

pub(crate) fn downloads_folder() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_Downloads, std::ptr::null_mut())
}

pub(crate) fn fonts_folder() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_Fonts, std::ptr::null_mut())
}

pub(crate) fn install_root() -> Result<PathBuf, String> {
    known_folder(&FOLDERID_ProgramFilesX64, std::ptr::null_mut())
        .map(|folder| folder.join("OxideIME"))
}

pub(crate) fn installation_in_progress() -> Result<bool, String> {
    // 安裝和解除安裝持有同一個跨工作階段的 Windows 物件。
    let name = wide(r"Global\OxideIme.Installing");
    let raw = unsafe { OpenMutexW(SYNCHRONIZE, 0, name.as_ptr()) };
    if !raw.is_null() {
        let _handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_FILE_NOT_FOUND) => Ok(false),
        // 以其他管理員帳戶安裝時，標準使用者可能無權開啟這個物件。
        Some(ERROR_ACCESS_DENIED) => Ok(true),
        _ => Err(format!("無法確認安裝狀態（{error}）")),
    }
}

fn known_folder(folder: &GUID, token: Raw) -> Result<PathBuf, String> {
    unsafe {
        let mut path = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(folder, 0, token, &mut path);
        if hr < 0 || path.is_null() {
            CoTaskMemFree(path.cast());
            return Err(format!("找不到 Windows 資料夾（0x{:08X}）", hr as u32));
        }
        let len = (0..).take_while(|index| *path.add(*index) != 0).count();
        let directory = PathBuf::from(OsString::from_wide(std::slice::from_raw_parts(path, len)));
        CoTaskMemFree(path.cast());
        Ok(directory)
    }
}

pub(crate) fn user_data(root: &Path) -> Result<PathBuf, String> {
    if !installed(root) {
        return Ok(root.join("data"));
    }
    if let Some(directory) = configured_data_directory() {
        return Ok(directory);
    }
    user_root()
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
    key.set_string(Some("DataDirectory"), directory.as_os_str())
        .map_err(|rc| format!("無法寫入登錄設定（{rc}）"))
}

pub(crate) fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    // 拒絕正在覆寫的檔案，仍允許編輯器以重新命名方式原子儲存。
    let file = fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
        .open(path)?;
    read_bounded_file(&file, limit)
}

pub(crate) fn read_bounded_file(file: &fs::File, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "檔案大小超出上限",
        ));
    }
    Ok(bytes)
}

pub(crate) fn read_text_bounded(path: &Path, limit: u64) -> io::Result<String> {
    String::from_utf8(read_bounded(path, limit)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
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

/// 從同一個目錄發佈檔案，避免讀取者看見未寫完的內容。
pub(crate) fn write_staged<T>(
    destination: &Path,
    contents: &[u8],
    publish: impl FnOnce(&Path, &Path) -> io::Result<T>,
) -> io::Result<T> {
    static NEXT_STAGE: AtomicU32 = AtomicU32::new(0);
    let (stage, mut file) = loop {
        let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
        let path =
            destination.with_file_name(format!(".oxide-{}-{sequence}.tmp", std::process::id()));
        match fs::File::create_new(&path) {
            Ok(file) => break (path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let written = file.write_all(contents).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| publish(&stage, destination));
    if result.is_err() {
        let _ = fs::remove_file(stage);
    }
    result
}

pub(crate) fn replace_file(destination: &Path, contents: &[u8]) -> io::Result<()> {
    write_staged(destination, contents, |stage, destination| {
        fs::rename(stage, destination)
    })
}

pub(crate) fn publish_new(stage: &Path, destination: &Path) -> io::Result<()> {
    let source = wide_os(stage.as_os_str());
    let target = wide_os(destination.as_os_str());
    if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

// 以同一個句柄核對和移動檔案。核對時拒絕他人寫入、刪除或重新命名。
pub(crate) fn open_for_move(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "非一般檔案"));
    }
    if metadata.file_attributes() & FILE_ATTRIBUTE_READONLY != 0 {
        return Err(io::Error::from(io::ErrorKind::PermissionDenied));
    }
    Ok(file)
}

pub(crate) fn move_open_file(file: &fs::File, destination: &Path) -> io::Result<()> {
    use std::mem::{offset_of, size_of};

    let destination = std::path::absolute(destination)?;
    let name = wide_os(destination.as_os_str());
    let name_offset = offset_of!(FILE_RENAME_INFO, FileName);
    let size = size_of::<FILE_RENAME_INFO>() + name.len() * size_of::<u16>();
    let mut info = vec![0usize; size.div_ceil(size_of::<usize>())];
    let buffer = info.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    // 緩衝區使用 FILE_RENAME_INFO 所需對齊，並含完整寬字元名稱。
    // 全零旗標表示目的地若已有檔案就拒絕移動。
    let renamed = unsafe {
        (*buffer).FileNameLength = ((name.len() - 1) * size_of::<u16>()) as u32;
        let target = buffer.cast::<u8>().add(name_offset).cast::<u16>();
        std::ptr::copy_nonoverlapping(name.as_ptr(), target, name.len());
        SetFileInformationByHandle(
            file.as_raw_handle().cast(),
            FileRenameInfo,
            buffer.cast(),
            size as u32,
        )
    };
    if renamed != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn file_identity(file: &fs::File) -> io::Result<(u64, [u8; 16])> {
    let mut info = FILE_ID_INFO::default();
    let found = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    if found != 0 {
        Ok((info.VolumeSerialNumber, info.FileId.Identifier))
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn rename_stable_identity(file: &fs::File) -> Option<(u64, [u8; 16])> {
    let mut name = [0u16; 32];
    let found = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle().cast(),
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            name.as_mut_ptr(),
            name.len() as u32,
        )
    };
    let name = String::from_utf16_lossy(name.split(|unit| *unit == 0).next()?);
    if found != 0 && matches!(name.as_str(), "NTFS" | "ReFS") {
        file_identity(file).ok()
    } else {
        // FAT 的檔案識別碼可能隨改名而改變，這類磁碟以內容校驗。
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registered_release_only_selects_the_protected_runtime() {
        let bin = Path::new(r"C:\Program Files\OxideIME\bin");
        assert_eq!(
            registered_release(&bin.join("oxide_ime_v1.1.dll"), bin),
            Some("v1.1")
        );
        assert_eq!(
            registered_release(&bin.join("oxide_ime_v1.1_x86.dll"), bin),
            None
        );
        assert_eq!(
            registered_release(Path::new(r"C:\Temp\oxide_ime_v1.1.dll"), bin),
            None
        );
    }

    #[test]
    fn staged_writes_do_not_share_temp_files_or_leave_failed_payloads() {
        let root = crate::tests::fixture_dir("staged-write");
        let destination = root.join("existing");
        fs::write(&destination, b"original").unwrap();
        assert!(write_staged(&destination, b"other", |stage, _| {
            assert_eq!(fs::read(stage).unwrap(), b"other");
            Err::<(), _>(io::Error::from(io::ErrorKind::PermissionDenied))
        })
        .is_err());
        assert_eq!(fs::read(&destination).unwrap(), b"original");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let ready = std::sync::Barrier::new(4);
        std::thread::scope(|scope| {
            for id in 0..4u8 {
                let name = root.join(id.to_string());
                let ready = &ready;
                scope.spawn(move || {
                    ready.wait();
                    replace_file(&name, &[id]).unwrap();
                    assert_eq!(fs::read(name).unwrap(), [id]);
                });
            }
        });
        assert_eq!(fs::read_dir(&root).unwrap().count(), 5);
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn new_output_publication_never_overwrites_existing_contents() {
        let root = crate::tests::fixture_dir("staged-new-output");
        let output = root.join("output");
        fs::write(&output, b"existing").unwrap();
        assert!(write_staged(&output, b"new", publish_new).is_err());
        assert_eq!(fs::read(&output).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);

        let other = root.join("new");
        write_staged(&other, b"ready", publish_new).unwrap();
        assert_eq!(fs::read(other).unwrap(), b"ready");
        crate::tests::remove_fixture(&root);
    }
}
