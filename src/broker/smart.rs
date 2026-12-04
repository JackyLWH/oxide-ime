//! 智能組句的管道選項及背景載入。
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::protocol::{MAX_SMART_CANDIDATES, MAX_SMART_REQUEST};
use crate::diagnostics::{self, Level};
use crate::dictionary::{Dictionaries, Dictionary, DictionaryStore, InputMode, Ranking};
use crate::homophone::Fuzzy;
use crate::smart::{Decoded, Decoder, Request, SearchLimit};

const VERSION: u8 = 0x80;
const LIMIT: u8 = 1;
const SIMPLIFIED: u8 = 2;
const NO_FUZZY: u8 = 4;
const JYUTPING: u8 = 8;
const CANGJIE: u8 = 16;
const MODE: u8 = JYUTPING | CANGJIE;
const OPTIONS: u8 = LIMIT | SIMPLIFIED | NO_FUZZY | MODE;
const RETRY: Duration = Duration::from_secs(30);

pub(super) struct Options {
    pub mode: InputMode,
    pub use_fuzzy: bool,
    pub limit: bool,
    pub simplified: bool,
}

pub(super) fn write_response(
    body: &mut Vec<u8>,
    result: &Decoded,
    mut base: &[u8],
    mut count: usize,
    mut exact: usize,
) -> Result<usize, String> {
    let serialize =
        |result: &Decoded| serde_json::to_vec(result).map_err(|_| "智能組句資料無效".to_owned());
    let mut json = serialize(result)?;
    if json.len() > MAX_SMART_CANDIDATES {
        json = serialize(&Decoded::Exhausted(SearchLimit::ResponseSize))?;
        base = &[];
    }
    if matches!(result, Decoded::Exhausted(_)) || base.is_empty() {
        base = &[];
        count = 0;
        exact = 0;
    }
    body.extend_from_slice(&(base.len() as u32).to_le_bytes());
    body.extend_from_slice(&(exact as u32).to_le_bytes());
    body.extend_from_slice(base);
    body.extend_from_slice(&json);
    Ok(count)
}

impl Options {
    pub(super) fn flags(&self) -> Result<u8, String> {
        let mode = match self.mode {
            InputMode::Quick => 0,
            InputMode::Jyutping => JYUTPING,
            InputMode::Cangjie => CANGJIE,
            _ => return Err("智能組句方案無效".into()),
        };
        Ok(VERSION
            | mode
            | (u8::from(self.limit) * LIMIT)
            | (u8::from(self.simplified) * SIMPLIFIED)
            | (u8::from(!self.use_fuzzy) * NO_FUZZY))
    }

    pub(super) fn parse(flags: u8) -> Result<Self, String> {
        if flags & !OPTIONS != VERSION {
            return Err("智能組句查詢版本無效".into());
        }
        Ok(Self {
            mode: match flags & MODE {
                0 => InputMode::Quick,
                JYUTPING => InputMode::Jyutping,
                CANGJIE => InputMode::Cangjie,
                _ => return Err("智能組句方案無效".into()),
            },
            use_fuzzy: flags & NO_FUZZY == 0,
            limit: flags & LIMIT != 0,
            simplified: flags & SIMPLIFIED != 0,
        })
    }

    pub(super) fn decode_request(&self, payload: &[u8]) -> Result<Request, String> {
        if payload.len() > MAX_SMART_REQUEST {
            return Err("智能組句查詢過長".into());
        }
        let request: Request =
            serde_json::from_slice(payload).map_err(|_| "智能組句查詢格式無效")?;
        if !request.valid(self.mode) {
            return Err("智能組句編碼或範圍無效".into());
        }
        Ok(request)
    }
}

pub(super) struct Sources {
    cangjie: Arc<Dictionary>,
    pub fuzzy: Arc<Fuzzy>,
    ranking: Arc<Ranking>,
}

impl Sources {
    pub(super) fn new(tables: &Dictionaries, fuzzy: Arc<Fuzzy>) -> Self {
        Self {
            cangjie: tables.cangjie.clone(),
            ranking: tables.ranking.clone(),
            fuzzy,
        }
    }

    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.cangjie, &other.cangjie)
            && Arc::ptr_eq(&self.fuzzy, &other.fuzzy)
            && Arc::ptr_eq(&self.ranking, &other.ranking)
    }
}

struct Loaded {
    sources: Sources,
    decoder: Option<Arc<Decoder>>,
    retry_at: Instant,
}

impl Loaded {
    fn usable_for(&self, sources: &Sources) -> bool {
        self.sources.same(sources) && (self.decoder.is_some() || Instant::now() < self.retry_at)
    }
}

pub(super) struct Cache {
    loaded: Arc<Mutex<Option<Loaded>>>,
    pending: SyncSender<Sources>,
}

