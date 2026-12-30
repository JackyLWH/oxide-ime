//! Windows 命名管道、工作階段與存取權杖。
use crate::win32::{wide, LocalMemory};
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use crate::project_files;

pub(super) type Raw = *mut c_void;
const INVALID: Raw = -1isize as Raw;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_ALREADY_EXISTS: u32 = 183;
const ERROR_PIPE_BUSY: u32 = 231;
const ERROR_PIPE_CONNECTED: u32 = 535;
const ERROR_IO_PENDING: u32 = 997;
const WAIT_TIMEOUT: u32 = 258;
#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: Raw,
    inherit: i32,
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    high: usize,
    offset: u32,
    offset_high: u32,
    event: Raw,
}

struct OverlappedIo {
    event: OwnedHandle,
    data: UnsafeCell<Overlapped>,
}

pub(super) enum TransferError {
    TimedOut,
    Failed(String),
}

impl From<String> for TransferError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<TransferError> for String {
    fn from(error: TransferError) -> Self {
        match error {
            TransferError::TimedOut => "字庫連線逾時".into(),
            TransferError::Failed(message) => message,
        }
    }
}

impl OverlappedIo {
    fn new() -> Result<Self, String> {
        // SAFETY: 建立無名事件，空參數使用預設權限，結果只接管一次。
        let event = unsafe { own_handle(CreateEventW(ptr::null(), 1, 0, ptr::null())) }?;
        let data = UnsafeCell::new(Overlapped {
            internal: 0,
            high: 0,
            offset: 0,
            offset_high: 0,
            event: event.as_raw_handle(),
        });
        Ok(Self { event, data })
    }

    fn complete(
        &self,
        pipe: &OwnedHandle,
        pending: bool,
        timeout: u32,
    ) -> Result<usize, TransferError> {
        let mut transferred = 0;
        if pending {
            // SAFETY: OVERLAPPED 擁有事件，等待期間唔會關閉。
            let result = unsafe { WaitForSingleObject(self.event.as_raw_handle(), timeout) };
            if result != 0 {
                let error = if result == WAIT_TIMEOUT {
                    TransferError::TimedOut
                } else {
                    TransferError::Failed(last_error())
                };
                self.cancel(pipe);
                return Err(error);
            }
        }
        // SAFETY: 管道同 OVERLAPPED 仍屬於本次傳輸，transferred 係獨立輸出。
        if unsafe {
            GetOverlappedResult(pipe.as_raw_handle(), self.data.get(), &mut transferred, 0)
        } == 0
        {
            return Err(last_error().into());
        }
        Ok(transferred as usize)
    }

    fn cancel(&self, pipe: &OwnedHandle) {
        let mut transferred = 0;
        // SAFETY: 使用同一管道及 OVERLAPPED 取消並等候完成，期間保留傳輸緩衝區。
        unsafe {
            CancelIoEx(pipe.as_raw_handle(), self.data.get());
            // Windows 完成取消之前仍會存取 OVERLAPPED 及緩衝區。
            GetOverlappedResult(pipe.as_raw_handle(), self.data.get(), &mut transferred, 1);
        }
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Raw;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn SetLastError(error: u32);
    fn CreateEventW(
        attributes: *const SecurityAttributes,
        manual: i32,
        initial: i32,
        name: *const u16,
    ) -> Raw;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Raw;
    fn SetEvent(event: Raw) -> i32;
    fn WaitForSingleObject(handle: Raw, milliseconds: u32) -> u32;
    fn WaitForMultipleObjects(count: u32, handles: *const Raw, all: i32, milliseconds: u32) -> u32;
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: Raw,
        creation: u32,
        flags: u32,
        template: Raw,
    ) -> Raw;
    fn CreateNamedPipeW(
        name: *const u16,
        open_mode: u32,
        pipe_mode: u32,
        max: u32,
        out_buffer: u32,
        in_buffer: u32,
        timeout: u32,
        security: *const SecurityAttributes,
    ) -> Raw;
    fn ConnectNamedPipe(pipe: Raw, overlapped: *mut Overlapped) -> i32;
    fn ReadFile(
        file: Raw,
        buffer: Raw,
        length: u32,
        read: *mut u32,
        overlapped: *mut Overlapped,
    ) -> i32;
    fn WriteFile(
        file: Raw,
        buffer: *const c_void,
        length: u32,
        written: *mut u32,
        overlapped: *mut Overlapped,
    ) -> i32;
    fn GetOverlappedResult(
        file: Raw,
        overlapped: *mut Overlapped,
        transferred: *mut u32,
        wait: i32,
    ) -> i32;
    fn CancelIoEx(file: Raw, overlapped: *mut Overlapped) -> i32;
    fn WaitNamedPipeW(name: *const u16, timeout: u32) -> i32;
    fn GetNamedPipeClientSessionId(pipe: Raw, session: *mut u32) -> i32;
    fn GetNamedPipeClientProcessId(pipe: Raw, process: *mut u32) -> i32;
    fn GetNamedPipeServerProcessId(pipe: Raw, process: *mut u32) -> i32;
    fn GetNamedPipeServerSessionId(pipe: Raw, session: *mut u32) -> i32;
}

