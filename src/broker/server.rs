//! 在同一登入工作階段處理查詢並持有候選快照。
use std::borrow::Cow;
use std::collections::VecDeque;
use std::os::windows::io::OwnedHandle;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::identity;
use super::modes::{ModeAction, ModeStore};
use super::pipe::{
    client_process, connect, create_pipe, create_stop_event, make_security, pipe_name, project_id,
    read_all, request_stop, stopped, write_all, Raw,
};
use super::protocol::{
    add_text, decode_lookup_context, read_u32, Operation, Status, CLIPBOARD_T2S,
    HOMOPHONE_NO_FUZZY, INDEPENDENT_MODES, JYUTPING_NO_FUZZY, JYUTPING_ORDER_AND_READINGS,
    LOOKUP_CONTEXT, LOOKUP_MODE_SHIFT, MAGIC, MAX_BODY, MAX_CONTEXT_REQUEST, MAX_COUNT, MAX_PREFIX,
    MAX_SMART_BASE, MAX_SMART_REQUEST, RAW_STROKE_KEYS, SMART_REPLY_RESERVE, SMART_SERVER_TIMEOUT,
    STROKE_PAGE_SIZE,
};
use super::smart::{
    write_response as write_smart_response, Cache as SmartCache, Options as SmartOptions,
};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::dictionary::{
    stroke_code_for_key, Dictionaries, Dictionary, DictionaryMatch, DictionaryStore, InputMode,
};
use crate::engine::preview;
use crate::homophone::Fuzzy;
use crate::project_files;
use crate::simplify::{self, Converter};
use crate::smart::{CandidateContext, Decoded, Request as SmartRequest};

const MAX_CLIENTS: usize = 8;
const PER_PROCESS: usize = MAX_CLIENTS / 2;

#[derive(Default, Clone)]
struct Slots(Arc<Mutex<Vec<u32>>>);

struct Slot {
    slots: Slots,
    pid: u32,
}

impl Slots {
    fn acquire(&self, pid: u32) -> Option<Slot> {
        let mut active = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if pid == 0
            || active.len() >= MAX_CLIENTS
            || active.iter().filter(|&&p| p == pid).count() >= PER_PROCESS
        {
            return None;
        }
        active.push(pid);
        Some(Slot {
            slots: self.clone(),
            pid,
        })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut active = self.slots.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = active.iter().position(|&pid| pid == self.pid) {
            active.swap_remove(i);
        }
    }
}

const MAX_CLIPBOARD_BYTES_IN_FLIGHT: usize = 2 * MAX_BODY;
const MAX_SNAPSHOTS: usize = 512;
const MAX_SNAPSHOT_INDICES: usize = 2_000_000;
const MAX_CLIENT_SNAPSHOTS: usize = 32;
const MAX_CLIENT_INDICES: usize = MAX_SNAPSHOT_INDICES / 4;
const SNAPSHOT_TTL: Duration = Duration::from_secs(3600);

#[link(name = "bcrypt")]
extern "system" {
    fn BCryptGenRandom(algorithm: Raw, buffer: *mut u8, length: u32, flags: u32) -> i32;
}

#[derive(Clone, PartialEq, Eq)]
struct Client {
    process: u32,
    sid: Option<String>,
}

struct Snapshot {
    token: u64,
    client: Client,
    created: Instant,
    mode: InputMode,
    dictionary: Arc<Dictionary>,
    matches: Box<[DictionaryMatch]>,
    converter: Option<Arc<Converter>>,
}

struct BrokerState {
    owner: String,
    binaries: std::path::PathBuf,
    dictionary: Arc<Mutex<DictionaryStore>>,
    smart: SmartCache,
    snapshots: Mutex<VecDeque<Arc<Snapshot>>>,
    modes: Mutex<ModeStore>,
    clipboard_bytes: AtomicUsize,
}

struct LookupQuery<'a> {
    code: &'a str,
    flags: u8,
    mode: InputMode,
    operation: Operation,
    candidate_context: CandidateContext,
}

