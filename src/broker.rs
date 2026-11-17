//! 只為受限宿主提供查字；字典檔由同一登入工作階段的桌面程序保管。
mod permissions;

use std::collections::VecDeque;
use std::ffi::{c_void, OsStr};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::dictionary_store::DictionaryStore;
use crate::engine::{preview, Dictionary};
use crate::registration;

type Raw = *mut c_void;
const INVALID: Raw = -1isize as Raw;
const MAX_PREFIX: usize = 256;
const MAX_BODY: usize = 64 * 1024 * 1024;
const MAX_COUNT: usize = 100_000;
const MAX_CLIENTS: usize = 8;
const MAX_SNAPSHOTS: usize = 512;
const MAX_SNAPSHOT_INDICES: usize = 2_000_000;
const TIMEOUT: Duration = Duration::from_millis(750);
const MAGIC: &[u8; 4] = b"RI01";

#[repr(C)]
struct SecurityAttributes {
    length: u32,
    descriptor: Raw,
    inherit: i32,
}

#[repr(C)]
struct SidAndAttributes {
    sid: Raw,
    attributes: u32,
}

#[repr(C)]
struct TokenGroups {
    count: u32,
    groups: [SidAndAttributes; 1],
}

#[repr(C)]
struct Overlapped {
    internal: usize,
    high: usize,
    offset: u32,
    offset_high: u32,
    event: Raw,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> Raw;
    fn GetCurrentProcessId() -> u32;
    fn ProcessIdToSessionId(pid: u32, session: *mut u32) -> i32;
    fn GetLastError() -> u32;
    fn CloseHandle(handle: Raw) -> i32;
    fn LocalFree(memory: Raw) -> Raw;
    fn CreateEventW(attributes: Raw, manual: i32, initial: i32, name: *const u16) -> Raw;
    fn WaitForSingleObject(handle: Raw, milliseconds: u32) -> u32;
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
}

#[link(name = "user32")]
extern "system" {
    fn AllowSetForegroundWindow(process: u32) -> i32;
}

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(algorithm: Raw, buffer: *mut u8, length: u32, flags: u32) -> i32;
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

struct Handle(Raw);

// HANDLE 在這裏只有一個擁有者；交給工作執行緒後不再由原執行緒使用。
unsafe impl Send for Handle {}

impl Handle {
    fn new(raw: Raw) -> Result<Self, String> {
        if raw.is_null() || raw == INVALID {
            Err(last_error())
        } else {
            Ok(Self(raw))
        }
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct LocalMemory(Raw);
impl Drop for LocalMemory {
    fn drop(&mut self) {
        unsafe { LocalFree(self.0) };
    }
}

fn last_error() -> String {
    format!("Windows 錯誤 {}", unsafe { GetLastError() })
}

fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(Some(0)).collect()
}

fn token() -> Result<Handle, String> {
    let mut token = ptr::null_mut();
    if unsafe { OpenProcessToken(GetCurrentProcess(), 8, &mut token) } == 0 {
        return Err(last_error());
    }
    Handle::new(token)
}

fn token_information(token: &Handle, class: u32) -> Result<Vec<usize>, String> {
    let mut size = 0;
    unsafe { GetTokenInformation(token.0, class, ptr::null_mut(), 0, &mut size) };
    if size == 0 || size > 1024 * 1024 {
        return Err(last_error());
    }
    // usize 對齊 TOKEN_USER 和 TOKEN_GROUPS 內的 SID 指標。
    let mut buffer = vec![0usize; (size as usize).div_ceil(std::mem::size_of::<usize>())];
    if unsafe { GetTokenInformation(token.0, class, buffer.as_mut_ptr().cast(), size, &mut size) }
        == 0
    {
        return Err(last_error());
    }
    Ok(buffer)
}

fn sid_string(sid: Raw) -> Result<String, String> {
    let mut text = ptr::null_mut();
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(last_error());
    }
    let memory = LocalMemory(text.cast());
    let mut length = 0;
    unsafe {
        while *text.add(length) != 0 {
            length += 1;
        }
    }
    let value = String::from_utf16(unsafe { std::slice::from_raw_parts(text, length) })
        .map_err(|_| "SID 編碼無效".to_owned())?;
    drop(memory);
    Ok(value)
}

