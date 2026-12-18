//! 保存及驗證 Oxide IME 代裝的系統字體。
use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::{mem, ptr};

use windows_sys::Win32::Foundation::ERROR_UNSUPPORTED_TYPE;
use windows_sys::Win32::Graphics::Gdi::{AddFontResourceW, RemoveFontResourceW};
use windows_sys::Win32::Storage::FileSystem::{
    FileBasicInfo, FileDispositionInfo, GetFileInformationByHandleEx, SetFileInformationByHandle,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_BASIC_INFO, FILE_DISPOSITION_INFO,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
};
use windows_sys::Win32::System::Registry::{KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SendNotifyMessageW, HWND_BROADCAST, WM_FONTCHANGE,
};

use super::{setup, uninstall::Errors};
use crate::win32::registry::{Key, HKLM};
use crate::win32::wide_os;
use crate::{project_files, update};

const REGISTRY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Fonts";
const RECEIPTS: &str = r"SOFTWARE\OxideIME\InstalledFonts";
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

type Identity = (u64, [u8; 16]);

#[derive(Clone, Copy)]
struct Font {
    file: &'static str,
    value: &'static str,
}

const FONTS: [Font; 4] = [
    Font {
        file: "texgyretermes-regular.otf",
        value: "TeXGyreTermes-Regular (OpenType)",
    },
    Font {
        file: "TW-Kai.ttf",
        value: "全字庫正楷體 (TrueType)",
    },
    Font {
        file: "Noto-COLRv1.ttf",
        value: "Noto Color Emoji (TrueType)",
    },
    Font {
        file: "NotoColorEmoji_WindowsCompatible.ttf",
        value: "Noto Color Emoji (TrueType)",
    },
];

fn registry_error(code: i32) -> String {
    format!("無法存取字體登錄（{}）", io::Error::from_raw_os_error(code))
}

fn system_folder() -> Result<PathBuf, String> {
    let folder = project_files::fonts_folder()?;
    if !setup::plain(&folder, true)? {
        return Err("找不到 Windows 字體目錄。".into());
    }
    Ok(folder)
}

fn font_registry() -> Result<Key, String> {
    Key::open(
        HKLM,
        REGISTRY,
        KEY_WOW64_64KEY | KEY_QUERY_VALUE | KEY_SET_VALUE,
    )
    .map_err(registry_error)
}

fn identity(file: &File) -> io::Result<Identity> {
    project_files::rename_stable_identity(file)
        .ok_or_else(|| io::Error::other("無法確認字體的檔案身分"))
}

fn open_font(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "非一般字體檔案"));
    }
    Ok(file)
}

fn fingerprint(
    file: &File,
    binding: &OsStr,
    expected_hash: Option<&str>,
) -> Result<String, String> {
    let (volume, id) = identity(file).map_err(|error| error.to_string())?;
    let mut basic = FILE_BASIC_INFO::default();
    // SAFETY: 檔案借用期間保持開啟，結構大小同查詢類別相符。
    let result = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileBasicInfo,
            ptr::from_mut(&mut basic).cast(),
            mem::size_of_val(&basic) as u32,
        )
    };
    if result == 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    if basic.FileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
        return Err("字體路徑並非一般檔案。".into());
    }
    let contents = project_files::read_bounded_file(file, MAX_FONT_BYTES)
        .map_err(|error| error.to_string())?;
    let digest = update::digest(&contents)?;
    if expected_hash.is_some_and(|expected| !digest.eq_ignore_ascii_case(expected)) {
        return Err("字體檔案內容在安裝期間已改變。".into());
    }
    let binding = binding.to_str().ok_or("無法辨認字體的登錄檔名")?;
    Ok(format!(
        "1:{volume:x}:{:032x}:{}:{}:{digest}:{binding}",
        u128::from_le_bytes(id),
        basic.CreationTime,
        basic.ChangeTime
    ))
}

fn set_delete(file: &File, delete: bool) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: delete };
    // SAFETY: 處置資訊按 SDK 結構傳入，檔案保持開啟至設定完成。
    let result = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            ptr::from_ref(&info).cast(),
            mem::size_of_val(&info) as u32,
        )
    };
    if result != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

