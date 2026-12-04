//! 在同一登入工作階段處理查詢並持有候選快照。
use std::borrow::Cow;
use std::collections::VecDeque;
use std::os::windows::io::OwnedHandle;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::identity;
use super::modes::{ModeAction, ModeStore};
use super::pipe::{
    client_process, connect, create_pipe, create_stop_event, make_security, open_anchor, pipe_name,
    project_id, read_all, request_stop, stopped, write_all, Raw,
};
use super::protocol::{
    add_text, decode_lookup_context, read_u32, Operation, Status, EXTENDED_MODES,
    HOMOPHONE_NO_FUZZY, INDEPENDENT_MODES, JYUTPING_MATCH_ORDER, JYUTPING_NO_FUZZY,
    JYUTPING_READINGS, LOOKUP_CONTEXT, LOOKUP_MODE_SHIFT, MAGIC, MAX_BODY, MAX_CONTEXT_REQUEST,
    MAX_COUNT, MAX_PREFIX, MAX_SMART_BASE, MAX_SMART_REQUEST, MODERN_MODES, RAW_STROKE_KEYS,
    SMART_MODES, SMART_SERVER_TIMEOUT, STROKE_PAGE_SIZE,
};
use super::smart::{
    write_response as write_smart_response, Cache as SmartCache, Options as SmartOptions,
    Sources as SmartSources,
};
use crate::diagnostics::{self, Level, WarningLimit};
use crate::dictionary::{
    stroke_code_for_key, Dictionaries, Dictionary, DictionaryMatch, DictionaryStore, InputMode,
};
use crate::engine::preview;
use crate::homophone::Fuzzy;
use crate::project_files;
use crate::simplify::{self, Converter};
use crate::smart::{CandidateContext, Decoded, Request as SmartRequest, SearchLimit};

const MAX_CLIENTS: usize = 8;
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
    matches: Vec<DictionaryMatch>,
    converter: Option<Arc<Converter>>,
}

struct Selection {
    mode: InputMode,
    dictionary: Arc<Dictionary>,
    entry: DictionaryMatch,
    converter: Option<Arc<Converter>>,
}

struct BrokerState {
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
    fn active(&self) -> bool {
        self.created.elapsed() < SNAPSHOT_TTL
    }

