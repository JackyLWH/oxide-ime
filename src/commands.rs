//! 動態命令；剪貼簿只由目前宿主以 Windows 權限讀取，永不透過字庫服務讀取。
use crate::conversion::{longest_prefix, replace_prefixes};
use crate::project_files::{self, FileStamp};
use std::collections::HashMap;
#[cfg(not(feature = "integration-fixtures"))]
use std::ffi::c_void;
#[cfg(not(feature = "integration-fixtures"))]
use std::ptr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    ClipboardRaw,
    ClipboardConverted,
    Time,
    Date,
}

impl Command {
    pub(crate) const MARKERS: [(&'static str, Self); 4] = [
        ("__rime_clipboard_raw__", Self::ClipboardRaw),
        ("__rime_clipboard_s2t__", Self::ClipboardConverted),
        ("__rime_time__", Self::Time),
        ("__rime_date__", Self::Date),
    ];

    pub(crate) fn from_marker(text: &str) -> Option<Self> {
        Self::MARKERS
            .into_iter()
            .find_map(|(marker, command)| (text == marker).then_some(command))
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::ClipboardRaw | Self::ClipboardConverted => "zv",
            Self::Time => "ztime",
            Self::Date => "zdate",
        }
    }
}

pub(crate) struct ClipboardSnapshot {
    pub raw: Arc<str>,
    pub converted: Option<Arc<str>>,
}

pub(crate) trait CommandProvider: Send + Sync {
    fn clipboard(&self) -> Option<ClipboardSnapshot>;
    fn time(&self) -> String;
    fn date(&self) -> String;
}

pub(crate) struct WindowsCommands {
    pub sandboxed: bool,
}

#[repr(C)]
#[derive(Default)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(time: *mut SystemTime);
    #[cfg(not(feature = "integration-fixtures"))]
    fn GlobalSize(memory: *mut c_void) -> usize;
    #[cfg(not(feature = "integration-fixtures"))]
    fn GlobalLock(memory: *mut c_void) -> *mut c_void;
    #[cfg(not(feature = "integration-fixtures"))]
    fn GlobalUnlock(memory: *mut c_void) -> i32;
}

#[cfg(not(feature = "integration-fixtures"))]
#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(owner: *mut c_void) -> i32;
    fn CloseClipboard() -> i32;
    fn GetClipboardData(format: u32) -> *mut c_void;
}

impl CommandProvider for WindowsCommands {
    fn clipboard(&self) -> Option<ClipboardSnapshot> {
        use crate::diagnostics::{self, Level};

        let started = Instant::now();
        let Some(raw) = read_clipboard() else {
            let elapsed = started.elapsed();
            diagnostics::event(
                if elapsed.as_millis() >= 250 {
                    Level::Warning
                } else {
                    Level::Detail
                },
                "command",
                "clipboard_unavailable",
                &[("read_ms", diagnostics::millis(elapsed))],
            );
            return None;
        };
        let read = started.elapsed();
        let conversion_started = Instant::now();
        let converted = if self.sandboxed {
            // 轉換規則有獨立權限，由字庫服務查核。
            crate::broker::clipboard_enabled()
                .then(|| crate::broker::convert_clipboard(&raw).ok())
                .flatten()
        } else {
            convert_clipboard_text(&raw)
        };
        let conversion = conversion_started.elapsed();
        diagnostics::event(
            if (read + conversion).as_millis() >= 250 {
                Level::Warning
            } else {
                Level::Detail
            },
            "command",
            "clipboard",
            &[
                ("sandboxed", i64::from(self.sandboxed)),
                ("conversion_available", i64::from(converted.is_some())),
                ("read_ms", diagnostics::millis(read)),
                ("conversion_ms", diagnostics::millis(conversion)),
            ],
        );
        Some(ClipboardSnapshot {
            raw: raw.into(),
            converted: converted.map(Arc::from),
        })
    }

    fn time(&self) -> String {
        let mut now = SystemTime::default();
        unsafe { GetLocalTime(&mut now) };
        format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second)
    }

    fn date(&self) -> String {
        let mut now = SystemTime::default();
        unsafe { GetLocalTime(&mut now) };
        format!("{:02}/{:02}/{:04}", now.day, now.month, now.year)
    }
}

#[cfg(not(feature = "integration-fixtures"))]
struct ClipboardGuard;
#[cfg(not(feature = "integration-fixtures"))]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}

#[cfg(not(feature = "integration-fixtures"))]
struct GlobalGuard(*mut c_void);
#[cfg(not(feature = "integration-fixtures"))]
impl Drop for GlobalGuard {
    fn drop(&mut self) {
        unsafe { GlobalUnlock(self.0) };
    }
}