#[link(name = "advapi32")]
extern "system" {
    fn OpenProcessToken(process: Raw, access: u32, token: *mut Raw) -> i32;
    fn GetTokenInformation(token: Raw, class: u32, data: Raw, length: u32, needed: *mut u32)
        -> i32;
    fn ConvertSidToStringSidW(sid: Raw, text: *mut *mut u16) -> i32;
    fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
        text: *const u16,
        revision: u32,
        descriptor: *mut Raw,
        size: *mut u32,
    ) -> i32;
}

/// raw 必須是由 Windows 成功傳回且由呼叫者獨佔的 HANDLE，或其失敗值。
// SAFETY: 呼叫者只可轉交尚未被接管、可由 CloseHandle 關閉嘅控制代碼或失敗值。
pub(super) unsafe fn own_handle(raw: Raw) -> Result<OwnedHandle, String> {
    if raw.is_null() || raw == INVALID {
        Err(last_error())
    } else {
        Ok(OwnedHandle::from_raw_handle(raw))
    }
}

pub(super) fn last_error() -> String {
    win32_error(crate::win32::last_error_code())
}

fn win32_error(error: u32) -> String {
    crate::diagnostics::event(
        crate::diagnostics::Level::Detail,
        "broker_pipe",
        "win32_error",
        &[("win32", i64::from(error))],
    );
    format!("Windows 錯誤 {error}")
}

fn token() -> Result<OwnedHandle, String> {
    let mut token = ptr::null_mut();
    // SAFETY: 目前程序虛擬控制代碼毋須關閉，token 用作輸出。
    if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut token) } == 0 {
        return Err(last_error());
    }
    // SAFETY: 成功開啟權杖後只轉移一次擁有權。
    unsafe { own_handle(token) }
}

pub(super) fn token_information(token: &OwnedHandle, class: u32) -> Result<Vec<usize>, String> {
    let mut size = 0;
    // SAFETY: 空緩衝區配零長度，只要求 Windows 填寫所需位元組數。
    unsafe { GetTokenInformation(token.as_raw_handle(), class, ptr::null_mut(), 0, &mut size) };
    if size == 0 || size > 1024 * 1024 {
        return Err(last_error());
    }
    // usize 對齊 TOKEN_USER 和 TOKEN_GROUPS 內的 SID 指標。
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    // SAFETY: usize 陣列提供指標對齊，已按第一次查詢嘅位元組數向上取整。
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            class,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    } == 0
    {
        return Err(last_error());
    }
    Ok(buffer)
}

// SAFETY: sid 須指向有效 SID，權杖緩衝區須存活至 ConvertSidToStringSidW 返回。
pub(super) unsafe fn sid_string(sid: Raw) -> Result<String, String> {
    let mut text = ptr::null_mut();
    if ConvertSidToStringSidW(sid, &mut text) == 0 {
        return Err(last_error());
    }
    let memory = LocalMemory(text.cast());
    let value = windows::core::PCWSTR(text)
        .to_string()
        .map_err(|_| "SID 編碼無效".to_owned())?;
    drop(memory);
    Ok(value)
}

pub(super) fn current_user_sid() -> Result<String, String> {
    token_user_sid(&token()?)
}

