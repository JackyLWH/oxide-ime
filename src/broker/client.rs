//! 沙盒宿主使用的字庫查詢接口。
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::identity;
use super::pipe::{client_pipe_name, open_client, pipe_name, read_all, write_all};
use super::protocol::{
    decode_response, decode_single, read_u32, Operation, Status, EXTENDED_MODES, LOOKUP_MODE_SHIFT,
    MAGIC, MAX_BODY, MAX_COUNT, MAX_PREFIX, RAW_STROKE_KEYS, STROKE_PAGE_SIZE, TIMEOUT,
};
use super::{ModeAction, Modes};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::dictionary::InputMode;
use crate::project_files;

fn request(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
) -> Result<(usize, Vec<u8>), String> {
    request_from(name, operation, flags, payload, None)
}

fn request_from(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
    expected_pid: Option<u32>,
) -> Result<(usize, Vec<u8>), String> {
    static FAILED: WarningLimit = WarningLimit::new();
    let started = Instant::now();
    let mut phase = 0;
    let result = exchange(name, operation, flags, payload, expected_pid, &mut phase);
    if result.is_ok() || FAILED.ready() {
        let (count, bytes) = result
            .as_ref()
            .map_or((0, 0), |(count, body)| (*count, body.len()));
        diagnostics::event(
            if result.is_ok() {
                Level::Detail
            } else {
                Level::Warning
            },
            "broker_client",
            "request",
            &[
                ("operation", operation as i64),
                ("phase", phase),
                ("ok", i64::from(result.is_ok())),
                ("response_count", count as i64),
                ("response_bytes", bytes as i64),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
    }
    result
}

fn exchange(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
    expected_pid: Option<u32>,
    phase: &mut i64,
) -> Result<(usize, Vec<u8>), String> {
    let clipboard = operation == Operation::ConvertClipboard;
    if payload.len() > MAX_BODY || (payload.len() > u16::MAX as usize && !clipboard) {
        return Err("查字要求過長".into());
    }
    let deadline = Instant::now()
        + if operation == Operation::Modes {
            if flags & !EXTENDED_MODES == 0 {
                Duration::from_millis(30)
            } else {
                Duration::from_millis(150)
            }
        } else if clipboard {
            Duration::from_secs(5)
        } else {
            TIMEOUT
        };
    *phase = 1;
    let pipe = open_client(name, deadline)?;
    *phase = 5;
    // 核對 Windows 回報的程序身分後才傳送編碼或剪貼簿內容。
    let _peer = identity::verify_server(&pipe, expected_pid)?;
    let extended = clipboard && payload.len() > u16::MAX as usize;
    let mut request = Vec::with_capacity(12 + if clipboard { 0 } else { payload.len() });
    request.extend_from_slice(MAGIC);
    request.push(flags);
    request.push(operation as u8);
    request.extend_from_slice(&(if extended { 0 } else { payload.len() as u16 }).to_le_bytes());
    if extended {
        request.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    }
    if !clipboard {
        request.extend_from_slice(payload);
    }
    *phase = 2;
    write_all(&pipe, &request, deadline)?;
    // 若服務已拒絕轉換，先嘗試讀回拒絕原因。
    let upload_error = clipboard
        .then(|| write_all(&pipe, payload, deadline).err())
        .flatten();
    let mut header = [0u8; 16];
    *phase = 3;
    if let Err(error) = read_all(&pipe, &mut header, deadline) {
        return Err(upload_error.unwrap_or(error));
    }
    if &header[..4] != MAGIC {
        return Err("字庫未能處理查詢".into());
    }
    let status = read_u32(&header[4..8]);
    if status != Status::Success as u32 {
        return Err(Status::message(status).into());
    }
    if let Some(error) = upload_error {
        return Err(error);
    }
    let count = read_u32(&header[8..12]) as usize;
    let length = read_u32(&header[12..16]) as usize;
    if length > MAX_BODY {
        return Err("候選資料過長".into());
    }
    let mut body = vec![0; length];
    *phase = 4;
    read_all(&pipe, &mut body, deadline)?;
    Ok((count, body))
}

pub(crate) struct RemoteCandidates {
    pub snapshot: u64,
    pub previews: Vec<Arc<str>>,
}

pub(crate) struct RemoteStrokePages {
    pub snapshot: u64,
    pub count: usize,
    page: Mutex<(usize, Vec<String>)>,
    ui_previews: OnceLock<Option<Vec<String>>>,
}

impl RemoteStrokePages {
    /// 宿主繪製時一次取得同一快照的全部預覽，供 COM getter 直接讀取。
    pub(crate) fn prepare_ui(&self) {
        self.ui_previews.get_or_init(|| {
            let mut payload = [0u8; 12];
            payload[..8].copy_from_slice(&self.snapshot.to_le_bytes());
            let (count, body) =
                request(client_pipe_name().ok()?, Operation::StrokePage, 1, &payload).ok()?;
            if count != self.count {
                return None;
            }
            Some(
                decode_response(&body, count)
                    .ok()?
                    .into_iter()
                    .map(str::to_owned)
                    .collect(),
            )
        });
    }

    pub(crate) fn ui_preview(&self, index: usize) -> Option<String> {
        if index >= self.count {
            return None;
        }
        // 未宣告 UI-less 的宿主也可能在 BeginUIElement 回呼主動索取資料。
        if index >= STROKE_PAGE_SIZE {
            self.prepare_ui();
        }
        self.preview(index)
    }

    pub(crate) fn preview(&self, index: usize) -> Option<String> {
        if index >= self.count {
            return None;
        }
        if let Some(Some(previews)) = self.ui_previews.get() {
            return previews.get(index).cloned();
        }
        let start = index / STROKE_PAGE_SIZE * STROKE_PAGE_SIZE;
        let mut page = self.page.lock().unwrap_or_else(|error| error.into_inner());
        if page.0 != start {
            let mut payload = [0u8; 12];
            payload[..8].copy_from_slice(&self.snapshot.to_le_bytes());
            payload[8..].copy_from_slice(&(start as u32).to_le_bytes());
            let data = client_pipe_name().and_then(|name| {
                request(name, Operation::StrokePage, 0, &payload)
                    .and_then(|(count, body)| decode_stroke_page(&body, count, self.count - start))
            });
            *page = (start, data.unwrap_or_default());
        }
        page.1.get(index - start).cloned()
    }
}

fn decode_stroke_page(body: &[u8], count: usize, remaining: usize) -> Result<Vec<String>, String> {
    if count != remaining.min(STROKE_PAGE_SIZE) {
        return Err("筆劃候選頁資料不完整".into());
    }
    Ok(decode_response(body, count)?
        .into_iter()
        .map(str::to_owned)
        .collect())
}

pub(crate) fn lookup_stroke_pages(
    code: &str,
    limit: bool,
    simplified: bool,
) -> Result<RemoteStrokePages, String> {
    if code.len() > MAX_PREFIX || !InputMode::Stroke.accepts_lookup(code.as_bytes()) {
        return Err("查字編碼無效".into());
    }
    let (count, body) = request(
        client_pipe_name()?,
        Operation::StrokePageLookup,
        u8::from(limit) | (u8::from(simplified) << 1),
        code.as_bytes(),
    )?;
    let header = body.get(..12).ok_or("候選資料不完整")?;
    let snapshot = u64::from_le_bytes(header[..8].try_into().expect("八位元組"));
    let total = read_u32(&header[8..]) as usize;
    if total > MAX_COUNT || (snapshot == 0) != (total == 0) {
        return Err("候選快照無效".into());
    }
    let page = decode_stroke_page(&body[12..], count, total)?;
    Ok(RemoteStrokePages {
        snapshot,
        count: total,
        page: Mutex::new((0, page)),
        ui_previews: OnceLock::new(),
    })
}

pub(crate) fn lookup(
    mode: InputMode,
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
    if !mode.accepts_lookup(prefix.as_bytes()) {
        return Err("查字編碼無效".into());
    }
    let mut flags =
        u8::from(limit) | (u8::from(simplified) << 1) | ((mode as u8) << LOOKUP_MODE_SHIFT);
    if mode == InputMode::Stroke {
        flags |= RAW_STROKE_KEYS;
    }
    let (count, body) = request(
        client_pipe_name()?,
        Operation::Lookup,
        flags,
        prefix.as_bytes(),
    )?;
    let snapshot = u64::from_le_bytes(
        body.get(..8)
            .ok_or("候選資料不完整")?
            .try_into()
            .expect("八位元組"),
    );
    if (snapshot == 0) != (count == 0) {
        return Err("候選快照無效".into());
    }
    let previews = decode_response(&body[8..], count)?
        .into_iter()
        .map(Arc::from)
        .collect();
    Ok(RemoteCandidates { snapshot, previews })
}

pub(crate) fn resolve(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(Operation::Resolve, snapshot, index, 0)
}

pub(crate) fn has_exact_code(code: &str, limit: bool) -> bool {
    client_pipe_name()
        .and_then(|name| {
            request(
                name,
                Operation::ExactCangjie,
                u8::from(limit),
                code.as_bytes(),
            )
        })
        .is_ok_and(|(count, body)| count == 0 && body == [1])
}

pub(crate) fn resolve_original(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(Operation::Resolve, snapshot, index, 1)
}

pub(crate) fn reverse(text: &str) -> Result<String, String> {
    if text.is_empty() || text.len() > MAX_PREFIX {
        return Ok(String::new());
    }
    let (count, body) = request(client_pipe_name()?, Operation::Reverse, 0, text.as_bytes())?;
    decode_single(&body, count, "反查字碼資料無效")
}

pub(crate) fn reverse_match(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(Operation::ReverseMatch, snapshot, index, 0)
}

pub(crate) fn modes(action: ModeAction) -> Result<Modes, String> {
    mode_request(client_pipe_name()?, action, None)
}

pub(crate) fn clipboard_enabled() -> bool {
    client_pipe_name()
        .and_then(|name| request(name, Operation::PermissionStatus, 0, &[]))
        .is_ok_and(|(count, body)| count == 0 && body == [1])
}

fn mode_request(
    name: &[u16],
    action: ModeAction,
    expected_pid: Option<u32>,
) -> Result<Modes, String> {
    let (count, body) = request_from(
        name,
        Operation::Modes,
        (action as u8) | EXTENDED_MODES,
        &[],
        expected_pid,
    )?;
    match body.as_slice() {
        [bits @ 0..=95] if count == 0 => Ok(Modes::from_bits(u32::from(*bits))),
        _ => Err("輸入模式狀態無效".into()),
    }
}

fn phonetic_request(
    operation: Operation,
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
    phonetic_request(Operation::Jyutping, u8::from(exact), code)
}

pub(crate) fn homophones(text: &str, tone: usize) -> Result<Vec<(String, String)>, String> {
    phonetic_request(
        Operation::Homophones,
        tone.min(u8::MAX as usize) as u8,
        text,
    )
}

pub(crate) fn convert_clipboard(text: &str) -> Result<String, String> {
    if text.is_empty() {
        return Err("剪貼簿文字為空".into());
    }
    let (count, body) = request(
        client_pipe_name()?,
        Operation::ConvertClipboard,
        0,
        text.as_bytes(),
    )?;
    decode_single(&body, count, "轉換結果無效")
}

fn snapshot_text(
    operation: Operation,
    snapshot: u64,
    index: u32,
    flags: u8,
) -> Result<String, String> {
    let mut payload = [0u8; 12];
    payload[..8].copy_from_slice(&snapshot.to_le_bytes());
    payload[8..].copy_from_slice(&index.to_le_bytes());
    let (count, body) = request(client_pipe_name()?, operation, flags, &payload)?;
    decode_single(&body, count, "選取的候選無效")
}

pub(crate) fn check(expected_pid: Option<u32>) -> Result<(), String> {
    let name = pipe_name(&project_files::executable_root()?)?;
    mode_request(&name, ModeAction::Read, expected_pid).map(|_| ())
}
