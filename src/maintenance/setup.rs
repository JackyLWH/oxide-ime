//! 安裝程式在 Program Files 發布受保護的完整字庫範本。
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::ptr;

use windows_sys::Win32::Security::{
    Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo, SE_FILE_OBJECT,
    },
    EqualSid, GetAce, GetSecurityDescriptorControl, GetSecurityDescriptorDacl,
    GetSecurityDescriptorOwner, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
    OWNER_SECURITY_INFORMATION, SECURITY_ATTRIBUTES, SE_DACL_PROTECTED,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateDirectoryW, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ, FILE_SHARE_WRITE, READ_CONTROL,
};

use crate::public_data::{template_names, MAX_BYTES};
use crate::win32::{wide, wide_os, LocalMemory};
use crate::{project_files, update};

const ACL_TEXT: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;AU)";
const MANIFEST: &str = ".oxide-package.json";
const STAGE: &str = "bin/.oxide-templates-stage";
const BACKUP: &str = "bin/.oxide-templates-backup";
const ASSETS: &str = ".setup-assets";

fn io_error(path: &Path, error: io::Error) -> String {
    format!("{}：{error}", path.display())
}

pub(super) fn plain(path: &Path, directory: bool) -> Result<bool, String> {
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

fn security() -> Result<LocalMemory, String> {
    let mut descriptor = LocalMemory(ptr::null_mut());
    // SAFETY: 描述字串有效至轉換完畢，Windows 配置由 LocalMemory 管理。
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
    // SAFETY: 目錄路徑及 SECURITY_ATTRIBUTES 引用嘅安全描述均存活至建立返回。
    if unsafe { CreateDirectoryW(wide_os(path.as_os_str()).as_ptr(), &attributes) } == 0 {
        return Err(io_error(path, io::Error::last_os_error()));
    }
    Ok(())
}

fn open_protected(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .access_mode(READ_CONTROL)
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
    // SAFETY: 目錄控制代碼仍然有效，查得嘅 ACL 依附於持有嘅安全描述。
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
    // SAFETY: 安全描述仍存活，控制位元及版本輸出獨立可寫。
    let protected = unsafe {
        GetSecurityDescriptorControl(descriptor.0, &mut control, &mut revision) != 0
            && control & SE_DACL_PROTECTED != 0
            && GetSecurityDescriptorOwner(expected.0, &mut expected_owner, &mut defaulted) != 0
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

// SAFETY: 兩份 ACL 須來自仍存活嘅安全描述；GetAce 成功先按 ACE_HEADER 長度比較。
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

pub(super) struct Sources {
    pub(super) path: PathBuf,
    _guard: Option<File>,
}

pub(super) fn templates(root: &Path) -> Result<Sources, String> {
    if !project_files::installed(root) {
        let path = project_files::templates(root);
        check_ancestors(&path)?;
        return Ok(Sources { path, _guard: None });
    }

    let mut path = root.join("templates");
    // 如果安裝在切換資料夾後中斷，最後一份完整範本仍可供原有版本讀取。
    if !plain(&path, true)? {
        path = root.join(BACKUP);
    }
    protected_source(path)
}

pub(super) fn asset_sources(root: &Path) -> Result<Option<Sources>, String> {
    let path = root.join(ASSETS);
    if !project_files::installed(root) || !plain(&path, true)? {
        return Ok(None);
    }
    let sources = protected_source(path)?;
    if !plain(&sources.path.join("oxide-ime.png"), false)? {
        return Ok(None);
    }
    Ok(Some(sources))
}

fn protected_source(path: PathBuf) -> Result<Sources, String> {
    check_ancestors(&path)?;
    let guard = open_protected(&path)?;
    check_tree(&path)?;
    Ok(Sources {
        path,
        _guard: Some(guard),
    })
}

fn check_tree(path: &Path) -> Result<(), String> {
    for entry in fs::read_dir(path).map_err(|error| io_error(path, error))? {
        let entry = entry.map_err(|error| io_error(path, error))?;
        let kind = entry.file_type().map_err(|error| io_error(path, error))?;
        let child = entry.path();
        if plain(&child, kind.is_dir())? && kind.is_dir() {
            check_tree(&child)?;
        }
    }
    Ok(())
}

pub(super) fn prepare_folders(root: &Path) -> Result<(), String> {
    check_ancestors(root.parent().ok_or("找不到安裝目錄的上層")?)?;
    if !plain(root, true)? {
        fs::create_dir(root).map_err(|error| io_error(root, error))?;
    }
    check_tree(root)?;
    if plain(&root.join("bin"), true)? {
        recover_templates(root)?;
    }
    let assets = root.join(ASSETS);
    if !plain(&assets, true)? {
        create_protected(&assets)?;
    } else {
        protected_source(assets)?;
    }
    Ok(())
}

fn recover_templates(root: &Path) -> Result<(), String> {
    let live = root.join("templates");
    let backup = root.join(BACKUP);
    if plain(&live, true)? {
        protected_source(live)?;
        remove_protected(&backup)?;
    } else if plain(&backup, true)? {
        protected_source(backup.clone())?;
        publish(&backup, &live)?;
    }
    remove_protected(&root.join(STAGE))
}

fn read_templates(source: &Path, expected: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    check_ancestors(source)?;
    let read = |path: &Path, limit| {
        check_ancestors(path.parent().ok_or("找不到範本目錄")?)?;
        if !plain(path, false)? {
            return Err(format!("找不到範本 {}", path.display()));
        }
        project_files::read_bounded(path, limit).map_err(|error| io_error(path, error))
    };
    let manifest = read(&source.join(MANIFEST), 64 * 1024)?;
    if !update::digest(&manifest)?.eq_ignore_ascii_case(expected) {
        return Err("範本清單的 SHA-256 不符".into());
    }
    let files: BTreeMap<String, String> =
        serde_json::from_slice(&manifest).map_err(|error| error.to_string())?;
    if files.len() != template_names().count() {
        return Err("安裝包範本數目與公開字庫清單不符".into());
    }
    for name in template_names() {
        if !files.contains_key(name) {
            return Err(format!("範本清單缺少 {name}"));
        }
    }
    files
        .into_iter()
        .map(|(name, hash)| {
            if name.contains(['\\', ':'])
                || name
                    .split('/')
                    .any(|part| part.is_empty() || part.ends_with(['.', ' ']))
            {
                return Err(format!("範本路徑無效 {name}"));
            }
            let bytes = read(&source.join(&name), MAX_BYTES)?;
            if !update::digest(&bytes)?.eq_ignore_ascii_case(&hash) {
                return Err(format!("範本 {name} 的 SHA-256 不符"));
            }
            Ok((name, bytes))
        })
        .collect()
}

fn write_templates(path: &Path, sources: &[(String, Vec<u8>)]) -> Result<(), String> {
    for (name, bytes) in sources {
        let file = path.join(name);
        let parent = file.parent().ok_or("找不到範本目錄")?;
        fs::create_dir_all(parent).map_err(|error| io_error(parent, error))?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
            .map_err(|error| io_error(&file, error))?;
    }
    Ok(())
}

fn publish(from: &Path, to: &Path) -> Result<(), String> {
    project_files::publish_new(from, to).map_err(|error| io_error(to, error))
}

fn remove_protected(path: &Path) -> Result<(), String> {
    if !plain(path, true)? {
        return Ok(());
    }
    protected_source(path.to_path_buf())?;
    fs::remove_dir_all(path).map_err(|error| io_error(path, error))
}

pub(super) fn with_templates(
    root: &Path,
    source: &Path,
    hash: &str,
    register: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let sources = read_templates(source, hash)?;
    recover_templates(root)?;
    let live = root.join("templates");
    let stage = root.join(STAGE);
    let backup = root.join(BACKUP);
    let had_previous = plain(&live, true)?;
    create_protected(&stage)?;
    if let Err(error) = write_templates(&stage, &sources) {
        return Err(with_cleanup(error, remove_protected(&stage)));
    }
    if had_previous {
        if let Err(error) = publish(&live, &backup) {
            return Err(with_cleanup(error, remove_protected(&stage)));
        }
    }
    let restore = || {
        if had_previous {
            publish(&backup, &live)?;
        }
        remove_protected(&stage)
    };
    if let Err(error) = publish(&stage, &live) {
        return Err(with_cleanup(error, restore()));
    }
    if let Err(error) = register() {
        return Err(with_cleanup(
            error,
            publish(&live, &stage).and_then(|()| restore()),
        ));
    }
    if let Err(error) = remove_protected(&backup) {
        eprintln!("無法清理先前的範本。{error}");
    }
    Ok(())
}

fn with_cleanup(error: String, cleanup: Result<(), String>) -> String {
    match cleanup {
        Ok(()) => error,
        Err(previous) => format!("{error} 無法還原範本。{previous}"),
    }
}

pub(super) fn unregister_templates(root: &Path) -> Result<(), String> {
    let mut errors = super::uninstall::Errors::default();
    for dir in ["templates", STAGE, BACKUP, ASSETS] {
        errors.record(remove_protected(&root.join(dir)));
    }
    errors.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_the_entire_template_package_before_copying_files() {
        let fixture = crate::tests::fixture_dir("setup-templates");
        let source = fixture.join("source");
        let output = fixture.join("output");
        let mut manifest = BTreeMap::new();
        for name in template_names() {
            let path = source.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, name).unwrap();
            manifest.insert(name, update::digest(name.as_bytes()).unwrap());
        }
        let contents = serde_json::to_vec(&manifest).unwrap();
        fs::write(source.join(MANIFEST), &contents).unwrap();
        let hash = update::digest(&contents).unwrap();
        let sources = read_templates(&source, &hash).unwrap();
        write_templates(&output, &sources).unwrap();
        assert_eq!(
            fs::read(output.join(crate::public_data::CANGJIE)).unwrap(),
            b"cangjie3.dict.yaml"
        );
        assert_eq!(sources.len(), manifest.len());
        manifest.insert("build/extra.csv", update::digest(b"input").unwrap());
        let unexpected = serde_json::to_vec(&manifest).unwrap();
        fs::write(source.join(MANIFEST), &unexpected).unwrap();
        assert!(read_templates(&source, &update::digest(&unexpected).unwrap()).is_err());
        fs::write(source.join(MANIFEST), &contents).unwrap();
        fs::write(source.join(crate::public_data::CANGJIE), b"altered").unwrap();
        assert!(read_templates(&source, &hash)
            .unwrap_err()
            .contains("SHA-256"));
        crate::tests::remove_fixture(&fixture);
    }
}