fn current_user_sid() -> Result<String, String> {
    let token = token()?;
    let info = token_information(&token, 1)?;
    sid_string(unsafe { (*(info.as_ptr() as *const SidAndAttributes)).sid })
}

fn current_logon_sid() -> Result<String, String> {
    let token = token()?;
    let info = token_information(&token, 2)?;
    let groups = info.as_ptr() as *const TokenGroups;
    let count = unsafe { (*groups).count as usize };
    let offset = std::mem::offset_of!(TokenGroups, groups);
    if count
        > (info.len() * std::mem::size_of::<usize>() - offset)
            / std::mem::size_of::<SidAndAttributes>()
    {
        return Err("登入群組資料無效".into());
    }
    let first = unsafe { ptr::addr_of!((*groups).groups).cast::<SidAndAttributes>() };
    for index in 0..count {
        let group = unsafe { &*first.add(index) };
        if group.attributes & 0xc000_0000 == 0xc000_0000 {
            return sid_string(group.sid);
        }
    }
    Err("找不到登入工作階段 SID".into())
}

pub(crate) fn is_appcontainer() -> Result<bool, String> {
    let token = token()?;
    let mut inside = 0u32;
    let mut size = 0;
    if unsafe { GetTokenInformation(token.0, 29, (&mut inside as *mut u32).cast(), 4, &mut size) }
        == 0
    {
        return Err(last_error());
    }
    Ok(inside != 0)
}

fn project_root(path: &Path) -> Result<PathBuf, String> {
    path.parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "無法定位輸入法專案".into())
}

fn project_id(root: &Path) -> u64 {
    let path = root.to_string_lossy().to_lowercase();
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    let mut hash = 0xcbf29ce484222325u64;
    for byte in path.as_bytes() {
        hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3);
    }
    hash
}

fn pipe_name(root: &Path) -> Result<Vec<u16>, String> {
    let mut session = 0;
    if unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session) } == 0 {
        return Err(last_error());
    }
    let hash = project_id(root);
    let name = format!(
        r"\\.\pipe\rust-ime-v1-{}-{session}-{hash:016x}",
        current_user_sid()?
    );
    Ok(wide(OsStr::new(&name)))
}

fn client_pipe_name() -> Result<&'static [u16], String> {
    static NAME: OnceLock<Result<Vec<u16>, String>> = OnceLock::new();
    NAME.get_or_init(|| {
        let path =
            unsafe { registration::module_path() }.map_err(|_| "無法取得 DLL 路徑".to_owned())?;
        pipe_name(&project_root(Path::new(&path))?)
    })
    .as_deref()
    .map_err(Clone::clone)
}

fn deadline_ms(deadline: Instant) -> u32 {
    deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .min(u128::from(u32::MAX - 1)) as u32
}

fn transfer(
    pipe: &Handle,
    buffer: &mut [u8],
    writing: bool,
    deadline: Instant,
) -> Result<usize, String> {
    if buffer.is_empty() {
        return Ok(0);
    }
    let event = Handle::new(unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) })?;
    let mut operation = Overlapped {
        internal: 0,
        high: 0,
        offset: 0,
        offset_high: 0,
        event: event.0,
    };
    let length = buffer.len().min(u32::MAX as usize) as u32;
    let result = unsafe {
        if writing {
            WriteFile(
                pipe.0,
                buffer.as_ptr().cast(),
                length,
                ptr::null_mut(),
                &mut operation,
            )
        } else {
            ReadFile(
                pipe.0,
                buffer.as_mut_ptr().cast(),
                length,
                ptr::null_mut(),
                &mut operation,
            )
        }
    };
    if result == 0 {
        if unsafe { GetLastError() } != 997 {
            return Err(last_error());
        }
        if unsafe { WaitForSingleObject(event.0, deadline_ms(deadline)) } != 0 {
            unsafe {
                CancelIoEx(pipe.0, &mut operation);
                let mut ignored = 0;
                GetOverlappedResult(pipe.0, &mut operation, &mut ignored, 1);
            }
            return Err("字庫連線逾時".into());
        }
    }
    let mut transferred = 0;
    if unsafe { GetOverlappedResult(pipe.0, &mut operation, &mut transferred, 0) } == 0 {
        return Err(last_error());
    }
    if transferred == 0 {
        return Err("字庫連線已關閉".into());
    }
    Ok(transferred as usize)
}