    fn available_to(&self, client: &Client) -> bool {
        self.client == *client && self.active()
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
                    candidate_context,
                ),
            )
        };
        if !matches!(
            operation,
            Operation::Lookup
                | Operation::LookupWithPadding
                | Operation::JyutpingLookup
                | Operation::SmartLookup
        ) {
            // 舊操作只回傳詞條。宿主需要命令標記才能在自己的程序內產生結果。
            matches.retain(|item| dictionary.command(*item).is_none());
        }
        let count = matches.len();
        let ordinary_count = ordinary.as_ref().map_or(0, Vec::len);
        if count + ordinary_count > MAX_COUNT {
            return Err("候選數量過多".into());
        }
        let non_jyutping_exact = if operation == Operation::SmartLookup && !jyutping {
            matches.partition_point(|&item| dictionary.is_exact_code(mode, item, code))
        } else {
            0
        };
        let paged = operation == Operation::StrokePageLookup;
        let mut snapshot = Snapshot {
            token: 0,
            client: client.clone(),
            created: Instant::now(),
            mode,
            dictionary,
            matches,
            converter,
        };
        // 粵拼同時回傳普通候選及自訂詞條快照。只有自訂詞條需要另行取出全文。
        let snapshot_start = if jyutping { 8 } else { 0 };
        body.resize(snapshot_start + 8, 0);
        if paged {
            body.extend_from_slice(&(count as u32).to_le_bytes());
        }
        if operation == Operation::LookupWithPadding || jyutping {
            // 舊 DLL 在文字前會讀取每項候選的一個位元組。留空仍可使用相同的管道格式。
            body.resize(body.len() + count, 0);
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
            snapshots.retain(|snapshot| snapshot.active());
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
            if flags & JYUTPING_READINGS != 0 {
                for item in ordinary {
                    add_text(body, item.reading.as_deref().unwrap_or_default())?;
                }
            }
            if flags & JYUTPING_MATCH_ORDER != 0 {
                // 舊 DLL 仍可使用原回應。新版才索取完整匹配區的長度。
                body.extend_from_slice(&(match_order.0 as u32).to_le_bytes());
                body.extend_from_slice(&(match_order.1 as u32).to_le_bytes());
            }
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
        let (tables, sources) = {
            let mut store = self.dictionary.try_lock().map_err(|_| "字庫正在載入")?;
            let tables = store.dictionaries(mode)?;
            let sources = SmartSources::new(&tables, store.fuzzy());
            (tables, sources)
        };
        let fuzzy = sources.fuzzy.clone();
        let decoder = self.smart.get(sources);
        // 為序列化及管道回應保留時間，即使超限也能送出狀態。
        let search_deadline = deadline - Duration::from_millis(4);
        let converter = options.simplified.then(simplify::current);
        let mut base = Vec::new();
        let (count, custom_exact) = if Instant::now() < search_deadline
            && request.include_base
            && request.position.is_none()
            && request.code.len() <= MAX_PREFIX
            && mode.accepts_lookup(request.code.as_bytes())
        {
            let flags = u8::from(options.limit)
                | (u8::from(!options.use_fuzzy) * JYUTPING_NO_FUZZY)
                | (u8::from(request.include_readings) * JYUTPING_READINGS)
                | JYUTPING_MATCH_ORDER;
            let query = LookupQuery {
                code: &request.code,
                flags,
                mode,
                operation: Operation::SmartLookup,
                candidate_context: CandidateContext::default(),
            };
            let stats = self.lookup_snapshot(
                client,
                query,
                &tables,
                (mode == InputMode::Jyutping).then_some(fuzzy.as_ref()),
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
        let decoded = if Instant::now() >= search_deadline {
            Decoded::Exhausted(SearchLimit::Time)
        } else if let Some(decoder) = &decoder {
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
            .find(|entry| entry.token == token && entry.available_to(client));
        if snapshot.is_none() {
            diagnostics::event(Level::Detail, "broker", "snapshot_unavailable", &[]);
        }
        snapshot.cloned().ok_or_else(|| "候選快照已過期".into())
    }

    fn selected(&self, client: &Client, token: u64, index: usize) -> Result<Selection, String> {
        let snapshot = self.snapshot(client, token)?;
        let entry = *snapshot.matches.get(index).ok_or("候選編號無效")?;
        Ok(Selection {
            mode: snapshot.mode,
            dictionary: snapshot.dictionary.clone(),
            entry,
            converter: snapshot.converter.clone(),
        })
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

fn handle_client(pipe: OwnedHandle, state: Arc<BrokerState>) -> Result<(), String> {
    use Operation::*;

    let process = client_process(&pipe)?;
    let mut deadline = Instant::now() + Duration::from_secs(2);
    let mut header = [0u8; 8];
    read_all(&pipe, &mut header, deadline)?;
    if &header[..4] != MAGIC {
        return Err("查字要求無效".into());
    }
    let flags = header[4];
    let operation = Operation::try_from(header[5])?;
    if operation == SmartLookup {
        deadline = Instant::now() + SMART_SERVER_TIMEOUT;
    }
    let sid = identity::client_appcontainer_sid(&pipe)?;
    let client = Client { process, sid };
    let mut length = u16::from_le_bytes([header[6], header[7]]) as usize;
    if operation == ConvertClipboard {
        if flags != 0 {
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
        Lookup | LookupWithPadding | StrokePageLookup if flags & LOOKUP_CONTEXT != 0 => {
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
        LegacyLookup | Lookup | LookupWithPadding => {
            let raw_stroke_keys = flags & RAW_STROKE_KEYS != 0;
            let stroke_flags = RAW_STROKE_KEYS | LOOKUP_CONTEXT;
            let (keys, candidate_context) = decode_lookup_context(flags, &payload)?;
            let mode = InputMode::from_id((flags & !stroke_flags) >> LOOKUP_MODE_SHIFT)
                .filter(|mode| {
                    if raw_stroke_keys {
                        operation != LegacyLookup
                            && *mode == InputMode::Stroke
                            && mode.accepts_lookup(keys)
                    } else {
                        (flags & LOOKUP_CONTEXT == 0
                            || (operation != LegacyLookup && *mode == InputMode::Quick))
                            && (operation != LegacyLookup || *mode == InputMode::Cangjie)
                            && mode.accepts_code(keys)
                    }
                })
                .ok_or("查字編碼無效")?;
            let code = std::str::from_utf8(keys).map_err(|_| "查字編碼無效")?;
            let code = if mode == InputMode::Stroke && !raw_stroke_keys {
                // 舊 DLL 送出碼表符號。用等價的小鍵盤編碼查原筆劃候選。
                Cow::Owned(
                    code.bytes()
                        .map(|byte| match byte {
                            b'h' => '7',
                            b's' => '8',
                            b'p' => '9',
                            b'n' => '4',
                            b'z' => '5',
                            b'*' => '6',
                            _ => unreachable!("筆劃碼已驗證"),
                        })
                        .collect::<String>(),
                )
            } else {
                Cow::Borrowed(code)
            };
            state.lookup(
                &client,
                LookupQuery {
                    code: &code,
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
        Resolve | ReverseMatch if length == 12 && flags <= 1 => {
            let token = u64::from_le_bytes(payload[..8].try_into().expect("八位元組"));
            let index = read_u32(&payload[8..]) as usize;
            let Selection {
                mode,
                dictionary,
                entry,
                converter,
            } = state.selected(&client, token, index)?;
            let text = if operation == ReverseMatch {
                // 旗標 0 保留舊版 DLL 的反查結果。
                Cow::Owned(
                    dictionary.reverse(&dictionary.original(entry), (flags == 1).then_some(mode)),
                )
            } else if flags == 1 {
                dictionary.original(entry)
            } else {
                dictionary.text(entry, converter.as_deref())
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
            add_text(&mut body, &dictionary.reverse(text, Some(mode)))?;
            1
        }
        ConvertClipboard => {
            // 宿主讀取自己的剪貼簿；Broker 僅轉換本次要求傳入的文字。
            let text = std::str::from_utf8(&payload).map_err(|_| "轉換文字編碼無效")?;
            let converted =
                crate::commands::convert_clipboard_text(text).ok_or("無法讀取簡轉繁規則")?;
            add_text(&mut body, &converted)?;
            1
        }
        Modes if length == 0 => {
            let smart = flags & (MODERN_MODES | SMART_MODES) == (MODERN_MODES | SMART_MODES);
            let independent = flags & INDEPENDENT_MODES == INDEPENDENT_MODES;
            let action = ModeAction::try_from(flags & !INDEPENDENT_MODES)?;
            if (flags & SMART_MODES != 0 && !smart)
                || (action.prediction_flag().is_some()
                    && !independent
                    && !(smart && action == ModeAction::ToggleCangjieSmart))
            {
                return reply(&pipe, Status::Invalid, 0, &[], deadline);
            }
            let value = state
                .modes
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .apply(action, independent)?;
            if independent {
                body.extend_from_slice(&value.bits().to_le_bytes());
            } else if flags & MODERN_MODES != 0 {
                body.push(value.modern_bits(smart));
            } else {
                body.push(value.legacy_bits(flags & EXTENDED_MODES != 0));
            }
            0
        }
        JyutpingLookup
            if flags & !(7 | JYUTPING_MATCH_ORDER | JYUTPING_READINGS) == 0
                && InputMode::Jyutping.accepts_lookup(&payload) =>
        {
            let input = std::str::from_utf8(&payload).map_err(|_| "拼音查詢無效")?;
            state.lookup(
                &client,
                LookupQuery {
                    code: input,
                    flags,
                    mode: InputMode::Jyutping,
                    operation,
                    candidate_context: CandidateContext::default(),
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
        Jyutping | Homophones if length > 0 => {
            let input = std::str::from_utf8(&payload).map_err(|_| "字音查詢編碼無效")?;
            let jyutping = operation == Jyutping;
            if jyutping && (flags > 1 || !input.bytes().all(|ch| ch.is_ascii_lowercase())) {
                return Err("拼音查詢無效".into());
            }
            if !jyutping && input.chars().count() > 20 {
                0
            } else {
                let (fuzzy, ranking) = {
                    let mut dictionary = state
                        .dictionary
                        .lock()
                        .unwrap_or_else(|err| err.into_inner());
                    (dictionary.fuzzy(), dictionary.ranking())
                };
                let entries = if jyutping {
                    crate::homophone::reverse(&fuzzy, input, flags == 0, &ranking)
                } else {
                    crate::homophone::lookup(
                        &fuzzy,
                        input,
                        (flags & !HOMOPHONE_NO_FUZZY) as usize,
                        flags & HOMOPHONE_NO_FUZZY == 0,
                        &ranking,
                    )
                };
                let count = entries.len() * 2;
                for (text, comment) in entries {
                    add_text(&mut body, &text)?;
                    add_text(&mut body, &comment)?;
                }
                count
            }
        }
        _ => return Err("查字要求無效".into()),
    };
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
    // 保留第一個實例直至程序結束，避免其他程序在請求之間佔用管道名稱。
    // 它必須先接上本程序的客戶端，否則外來查詢可能連到無人處理的保留實例。
    let deadline = replace.then(|| Instant::now() + Duration::from_secs(5));
    let anchor = create_pipe(&name, &security, true, deadline)?;
    let _anchor_client = open_anchor(&name)?;
    connect(&anchor, None)?;
    let stop = create_stop_event(&root)?;
    let id = project_id(&root);
    let dictionary = Arc::new(Mutex::new(DictionaryStore::for_root(&root)?));
    let modes = Mutex::new(ModeStore::new(id, &root)?);
    let state = Arc::new(BrokerState {
        smart: SmartCache::start(root, dictionary.clone()),
        dictionary,
        snapshots: Mutex::new(VecDeque::new()),
        modes,
        clipboard_bytes: AtomicUsize::new(0),
    });
    diagnostics::event(Level::Info, "broker", "ready", &[]);
    static PIPE_FAILURE: WarningLimit = WarningLimit::new();
    static CLIENT_LIMIT: WarningLimit = WarningLimit::new();
    static REQUEST_FAILURE: WarningLimit = WarningLimit::new();
    let clients = Arc::new(AtomicUsize::new(0));
    while !stopped(&stop)? {
        let pipe = match create_pipe(&name, &security, false, None) {
            Ok(pipe) => pipe,
            Err(_) => {
                if PIPE_FAILURE.ready() {
                    diagnostics::event(Level::Error, "broker", "create_pipe_failed", &[]);
                }
                std::thread::sleep(Duration::from_millis(20));
                continue;
            }
        };
        match connect(&pipe, Some(&stop)) {
            Ok(true) => (),
            Ok(false) => break,
            Err(_) => {
                if PIPE_FAILURE.ready() {
                    diagnostics::event(Level::Warning, "broker", "connect_failed", &[]);
                }
                continue;
            }
        }
        if clients.load(Ordering::Relaxed) >= MAX_CLIENTS {
            if CLIENT_LIMIT.ready() {
                diagnostics::event(
                    Level::Warning,
                    "broker",
                    "client_limit",
                    &[("limit", MAX_CLIENTS as i64)],
                );
            }
            continue;
        }
        clients.fetch_add(1, Ordering::Relaxed);
        let state = state.clone();
        let clients = clients.clone();
        std::thread::spawn(move || {
            if handle_client(pipe, state).is_err() && REQUEST_FAILURE.ready() {
                diagnostics::event(Level::Warning, "broker", "request_failed", &[]);
            }
            clients.fetch_sub(1, Ordering::Relaxed);
        });
    }
    diagnostics::event(Level::Info, "broker", "stop_requested", &[]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