fn notify_font_change() {
    // SAFETY: 字型變更廣播只帶整數，非同步訊息冇借用堆疊資料。
    unsafe { SendNotifyMessageW(HWND_BROADCAST, WM_FONTCHANGE, 0, 0) };
}

fn publish_font(destination: &Path, bytes: &[u8]) -> io::Result<Identity> {
    project_files::write_staged(destination, bytes, |stage, destination| {
        let file = project_files::open_for_move(stage)?;
        let created = identity(&file)?;
        project_files::move_open_file(&file, destination)?;
        Ok(created)
    })
}

pub(super) fn install(source: &Path, expected_hash: &str) -> Result<(), String> {
    let font = FONTS
        .into_iter()
        .find(|font| source.file_name() == Some(OsStr::new(font.file)))
        .ok_or("無效的選用字體檔名")?;
    let folder = system_folder()?;
    let registry = font_registry()?;
    let (receipts, _) =
        Key::create(HKLM, RECEIPTS, 0, KEY_WOW64_64KEY | KEY_SET_VALUE).map_err(registry_error)?;
    install_file(font, source, expected_hash, &folder, &registry, &receipts)
}

fn install_file(
    font: Font,
    source: &Path,
    expected_hash: &str,
    folder: &Path,
    registry: &Key,
    receipts: &Key,
) -> Result<(), String> {
    let binding = OsStr::new(font.file);
    let destination = folder.join(binding);
    if registry
        .string(Some(font.value))
        .map_err(registry_error)?
        .is_some()
        || destination.exists()
    {
        println!("已略過現有字體：{}", font.file);
        return Ok(());
    }
    if !setup::plain(source, false)? {
        return Err("找不到已下載的字體檔案。".into());
    }
    let bytes =
        project_files::read_bounded(source, MAX_FONT_BYTES).map_err(|error| error.to_string())?;
    if !update::digest(&bytes)?.eq_ignore_ascii_case(expected_hash) {
        return Err("下載的字體未能通過 SHA-256 核對。".into());
    }
    let created = match publish_font(&destination, &bytes) {
        Ok(created) => created,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            println!("已略過現有字體：{}", font.file);
            return Ok(());
        }
        Err(error) => return Err(error.to_string()),
    };
    let installed = (|| {
        let file = open_font(&destination).map_err(|error| error.to_string())?;
        if identity(&file).map_err(|error| error.to_string())? != created {
            return Err("字體檔案在安裝期間已更改。".into());
        }
        let proof = fingerprint(&file, binding, Some(expected_hash))?;
        if registry
            .string(Some(font.value))
            .map_err(registry_error)?
            .is_some()
        {
            return Err("字體登錄在安裝期間已更改。".into());
        }
        let path = wide_os(destination.as_os_str());
        // SAFETY: 字型檔名以 NUL 結尾，完整路徑有效至加入完成。
        if unsafe { AddFontResourceW(path.as_ptr()) } == 0 {
            return Err("Windows 未能載入字體。".into());
        }
        if let Err(code) = registry.set_string(Some(font.value), binding) {
            // SAFETY: 回滾使用同一份仍有效嘅字型檔名。
            unsafe { RemoveFontResourceW(path.as_ptr()) };
            return Err(registry_error(code));
        }
        if let Err(code) = receipts.set_string(Some(font.file), proof) {
            eprintln!("字體已安裝，未能保存清理紀錄。{}", registry_error(code));
        }
        notify_font_change();
        println!("已安裝字體：{}", font.file);
        Ok(())
    })();
    if installed.is_err() && matches!(registry.string(Some(font.value)), Ok(None)) {
        // 只回收這次發佈的檔案，保留同一時間由其他程式放入的檔案。
        if let Ok(file) = project_files::open_for_move(&destination) {
            if identity(&file).is_ok_and(|current| current == created)
                && fingerprint(&file, binding, Some(expected_hash)).is_ok()
            {
                let _ = set_delete(&file, true);
            }
        }
    }
    installed
}