fn transfer_all(
    pipe: &Handle,
    buffer: &mut [u8],
    writing: bool,
    deadline: Instant,
) -> Result<(), String> {
    let mut offset = 0;
    while offset < buffer.len() {
        offset += transfer(pipe, &mut buffer[offset..], writing, deadline)?;
    }
    Ok(())
}

fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("四位元組"))
}

fn decode_response(body: &[u8], count: usize) -> Result<Vec<Arc<str>>, String> {
    if count > MAX_COUNT || count > body.len() / 4 {
        return Err("候選資料數量無效".into());
    }
    let mut entries = Vec::with_capacity(count);
    let mut offset = 0usize;
    for _ in 0..count {
        let end = offset.checked_add(4).ok_or("候選資料過長")?;
        let length = read_u32(body.get(offset..end).ok_or("候選資料不完整")?) as usize;
        offset = end;
        let end = offset.checked_add(length).ok_or("候選資料過長")?;
        let text = std::str::from_utf8(body.get(offset..end).ok_or("候選資料不完整")?)
            .map_err(|_| "候選文字編碼無效")?;
        entries.push(Arc::from(text));
        offset = end;
    }
    if offset != body.len() {
        return Err("候選資料有多餘內容".into());
    }
    Ok(entries)
}

fn request(
    name: &[u16],
    operation: u8,
    flags: u8,
    payload: &[u8],
) -> Result<(usize, Vec<u8>), String> {
    if payload.len() > MAX_BODY || (payload.len() > u16::MAX as usize && operation != 5) {
        return Err("查字要求過長".into());
    }
    let deadline = Instant::now()
        + if operation == 5 {
            Duration::from_secs(5)
        } else {
            TIMEOUT
        };
    let pipe = loop {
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
            break Handle::new(raw)?;
        }
        if unsafe { GetLastError() } != 231 || deadline_ms(deadline) == 0 {
            return Err(last_error());
        }
        unsafe { WaitNamedPipeW(name.as_ptr(), deadline_ms(deadline).min(30)) };
    };
    if operation == 7 {
        let mut pid = 0;
        if unsafe { GetNamedPipeServerProcessId(pipe.0, &mut pid) } != 0 {
            unsafe { AllowSetForegroundWindow(pid) };
        }
    }
    let extended = operation == 5 && payload.len() > u16::MAX as usize;
    let mut request = Vec::with_capacity(12 + payload.len());
    request.extend_from_slice(MAGIC);
    request.push(flags);
    request.push(operation);
    request.extend_from_slice(&(if extended { 0 } else { payload.len() as u16 }).to_le_bytes());
    if extended {
        request.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    }
    request.extend_from_slice(payload);
    transfer_all(&pipe, &mut request, true, deadline)?;
    let mut header = [0u8; 16];
    transfer_all(&pipe, &mut header, false, deadline)?;
    if &header[..4] != MAGIC || read_u32(&header[4..8]) != 0 {
        return Err("字庫未能處理查詢".into());
    }
    let count = read_u32(&header[8..12]) as usize;
    let length = read_u32(&header[12..16]) as usize;
    if length > MAX_BODY {
        return Err("候選資料過長".into());
    }
    let mut body = vec![0; length];
    transfer_all(&pipe, &mut body, false, deadline)?;
    Ok((count, body))
}

pub(crate) struct RemoteCandidates {
    pub snapshot: u64,
    pub previews: Vec<Arc<str>>,
}

pub(crate) fn lookup(
    prefix: &str,
    limit: bool,
    simplified: bool,
) -> Result<RemoteCandidates, String> {
    if prefix.len() > MAX_PREFIX {
        return Ok(RemoteCandidates {
            snapshot: 0,
            previews: Vec::new(),
        });
    }
    if prefix.is_empty() || !prefix.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return Err("查字編碼無效".into());
    }
    let (count, body) = request(
        client_pipe_name()?,
        4,
        u8::from(limit) | (u8::from(simplified) << 1),
        prefix.as_bytes(),
    )?;
    let snapshot = u64::from_le_bytes(
        body.get(..8)
            .ok_or("候選資料不完整")?
            .try_into()
            .expect("八位元組"),
    );
    let previews = decode_response(&body[8..], count)?;
    if (snapshot == 0) != previews.is_empty() {
        return Err("候選快照無效".into());
    }
    Ok(RemoteCandidates { snapshot, previews })
}

