//! 沙盒宿主使用的字庫查詢接口。
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::identity;
use super::pipe::{client_pipe_name, open_client, pipe_name, read_all, write_all, TransferError};
use super::protocol::{
    decode_response, decode_single, encode_lookup_context, read_u32, split_texts, Operation,
    Status, HOMOPHONE_NO_FUZZY, INDEPENDENT_MODES, JYUTPING_MATCH_ORDER, JYUTPING_NO_FUZZY,
    JYUTPING_READINGS, LOOKUP_MODE_SHIFT, MAGIC, MAX_BODY, MAX_COUNT, MAX_PREFIX, MAX_SMART_BASE,
    MAX_SMART_BODY, MAX_SMART_CANDIDATES, MAX_SMART_REQUEST, RAW_STROKE_KEYS, SMART_TIMEOUT,
    STROKE_PAGE_SIZE, TIMEOUT,
};
use super::smart::Options as SmartOptions;
use super::{ModeAction, Modes, SmartResponse};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::dictionary::{InputMode, JyutpingMatches};
use crate::homophone::{valid_syllable, JyutpingCandidate};
use crate::project_files;
use crate::smart::{CandidateContext, Decoded, Request, SearchLimit, MAX_RESULTS};

enum RequestError {
    ResponseTimeout,
    Failed(String),
}

impl RequestError {
    fn response(error: TransferError) -> Self {
        match error {
            TransferError::TimedOut => Self::ResponseTimeout,
            TransferError::Failed(message) => Self::Failed(message),
        }
    }
}

impl From<RequestError> for String {
    fn from(error: RequestError) -> Self {
        match error {
            RequestError::ResponseTimeout => TransferError::TimedOut.into(),
            RequestError::Failed(message) => message,
        }
    }
}

fn request(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
) -> Result<(usize, Vec<u8>), String> {
    request_from(name, operation, flags, payload, None)
}

fn request_lookup_extension(
    operation: Operation,
    extended: (u8, &[u8]),
    original: (u8, &[u8]),
) -> Result<(usize, Vec<u8>), String> {
    let name = client_pipe_name()?;
    let attempt = |(flags, payload), timeout| {
        request_with_timeout(name, operation, flags, payload, None, timeout)
    };
    let deadline = Instant::now() + TIMEOUT;
    match attempt(extended, TIMEOUT) {
        Err(RequestError::Failed(_)) if Instant::now() < deadline => {
            // 覆蓋安裝期間，舊 Broker 仍可回傳沒有新資料的原候選。
            attempt(original, deadline.saturating_duration_since(Instant::now()))
        }
        result => result,
    }
    .map_err(String::from)
}

fn request_from(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
    expected_pid: Option<u32>,
) -> Result<(usize, Vec<u8>), String> {
    let timeout = match operation {
        Operation::Modes if flags & !INDEPENDENT_MODES == 0 => Duration::from_millis(30),
        Operation::Modes => Duration::from_millis(150),
        Operation::ConvertClipboard => Duration::from_secs(5),
        _ => TIMEOUT,
    };
    request_with_timeout(name, operation, flags, payload, expected_pid, timeout)
        .map_err(String::from)
}