pub(super) fn token_user_sid(token: &OwnedHandle) -> Result<String, String> {
    let info = token_information(token, 1)?;
    let user = info
        .as_ptr()
        .cast::<windows_sys::Win32::Security::TOKEN_USER>();
    if std::mem::size_of_val(info.as_slice())
        < std::mem::size_of::<windows_sys::Win32::Security::TOKEN_USER>()
    {
        return Err("使用者權杖資料無效".into());
    }
    // SAFETY: 已確認 TOKEN_USER 大小，SID 由此次查詢嘅 info 持有。
    unsafe { sid_string((*user).User.Sid) }
}

pub(crate) fn current_logon_sid() -> Result<String, String> {
    let token = token()?;
    let info = token_information(&token, 2)?;
    use windows_sys::Win32::Security::{SID_AND_ATTRIBUTES, TOKEN_GROUPS};
    let count = info[0] as u32 as usize;
    let offset = std::mem::offset_of!(TOKEN_GROUPS, Groups);
    let bytes = std::mem::size_of_val(info.as_slice());
    if offset > bytes || count > (bytes - offset) / std::mem::size_of::<SID_AND_ATTRIBUTES>() {
        return Err("登入群組資料無效".into());
    }
    // SAFETY: 已按 SDK 欄位偏移、陣列長度同元素大小檢查界限，usize 提供指標對齊。
    let groups = unsafe {
        std::slice::from_raw_parts(
            info.as_ptr().byte_add(offset).cast::<SID_AND_ATTRIBUTES>(),
            count,
        )
    };
    for group in groups {
        if group.Attributes & 0xc000_0000 == 0xc000_0000 {
            // SAFETY: SID 指向仍由 info 持有嘅權杖資料，轉換期間唔會移動。
            return unsafe { sid_string(group.Sid) };
        }
    }
    Err("找不到登入工作階段 SID".into())
}

pub(crate) fn is_elevated() -> Result<bool, String> {
    Ok(token_information(&token()?, 20)?[0] as u32 != 0) // TokenElevation
}

pub(crate) fn is_appcontainer() -> Result<bool, String> {
    let token = token()?;
    let mut inside = 0u32;
    let mut size = 0;
    // SAFETY: TokenIsAppContainer 回傳 DWORD，輸出大小與 inside 相同。
    if unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            29,
            (&mut inside as *mut u32).cast(),
            4,
            &mut size,
        )
    } == 0
    {
        return Err(last_error());
    }
    Ok(inside != 0)
}

pub(super) fn project_id(root: &Path) -> u64 {
    let path = root.to_string_lossy().to_lowercase();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut hash = 0xcbf29ce484222325u64;
    for byte in path.as_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    hash
}

fn broker_name(root: &Path) -> Result<String, String> {
    let mut session = 0;
    // SAFETY: 目前程序 ID 配可寫嘅工作階段編號。
    if unsafe { ProcessIdToSessionId(std::process::id(), &mut session) } == 0 {
        return Err(last_error());
    }
    let hash = project_id(root);
    Ok(format!(
        "rust-ime-v1-{}-{session}-{hash:016x}",
        current_user_sid()?
    ))
}

pub(super) fn pipe_name(root: &Path) -> Result<Vec<u16>, String> {
    Ok(wide(&format!(r"\\.\pipe\{}", broker_name(root)?)))
}

pub(super) fn client_pipe_name() -> Result<&'static [u16], String> {
    static NAME: OnceLock<Result<Vec<u16>, String>> = OnceLock::new();
    NAME.get_or_init(|| pipe_name(&project_files::dll_root()?))
        .as_deref()
        .map_err(Clone::clone)
}

fn deadline_ms(deadline: Instant) -> u32 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(u128::from(u32::MAX - 1)) as u32
}

