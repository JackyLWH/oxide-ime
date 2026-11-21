//! 正式安裝的共用重建來源。系統管理員發布，使用者登入時複製到個人資料目錄。
use std::ffi::{c_void, OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::{LocalFree, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows_sys::Win32::Security::{
    Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT,
    },
    EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
};
use windows_sys::Win32::System::Com::CoCreateGuid;

use crate::public_data::{BUILD_TEMPLATES, MAX_BYTES};
use crate::win32::{
    registry::{Key, HKLM},
    wide, wide_os,
};
use crate::{project_files, update};

const SOURCE_KEY: &str = r"SOFTWARE\OxideIME";
const SOURCE_NAME: &str = "BuildSources";
const PREFIX: &str = "OxideIME-Sources-";
const ACL_TEXT: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;AU)";
const QUERY_64: u32 = 0x0101;
const SET_64: u32 = 0x0102;

struct LocalMemory(*mut c_void);

impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn io_error(path: &Path, error: io::Error) -> String {
    format!("{}：{error}", path.display())
}

fn plain(path: &Path, directory: bool) -> Result<bool, String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(path, error)),
        Ok(metadata)
            if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && (if directory {
                    metadata.is_dir()
                } else {
                    metadata.is_file()
                }) =>
        {
            Ok(true)
        }
        Ok(_) => Err(format!(
            "重建來源路徑含有重新解析點或類型不符。{}",
            path.display()
        )),
    }
}

fn check_ancestors(path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("重建來源需要完整的目錄路徑".into());
    }
    for directory in path.ancestors() {
        if !plain(directory, true)? {
            return Err(format!("找不到重建來源目錄 {}", directory.display()));
        }
    }
    Ok(())
}

fn directory_name() -> Result<String, String> {
    let mut id = GUID::default();
    let hr = unsafe { CoCreateGuid(&mut id) };
    if hr < 0 {
        return Err(format!(
            "無法建立共用重建來源目錄名稱（0x{:08X}）",
            hr as u32
        ));
    }
    let suffix = u64::from_be_bytes(id.data4);
    Ok(format!(
        "{PREFIX}{:08x}{:04x}{:04x}{suffix:016x}",
        id.data1, id.data2, id.data3
    ))
}

fn source_folder(base: &Path, name: &OsStr) -> Result<PathBuf, String> {
    let valid = name
        .to_str()
        .and_then(|name| name.strip_prefix(PREFIX))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    if !valid {
        return Err("共用重建來源的登錄路徑無效".into());
    }
    Ok(base.join(name))
}

fn security() -> Result<LocalMemory, String> {
    let mut descriptor = LocalMemory(ptr::null_mut());
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(ACL_TEXT).as_ptr(),
            1,
            &mut descriptor.0,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error().to_string());
    }
    Ok(descriptor)
}

fn create_protected(path: &Path) -> Result<(), String> {
    let descriptor = security()?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: 0,
    };
    if unsafe { CreateDirectoryW(wide_os(path.as_os_str()).as_ptr(), &attributes) } == 0 {
        return Err(io_error(path, io::Error::last_os_error()));
    }
    Ok(())
}

fn open_protected(path: &Path, deleting: bool) -> Result<File, String> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL | if deleting { DELETE } else { 0 })
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .map_err(|error| io_error(path, error))?;
    let metadata = file.metadata().map_err(|error| io_error(path, error))?;
    if !metadata.is_dir() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(format!("無效的共用重建來源目錄 {}", path.display()));
    }

    let mut descriptor = LocalMemory(ptr::null_mut());
    let mut owner = ptr::null_mut();
    let mut acl = ptr::null_mut();
    let rc = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor.0,
        )
    };
    if rc != 0 {
        return Err(io_error(path, io::Error::from_raw_os_error(rc as i32)));
    }
    let expected = security()?;
    let (mut expected_owner, mut expected_acl) = (ptr::null_mut(), ptr::null_mut());
    let (mut present, mut defaulted, mut revision, mut control) = (0, 0, 0, 0);
    let protected = unsafe {
        GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) != 0
            && control & SE_DACL_PROTECTED != 0
            && GetSecurityDescriptorOwner(expected.0, &mut expected_owner, ptr::null_mut()) != 0
            && !owner.is_null()
            && EqualSid(owner, expected_owner) != 0
            && GetSecurityDescriptorDacl(
                expected.0,
                &mut present,
                &mut expected_acl,
                &mut defaulted,
            ) != 0
            && same_aces(acl, expected_acl)
    };
    if !protected {
        return Err(format!(
            "共用重建來源目錄的擁有者或權限不符。{}",
            path.display()
        ));
    }
    Ok(file)
}