pub(super) fn remove_owned() -> Result<(), String> {
    let Some(receipts) = Key::open_optional(HKLM, RECEIPTS, KEY_WOW64_64KEY | KEY_QUERY_VALUE)
        .map_err(registry_error)?
    else {
        return Ok(());
    };
    let folder = system_folder()?;
    let registry = font_registry()?;
    let mut errors = Errors::default();
    for font in FONTS {
        match remove_matching(font, &folder, &registry, &receipts) {
            Ok(true) => println!("已移除字體：{}", font.file),
            Ok(false) => {}
            Err(error) => errors.record(Err(format!("未能移除字體 {}。{error}", font.file))),
        }
    }
    errors.finish()
}

fn remove_matching(
    font: Font,
    folder: &Path,
    registry: &Key,
    receipts: &Key,
) -> Result<bool, String> {
    let Some(proof) = receipts.string(Some(font.file)).map_err(registry_error)? else {
        return Ok(false);
    };
    let binding = OsStr::new(font.file);
    if registry
        .string(Some(font.value))
        .map_err(registry_error)?
        .as_deref()
        != Some(binding)
    {
        return Ok(false);
    }
    let destination = folder.join(binding);
    let file = match open_font(&destination) {
        Ok(file) => file,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::InvalidData
            ) =>
        {
            return Ok(false);
        }
        Err(error) => return Err(error.to_string()),
    };
    if proof != OsStr::new(&fingerprint(&file, binding, None)?) {
        return Ok(false);
    }

    // 另一個字體登錄若共用此檔案，保留它所依賴的檔案。
    for name in registry.value_names().map_err(registry_error)? {
        if name.eq_ignore_ascii_case(font.value) {
            continue;
        }
        match registry.string(Some(&name)) {
            Ok(Some(value))
                if value.eq_ignore_ascii_case(binding)
                    || value.eq_ignore_ascii_case(destination.as_os_str()) =>
            {
                return Ok(false);
            }
            Ok(_) => {}
            Err(code) if code as u32 == ERROR_UNSUPPORTED_TYPE => {}
            Err(code) => return Err(registry_error(code)),
        }
    }
    if registry
        .string(Some(font.value))
        .map_err(registry_error)?
        .as_deref()
        != Some(binding)
    {
        return Ok(false);
    }
    let path = wide_os(destination.as_os_str());
    // GDI 在卸載字體時會重新開啟檔案，因此先持有只讀控制代碼。
    // SAFETY: 字型路徑緩衝區有效至同步移除返回。
    let unloaded = unsafe { RemoveFontResourceW(path.as_ptr()) } != 0;
    drop(file);

    let removed = (|| {
        let file = match project_files::open_for_move(&destination) {
            Ok(file) => file,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::InvalidData
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error.to_string()),
        };
        if proof != OsStr::new(&fingerprint(&file, binding, None)?)
            || registry
                .string(Some(font.value))
                .map_err(registry_error)?
                .as_deref()
                != Some(binding)
        {
            return Ok(false);
        }
        set_delete(&file, true).map_err(|error| error.to_string())?;
        if let Err(code) = registry.remove_value(font.value) {
            set_delete(&file, false).map_err(|error| error.to_string())?;
            return Err(registry_error(code));
        }
        Ok(true)
    })();
    if unloaded && !matches!(removed, Ok(true)) {
        if let Ok(file) = open_font(&destination) {
            let same_file = fingerprint(&file, binding, None)
                .is_ok_and(|current| proof == OsStr::new(&current));
            let still_registered = registry
                .string(Some(font.value))
                .is_ok_and(|value| value.as_deref() == Some(binding));
            if same_file && still_registered {
                // SAFETY: 恢復登記使用存活嘅 NUL 結尾字型路徑。
                unsafe { AddFontResourceW(path.as_ptr()) };
            }
        }
    }
    if matches!(removed, Ok(true)) || unloaded {
        notify_font_change();
    }
    removed
}

#[cfg(test)]
mod tests;