fn transfer_all(
    pipe: &OwnedHandle,
    length: usize,
    deadline: Instant,
    mut transfer: impl FnMut(usize, u32, *mut Overlapped) -> i32,
) -> Result<(), TransferError> {
    let mut offset = 0;
    while offset < length {
        // 即使每次分段讀寫都同步完成，亦唔可以越過同一個絕對期限。
        if Instant::now() >= deadline {
            return Err(TransferError::TimedOut);
        }
        let operation = OverlappedIo::new()?;
        let size = (length - offset).min(u32::MAX as usize) as u32;
        let pending = transfer(offset, size, operation.data.get()) == 0;
        if pending && crate::win32::last_error_code() != ERROR_IO_PENDING {
            return Err(last_error().into());
        }
        let timeout = if pending { deadline_ms(deadline) } else { 0 };
        let transferred = operation.complete(pipe, pending, timeout)?;
        if transferred == 0 {
            return Err(TransferError::Failed("字庫連線已關閉".into()));
        }
        offset += transferred;
    }
    Ok(())
}

pub(super) fn read_all(
    pipe: &OwnedHandle,
    buffer: &mut [u8],
    deadline: Instant,
) -> Result<(), TransferError> {
    transfer_all(
        pipe,
        buffer.len(),
        deadline,
        // SAFETY: 讀取範圍喺獨佔切片內，transfer_all 等候完成或取消後先放開緩衝區同 OVERLAPPED。
        |offset, size, operation| unsafe {
            ReadFile(
                pipe.as_raw_handle(),
                buffer.as_mut_ptr().add(offset).cast(),
                size,
                ptr::null_mut(),
                operation,
            )
        },
    )
}

pub(super) fn write_all(
    pipe: &OwnedHandle,
    buffer: &[u8],
    deadline: Instant,
) -> Result<(), TransferError> {
    transfer_all(
        pipe,
        buffer.len(),
        deadline,
        // SAFETY: 寫入範圍喺借用切片內，transfer_all 等候完成或取消後先返回。
        |offset, size, operation| unsafe {
            WriteFile(
                pipe.as_raw_handle(),
                buffer.as_ptr().add(offset).cast(),
                size,
                ptr::null_mut(),
                operation,
            )
        },
    )
}

pub(super) fn make_security() -> Result<LocalMemory, String> {
    // 部分 AppContainer token 沒有登入 SID，因此也須授權目前使用者連線；
    // 此權限與受限 SID 權限都不含 FILE_CREATE_PIPE_INSTANCE。
    // 連線後另行核對工作階段，並由 CreateNamedPipeW 拒絕遠端連線。
    let sddl = format!(
        "D:(A;;FA;;;SY)(A;;FA;;;{})(A;;0x00120083;;;{})(A;;0x00120083;;;AC)(A;;0x00120083;;;S-1-15-2-2)S:(ML;;NW;;;LW)",
        current_logon_sid()?,
        current_user_sid()?
    );
    security_descriptor(&sddl)
}

fn security_descriptor(sddl: &str) -> Result<LocalMemory, String> {
    let sddl = wide(sddl);
    let mut descriptor = ptr::null_mut();
    // SAFETY: 安全描述字串以 NUL 結尾，成功配置嘅描述由 LocalMemory 釋放。
    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(last_error());
    }
    Ok(LocalMemory(descriptor))
}

fn stop_event_name(root: &Path) -> Result<Vec<u16>, String> {
    Ok(wide(&format!(r"Local\{}-stop", broker_name(root)?)))
}

pub(super) fn create_stop_event(root: &Path) -> Result<OwnedHandle, String> {
    let name = stop_event_name(root)?;
    // 同一帳戶的一般程序可停止升權後啟動的字庫服務；低完整性程序不能寫入此事件。
    let security = security_descriptor(&format!(
        "D:(A;;GA;;;SY)(A;;GA;;;{})S:(ML;;NW;;;ME)",
        current_user_sid()?
    ))?;
    let attributes = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: security.0,
        inherit: 0,
    };
    // SAFETY: 事件名稱同安全描述保持到建立完成，先重設錯誤碼以辨認既有事件。
    let raw = unsafe {
        SetLastError(0);
        CreateEventW(&attributes, 1, 0, name.as_ptr())
    };
    let error = crate::win32::last_error_code();
    if raw.is_null() {
        return Err(win32_error(error));
    }
    // SAFETY: 已排除建立失敗值，事件控制代碼只交畀一個擁有者。
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    if error == ERROR_ALREADY_EXISTS {
        return Err("字庫服務的停止事件已被佔用".into());
    }
    Ok(event)
}