unsafe fn same_aces(left: *const ACL, right: *const ACL) -> bool {
    if left.is_null() || right.is_null() || (*left).AceCount != (*right).AceCount {
        return false;
    }
    (0..u32::from((*left).AceCount)).all(|index| {
        let (mut a, mut b) = (ptr::null_mut(), ptr::null_mut());
        if GetAce(left, index, &mut a) == 0 || GetAce(right, index, &mut b) == 0 {
            return false;
        }
        let length = (*a.cast::<ACE_HEADER>()).AceSize;
        length == (*b.cast::<ACE_HEADER>()).AceSize
            && std::slice::from_raw_parts(a.cast::<u8>(), length as usize)
                == std::slice::from_raw_parts(b.cast::<u8>(), length as usize)
    })
}

fn current(key: &Key) -> Result<Option<OsString>, String> {
    key.string(Some(SOURCE_NAME))
        .map_err(|code| format!("無法讀取重建來源登錄（{code}）"))
}

fn set_current(key: &Key, name: Option<&OsStr>) -> Result<(), String> {
    let result = match name {
        Some(name) => key.set_string(Some(SOURCE_NAME), name),
        None => key.remove_value(SOURCE_NAME),
    };
    result.map_err(|code| format!("無法寫入重建來源登錄（{code}）"))
}

fn source_key(access: u32) -> Result<Option<Key>, String> {
    match unsafe { Key::open(HKLM, SOURCE_KEY, access) } {
        Ok(key) => Ok(Some(key)),
        Err(code) if [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND].contains(&(code as u32)) => {
            Ok(None)
        }
        Err(code) => Err(format!("無法開啟重建來源登錄（{code}）")),
    }
}

pub(super) struct Sources {
    pub(super) path: PathBuf,
    _guard: File,
}

pub(super) fn templates() -> Result<Option<Sources>, String> {
    let Some(key) = source_key(QUERY_64)? else {
        return Ok(None);
    };
    let Some(name) = current(&key)? else {
        return Ok(None);
    };
    let base = project_files::program_data()?;
    check_ancestors(&base)?;
    let path = source_folder(&base, &name)?;
    let guard = open_protected(&path, false)?;
    Ok(Some(Sources {
        path,
        _guard: guard,
    }))
}

fn read_templates(source: &Path, hashes: &str) -> Result<Vec<(&'static str, Vec<u8>)>, String> {
    check_ancestors(&source.join("build/s2t-rules"))?;
    let hashes: Vec<_> = hashes.split(',').collect();
    if hashes.len() != BUILD_TEMPLATES.len() {
        return Err("重建來源雜湊數量不符".into());
    }
    BUILD_TEMPLATES
        .into_iter()
        .zip(hashes)
        .map(|(name, expected)| {
            let path = source.join(name);
            if !plain(&path, false)? {
                return Err(format!("找不到重建來源 {name}"));
            }
            let bytes = project_files::read_bounded(&path, MAX_BYTES)
                .map_err(|error| io_error(&path, error))?;
            if !update::digest(&bytes)?.eq_ignore_ascii_case(expected) {
                return Err(format!("重建來源 {name} 的 SHA-256 不符"));
            }
            Ok((name, bytes))
        })
        .collect()
}

fn write_templates(path: &Path, sources: &[(&str, Vec<u8>)]) -> Result<(), String> {
    let build = path.join("build");
    for directory in [&build, &build.join("s2t-rules")] {
        fs::create_dir(directory).map_err(|error| io_error(directory, error))?;
    }
    for (name, bytes) in sources {
        let file = path.join(name);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
            .map_err(|error| io_error(&file, error))?;
    }
    Ok(())
}