pub(crate) fn resolve(snapshot: u64, index: u32) -> Result<String, String> {
    resolve_form(snapshot, index, false)
}

pub(crate) fn resolve_original(snapshot: u64, index: u32) -> Result<String, String> {
    resolve_form(snapshot, index, true)
}

pub(crate) fn reverse(text: &str) -> Result<String, String> {
    if text.is_empty() || text.len() > MAX_PREFIX {
        return Ok(String::new());
    }
    let (count, body) = request(client_pipe_name()?, 3, 0, text.as_bytes())?;
    let mut entries = decode_response(&body, count)?;
    if entries.len() != 1 {
        return Err("反查字碼資料無效".into());
    }
    Ok(entries.remove(0).to_string())
}

pub(crate) fn reverse_match(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(6, snapshot, index, 0)
}

pub(crate) fn private_enabled() -> Result<bool, String> {
    let (count, body) = request(client_pipe_name()?, 2, 0, &[])?;
    if count != 0 || body.len() != 1 || body[0] > 1 {
        return Err("字庫服務狀態無效".into());
    }
    Ok(body[0] == 1)
}

pub(crate) fn request_private_change() -> Result<(), String> {
    request(client_pipe_name()?, 7, 0, &[]).map(|_| ())
}

fn phonetic_request(
    operation: u8,
    flags: u8,
    input: &str,
) -> Result<Vec<(String, String)>, String> {
    if input.is_empty() || input.len() > MAX_PREFIX {
        return Ok(Vec::new());
    }
    let (count, body) = request(client_pipe_name()?, operation, flags, input.as_bytes())?;
    if count % 2 != 0 {
        return Err("字音候選資料不完整".into());
    }
    Ok(decode_response(&body, count)?
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| (pair[0].to_string(), pair[1].to_string()))
        .collect())
}

pub(crate) fn jyutping(code: &str, exact: bool) -> Result<Vec<(String, String)>, String> {
    phonetic_request(8, u8::from(exact), code)
}

pub(crate) fn homophones(text: &str, tone: usize) -> Result<Vec<(String, String)>, String> {
    phonetic_request(9, tone.min(u8::MAX as usize) as u8, text)
}

pub(crate) fn convert_clipboard(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("剪貼簿文字為空".into());
    }
    let (count, body) = request(client_pipe_name()?, 5, 0, text.as_bytes())?;
    let mut values = decode_response(&body, count)?;
    if values.len() != 1 {
        return Err("轉換結果無效".into());
    }
    Ok(values.remove(0).to_string())
}

fn resolve_form(snapshot: u64, index: u32, original: bool) -> Result<String, String> {
    snapshot_text(1, snapshot, index, u8::from(original))
}

fn snapshot_text(operation: u8, snapshot: u64, index: u32, flags: u8) -> Result<String, String> {
    let mut payload = [0u8; 12];
    payload[..8].copy_from_slice(&snapshot.to_le_bytes());
    payload[8..].copy_from_slice(&index.to_le_bytes());
    let (count, body) = request(client_pipe_name()?, operation, flags, &payload)?;
    let mut entries = decode_response(&body, count)?;
    if entries.len() != 1 {
        return Err("選取的候選無效".into());
    }
    Ok(entries.remove(0).to_string())
}

pub(crate) fn check() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let name = pipe_name(&project_root(&exe)?)?;
    let (count, body) = request(&name, 2, 0, &[])?;
    if count != 0 || body != [0] {
        return Err("字庫服務檢查失敗".into());
    }
    Ok(())
}