fn request_with_timeout(
    name: &[u16],
    operation: Operation,
    flags: u8,
    payload: &[u8],
    expected_pid: Option<u32>,
    timeout: Duration,
) -> Result<(usize, Vec<u8>), RequestError> {
    static FAILED: WarningLimit = WarningLimit::new();
    let started = Instant::now();
    let deadline = started + timeout;
    let mut phase = 0;
    let result = exchange(
        name,
        operation,
        flags,
        payload,
        expected_pid,
        deadline,
        &mut phase,
    );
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
    deadline: Instant,
    phase: &mut i64,
) -> Result<(usize, Vec<u8>), RequestError> {
    let clipboard = operation == Operation::ConvertClipboard;
    let smart = operation == Operation::SmartLookup;
    if payload.len() > MAX_BODY || (payload.len() > u16::MAX as usize && !clipboard) {
        return Err(RequestError::Failed("查字要求過長".into()));
    }
    *phase = 1;
    let pipe = open_client(name, deadline).map_err(RequestError::Failed)?;
    *phase = 5;
    // 核對 Windows 回報的程序身分後才傳送編碼或剪貼簿內容。
    let _peer = identity::verify_server(&pipe, expected_pid).map_err(RequestError::Failed)?;
    if smart && Instant::now() >= deadline {
        return Err(RequestError::Failed("智能組句查詢逾時".into()));
    }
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
    write_all(&pipe, &request, deadline).map_err(|error| RequestError::Failed(error.into()))?;
    // 服務可能在接收文字前回報超出限制，先嘗試讀回狀態。
    let upload_error = clipboard
        .then(|| write_all(&pipe, payload, deadline).err())
        .flatten();
    let mut header = [0u8; 16];
    let response_error = |error| {
        if smart && Instant::now() >= deadline {
            RequestError::ResponseTimeout
        } else {
            RequestError::response(error)
        }
    };
    *phase = 3;
    if let Err(error) = read_all(&pipe, &mut header, deadline) {
        return Err(match upload_error {
            Some(error) => RequestError::Failed(error.into()),
            None => response_error(error),
        });
    }
    if &header[..4] != MAGIC {
        return Err(RequestError::Failed("字庫未能處理查詢".into()));
    }
    let status = read_u32(&header[4..8]);
    if status != Status::Success as u32 {
        return Err(RequestError::Failed(Status::message(status).into()));
    }
    if let Some(error) = upload_error {
        return Err(RequestError::Failed(error.into()));
    }
    let count = read_u32(&header[8..12]) as usize;
    let length = read_u32(&header[12..16]) as usize;
    if length > if smart { MAX_SMART_BODY } else { MAX_BODY } {
        return Err(RequestError::Failed("候選資料過長".into()));
    }
    let mut body = vec![0; length];
    *phase = 4;
    read_all(&pipe, &mut body, deadline).map_err(response_error)?;
    if smart && Instant::now() >= deadline {
        return Err(RequestError::ResponseTimeout);
    }
    Ok((count, body))
}

pub(crate) struct RemoteCandidates {
    pub snapshot: u64,
    pub entries: Vec<Arc<str>>,
}

pub(crate) struct RemoteStrokePages {
    pub snapshot: u64,
    pub count: usize,
    page: Mutex<CachedStrokePage>,
    ui_previews: OnceLock<Vec<String>>,
    ui_request: Mutex<StrokePreviewRequest>,
}

#[derive(Default)]
struct CachedStrokePage {
    start: usize,
    previews: Option<Vec<String>>,
    request: StrokePreviewRequest,
}

const STROKE_PREVIEW_RETRY_DELAY: Duration = Duration::from_millis(100);
const STROKE_PREVIEW_RETRY_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Default)]
enum StrokePreviewRequest {
    #[default]
    First,
    RetryAt(Instant),
    Finished,
}

impl StrokePreviewRequest {
    fn load(
        &mut self,
        fetch: impl FnOnce(Duration) -> Result<Vec<String>, String>,
    ) -> Option<Vec<String>> {
        let (timeout, first) = match *self {
            Self::First => (TIMEOUT, true),
            Self::RetryAt(at) if Instant::now() >= at => (STROKE_PREVIEW_RETRY_TIMEOUT, false),
            _ => return None,
        };
        let previews = fetch(timeout).ok();
        *self = if first && previews.is_none() {
            Self::RetryAt(Instant::now() + STROKE_PREVIEW_RETRY_DELAY)
        } else {
            Self::Finished
        };
        previews
    }
}