pub(super) fn request_stop(root: &Path) -> Result<(), String> {
    let name = stop_event_name(root)?;
    // SAFETY: 事件名稱以 NUL 結尾，唔繼承控制代碼。
    let raw = unsafe { OpenEventW(2, 0, name.as_ptr()) }; // EVENT_MODIFY_STATE
    if raw.is_null() {
        let error = crate::win32::last_error_code();
        return if error == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(win32_error(error))
        };
    }
    // SAFETY: OpenEventW 已成功，唯一控制代碼交由 OwnedHandle 關閉。
    let event = unsafe { OwnedHandle::from_raw_handle(raw) };
    // SAFETY: 設定訊號期間事件仍然開啟。
    if unsafe { SetEvent(event.as_raw_handle()) } == 0 {
        return Err(last_error());
    }
    Ok(())
}

pub(super) fn create_pipe(
    name: &[u16],
    security: &LocalMemory,
    first: bool,
    retry_until: Option<Instant>,
) -> Result<OwnedHandle, String> {
    let attributes = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: security.0,
        inherit: 0,
    };
    let flags = 0x0000_0003 | 0x4000_0000 | if first { 0x0008_0000 } else { 0 };
    loop {
        // SAFETY: 管道名稱同安全描述有效至建立完成，回傳值交由 own_handle 檢查。
        let raw = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                flags,
                0x0000_0008,
                12,
                65536,
                4096,
                0,
                &attributes,
            )
        };
        if raw != INVALID {
            // SAFETY: 建立管道所得控制代碼未轉交其他擁有者。
            return unsafe { own_handle(raw) };
        }
        let error = crate::win32::last_error_code();
        if error != ERROR_ACCESS_DENIED
            || !retry_until.is_some_and(|deadline| Instant::now() < deadline)
        {
            return Err(win32_error(error));
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

pub(super) fn stopped(event: &OwnedHandle) -> Result<bool, String> {
    // SAFETY: 停止事件由呼叫者持有，零逾時只檢查訊號。
    match unsafe { WaitForSingleObject(event.as_raw_handle(), 0) } {
        0 => Ok(true),
        WAIT_TIMEOUT => Ok(false),
        _ => Err(last_error()),
    }
}

pub(super) fn connect(pipe: &OwnedHandle, stop: &OwnedHandle) -> Result<bool, String> {
    let operation = OverlappedIo::new()?;
    // SAFETY: 管道同連線用 OVERLAPPED 保留至完成或取消。
    if unsafe { ConnectNamedPipe(pipe.as_raw_handle(), operation.data.get()) } != 0 {
        return Ok(true);
    }
    match crate::win32::last_error_code() {
        ERROR_PIPE_CONNECTED => Ok(true),
        ERROR_IO_PENDING => {
            let handles = [stop.as_raw_handle(), operation.event.as_raw_handle()];
            // SAFETY: 陣列數量同傳入長度一致，兩個事件喺等待期間均有效。
            match unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, u32::MAX) } {
                0 => {
                    operation.cancel(pipe);
                    Ok(false)
                }
                1 => {
                    operation.complete(pipe, false, 0)?;
                    Ok(true)
                }
                _ => {
                    let error = last_error();
                    operation.cancel(pipe);
                    Err(error)
                }
            }
        }
        _ => Err(last_error()),
    }
}

pub(super) fn server_process(pipe: &OwnedHandle) -> Result<u32, String> {
    let mut pid = 0;
    // SAFETY: 使用已連線管道，PID 輸出指向 DWORD。
    if unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } == 0 {
        return Err(last_error());
    }
    Ok(pid)
}

pub(super) fn verify_server_session(pipe: &OwnedHandle) -> Result<(), String> {
    let mut server = 0;
    let mut current = 0;
    // SAFETY: 管道仍開啟，伺服器工作階段輸出可寫。
    if unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut server) } == 0
        // SAFETY: 本機程序編號配獨立 DWORD 輸出。
        || unsafe { ProcessIdToSessionId(std::process::id(), &mut current) } == 0
        || server != current
    {
        return Err("字庫服務不屬於目前工作階段".into());
    }
    Ok(())
}