fn make_security() -> Result<LocalMemory, String> {
    // 部分 AppContainer token 沒有登入 SID，因此也須授權目前使用者連線；
    // 此權限與受限 SID 權限都不含 FILE_CREATE_PIPE_INSTANCE。
    // 連線後另行核對工作階段，並由 CreateNamedPipeW 拒絕遠端連線。
    let sddl = format!(
        "D:(A;;FA;;;SY)(A;;FA;;;{})(A;;0x00120083;;;{})(A;;0x00120083;;;AC)(A;;0x00120083;;;S-1-15-2-2)S:(ML;;NW;;;LW)",
        current_logon_sid()?,
        current_user_sid()?
    );
    let sddl = wide(OsStr::new(&sddl));
    let mut descriptor = ptr::null_mut();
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

fn create_pipe(name: &[u16], security: &LocalMemory, first: bool) -> Result<Handle, String> {
    let attributes = SecurityAttributes {
        length: std::mem::size_of::<SecurityAttributes>() as u32,
        descriptor: security.0,
        inherit: 0,
    };
    let flags = 0x0000_0003 | 0x4000_0000 | if first { 0x0008_0000 } else { 0 };
    Handle::new(unsafe {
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
    })
}

fn connect(pipe: &Handle) -> Result<(), String> {
    let event = Handle::new(unsafe { CreateEventW(ptr::null_mut(), 1, 0, ptr::null()) })?;
    let mut operation = Overlapped {
        internal: 0,
        high: 0,
        offset: 0,
        offset_high: 0,
        event: event.0,
    };
    if unsafe { ConnectNamedPipe(pipe.0, &mut operation) } == 0 {
        match unsafe { GetLastError() } {
            535 => return Ok(()), // 連線在呼叫前已完成。
            997 => {}
            _ => return Err(last_error()),
        }
        if unsafe { WaitForSingleObject(event.0, u32::MAX) } != 0 {
            unsafe {
                CancelIoEx(pipe.0, &mut operation);
                let mut ignored = 0;
                GetOverlappedResult(pipe.0, &mut operation, &mut ignored, 1);
            }
            return Err("等待連線失敗".into());
        }
        let mut ignored = 0;
        if unsafe { GetOverlappedResult(pipe.0, &mut operation, &mut ignored, 0) } == 0 {
            return Err(last_error());
        }
    }
    Ok(())
}

struct Snapshot {
    token: u64,
    process: u32,
    created: Instant,
    dictionary: Arc<Dictionary>,
    matches: Vec<crate::engine::DictionaryMatch>,
    simplified: bool,
    private: bool,
    sid: Option<String>,
}

struct BrokerState {
    base: Mutex<DictionaryStore>,
    private: Mutex<DictionaryStore>,
    snapshots: Mutex<VecDeque<Snapshot>>,
    permissions: permissions::Permissions,
}

fn new_snapshot_token() -> Result<u64, String> {
    let mut token = [0u8; 8];
    if unsafe { BCryptGenRandom(ptr::null_mut(), token.as_mut_ptr(), token.len() as u32, 2) } < 0 {
        return Err("無法產生候選快照識別碼".into());
    }
    let token = u64::from_le_bytes(token);
    if token == 0 {
        return new_snapshot_token();
    }
    Ok(token)
}

fn add_text(body: &mut Vec<u8>, text: &str) -> Result<(), String> {
    if body
        .len()
        .checked_add(4)
        .and_then(|size| size.checked_add(text.len()))
        .is_none_or(|size| size > MAX_BODY)
    {
        return Err("候選資料過長".into());
    }
    body.extend_from_slice(&(text.len() as u32).to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    Ok(())
}

fn handle_client(pipe: Handle, state: Arc<BrokerState>) -> Result<(), String> {
    let mut client_session = 0;
    let mut server_session = 0;
    let mut client_process = 0;
    if unsafe { GetNamedPipeClientSessionId(pipe.0, &mut client_session) } == 0
        || unsafe { GetNamedPipeClientProcessId(pipe.0, &mut client_process) } == 0
        || unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut server_session) } == 0
        || client_session != server_session
    {
        return Err("連線並非來自目前登入工作階段".into());
    }
    let mut deadline = Instant::now() + Duration::from_secs(2);
    let mut header = [0u8; 8];
    transfer_all(&pipe, &mut header, false, deadline)?;
    let flags = header[4];
    let operation = header[5];
    if operation == 5 {
        deadline = Instant::now() + Duration::from_secs(5);
    }
    let mut length = u16::from_le_bytes([header[6], header[7]]) as usize;
    if &header[..4] != MAGIC {
        return Err("查字要求無效".into());
    }
    if operation == 5 && length == 0 {
        let mut extended = [0u8; 4];
        transfer_all(&pipe, &mut extended, false, deadline)?;
        length = read_u32(&extended) as usize;
    }
    if length > if operation == 5 { MAX_BODY } else { MAX_PREFIX } {
        return Err("查字要求無效".into());
    }
    let mut payload = vec![0; length];
    transfer_all(&pipe, &mut payload, false, deadline)?;
    let sid = permissions::client_sid(&pipe)?;
    let include_custom = sid
        .as_deref()
        .is_some_and(|sid| state.permissions.enabled(sid));
    let store = if include_custom {
        &state.private
    } else {
        &state.base
    };
    let mut body = Vec::new();
    let mut prompt = false;
    let count = match operation {
        0 | 4 if flags & !3 == 0 && length > 0 && payload.iter().all(u8::is_ascii_lowercase) => {
            let code = std::str::from_utf8(&payload).map_err(|_| "查字編碼無效")?;
            let dictionary = store
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .refresh()?;
            let simplified = flags & 2 != 0;
            let matches: Vec<_> = dictionary
                .lookup(code, flags & 1 != 0, simplified)
                .into_iter()
                .filter(|item| operation == 4 || dictionary.command(*item).is_none())
                .collect();
            let count = matches.len();
            if count > MAX_COUNT {
                return Err("候選數量過多".into());
            }
            let mut snapshots = state
                .snapshots
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            snapshots.retain(|entry| entry.created.elapsed() < Duration::from_secs(3600));
            let mut token = if count == 0 { 0 } else { new_snapshot_token()? };
            while token != 0 && snapshots.iter().any(|entry| entry.token == token) {
                token = new_snapshot_token()?;
            }
            body.extend_from_slice(&token.to_le_bytes());
            for index in &matches {
                let value = dictionary.text(*index, simplified);
                if operation == 4 && dictionary.command(*index).is_some() {
                    add_text(&mut body, &value)?;
                } else {
                    add_text(&mut body, &preview(&value))?;
                }
            }
            if token != 0 {
                while snapshots.len() >= MAX_SNAPSHOTS
                    || snapshots
                        .iter()
                        .map(|item| item.matches.len())
                        .sum::<usize>()
                        + count
                        > MAX_SNAPSHOT_INDICES
                {
                    snapshots.pop_front();
                }
                snapshots.push_back(Snapshot {
                    token,
                    process: client_process,
                    created: Instant::now(),
                    dictionary,
                    matches,
                    simplified,
                    private: include_custom,
                    sid: sid.clone(),
                });
            }
            count
        }
        1 | 6
            if length == 12
                && ((operation == 1 && flags <= 1) || (operation == 6 && flags == 0)) =>
        {
            let token = u64::from_le_bytes(payload[..8].try_into().expect("八位元組"));
            let index = read_u32(&payload[8..]) as usize;
            let (dictionary, selected, simplified) = {
                let snapshots = state
                    .snapshots
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let snapshot = snapshots
                    .iter()
                    .find(|entry| {
                        entry.token == token
                            && entry.process == client_process
                            && entry.sid == sid
                            && (!entry.private || include_custom)
                            && entry.created.elapsed() < Duration::from_secs(3600)
                    })
                    .ok_or("候選快照已過期")?;
                (
                    snapshot.dictionary.clone(),
                    *snapshot.matches.get(index).ok_or("候選編號無效")?,
                    snapshot.simplified,
                )
            };
            let text = if operation == 6 {
                dictionary.reverse(&dictionary.original(selected))
            } else if flags == 1 {
                dictionary.original(selected)
            } else {
                dictionary.text(selected, simplified)
            };
            add_text(&mut body, &text)?;
            1
        }
        2 if flags == 0 && length == 0 => {
            body.push(u8::from(include_custom));
            0
        }
        3 if flags == 0 && length > 0 => {
            let text = std::str::from_utf8(&payload).map_err(|_| "反查文字無效")?;
            let dictionary = store
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .refresh()?;
            add_text(&mut body, &dictionary.reverse(text))?;
            1
        }
        5 if flags == 0 && length > 0 && include_custom => {
            let text = std::str::from_utf8(&payload).map_err(|_| "轉換文字編碼無效")?;
            let converted =
                crate::commands::convert_clipboard_text(text).ok_or("無法讀取私人轉換規則")?;
            add_text(&mut body, &converted)?;
            1
        }
        7 if flags == 0 && length == 0 && sid.is_some() => {
            prompt = true;
            0
        }
        8 | 9 if length > 0 => {
            let input = std::str::from_utf8(&payload).map_err(|_| "字音查詢編碼無效")?;
            let entries = if operation == 8 {
                if flags > 1 || !input.bytes().all(|ch| ch.is_ascii_lowercase()) {
                    return Err("拼音查詢無效".into());
                }
                let fuzzy = state
                    .base
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .fuzzy();
                crate::homophone::reverse(&fuzzy, input, flags != 0)
            } else if input.chars().count() <= 20 {
                let fuzzy = state
                    .base
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .fuzzy();
                crate::homophone::lookup(&fuzzy, input, flags as usize)
            } else {
                Vec::new()
            };
            let count = entries.len() * 2;
            for (text, comment) in entries {
                add_text(&mut body, &text)?;
                add_text(&mut body, &comment)?;
            }
            count
        }
        _ => return Err("查字要求無效".into()),
    };
    let mut response = Vec::with_capacity(16);
    response.extend_from_slice(MAGIC);
    response.extend_from_slice(&0u32.to_le_bytes());
    response.extend_from_slice(&(count as u32).to_le_bytes());
    response.extend_from_slice(&(body.len() as u32).to_le_bytes());
    transfer_all(&pipe, &mut response, true, deadline)?;
    transfer_all(&pipe, &mut body, true, deadline)?;
    drop(pipe);
    if prompt {
        state
            .permissions
            .ask(client_process, sid.as_deref().expect("沙盒 SID"))?;
    }
    Ok(())
}