impl RemoteStrokePages {
    /// 宿主繪製時一次取得同一快照的全部預覽，供 COM getter 直接讀取。
    pub(crate) fn prepare_ui(&self) {
        if self.ui_previews.get().is_some() {
            return;
        }
        let Ok(mut request) = self.ui_request.try_lock() else {
            return;
        };
        // 舊版服務可能直接關閉連線，與暫時斷線無法區分。每個快照只再短暫嘗試一次。
        if let Some(previews) = request.load(|timeout| self.request_previews(0, true, timeout)) {
            let _ = self.ui_previews.set(previews);
        }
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
        if let Some(previews) = self.ui_previews.get() {
            return previews.get(index).cloned();
        }
        let start = index / STROKE_PAGE_SIZE * STROKE_PAGE_SIZE;
        let mut page = self.page.lock().unwrap_or_else(|error| error.into_inner());
        if page.start != start {
            *page = CachedStrokePage {
                start,
                ..CachedStrokePage::default()
            };
        }
        if page.previews.is_none() {
            page.previews = page
                .request
                .load(|timeout| self.request_previews(start, false, timeout));
        }
        page.previews.as_ref()?.get(index - start).cloned()
    }

    fn request_previews(
        &self,
        start: usize,
        all: bool,
        timeout: Duration,
    ) -> Result<Vec<String>, String> {
        let mut payload = [0u8; 12];
        payload[..8].copy_from_slice(&self.snapshot.to_le_bytes());
        payload[8..].copy_from_slice(&(start as u32).to_le_bytes());
        let (count, body) = request_with_timeout(
            client_pipe_name()?,
            Operation::StrokePage,
            u8::from(all),
            &payload,
            None,
            timeout,
        )
        .map_err(String::from)?;
        let expected = if all {
            self.count
        } else {
            (self.count - start).min(STROKE_PAGE_SIZE)
        };
        decode_stroke_previews(&body, count, expected)
    }
}