#[cfg(feature = "integration-fixtures")]
fn read_clipboard() -> Option<String> {
    if std::env::var_os("RUST_IME_TEST_LONG_CLIPBOARD").is_some() {
        Some(("合成測試🙂。".repeat(64) + "\n").repeat(70) + "最後一行。")
    } else {
        Some("合成简体\n第二行🙂".to_owned())
    }
}

#[cfg(not(feature = "integration-fixtures"))]
fn read_clipboard() -> Option<String> {
    if unsafe { OpenClipboard(ptr::null_mut()) } == 0 {
        return None;
    }
    let _clipboard = ClipboardGuard;
    let handle = unsafe { GetClipboardData(13) }; // CF_UNICODETEXT
    if handle.is_null() {
        return None;
    }
    let bytes = unsafe { GlobalSize(handle) };
    if !(2..=64 * 1024 * 1024).contains(&bytes) || bytes % 2 != 0 {
        return None;
    }
    let pointer = unsafe { GlobalLock(handle) }.cast::<u16>();
    if pointer.is_null() {
        return None;
    }
    let _lock = GlobalGuard(handle);
    let words = unsafe { std::slice::from_raw_parts(pointer, bytes / 2) };
    let end = words.iter().position(|word| *word == 0)?;
    if end == 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&words[..end]))
}

struct Converter {
    groups: [Rules; 2],
}

struct Rules {
    entries: HashMap<String, String>,
    max_chars: HashMap<char, usize>,
}

impl Converter {
    fn parse(custom: &str, standard: &str) -> Self {
        let groups = [custom, standard].map(|source| {
            let mut entries = HashMap::new();
            for line in source.lines() {
                if let Some((key, value)) = line.split_once('\t') {
                    if !key.is_empty() && !value.is_empty() {
                        entries.insert(key.to_owned(), value.to_owned());
                    }
                }
            }
            let mut max_chars = HashMap::<char, usize>::new();
            for key in entries.keys() {
                let mut chars = key.chars();
                let first = chars.next().expect("詞條必須有字首");
                let length = chars.count() + 1;
                let maximum = max_chars.entry(first).or_default();
                *maximum = (*maximum).max(length);
            }
            Rules { entries, max_chars }
        });
        Self { groups }
    }

    fn convert(&self, text: &str) -> String {
        replace_prefixes(text, |rest| {
            // 私人詞表優先；當中相符的短詞也優先於標準詞表的長詞。
            let first = rest.chars().next()?;
            self.groups.iter().find_map(|group| {
                let max_chars = *group.max_chars.get(&first)?;
                longest_prefix(rest, max_chars, |prefix| {
                    group.entries.get(prefix).map(String::as_str)
                })
            })
        })
    }
}

#[derive(Default)]
struct ConverterCache {
    stamp: Option<[FileStamp; 2]>,
    current: Option<Arc<Converter>>,
}

fn converter() -> Option<Arc<Converter>> {
    static CACHE: OnceLock<Mutex<ConverterCache>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(ConverterCache::default()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let reload = || {
        let root = project_files::runtime_root()?;
        let dir = project_files::user_data(root).ok()?.join("clipboard_s2t");
        let paths = [dir.join("custom.txt"), dir.join("standard.txt")];
        let before = [
            FileStamp::read(&paths[0]).ok()?,
            FileStamp::read(&paths[1]).ok()?,
        ];
        if cache.stamp.as_ref() == Some(&before) {
            return cache.current.clone().map(|value| (before, value));
        }
        let custom = std::fs::read_to_string(&paths[0]).ok()?;
        let standard = std::fs::read_to_string(&paths[1]).ok()?;
        if [
            FileStamp::read(&paths[0]).ok()?,
            FileStamp::read(&paths[1]).ok()?,
        ] != before
        {
            return None;
        }
        Some((before, Arc::new(Converter::parse(&custom, &standard))))
    };
    if let Some((stamp, value)) = reload() {
        cache.stamp = Some(stamp);
        cache.current = Some(value);
    }
    cache.current.clone()
}

pub(crate) fn convert_clipboard_text(text: &str) -> Option<String> {
    converter().map(|rules| rules.convert(text))
}

#[cfg(test)]
mod tests {
    use super::Converter;

    #[test]
    fn converter_uses_longest_match_custom_priority_and_no_second_pass() {
        let converter = Converter::parse(
            "甲乙\t自訂\n保留\t保留\n",
            "甲\t一\n甲乙\t二\n自訂\t錯\n甲乙丙\t最長\n",
        );
        assert_eq!(
            converter.convert("甲乙丙甲乙甲保留🙂\n"),
            "自訂丙自訂一保留🙂\n"
        );
    }
}