struct ClipboardReservation<'a> {
    in_flight: &'a AtomicUsize,
    bytes: usize,
}

impl<'a> ClipboardReservation<'a> {
    fn acquire(in_flight: &'a AtomicUsize, bytes: usize) -> Option<Self> {
        let mut current = in_flight.load(Ordering::Relaxed);
        loop {
            let total = current
                .checked_add(bytes)
                .filter(|&n| n <= MAX_CLIPBOARD_BYTES_IN_FLIGHT)?;
            match in_flight.compare_exchange_weak(
                current,
                total,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(Self { in_flight, bytes }),
                Err(used) => current = used,
            }
        }
    }
}

impl Drop for ClipboardReservation<'_> {
    fn drop(&mut self) {
        self.in_flight.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

impl Snapshot {
    fn available_to(&self, client: &Client) -> bool {
        self.client == *client && self.created.elapsed() < SNAPSHOT_TTL
    }

    fn write_previews(
        &self,
        matches: &[DictionaryMatch],
        body: &mut Vec<u8>,
    ) -> Result<usize, String> {
        for &item in matches {
            let text = self.dictionary.text(item, self.converter.as_deref());
            if self.dictionary.command(item).is_some() {
                add_text(body, &text)?;
            } else {
                add_text(body, &preview(&text, self.mode))?;
            }
        }
        Ok(matches.len())
    }
}

impl BrokerState {
    fn dictionary(&self, mode: InputMode) -> Result<Arc<Dictionary>, String> {
        self.dictionary
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .dictionaries(mode)?
            .table(mode)
            .cloned()
            .ok_or_else(|| "找不到反查字庫".into())
    }

    fn lookup(
        &self,
        client: &Client,
        query: LookupQuery<'_>,
        body: &mut Vec<u8>,
    ) -> Result<usize, String> {
        let jyutping = query.operation == Operation::JyutpingLookup;
        let (dictionaries, fuzzy) = {
            let mut store = self
                .dictionary
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            (
                store.dictionaries(query.mode)?,
                jyutping.then(|| store.fuzzy()),
            )
        };
        let converter = (query.flags & 2 != 0).then(simplify::current);
        let (count, _) = self.lookup_snapshot(
            client,
            query,
            &dictionaries,
            fuzzy.as_deref(),
            converter,
            body,
        )?;
        Ok(count)
    }

    fn lookup_snapshot(
        &self,
        client: &Client,
        query: LookupQuery<'_>,
        dictionaries: &Dictionaries,
        fuzzy: Option<&Fuzzy>,
        converter: Option<Arc<Converter>>,
        body: &mut Vec<u8>,
    ) -> Result<(usize, usize), String> {
        let LookupQuery {
            code,
            flags,
            mode,
            operation,
            candidate_context,
        } = query;
        let words = if !candidate_context.is_empty()
            && mode != InputMode::Cangjie
            && self
                .modes
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .apply(ModeAction::Read)?
                .prediction
                .context_enabled(mode)
        {
            self.smart
                .get()
                .and_then(|ready| {
                    ready
                        .decoder
                        .as_ref()
                        .map(|d| d.next_letters(candidate_context))
                })
                .unwrap_or_default()
        } else {
            Default::default()
        };
        let scores = crate::smart::ContextScores::current(candidate_context, words);
        let jyutping = fuzzy.is_some();
        let dictionary = dictionaries.table(mode).ok_or("無法讀取筆劃字庫")?.clone();
        let limit = flags & 1 != 0;
        let (ordinary, match_order, mut matches) = if let Some(fuzzy) = fuzzy {
            let result = dictionaries.jyutping(
                fuzzy,
                code,
                flags & JYUTPING_NO_FUZZY == 0,
                limit,
                converter.as_deref(),
                scores.as_ref(),
            );
            (
                Some(result.ordinary),
                (result.ordinary_exact, result.custom_exact),
                result.custom,
            )
        } else {
            (
                None,
                (0, 0),
                dictionary.lookup_with_prediction(
                    mode,
                    code,
                    limit,
                    converter.as_deref(),
                    &dictionaries.ranking,
                    scores.as_ref(),
                ),
            )
        };
        let paged = operation == Operation::StrokePageLookup;
        if paged {
            // 分頁預覽不會在宿主內展開動態指令。
            matches.retain(|item| dictionary.command(*item).is_none());
        }
        let count = matches.len();
        let ordinary_count = ordinary.as_ref().map_or(0, Vec::len);
        if count + ordinary_count > MAX_COUNT {
            return Err("候選數量過多".into());
        }
        let non_jyutping_exact = if operation == Operation::SmartLookup && !jyutping {
            dictionary.exact_match_count(mode, &matches, code)
        } else {
            0
        };
        let mut snapshot = Snapshot {
            token: 0,
            client: client.clone(),
            created: Instant::now(),
            mode,
            dictionary,
            // 快照按去重後嘅項數計算上限，唔保留查詢時嘅多餘容量。
            matches: matches.into_boxed_slice(),
            converter,
        };
        // 粵拼同時回傳普通候選及自訂詞條快照。只有自訂詞條需要另行取出全文。
        let snapshot_start = if jyutping { 8 } else { 0 };
        body.resize(snapshot_start + 8, 0);
        if paged {
            body.extend_from_slice(&(count as u32).to_le_bytes());
        }
        let page_end = if paged {
            count.min(STROKE_PAGE_SIZE)
        } else {
            count
        };
        snapshot.write_previews(&snapshot.matches[..page_end], body)?;
        if count > 0 {
            // 預覽已序列化，持鎖期間只管理快照，其他客戶可同時查字。
            let mut snapshots = self
                .snapshots
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            let now = Instant::now();
            snapshots.retain(|snapshot| now.duration_since(snapshot.created) < SNAPSHOT_TTL);
            let token = loop {
                let token = new_snapshot_token()?;
                if !snapshots.iter().any(|entry| entry.token == token) {
                    break token;
                }
            };
            trim_snapshots(&mut snapshots, client, count);
            snapshot.token = token;
            snapshots.push_back(Arc::new(snapshot));
            body[snapshot_start..snapshot_start + 8].copy_from_slice(&token.to_le_bytes());
        }
        if let Some(ordinary) = ordinary {
            let private_size = (body.len() - snapshot_start) as u32;
            body[..4].copy_from_slice(&(count as u32).to_le_bytes());
            body[4..8].copy_from_slice(&private_size.to_le_bytes());
            for item in &ordinary {
                add_text(body, &item.text)?;
            }
            for item in ordinary {
                add_text(body, &item.reading)?;
            }
            body.extend_from_slice(&(match_order.0 as u32).to_le_bytes());
            body.extend_from_slice(&(match_order.1 as u32).to_le_bytes());
        }
        Ok((page_end + ordinary_count, non_jyutping_exact))
    }

    fn smart_lookup(
        &self,
        client: &Client,
        options: SmartOptions,
        request: SmartRequest,
        deadline: Instant,
        body: &mut Vec<u8>,
    ) -> Result<usize, String> {
        let started = Instant::now();
        let mode = options.mode;
        let ready = self.smart.get().ok_or("字庫正在載入")?;
        let decoder = ready.decoder.as_deref();
        // 為序列化及管道回應保留時間，即使超限也能送出狀態。
        let search_deadline = deadline - SMART_REPLY_RESERVE;
        let converter = options.simplified.then(|| ready.converter.clone());
        let mut base = Vec::new();
        let (count, custom_exact) = if Instant::now() < search_deadline
            && request.include_base
            && request.position.is_none()
            && request.code.len() <= MAX_PREFIX
            && mode.accepts_lookup(request.code.as_bytes())
        {
            let flags =
                u8::from(options.limit) | (u8::from(!options.use_fuzzy) * JYUTPING_NO_FUZZY);
            let query = LookupQuery {
                code: &request.code,
                flags,
                mode,
                operation: Operation::SmartLookup,
                candidate_context: request.context,
            };
            let stats = self.lookup_snapshot(
                client,
                query,
                &ready.tables,
                (mode == InputMode::Jyutping).then_some(ready.fuzzy.as_ref()),
                converter.clone(),
                &mut base,
            );
            match stats {
                Ok(stats) if base.len() <= MAX_SMART_BASE => stats,
                _ => {
                    base.clear();
                    (0, 0)
                }
            }
        } else {
            (0, 0)
        };
        let decoded = if let Some(decoder) = decoder {
            decoder.decode(
                mode,
                &request,
                options.use_fuzzy,
                options.limit,
                converter.as_deref(),
                search_deadline,
            )
        } else {
            Decoded::default()
        };
        let count = write_smart_response(body, &decoded, &base, count, custom_exact)?;
        diagnostics::event(
            Level::Detail,
            "broker",
            "smart_lookup",
            &[
                ("warm", i64::from(decoder.is_some())),
                ("count", decoded.candidates().len() as i64),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
        Ok(count)
    }

    fn snapshot(&self, client: &Client, token: u64) -> Result<Arc<Snapshot>, String> {
        let snapshots = self
            .snapshots
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let snapshot = snapshots
            .iter()
            .rev()
            .find(|entry| entry.token == token && entry.available_to(client))
            .cloned();
        drop(snapshots);
        if snapshot.is_none() {
            diagnostics::event(Level::Detail, "broker", "snapshot_unavailable", &[]);
        }
        snapshot.ok_or_else(|| "候選快照已過期".into())
    }
}

fn trim_snapshots(snapshots: &mut VecDeque<Arc<Snapshot>>, client: &Client, count: usize) {
    let (mut own, mut own_indices, mut all_indices) =
        snapshots
            .iter()
            .fold((0, 0, 0), |(own, own_indices, all), entry| {
                let size = entry.matches.len();
                if entry.client == *client {
                    (own + 1, own_indices + size, all + size)
                } else {
                    (own, own_indices, all + size)
                }
            });
    while own >= MAX_CLIENT_SNAPSHOTS || own_indices + count > MAX_CLIENT_INDICES {
        let index = snapshots
            .iter()
            .position(|entry| entry.client == *client)
            .expect("超過同一程序的快照上限");
        let removed = snapshots.remove(index).expect("已找到需清除的快照");
        own -= 1;
        own_indices -= removed.matches.len();
        all_indices -= removed.matches.len();
    }
    while snapshots.len() >= MAX_SNAPSHOTS || all_indices + count > MAX_SNAPSHOT_INDICES {
        let removed = snapshots.pop_front().expect("超過全部快照上限");
        all_indices -= removed.matches.len();
    }
}

fn new_snapshot_token() -> Result<u64, String> {
    let mut token = [0u8; 8];
    loop {
        // SAFETY: 使用系統隨機來源，輸出大小依實際陣列位元組數傳入。
        if unsafe { BCryptGenRandom(ptr::null_mut(), token.as_mut_ptr(), token.len() as u32, 2) }
            < 0
        {
            return Err("無法產生候選快照識別碼".into());
        }
        let id = u64::from_le_bytes(token);
        if id != 0 {
            return Ok(id);
        }
    }
}

fn handle_client(
    pipe: OwnedHandle,
    state: &BrokerState,
    process: u32,
    accepted: Instant,
) -> Result<(), String> {
    use Operation::*;

    let mut deadline = accepted + Duration::from_secs(2);
    let mut header = [0u8; 8];
    read_all(&pipe, &mut header, accepted + super::protocol::TIMEOUT)?;
    if &header[..4] != MAGIC {
        return Err("查字要求無效".into());
    }
    let flags = header[4];
    let operation = Operation::try_from(header[5])?;
    if operation == SmartLookup {
        deadline = Instant::now() + SMART_SERVER_TIMEOUT;
    }
    let sid = identity::client_appcontainer_sid(&pipe, &state.owner)?;
    let client = Client { process, sid };
    let mut length = u16::from_le_bytes([header[6], header[7]]) as usize;
    if operation == ConvertClipboard {
        if !matches!(flags, 0 | CLIPBOARD_T2S) {
            return reply(&pipe, Status::Invalid, 0, &[], deadline);
        }
        if length == 0 {
            let mut extended = [0u8; 4];
            read_all(&pipe, &mut extended, deadline)?;
            length = read_u32(&extended) as usize;
        }
        if length == 0 {
            return reply(&pipe, Status::Invalid, 0, &[], deadline);
        }
    }
    let max_length = match operation {
        ConvertClipboard => MAX_BODY,
        SmartLookup => MAX_SMART_REQUEST,
        WordMatches => CandidateContext::MAX_BYTES,
        Lookup | StrokePageLookup | JyutpingLookup if flags & LOOKUP_CONTEXT != 0 => {
            MAX_CONTEXT_REQUEST
        }
        _ => MAX_PREFIX,
    };
    if length > max_length {
        return reply(&pipe, Status::TooLarge, 0, &[], deadline);
    }
    let mut payload = Vec::new();
    let _reservation = if operation == ConvertClipboard {
        let Some(reservation) = ClipboardReservation::acquire(&state.clipboard_bytes, length)
        else {
            return reply(&pipe, Status::Busy, 0, &[], deadline);
        };
        deadline = Instant::now() + Duration::from_secs(5);
        Some(reservation)
    } else {
        None
    };
    if payload.try_reserve_exact(length).is_err() {
        return reply(&pipe, Status::Busy, 0, &[], deadline);
    }
    payload.resize(length, 0);
    read_all(&pipe, &mut payload, deadline)?;
    diagnostics::event(
        Level::Detail,
        "broker",
        "request",
        &[
            ("client_pid", i64::from(process)),
            ("sandboxed", i64::from(client.sid.is_some())),
            ("operation", operation as i64),
        ],
    );
    let mut body = Vec::new();
    let count = match operation {
        WordMatches if flags == 0 => {
            let history = std::str::from_utf8(&payload)
                .ok()
                .and_then(CandidateContext::parse)
                .ok_or("前文無效")?;
            let ready = state.smart.get().ok_or("字庫正在載入")?;
            let decoder = ready.decoder.as_ref().ok_or("組句字庫未載入")?;
            for letters in decoder.next_letters(history) {
                add_text(&mut body, &letters)?;
            }
            2
        }
        Lookup => {
            let raw_stroke_keys = flags & RAW_STROKE_KEYS != 0;
            let (keys, candidate_context) = decode_lookup_context(flags, &payload)?;
            let mode = InputMode::from_id(
                (flags & !(RAW_STROKE_KEYS | LOOKUP_CONTEXT)) >> LOOKUP_MODE_SHIFT,
            )
            .filter(|mode| {
                *mode != InputMode::Jyutping
                    && raw_stroke_keys == (*mode == InputMode::Stroke)
                    && mode.accepts_lookup(keys)
            })
            .ok_or("查字編碼無效")?;
            let code = std::str::from_utf8(keys).map_err(|_| "查字編碼無效")?;
            state.lookup(
                &client,
                LookupQuery {
                    code,
                    flags,
                    mode,
                    operation,
                    candidate_context,
                },
                &mut body,
            )?
        }
        StrokePageLookup if flags & !(3 | LOOKUP_CONTEXT) == 0 => {
            let (keys, candidate_context) = decode_lookup_context(flags, &payload)?;
            let code = std::str::from_utf8(keys).map_err(|_| "查字編碼無效")?;
            if code.is_empty() || !code.chars().all(|key| stroke_code_for_key(key).is_some()) {
                return Err("分頁查詢只接受筆劃鍵".into());
            }
            state.lookup(
                &client,
                LookupQuery {
                    code,
                    flags,
                    mode: InputMode::Stroke,
                    operation,
                    candidate_context,
                },
                &mut body,
            )?
        }
        StrokePage if flags <= 1 && length == 12 => {
            let token = u64::from_le_bytes(payload[..8].try_into().expect("八位元組"));
            let start = read_u32(&payload[8..]) as usize;
            let snapshot = state.snapshot(&client, token)?;
            if snapshot.mode != InputMode::Stroke
                || start >= snapshot.matches.len()
                || (flags == 0 && !start.is_multiple_of(STROKE_PAGE_SIZE))
                || (flags == 1 && start != 0)
            {
                return Err("筆劃候選頁無效".into());
            }
            let end = if flags == 1 {
                snapshot.matches.len()
            } else {
                (start + STROKE_PAGE_SIZE).min(snapshot.matches.len())
            };
            snapshot.write_previews(&snapshot.matches[start..end], &mut body)?
        }
        Resolve | ReverseMatch
            if length == 12 && (flags == 1 || (operation == Resolve && flags == 0)) =>
        {
            let token = u64::from_le_bytes(payload[..8].try_into().expect("八位元組"));
            let index = read_u32(&payload[8..]) as usize;
            let snapshot = state.snapshot(&client, token)?;
            let entry = *snapshot.matches.get(index).ok_or("候選編號無效")?;
            let dictionary = &snapshot.dictionary;
            let text = if operation == ReverseMatch {
                Cow::Owned(dictionary.reverse(&dictionary.original(entry), snapshot.mode))
            } else if flags == 1 {
                dictionary.original(entry)
            } else {
                dictionary.text(entry, snapshot.converter.as_deref())
            };
            add_text(&mut body, &text)?;
            1
        }
        Reverse if length > 0 => {
            let text = std::str::from_utf8(&payload).map_err(|_| "反查文字無效")?;
            let mode = InputMode::from_id(flags)
                .filter(|mode| *mode != InputMode::Jyutping)
                .ok_or("反查方案無效")?;
            let dictionary = state.dictionary(mode)?;
            add_text(&mut body, &dictionary.reverse(text, mode))?;
            1
        }
        ConvertClipboard => {
            // 宿主讀取自己的剪貼簿；Broker 僅轉換本次要求傳入的文字。
            let text = std::str::from_utf8(&payload).map_err(|_| "轉換文字編碼無效")?;
            if flags == CLIPBOARD_T2S {
                add_text(&mut body, &simplify::current().convert(text))?;
            } else {
                let converted =
                    crate::commands::convert_clipboard_text(text).ok_or("無法讀取簡轉繁規則")?;
                add_text(&mut body, &converted)?;
            }
            1
        }
        Modes if length == 0 && flags & INDEPENDENT_MODES == INDEPENDENT_MODES => {
            let action = ModeAction::try_from(flags & !INDEPENDENT_MODES)?;
            if action != ModeAction::Read && !identity::mode_writer(process, &state.binaries) {
                return reply(&pipe, Status::Invalid, 0, &[], deadline);
            }
            let value = state
                .modes
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .apply(action)?;
            body.extend_from_slice(&value.bits().to_le_bytes());
            0
        }
        JyutpingLookup if flags & !(7 | LOOKUP_CONTEXT) == JYUTPING_ORDER_AND_READINGS => {
            let (keys, candidate_context) = decode_lookup_context(flags, &payload)?;
            if !InputMode::Jyutping.accepts_lookup(keys) {
                return Err("拼音查詢無效".into());
            }
            let code = std::str::from_utf8(keys).map_err(|_| "拼音查詢無效")?;
            state.lookup(
                &client,
                LookupQuery {
                    code,
                    flags,
                    mode: InputMode::Jyutping,
                    operation,
                    candidate_context,
                },
                &mut body,
            )?
        }
        SmartLookup => {
            let Ok(options) = SmartOptions::parse(flags) else {
                return reply(&pipe, Status::Invalid, 0, &[], deadline);
            };
            let Ok(request) = options.decode_request(&payload) else {
                return reply(&pipe, Status::Invalid, 0, &[], deadline);
            };
            match state.smart_lookup(&client, options, request, deadline, &mut body) {
                Ok(count) => count,
                Err(_) => return reply(&pipe, Status::Busy, 0, &[], deadline),
            }
        }
        Homophones | HomophoneReadings if length > 0 => {
            let input = std::str::from_utf8(&payload).map_err(|_| "字音查詢編碼無效")?;
            if input.chars().count() > 20 {
                0
            } else {
                let (fuzzy, ranking) = {
                    let mut dictionary = state
                        .dictionary
                        .lock()
                        .unwrap_or_else(|err| err.into_inner());
                    (dictionary.fuzzy(), dictionary.ranking())
                };
                let entries = crate::homophone::lookup(
                    &fuzzy,
                    input,
                    (flags & !HOMOPHONE_NO_FUZZY) as usize,
                    flags & HOMOPHONE_NO_FUZZY == 0,
                    &ranking,
                );
                let annotated = operation == HomophoneReadings;
                let count = entries.len() * if annotated { 3 } else { 2 };
                for (text, comment, reading) in entries {
                    add_text(&mut body, &text)?;
                    add_text(&mut body, &comment)?;
                    if annotated {
                        add_text(&mut body, &reading)?;
                    }
                }
                count
            }
        }
        _ => return Err("查字要求無效".into()),
    };
    if operation == SmartLookup && Instant::now() >= deadline {
        return Err("智能組句回應逾時".into());
    }
    reply(&pipe, Status::Success, count as u32, &body, deadline)
}

fn reply(
    pipe: &OwnedHandle,
    status: Status,
    count: u32,
    body: &[u8],
    deadline: Instant,
) -> Result<(), String> {
    let mut response = [0u8; 16];
    response[..4].copy_from_slice(MAGIC);
    response[4..8].copy_from_slice(&(status as u32).to_le_bytes());
    response[8..12].copy_from_slice(&count.to_le_bytes());
    response[12..].copy_from_slice(&(body.len() as u32).to_le_bytes());
    write_all(pipe, &response, deadline)?;
    write_all(pipe, body, deadline).map_err(String::from)
}

struct Connection {
    pipe: OwnedHandle,
    slot: Slot,
    accepted: Instant,
}

impl Connection {
    fn serve(self, state: &BrokerState) {
        static REQUEST_FAILURE: WarningLimit = WarningLimit::new();
        if handle_client(self.pipe, state, self.slot.pid, self.accepted).is_err()
            && REQUEST_FAILURE.ready()
        {
            diagnostics::event(Level::Warning, "broker", "request_failed", &[]);
        }
    }
}

// 一般連續打字共用一個工作執行緒。零容量通道只交畀正等候嘅接收端，
// 並行要求仍獨立處理，唔會排喺慢連線後面。每條連線重新驗證身分。
fn dispatch(
    idle: &mut Option<SyncSender<Connection>>,
    state: &Arc<BrokerState>,
    mut request: Connection,
) -> std::io::Result<()> {
    if let Some(sender) = idle {
        match sender.try_send(request) {
            Ok(()) => return Ok(()),
            Err(TrySendError::Full(pending)) => {
                let state = state.clone();
                std::thread::Builder::new().spawn(move || pending.serve(&state))?;
                return Ok(());
            }
            Err(TrySendError::Disconnected(pending)) => request = pending,
        }
    }
    let state = state.clone();
    let (sender, receiver) = sync_channel::<Connection>(0);
    std::thread::Builder::new().spawn(move || {
        request.serve(&state);
        for next in receiver {
            next.serve(&state);
        }
    })?;
    *idle = Some(sender);
    Ok(())
}

pub(crate) fn serve(replace: bool) -> Result<(), String> {
    let root = project_files::executable_root()?;
    if project_files::installed(&root) && project_files::installation_in_progress()? {
        return Err("Oxide IME 安裝期間暫停字庫服務".into());
    }
    identity::allow_process_query()?;
    let name = pipe_name(&root)?;
    let security = make_security()?;
    if replace {
        request_stop(&root)?;
    }
    // 首個實例直接接收查詢，避免 Broker 同啟動期間嘅客戶爭用同一條管道。
    let deadline = replace.then(|| Instant::now() + Duration::from_secs(5));
    let mut listener = create_pipe(&name, &security, true, deadline)?;
    let stop = create_stop_event(&root)?;
    let id = project_id(&root);
    let dictionary = Arc::new(Mutex::new(DictionaryStore::for_root(&root)?));
    let modes = Mutex::new(ModeStore::new(id, &root)?);
    let state = Arc::new(BrokerState {
        owner: super::pipe::current_user_sid()?,
        binaries: project_files::binaries(&root),
        smart: SmartCache::start(root, dictionary.clone()),
        dictionary,
        snapshots: Mutex::new(VecDeque::new()),
        modes,
        clipboard_bytes: AtomicUsize::new(0),
    });
    diagnostics::event(Level::Info, "broker", "ready", &[]);
    static PIPE_FAILURE: WarningLimit = WarningLimit::new();
    static CLIENT_LIMIT: WarningLimit = WarningLimit::new();
    let mut idle = None;
    // 接收時先按 PID 分配名額，避免單一客戶端佔滿所有連線。
    // 建立失敗、正常結束或 panic unwind 都會自動釋放。
    let clients = Slots::default();
    'serve: while !stopped(&stop)? {
        let connected = connect(&listener, &stop);
        if matches!(connected, Ok(false)) {
            break;
        }
        let accepted = Instant::now();
        // 交畀工作執行緒或釋放斷線實例之前，先保證有下一條管道持有名稱。
        let next = loop {
            if let Ok(pipe) = create_pipe(&name, &security, false, None) {
                break pipe;
            }
            if PIPE_FAILURE.ready() {
                diagnostics::event(Level::Error, "broker", "create_pipe_failed", &[]);
            }
            if stopped(&stop)? {
                break 'serve;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let pipe = std::mem::replace(&mut listener, next);
        if connected.is_err() {
            if PIPE_FAILURE.ready() {
                diagnostics::event(Level::Warning, "broker", "connect_failed", &[]);
            }
            continue;
        }
        let Ok(process) = client_process(&pipe) else {
            continue;
        };
        let Some(slot) = clients.acquire(process) else {
            if CLIENT_LIMIT.ready() {
                diagnostics::event(
                    Level::Warning,
                    "broker",
                    "client_limit",
                    &[("limit", MAX_CLIENTS as i64)],
                );
            }
            continue;
        };
        let request = Connection {
            pipe,
            slot,
            accepted,
        };
        if dispatch(&mut idle, &state, request).is_err() && PIPE_FAILURE.ready() {
            diagnostics::event(Level::Error, "broker", "spawn_failed", &[]);
        }
    }
    diagnostics::event(Level::Info, "broker", "stop_requested", &[]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_process_slots_leave_room_and_recover() {
        let slots = Slots::default();
        let first: Vec<_> = (0..PER_PROCESS)
            .map(|_| slots.acquire(1).unwrap())
            .collect();
        assert!(slots.acquire(1).is_none());
        let second: Vec<_> = (0..PER_PROCESS)
            .map(|_| slots.acquire(2).unwrap())
            .collect();
        assert!(slots.acquire(3).is_none());
        drop(first);
        assert!(slots.acquire(3).is_some());
        drop(second);
        assert!(slots.0.lock().unwrap().is_empty());
    }

    #[test]
    fn shared_conversion_budget_releases_capacity_after_failure_or_completion() {
        let budget = AtomicUsize::new(0);
        let first = ClipboardReservation::acquire(&budget, MAX_BODY).unwrap();
        let second = ClipboardReservation::acquire(&budget, MAX_BODY).unwrap();
        assert!(ClipboardReservation::acquire(&budget, 1).is_none());
        drop(first);
        assert!(ClipboardReservation::acquire(&budget, MAX_BODY).is_some());
        drop(second);
        assert_eq!(budget.load(Ordering::Relaxed), 0);
    }
}
