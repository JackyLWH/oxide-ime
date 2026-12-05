//! 智能組句的管道選項及背景載入。
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::protocol::{MAX_SMART_CANDIDATES, MAX_SMART_REQUEST};
use crate::diagnostics::{self, Level};
use crate::dictionary::{Dictionaries, DictionaryStore, InputMode};
use crate::homophone::Fuzzy;
use crate::project_files::FileStamp;
use crate::simplify::{self, Converter};
use crate::smart::{self, Decoded, Decoder, Request};

const VERSION: u8 = 0x80;
const LIMIT: u8 = 1;
const SIMPLIFIED: u8 = 2;
const NO_FUZZY: u8 = 4;
const JYUTPING: u8 = 8;
const CANGJIE: u8 = 16;
const MODE: u8 = JYUTPING | CANGJIE;
const OPTIONS: u8 = LIMIT | SIMPLIFIED | NO_FUZZY | MODE;
const RETRY: Duration = Duration::from_secs(30);
const REFRESH: Duration = Duration::from_millis(250);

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
    let json = serialize(result)?;
    let json = if json.len() <= MAX_SMART_CANDIDATES {
        json.as_slice()
    } else {
        b"[]"
    };
    if matches!(result, Decoded::Exhausted(_)) || base.is_empty() {
        base = &[];
        count = 0;
        exact = 0;
    }
    body.extend_from_slice(&(base.len() as u32).to_le_bytes());
    body.extend_from_slice(&(exact as u32).to_le_bytes());
    body.extend_from_slice(base);
    body.extend_from_slice(json);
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

pub(super) struct Ready {
    pub tables: Dictionaries,
    pub fuzzy: Arc<Fuzzy>,
    pub converter: Arc<Converter>,
    pub decoder: Option<Arc<Decoder>>,
}

struct Loaded {
    ready: Arc<Ready>,
    word_stamp: Option<FileStamp>,
    retry_at: Option<Instant>,
}

impl Loaded {
    fn reusable(
        &self,
        tables: &Dictionaries,
        fuzzy: &Arc<Fuzzy>,
        stamp: &Option<FileStamp>,
    ) -> bool {
        self.word_stamp == *stamp
            && Arc::ptr_eq(&self.ready.tables.cangjie, &tables.cangjie)
            && Arc::ptr_eq(&self.ready.tables.ranking, &tables.ranking)
            && Arc::ptr_eq(&self.ready.fuzzy, fuzzy)
            && self.retry_at.is_none_or(|at| Instant::now() < at)
    }
}

pub(super) struct Cache {
    loaded: Arc<Mutex<Option<Loaded>>>,
    pending: SyncSender<()>,
}

impl Cache {
    pub(super) fn start(root: PathBuf, dictionary: Arc<Mutex<DictionaryStore>>) -> Self {
        let loaded = Arc::new(Mutex::new(None));
        let worker_slot = loaded.clone();
        let (pending, incoming) = mpsc::sync_channel(1);
        let started = std::thread::Builder::new()
            .name("smart-dictionary".into())
            .spawn(move || {
                let mut checked = Instant::now();
                load(&root, &worker_slot, &dictionary);
                for () in incoming {
                    if checked.elapsed() >= REFRESH {
                        checked = Instant::now();
                        load(&root, &worker_slot, &dictionary);
                    }
                }
            });
        if started.is_err() {
            diagnostics::event(Level::Warning, "broker", "smart_worker_failed", &[]);
        }
        Self { loaded, pending }
    }

    pub(super) fn get(&self) -> Option<Arc<Ready>> {
        // 檔案檢查、解析及建立詞格留在背景。查詢只取得已備妥的資料。
        let _ = self.pending.try_send(());
        Some(self.loaded.try_lock().ok()?.as_ref()?.ready.clone())
    }
}

fn load(root: &Path, slot: &Mutex<Option<Loaded>>, dictionary: &Mutex<DictionaryStore>) {
    let (tables, fuzzy) = {
        let mut dictionary = dictionary.lock().unwrap_or_else(|error| error.into_inner());
        let Ok(tables) = dictionary.dictionaries(InputMode::Quick) else {
            return;
        };
        (tables, dictionary.fuzzy())
    };
    let converter = simplify::current();
    let (word_stamp, missing) = smart::words_path(root).map_or((None, false), |path| {
        match FileStamp::read(&path) {
            Ok(stamp) => (Some(stamp), false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // 先排除字庫重置正在交換目錄的情況，再確認檔案確實已移除。
                let missing = path
                    .parent()
                    .and_then(|directory| crate::update::publication_reader(directory).ok())
                    .is_some_and(|_guard| {
                        FileStamp::read(&path)
                            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
                    });
                (None, missing)
            }
            Err(_) => (None, false),
        }
    });
    let (previous, reusable) = {
        let mut loaded = slot.lock().unwrap_or_else(|error| error.into_inner());
        let reusable = loaded.as_ref().filter(|old| {
            (!missing || old.ready.decoder.is_none()) && old.reusable(&tables, &fuzzy, &word_stamp)
        });
        if reusable.is_some_and(|old| Arc::ptr_eq(&old.ready.converter, &converter)) {
            return;
        }
        let reuse = (
            loaded.as_ref().and_then(|old| old.ready.decoder.clone()),
            reusable.map(|old| old.retry_at),
        );
        if loaded.is_none() {
            // 詞庫在背景建立期間，沙盒仍可取得原有的普通候選。
            *loaded = Some(Loaded {
                ready: Arc::new(Ready {
                    tables: tables.clone(),
                    fuzzy: fuzzy.clone(),
                    converter: converter.clone(),
                    decoder: None,
                }),
                word_stamp: None,
                retry_at: None,
            });
        }
        reuse
    };
    let (decoder, retry_at) = if missing {
        (None, None)
    } else if let Some(retry_at) = reusable {
        (previous, retry_at)
    } else {
        let started = Instant::now();
        let decoder = Decoder::open(root, &tables.cangjie, &fuzzy, &tables.ranking)
            .ok()
            .map(Arc::new);
        let ok = decoder.is_some();
        diagnostics::event(
            if ok { Level::Info } else { Level::Warning },
            "broker",
            "smart_loaded",
            &[
                ("ok", i64::from(ok)),
                ("elapsed_ms", diagnostics::millis(started.elapsed())),
            ],
        );
        (decoder.or(previous), (!ok).then(|| Instant::now() + RETRY))
    };
    let ready = Arc::new(Ready {
        tables,
        fuzzy,
        converter,
        decoder,
    });
    let old = slot
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .replace(Loaded {
            ready,
            word_stamp,
            retry_at,
        });
    drop(old);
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
    fn oversized_sentence_response_drops_only_the_sentence_candidates() {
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
        assert_eq!(count, 2);
        assert_eq!(&body[..8], &[8, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(&body[8..16], &[1; 8]);
        assert_eq!(&body[16..], b"[]");
    }
}