fn remove_templates(path: &Path) -> Result<(), String> {
    if !plain(path, true)? {
        return Ok(());
    }
    let guard = open_protected(path, true)?;
    let build = path.join("build");
    let rules = build.join("s2t-rules");
    if plain(&build, true)? {
        let has_rules = plain(&rules, true)?;
        for name in BUILD_TEMPLATES {
            let file = path.join(name);
            if plain(&file, false)? {
                fs::remove_file(&file).map_err(|error| io_error(&file, error))?;
            }
        }
        if has_rules {
            fs::remove_dir(&rules).map_err(|error| io_error(&rules, error))?;
        }
        fs::remove_dir(&build).map_err(|error| io_error(&build, error))?;
    }
    drop(guard);
    fs::remove_dir(path).map_err(|error| io_error(path, error))
}

pub(super) fn with_templates(
    source: &Path,
    hashes: &str,
    register: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let sources = read_templates(source, hashes)?;
    let base = project_files::program_data()?;
    check_ancestors(&base)?;
    let (key, _) = unsafe { Key::create(HKLM, SOURCE_KEY, 0, QUERY_64 | SET_64) }
        .map_err(|code| format!("無法建立重建來源登錄（{code}）"))?;
    let previous = current(&key)?;
    let previous_path = previous
        .as_deref()
        .map(|name| source_folder(&base, name))
        .transpose()?;
    if previous_path.as_ref().is_some_and(|path| {
        open_protected(path, false).is_ok_and(|_guard| read_templates(path, hashes).is_ok())
    }) {
        return register();
    }
    let name = directory_name()?;
    let path = source_folder(&base, OsStr::new(&name))?;
    create_protected(&path)?;
    let result = (|| {
        let _guard = open_protected(&path, false)?;
        write_templates(&path, &sources)?;
        set_current(&key, Some(OsStr::new(&name)))?;
        Ok(())
    })();
    if let Err(error) = result {
        return Err(cleanup_failed_stage(&path, error));
    }
    if let Err(error) = register() {
        if let Err(restore) = set_current(&key, previous.as_deref()) {
            return Err(format!("{error} 無法還原重建來源登錄。{restore}"));
        }
        return Err(cleanup_failed_stage(&path, error));
    }
    if let Some(previous) = previous_path {
        if let Err(error) = remove_templates(&previous) {
            eprintln!("無法清理先前的共用重建來源。{error}");
        }
    }
    Ok(())
}

fn cleanup_failed_stage(path: &Path, error: String) -> String {
    match remove_templates(path) {
        Ok(()) => error,
        Err(cleanup) => format!("{error} 無法清理重建來源暫存。{cleanup}"),
    }
}

pub(super) fn unregister_templates() -> Result<(), String> {
    let Some(key) = source_key(QUERY_64 | SET_64)? else {
        return Ok(());
    };
    let Some(name) = current(&key)? else {
        return Ok(());
    };
    let base = project_files::program_data()?;
    check_ancestors(&base)?;
    remove_templates(&source_folder(&base, &name)?)?;
    set_current(&key, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_all_four_build_sources_before_creating_account_copies() {
        let root = crate::tests::fixture_dir("shared-setup-source");
        let templates = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/templates");
        let hashes = BUILD_TEMPLATES
            .iter()
            .map(|name| update::digest(&fs::read(templates.join(name)).unwrap()).unwrap())
            .collect::<Vec<_>>()
            .join(",");
        let contents = read_templates(&templates, &hashes).unwrap();
        write_templates(&root, &contents).unwrap();
        assert_eq!(read_templates(&root, &hashes).unwrap(), contents);
        let data = root.join("account/data");
        let docs = root.join("account/docs");
        super::super::data::initialise(&data, &docs, Some(&root), "opencc").unwrap();
        for (name, expected) in contents {
            assert_eq!(
                fs::read(data.join("dictionaries").join(name)).unwrap(),
                expected
            );
        }
        fs::write(root.join(BUILD_TEMPLATES[3]), b"altered").unwrap();
        assert!(read_templates(&root, &hashes)
            .unwrap_err()
            .contains("SHA-256"));
        crate::tests::remove_fixture(&root);
    }

    #[test]
    fn setup_source_registry_names_cannot_escape_program_data() {
        let base = Path::new(r"C:\ProgramData");
        let name = directory_name().unwrap();
        assert_eq!(
            source_folder(base, OsStr::new(&name)).unwrap(),
            base.join(name)
        );
        for name in [
            r"..\elsewhere",
            r"C:\unrelated",
            r"OxideIME-Sources-..\elsewhere",
        ] {
            assert!(source_folder(base, OsStr::new(name)).is_err());
        }
    }
}