#[cfg(feature = "integration-fixtures")]
pub(crate) fn set_test_permission(sid: &str, enabled: bool) -> Result<(), String> {
    if !sid.starts_with("S-1-15-2-") || !sid.bytes().all(|ch| b"S-0123456789".contains(&ch)) {
        return Err("無效測試 SID".into());
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    permissions::Permissions::new(project_id(&project_root(&exe)?)).write(sid, enabled)
}

pub(crate) fn serve() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let root = project_root(&exe)?;
    let name = pipe_name(&root)?;
    let security = make_security()?;
    // 保留第一個實例直至程序結束，避免其他程序在請求之間佔用管道名稱。
    // 它必須先接上本程序的客戶端，否則外來查詢可能連到無人處理的保留實例。
    let anchor = create_pipe(&name, &security, true)?;
    let _anchor_client = Handle::new(unsafe {
        CreateFileW(
            name.as_ptr(),
            0x0012_0003,
            0,
            ptr::null_mut(),
            3,
            0,
            ptr::null_mut(),
        )
    })?;
    connect(&anchor)?;
    let state = Arc::new(BrokerState {
        base: Mutex::new(DictionaryStore::with_custom(root.join("data"), false)),
        private: Mutex::new(DictionaryStore::new(root.join("data"))),
        snapshots: Mutex::new(VecDeque::new()),
        permissions: permissions::Permissions::new(project_id(&root)),
    });
    state
        .base
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .refresh()?;
    let clients = Arc::new(AtomicUsize::new(0));
    loop {
        let pipe = match create_pipe(&name, &security, false) {
            Ok(pipe) => pipe,
            Err(_) => {
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        if connect(&pipe).is_err() {
            continue;
        }
        if clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
            continue;
        }
        clients.fetch_add(1, Ordering::Relaxed);
        let state = state.clone();
        let clients = clients.clone();
        std::thread::spawn(move || {
            let _ = handle_client(pipe, state);
            clients.fetch_sub(1, Ordering::Relaxed);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_protocol_rejects_truncated_or_oversized_data() {
        let mut body = Vec::new();
        body.extend_from_slice(&3u32.to_le_bytes());
        body.extend_from_slice("日".as_bytes());
        assert_eq!(&*decode_response(&body, 1).unwrap()[0], "日");
        assert!(decode_response(&body[..6], 1).is_err());
        assert!(decode_response(&body, 2).is_err());
        assert!(decode_response(&body, 0).is_err());
        assert!(decode_response(&body, MAX_COUNT + 1).is_err());
    }
}
