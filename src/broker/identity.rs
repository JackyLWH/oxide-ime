//! 核對字庫管道的服務程序與客戶端身分。
use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Globalization::{CompareStringOrdinal, CSTR_EQUAL};
use windows_sys::Win32::Security::{
    Authorization::{
        BuildTrusteeWithSidW, ConvertStringSidToSidW, GetSecurityInfo, SetEntriesInAclW,
        SetSecurityInfo, EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_KERNEL_OBJECT,
    },
    RevertToSelf, TokenAppContainerSid, DACL_SECURITY_INFORMATION, TOKEN_QUERY,
};
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, OpenProcess, OpenThreadToken, QueryFullProcessImageNameW,
    WaitForSingleObject, PROCESS_QUERY_LIMITED_INFORMATION,
};

use super::pipe::{
    last_error, own_handle, server_process, sid_string, token_information, verify_server_session,
    LocalMemory, Raw,
};
use crate::project_files;
use crate::win32::wide;

const QUERY_ACCESS: u32 = PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE;

#[link(name = "advapi32")]
extern "system" {
    fn ImpersonateNamedPipeClient(pipe: Raw) -> i32;
}

struct Impersonation;

impl Drop for Impersonation {
    fn drop(&mut self) {
        // 此執行緒若不能還原，不得再以錯誤身分存取資料。
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
    }
}

pub(super) fn client_appcontainer_sid(pipe: &OwnedHandle) -> Result<Option<String>, String> {
    if unsafe { ImpersonateNamedPipeClient(pipe.as_raw_handle()) } == 0 {
        return Err(last_error());
    }
    let identity = Impersonation;
    let mut raw = ptr::null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) } == 0 {
        return Err(last_error());
    }
    let token = unsafe { own_handle(raw) }?;
    drop(identity);
    let info = token_information(&token, TokenAppContainerSid as u32)?;
    match info[0] as Raw {
        sid if sid.is_null() => Ok(None),
        sid => sid_string(sid).map(Some),
    }
}

pub(super) fn verify_server(
    pipe: &OwnedHandle,
    expected_pid: Option<u32>,
) -> Result<Arc<OwnedHandle>, String> {
    static PEER: Mutex<Option<(u32, Arc<OwnedHandle>)>> = Mutex::new(None);
    let pid = server_process(pipe)?;
    if expected_pid.is_some_and(|expected| expected != pid) {
        return Err("命名管道尚未由新字庫服務接手".into());
    }
    let mut peer = PEER.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((known_pid, process)) = &*peer {
        if pid == *known_pid && running(process) {
            return Ok(Arc::clone(process));
        }
    }
    verify_server_session(pipe)?;
    let process = unsafe { own_handle(OpenProcess(QUERY_ACCESS, 0, pid)) }?;
    let root = project_files::runtime_root().ok_or("無法定位字庫服務目錄")?;
    let mut image = vec![0; 32_768];
    let mut length = image.len() as u32;
    if unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, image.as_mut_ptr(), &mut length)
    } == 0
    {
        return Err(last_error());
    }
    let image = OsString::from_wide(&image[..length as usize]);
    if !trusted_image(Path::new(&image), &project_files::binaries(root))
        || !running(&process)
        || server_process(pipe)? != pid
    {
        return Err("無法驗證字庫服務的程序身分".into());
    }
    // 仍持有程序的 HANDLE 時，Windows 不會把 PID 分配給其他程序。
    let process = Arc::new(process);
    *peer = Some((pid, Arc::clone(&process)));
    Ok(process)
}

fn running(process: &OwnedHandle) -> bool {
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn trusted_image(image: &Path, directory: &Path) -> bool {
    let Some(name) = image.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    let Some(release) = name
        .strip_prefix("oxide_ime_broker_")
        .and_then(|name| name.strip_suffix(".exe"))
    else {
        return false;
    };
    project_files::valid_release(release)
        && image
            .parent()
            .is_some_and(|parent| same_directory(parent, directory))
}

fn same_directory(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    const VERBATIM: &[u16] = &[92, 92, 63, 92];
    let left: Vec<u16> = left.as_os_str().encode_wide().chain([0]).collect();
    let right: Vec<u16> = right.as_os_str().encode_wide().chain([0]).collect();
    let left = left.strip_prefix(VERBATIM).unwrap_or(&left);
    let right = right.strip_prefix(VERBATIM).unwrap_or(&right);
    unsafe { CompareStringOrdinal(left.as_ptr(), -1, right.as_ptr(), -1, 1) == CSTR_EQUAL }
}

pub(super) fn allow_process_query() -> Result<(), String> {
    let process = unsafe { GetCurrentProcess() };
    let mut security = LocalMemory(ptr::null_mut());
    let mut old_acl = ptr::null_mut();
    status(unsafe {
        GetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut old_acl,
            ptr::null_mut(),
            &mut security.0,
        )
    })?;
    if old_acl.is_null() {
        return Ok(());
    }
    let mut sids = [LocalMemory(ptr::null_mut()), LocalMemory(ptr::null_mut())];
    let mut entries = [EXPLICIT_ACCESS_W {
        grfAccessPermissions: QUERY_ACCESS,
        grfAccessMode: GRANT_ACCESS,
        ..Default::default()
    }; 2];
    for ((entry, sid), value) in entries
        .iter_mut()
        .zip(&mut sids)
        .zip(["S-1-15-2-1", "S-1-15-2-2"])
    {
        if unsafe { ConvertStringSidToSidW(wide(value).as_ptr(), &mut sid.0) } == 0 {
            return Err(last_error());
        }
        unsafe { BuildTrusteeWithSidW(&mut entry.Trustee, sid.0) };
    }
    let mut acl = ptr::null_mut();
    status(unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), old_acl, &mut acl) })?;
    let acl = LocalMemory(acl.cast());
    status(unsafe {
        SetSecurityInfo(
            process,
            SE_KERNEL_OBJECT,
            DACL_SECURITY_INFORMATION,
            ptr::null_mut(),
            ptr::null_mut(),
            acl.0.cast(),
            ptr::null(),
        )
    })
}

fn status(code: u32) -> Result<(), String> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_release_brokers_in_the_expected_binary_directory() {
        let directory = Path::new(r"C:\Program Files\OxideIME\bin");
        assert!(trusted_image(
            &directory.join("oxide_ime_broker_v2.0.exe"),
            directory
        ));
        assert!(trusted_image(
            Path::new(r"\\?\c:\PROGRAM FILES\OXIDEIME\bin\oxide_ime_broker_v3.0.exe"),
            directory,
        ));
        assert!(!trusted_image(
            &directory.join("oxide_ime_broker_temp.exe"),
            directory
        ));
        assert!(!trusted_image(
            Path::new(r"C:\Users\Test\oxide_ime_broker_v3.0.exe"),
            directory,
        ));
    }
}