fn decode_stroke_previews(
    body: &[u8],
    count: usize,
    expected: usize,
) -> Result<Vec<String>, String> {
    if count != expected {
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
    history: CandidateContext,
) -> Result<RemoteStrokePages, String> {
    if code.len() > MAX_PREFIX || !InputMode::Stroke.accepts_lookup(code.as_bytes()) {
        return Err("查字編碼無效".into());
    }
    let (flags, payload) =
        encode_lookup_context(u8::from(limit) | (u8::from(simplified) << 1), code, history);
    let (count, body) = request(
        client_pipe_name()?,
        Operation::StrokePageLookup,
        flags,
        &payload,
    )?;
    let header = body.get(..12).ok_or("候選資料不完整")?;
    let snapshot = u64::from_le_bytes(header[..8].try_into().expect("八位元組"));
    let total = read_u32(&header[8..]) as usize;
    if total > MAX_COUNT || (snapshot == 0) != (total == 0) {
        return Err("候選快照無效".into());
    }
    let page = decode_stroke_previews(&body[12..], count, total.min(STROKE_PAGE_SIZE))?;
    Ok(RemoteStrokePages {
        snapshot,
        count: total,
        page: Mutex::new(CachedStrokePage {
            start: 0,
            previews: Some(page),
            request: StrokePreviewRequest::Finished,
        }),
        ui_previews: OnceLock::new(),
        ui_request: Mutex::new(StrokePreviewRequest::First),
    })
}

pub(crate) fn lookup(
    mode: InputMode,
    prefix: &str,
    limit: bool,
    simplified: bool,
    history: CandidateContext,
) -> Result<RemoteCandidates, String> {
    if prefix.len() > MAX_PREFIX {
        return Ok(RemoteCandidates {
            snapshot: 0,
            entries: Vec::new(),
        });
    }
    if mode == InputMode::Jyutping || !mode.accepts_lookup(prefix.as_bytes()) {
        return Err("查字編碼無效".into());
    }
    let flags = u8::from(limit) | (u8::from(simplified) << 1) | ((mode as u8) << LOOKUP_MODE_SHIFT);
    let original_flags = flags | (u8::from(mode == InputMode::Stroke) * RAW_STROKE_KEYS);
    let (flags, payload) = encode_lookup_context(original_flags, prefix, history);
    let (count, body) =
        if matches!(mode, InputMode::Cangjie | InputMode::Quick) && !history.is_empty() {
            request_lookup_extension(
                Operation::Lookup,
                (flags, &payload),
                (original_flags, prefix.as_bytes()),
            )
        } else {
            request(client_pipe_name()?, Operation::Lookup, flags, &payload)
        }?;
    decode_candidates(&body, count, 0)
}

fn decode_candidates(
    body: &[u8],
    count: usize,
    reserved_bytes: usize,
) -> Result<RemoteCandidates, String> {
    let (token, body) = body.split_at_checked(8).ok_or("候選資料不完整")?;
    let snapshot = u64::from_le_bytes(token.try_into().expect("八位元組"));
    if (snapshot == 0) != (count == 0) {
        return Err("候選快照無效".into());
    }
    let text = body.get(reserved_bytes..).ok_or("候選資料不完整")?;
    let entries = decode_response(text, count)?
        .into_iter()
        .map(Arc::from)
        .collect();
    Ok(RemoteCandidates { snapshot, entries })
}

pub(crate) fn resolve(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(Operation::Resolve, snapshot, index, 0)
}

pub(crate) fn resolve_original(snapshot: u64, index: u32) -> Result<String, String> {
    snapshot_text(Operation::Resolve, snapshot, index, 1)
}

pub(crate) fn reverse(text: &str, mode: InputMode) -> Result<String, String> {
    if text.is_empty() || text.len() > MAX_PREFIX {
        return Ok(String::new());
    }
    let (count, body) = request(
        client_pipe_name()?,
        Operation::Reverse,
        mode as u8,
        text.as_bytes(),
    )?;
    decode_single(&body, count, "反查字碼資料無效")
}

pub(crate) fn reverse_match(snapshot: u64, index: u32, mode: InputMode) -> Result<String, String> {
    snapshot_text(
        Operation::ReverseMatch,
        snapshot,
        index,
        u8::from(mode != InputMode::Cangjie),
    )
}

pub(crate) fn modes(action: ModeAction) -> Result<Modes, String> {
    mode_request(client_pipe_name()?, action, None)
}

fn mode_request(
    name: &[u16],
    action: ModeAction,
    expected_pid: Option<u32>,
) -> Result<Modes, String> {
    let (count, body) = request_from(
        name,
        Operation::Modes,
        (action as u8) | INDEPENDENT_MODES,
        &[],
        expected_pid,
    )?;
    match body.as_slice() {
        [bits] if count == 0 && bits & 0x10 == 0 => Ok(Modes::from_modern_byte(*bits)),
        [_, _, _, _] if count == 0 => Ok(Modes::from_bits(read_u32(&body))),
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

pub(crate) fn jyutping(
    code: &str,
    use_fuzzy: bool,
    limit: bool,
    simplified: bool,
    context: CandidateContext,
) -> Result<JyutpingMatches<RemoteCandidates>, String> {
    let flags = u8::from(limit)
        | (u8::from(simplified) << 1)
        | (u8::from(!use_fuzzy) * JYUTPING_NO_FUZZY)
        | JYUTPING_MATCH_ORDER;
    let (extended, payload) = encode_lookup_context(flags | JYUTPING_READINGS, code, context);
    let (count, body) = request_lookup_extension(
        Operation::JyutpingLookup,
        (extended, &payload),
        (flags, code.as_bytes()),
    )?;
    decode_jyutping_candidates(&body, count)
}

fn decode_jyutping_candidates(
    body: &[u8],
    count: usize,
) -> Result<JyutpingMatches<RemoteCandidates>, String> {
    let (body, order) = body
        .split_last_chunk::<8>()
        .ok_or("粵拼候選排序資料不完整")?;
    let ordinary_exact = read_u32(&order[..4]) as usize;
    let custom_exact = read_u32(&order[4..]) as usize;
    let (header, body) = body.split_at_checked(8).ok_or("粵拼候選資料不完整")?;
    let private_count = read_u32(&header[..4]) as usize;
    let private_size = read_u32(&header[4..]) as usize;
    let ordinary_count = count.checked_sub(private_count).ok_or("粵拼候選數量無效")?;
    if count > MAX_COUNT || ordinary_exact > ordinary_count || custom_exact > private_count {
        return Err("粵拼候選數量無效".into());
    }
    let (private, ordinary) = body
        .split_at_checked(private_size)
        .ok_or("粵拼候選資料不完整")?;
    let (texts, readings) = split_texts(ordinary, ordinary_count)?;
    let readings = if readings.is_empty() {
        Vec::new()
    } else {
        decode_response(readings, ordinary_count)?
    };
    if readings
        .iter()
        .any(|reading| !reading.is_empty() && !valid_syllable(reading))
    {
        return Err("粵拼候選讀音無效".into());
    }
    let ordinary = texts
        .into_iter()
        .enumerate()
        .map(|(index, text)| JyutpingCandidate {
            text: Arc::from(text),
            reading: readings
                .get(index)
                .filter(|reading| !reading.is_empty())
                .map(|&reading| Arc::from(reading)),
        })
        .collect();
    Ok(JyutpingMatches {
        ordinary,
        custom: decode_candidates(private, private_count, private_count)?,
        ordinary_exact,
        custom_exact,
    })
}

pub(crate) fn smart_lookup(
    mode: InputMode,
    query: &Request,
    use_fuzzy: bool,
    limit: bool,
    simplified: bool,
) -> Result<SmartResponse, String> {
    let flags = SmartOptions {
        mode,
        use_fuzzy,
        limit,
        simplified,
    }
    .flags()?;
    if !query.valid(mode) {
        return Err("智能組句編碼或範圍無效".into());
    }
    let payload = serde_json::to_vec(query).map_err(|_| "智能組句查詢格式無效")?;
    if payload.len() > MAX_SMART_REQUEST {
        return Err("智能組句查詢過長".into());
    }
    let result = request_with_timeout(
        client_pipe_name()?,
        Operation::SmartLookup,
        flags,
        &payload,
        None,
        SMART_TIMEOUT,
    );
    decode_smart_reply(mode, query, result)
}

fn decode_smart_reply(
    mode: InputMode,
    query: &Request,
    result: Result<(usize, Vec<u8>), RequestError>,
) -> Result<SmartResponse, String> {
    match result {
        Ok((count, body)) => decode_smart_candidates(mode, query, &body, count),
        // 只有已送出查詢之後等覆逾時，先算用盡組句預算。
        Err(RequestError::ResponseTimeout) => Ok(SmartResponse {
            base: None,
            decoded: Decoded::Exhausted(SearchLimit::Time),
        }),
        Err(error) => Err(error.into()),
    }
}

fn decode_smart_candidates(
    mode: InputMode,
    query: &Request,
    body: &[u8],
    count: usize,
) -> Result<SmartResponse, String> {
    let (header, body) = body.split_at_checked(8).ok_or("智能組句資料不完整")?;
    let base_size = read_u32(&header[..4]) as usize;
    let custom_exact = read_u32(&header[4..]) as usize;
    if base_size > MAX_SMART_BASE || count > MAX_COUNT || custom_exact > count {
        return Err("智能組句普通候選資料無效".into());
    }
    let (base, json) = body
        .split_at_checked(base_size)
        .ok_or("智能組句資料不完整")?;
    if json.len() > MAX_SMART_CANDIDATES {
        return Err("智能組句資料過長".into());
    }
    let base = if base.is_empty() && count == 0 {
        None
    } else if query.include_base
        && query.position.is_none()
        && mode.accepts_lookup(query.code.as_bytes())
    {
        Some(match mode {
            InputMode::Cangjie | InputMode::Quick => JyutpingMatches {
                ordinary: Vec::new(),
                custom: decode_candidates(base, count, 0)?,
                ordinary_exact: 0,
                custom_exact,
            },
            InputMode::Jyutping if custom_exact == 0 => decode_jyutping_candidates(base, count)?,
            _ => return Err("智能組句普通候選資料無效".into()),
        })
    } else {
        return Err("智能組句普通候選資料無效".into());
    };
    let decoded: Decoded = serde_json::from_slice(json).map_err(|_| "智能組句資料無效")?;
    if matches!(&decoded, Decoded::InvalidTail { prefix } if !prefix.valid_prefix(query)) {
        return Err("智能組句前段範圍無效".into());
    }
    let candidates = decoded.candidates();
    if candidates.len() > MAX_RESULTS || candidates.iter().any(|candidate| !candidate.valid(query))
    {
        return Err("智能組句候選資料無效".into());
    }
    if matches!(decoded, Decoded::Exhausted(_)) && base.is_some() {
        return Err("智能組句超限回應含有候選".into());
    }
    Ok(SmartResponse { base, decoded })
}

pub(crate) fn homophones(
    text: &str,
    tone: usize,
    use_fuzzy: bool,
) -> Result<Vec<(String, String)>, String> {
    let tone = tone.min((HOMOPHONE_NO_FUZZY - 1) as usize) as u8;
    let flags = tone | (u8::from(!use_fuzzy) * HOMOPHONE_NO_FUZZY);
    phonetic_request(Operation::Homophones, flags, text)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_response_distinguishes_search_timeout_from_no_candidates() {
        let query = Request {
            code: "onfvnd".into(),
            locked: Vec::new(),
            position: None,
            include_base: false,
            include_readings: false,
            ..Request::default()
        };
        for (body, expired) in [(b"\"time\"".as_slice(), true), (b"[]", false)] {
            let mut response = vec![0; 8];
            response.extend_from_slice(body);
            let decoded = decode_smart_candidates(InputMode::Cangjie, &query, &response, 0)
                .unwrap()
                .decoded;
            assert_eq!(matches!(decoded, Decoded::Exhausted(_)), expired);
        }
    }

    #[test]
    fn smart_response_timeout_and_disconnection_are_distinct() {
        let query = Request {
            code: "neihou".into(),
            ..Request::default()
        };
        let timeout = decode_smart_reply(
            InputMode::Jyutping,
            &query,
            Err(RequestError::ResponseTimeout),
        )
        .unwrap();
        assert!(matches!(
            timeout.decoded,
            Decoded::Exhausted(SearchLimit::Time)
        ));
        assert!(timeout.base.is_none());

        assert!(decode_smart_reply(
            InputMode::Jyutping,
            &query,
            Err(RequestError::Failed("無法連線".into())),
        )
        .is_err());
    }

    #[test]
    fn smart_lookup_returns_quick_exact_matches_from_the_same_snapshot() {
        let mut base = 40u64.to_le_bytes().to_vec();
        super::super::protocol::add_text(&mut base, "私人詞條").unwrap();
        super::super::protocol::add_text(&mut base, "預測").unwrap();
        let mut body = (base.len() as u32).to_le_bytes().to_vec();
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&base);
        body.extend_from_slice(b"[]");
        let request = Request {
            code: "ofvd".into(),
            locked: Vec::new(),
            position: None,
            include_base: true,
            include_readings: false,
            ..Request::default()
        };
        let response = decode_smart_candidates(InputMode::Quick, &request, &body, 2).unwrap();
        let base = response.base.unwrap();
        assert_eq!(base.custom.snapshot, 40);
        assert_eq!(base.custom_exact, 1);
        assert_eq!(&*base.custom.entries[0], "私人詞條");
        body[4] = 3;
        assert!(decode_smart_candidates(InputMode::Quick, &request, &body, 2).is_err());
    }

    #[test]
    fn smart_lookup_rejects_candidates_outside_the_request() {
        let mut body = vec![0; 8];
        body.extend_from_slice(
            r#"[{"text":"日","parts":[{"start":5,"end":6,"original":"日"}],"direct":false,"prediction":false}]"#
                .as_bytes(),
        );
        let request = Request {
            code: "ofvd".into(),
            locked: Vec::new(),
            position: None,
            include_base: false,
            include_readings: false,
            ..Request::default()
        };
        assert!(decode_smart_candidates(InputMode::Quick, &request, &body, 0).is_err());
    }
}