pub(super) fn open_client(name: &[u16], deadline: Instant) -> Result<OwnedHandle, String> {
    loop {
        // SAFETY: 管道名稱以 NUL 結尾，空模板同安全參數符合 OPEN_EXISTING。
        let raw = unsafe {
            CreateFileW(
                name.as_ptr(),
                0x0012_0003,
                0,
                ptr::null_mut(),
                3,
                0x4011_0000, // FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION
                ptr::null_mut(),
            )
        };
        if raw != INVALID {
            // SAFETY: CreateFileW 成功後轉移唯一擁有權。
            return unsafe { own_handle(raw) };
        }
        if crate::win32::last_error_code() != ERROR_PIPE_BUSY || deadline_ms(deadline) == 0 {
            return Err(last_error());
        }
        // SAFETY: 等待期間管道名稱嘅 UTF-16 緩衝區仍有效。
        unsafe { WaitNamedPipeW(name.as_ptr(), deadline_ms(deadline).min(30)) };
    }
}

pub(super) fn client_process(pipe: &OwnedHandle) -> Result<u32, String> {
    let mut client_session = 0;
    let mut server_session = 0;
    let mut client_process = 0;
    // SAFETY: 管道仍開啟，客戶工作階段輸出可寫。
    if unsafe { GetNamedPipeClientSessionId(pipe.as_raw_handle(), &mut client_session) } == 0
        // SAFETY: 連線仍存活，PID 使用獨立 DWORD 輸出。
        || unsafe { GetNamedPipeClientProcessId(pipe.as_raw_handle(), &mut client_process) } == 0
        // SAFETY: 以目前程序編號查詢工作階段，提供可寫 DWORD。
        || unsafe { ProcessIdToSessionId(std::process::id(), &mut server_session) } == 0
        || client_session != server_session
    {
        return Err("連線並非來自目前登入工作階段".into());
    }
    Ok(client_process)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_client_can_arrive_before_listening_without_losing_the_name() {
        let name = wide(&format!(
            r"\\.\pipe\OxideIme-FirstClient-{}",
            std::process::id()
        ));
        let security = make_security().unwrap();
        let stop = OverlappedIo::new().unwrap().event;
        let first = create_pipe(&name, &security, true, None).unwrap();
        let until = || Instant::now() + Duration::from_secs(1);
        let client = open_client(&name, until()).unwrap();
        assert!(write_all(&client, b"first", until()).is_ok());
        assert!(connect(&first, &stop).unwrap());
        let next = create_pipe(&name, &security, false, None).unwrap();
        let mut bytes = [0; 5];
        assert!(read_all(&first, &mut bytes, until()).is_ok());
        assert_eq!(&bytes, b"first");
        drop((client, first));
        assert!(create_pipe(&name, &security, true, None).is_err());
        let other = open_client(&name, until()).unwrap();
        assert!(connect(&next, &stop).unwrap());
        assert_eq!(server_process(&other).unwrap(), std::process::id());
    }

    #[test]
    fn pending_pipe_read_distinguishes_wait_timeout_from_a_closed_pipe() {
        let name = wide(&format!(
            r"\\.\pipe\OxideIme-TimeoutTest-{}",
            std::process::id()
        ));
        let server = create_pipe(&name, &make_security().unwrap(), true, None).unwrap();
        let client = open_client(&name, Instant::now() + Duration::from_secs(1)).unwrap();
        let stop = OverlappedIo::new().unwrap().event;
        assert!(connect(&server, &stop).unwrap());
        let mut byte = [0];
        assert!(matches!(
            read_all(&client, &mut byte, Instant::now()),
            Err(TransferError::TimedOut)
        ));
        let until = || Instant::now() + Duration::from_millis(100);
        assert!(matches!(
            read_all(&client, &mut byte, until()),
            Err(TransferError::TimedOut)
        ));
        assert!(write_all(&server, b"x", until()).is_ok());
        assert!(matches!(
            read_all(&client, &mut byte, Instant::now()),
            Err(TransferError::TimedOut)
        ));
        assert!(read_all(&client, &mut byte, until()).is_ok());
        assert_eq!(byte, *b"x");
        drop(server);
        assert!(matches!(
            read_all(&client, &mut byte, until()),
            Err(TransferError::Failed(_))
        ));
    }
}
