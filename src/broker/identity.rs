//! 核對字庫管道的服務程序與客戶端身分。
use std::ffi::OsString;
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
    Raw,
};
use crate::project_files::{self, Binary};
use crate::win32::{wide, LocalMemory};

const QUERY_ACCESS: u32 = PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE;

#[link(name = "advapi32")]
extern "system" {
    fn ImpersonateNamedPipeClient(pipe: Raw) -> i32;
}

struct Impersonation;

impl Drop for Impersonation {
    fn drop(&mut self) {
        // 此執行緒若不能還原，不得再以錯誤身分存取資料。
        // SAFETY: 同一執行緒成功模擬管道客戶後，由守衛還原身分。
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
    }
}

pub(super) fn client_appcontainer_sid(
    pipe: &OwnedHandle,
    owner: &str,
) -> Result<Option<String>, String> {
    // SAFETY: 管道由本次連線持有，成功先建立還原守衛。
    if unsafe { ImpersonateNamedPipeClient(pipe.as_raw_handle()) } == 0 {
        return Err(last_error());
    }
    let identity = Impersonation;
    let mut raw = ptr::null_mut();
    // SAFETY: 目前執行緒已模擬客戶，raw 係可寫嘅權杖輸出槽。
    if unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, 1, &mut raw) } == 0 {
        return Err(last_error());
    }
    // SAFETY: OpenThreadToken 成功，唯一擁有權交畀 OwnedHandle。
    let token = unsafe { own_handle(raw) }?;
    drop(identity);
    if super::pipe::token_user_sid(&token)? != owner {
        return Err("管道客戶端唔屬於目前帳戶".into());
    }
    let info = token_information(&token, TokenAppContainerSid as u32)?;
    // SAFETY: TokenAppContainerSid 成功回傳至少一個對齊嘅指標欄位。
    let sid = unsafe { info.as_ptr().cast::<Raw>().read() };
    match sid {
        sid if sid.is_null() => Ok(None),
        // SAFETY: 非空 SID 屬於仍然存活嘅權杖查詢緩衝區。
        sid => unsafe { sid_string(sid) }.map(Some),
    }
}

// 只喺修改共用狀態時核對客戶端有載入同一安裝目錄嘅 TSF DLL。
// PID 來自管道核心物件，唔使用請求提供嘅路徑或程序編號。
pub(super) fn mode_writer(pid: u32, directory: &Path) -> bool {
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
        TH32CS_SNAPMODULE32,
    };
    if pid == 0 {
        return false;
    }
    for _ in 0..3 {
        // SAFETY: 只讀取連線程序嘅模組清單，成功時交由 OwnedHandle 釋放。
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid) };
        if raw == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            if crate::win32::last_error_code() == windows_sys::Win32::Foundation::ERROR_BAD_LENGTH {
                continue;
            }
            return false;
        }
        // SAFETY: 已排除失敗值，快照只有一個擁有者。
        let Ok(snapshot) = (unsafe { own_handle(raw) }) else {
            return false;
        };
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        // SAFETY: 快照仍有效，已設定結構大小，輸出可寫。
        let mut found = unsafe { Module32FirstW(snapshot.as_raw_handle(), &mut entry) };
        while found != 0 {
            if let Some(n) = entry.szExePath.iter().position(|&v| v == 0) {
                let path = std::path::PathBuf::from(OsString::from_wide(&entry.szExePath[..n]));
                if (Binary::Dll64.matches(&path) || Binary::Dll32.matches(&path))
                    && path
                        .parent()
                        .is_some_and(|dir| same_directory(dir, directory))
                {
                    return true;
                }
            }
            // SAFETY: 沿用同一快照及有效嘅輸出結構。
            found = unsafe { Module32NextW(snapshot.as_raw_handle(), &mut entry) };
        }
        return false;
    }
    false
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
    // SAFETY: 只按系統提供嘅 PID 開啟程序，傳回值交由 own_handle 檢查及接管。
    let process = unsafe { own_handle(OpenProcess(QUERY_ACCESS, 0, pid)) }?;
    let root = project_files::runtime_root().ok_or("無法定位字庫服務目錄")?;
    let mut image = vec![0; 32_768];
    let mut length = image.len() as u32;
    // SAFETY: 程序控制代碼仍開啟，length 以 UTF-16 單元表示 image 容量。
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
    // SAFETY: 等待期間保留程序控制代碼，零逾時唔會阻塞。
    unsafe { WaitForSingleObject(process.as_raw_handle(), 0) == WAIT_TIMEOUT }
}

fn trusted_image(image: &Path, directory: &Path) -> bool {
    Binary::Broker.matches(image)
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
    // SAFETY: 兩組 UTF-16 資料同各自長度一致，呼叫期間唔會釋放。
    unsafe { CompareStringOrdinal(left.as_ptr(), -1, right.as_ptr(), -1, 1) == CSTR_EQUAL }
}

pub(super) fn allow_process_query() -> Result<(), String> {
    // SAFETY: 只取目前程序嘅虛擬控制代碼，唔交畀 CloseHandle。
    let process = unsafe { GetCurrentProcess() };
    let mut security = LocalMemory(ptr::null_mut());
    let mut old_acl = ptr::null_mut();
    // SAFETY: 輸出槽獨立，原 ACL 由 security 保持到合併完成。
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
        // SAFETY: SID 字串以 NUL 結尾，輸出配置由 LocalMemory 接管。
        if unsafe { ConvertStringSidToSidW(wide(value).as_ptr(), &mut sid.0) } == 0 {
            return Err(last_error());
        }
        // SAFETY: Trustee 只借用 sid，建立 ACL 前保留配置。
        unsafe { BuildTrusteeWithSidW(&mut entry.Trustee, sid.0) };
    }
    let mut acl = ptr::null_mut();
    // SAFETY: 權限項目同原 ACL 仍然有效，新 ACL 由 LocalMemory 接管。
    status(unsafe { SetEntriesInAclW(entries.len() as u32, entries.as_ptr(), old_acl, &mut acl) })?;
    let acl = LocalMemory(acl.cast());
    // SAFETY: 新 ACL 同程序控制代碼均保持至系統複製權限資料後。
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