impl Cache {
    pub(super) fn start(root: PathBuf, dictionary: Arc<Mutex<DictionaryStore>>) -> Self {
        let loaded = Arc::new(Mutex::new(None));
        let worker_slot = loaded.clone();
        let (pending, incoming) = mpsc::sync_channel(1);
        let started = std::thread::Builder::new()
            .name("smart-dictionary".into())
            .spawn(move || {
                let warm = {
                    let mut dictionary =
                        dictionary.lock().unwrap_or_else(|error| error.into_inner());
                    dictionary
                        .dictionaries(InputMode::Quick)
                        .ok()
                        .map(|tables| Sources::new(&tables, dictionary.fuzzy()))
                };
                drop(dictionary);
                if let Some(sources) = warm {
                    load(&root, &worker_slot, sources);
                }
                for sources in incoming {
                    load(&root, &worker_slot, sources);
                }
            });
        if started.is_err() {
            diagnostics::event(Level::Warning, "broker", "smart_worker_failed", &[]);
        }
        Self { loaded, pending }
    }

    pub(super) fn get(&self, sources: Sources) -> Option<Arc<Decoder>> {
        let loaded = self
            .loaded
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(loaded) = loaded.as_ref().filter(|loaded| loaded.usable_for(&sources)) {
            return loaded.decoder.clone();
        }
        // 背景只保留一個待載入版本。若已排滿，下次查詢會再次提交當前版本。
        let _ = self.pending.try_send(sources);
        None
    }
}

fn load(root: &Path, slot: &Mutex<Option<Loaded>>, sources: Sources) {
    let mut loaded = slot.lock().unwrap_or_else(|error| error.into_inner());
    if loaded
        .as_ref()
        .is_some_and(|loaded| loaded.usable_for(&sources))
    {
        return;
    }
    let previous = loaded.take();
    drop(loaded);
    drop(previous);
    let started = Instant::now();
    let decoder = Decoder::open(root, &sources.cangjie, &sources.fuzzy, &sources.ranking)
        .ok()
        .map(Arc::new);
    diagnostics::event(
        if decoder.is_some() {
            Level::Info
        } else {
            Level::Warning
        },
        "broker",
        "smart_loaded",
        &[
            ("ok", i64::from(decoder.is_some())),
            ("elapsed_ms", diagnostics::millis(started.elapsed())),
        ],
    );
    *slot.lock().unwrap_or_else(|error| error.into_inner()) = Some(Loaded {
        sources,
        decoder,
        retry_at: Instant::now() + RETRY,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsupported_smart_protocol_version() {
        assert!(Options::parse(0x0f).is_err());
        assert!(Options::parse(0x9f).is_err());
        let options = Options::parse(0x8f).unwrap();
        assert_eq!(options.mode, InputMode::Jyutping);
        assert!(options.limit && options.simplified && !options.use_fuzzy);
        assert_eq!(options.flags().unwrap(), 0x8f);
        let cangjie = Options::parse(0x90).unwrap();
        assert_eq!(cangjie.mode, InputMode::Cangjie);
        assert_eq!(cangjie.flags().unwrap(), 0x90);
        assert!(Options::parse(0x98).is_err());
    }

    #[test]
    fn rejects_invalid_wire_request_ranges_and_sizes() {
        let options = Options::parse(0x80).unwrap();
        let query = br#"{"code":"ofvd","locked":[],"position":null,"include_base":true}"#;
        assert!(options.decode_request(query).is_ok());
        let position = br#"{"code":"ofvd","locked":[],"position":4,"include_base":false}"#;
        assert!(options.decode_request(position).is_err());
        let invalid = r#"{"code":"ofvd","locked":[{"start":2,"end":5,"original":"日"}],"position":null,"include_base":true}"#;
        assert!(options.decode_request(invalid.as_bytes()).is_err());
        assert!(options
            .decode_request(&vec![b' '; MAX_SMART_REQUEST + 1])
            .is_err());
    }

    #[test]
    fn oversized_sentence_response_reports_the_limit_and_drops_the_ordinary_fallback() {
        use crate::smart::{Candidate, Segment, MAX_RESULTS};

        let candidate = Candidate {
            text: "日".repeat(600),
            parts: (0..600)
                .map(|start| Segment {
                    start,
                    end: start + 1,
                    original: "日".into(),
                    reading: None,
                })
                .collect(),
            direct: false,
            prediction: false,
        };
        let result = Decoded::Complete(vec![candidate; MAX_RESULTS]);
        let mut body = Vec::new();
        let count = write_response(&mut body, &result, &[1; 8], 2, 1).unwrap();
        assert_eq!(count, 0);
        assert_eq!(&body[..8], &[0; 8]);
        assert!(matches!(
            serde_json::from_slice::<Decoded>(&body[8..]).unwrap(),
            Decoded::Exhausted(SearchLimit::ResponseSize)
        ));
    }
}
