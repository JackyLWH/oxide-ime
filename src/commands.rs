//! 動態命令；剪貼簿只由目前宿主以 Windows 權限讀取，永不透過字庫服務讀取。
use std::collections::HashMap;
#[cfg(not(feature = "integration-fixtures"))]
use std::ffi::c_void;
use std::path::PathBuf;
#[cfg(not(feature = "integration-fixtures"))]
use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime as FileTime;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    ClipboardRaw,
    ClipboardConverted,
    Time,
    Date,
}

impl Command {
    pub(crate) fn from_marker(text: &str) -> Option<Self> {
        Some(match text {
            "__rime_clipboard_raw__" => Self::ClipboardRaw,
            "__rime_clipboard_s2t__" => Self::ClipboardConverted,
            "__rime_time__" => Self::Time,
            "__rime_date__" => Self::Date,
            _ => return None,
        })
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
    pub raw: String,
    pub converted: Option<String>,
}

pub(crate) trait CommandProvider: Send + Sync {
    fn clipboard(&self) -> Option<ClipboardSnapshot>;
    fn time(&self) -> String;
    fn date(&self) -> String;
}

pub(crate) struct WindowsCommands;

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
        let raw = read_clipboard()?;
        let converted = convert_clipboard_text(&raw).or_else(|| {
            // 只有使用者明確啟用沙盒私人字典時，才可請同一工作階段
            // 的服務使用私人轉換規則；服務不會讀取系統剪貼簿。
            if crate::broker::is_appcontainer().unwrap_or(false)
                && crate::broker::private_enabled().unwrap_or(false)
            {
                crate::broker::convert_clipboard(&raw).ok()
            } else {
                None
            }
        });
        Some(ClipboardSnapshot { raw, converted })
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
    Some("合成简体\n第二行🙂".to_owned())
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
    max_chars: usize,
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
            let max_chars = entries
                .keys()
                .map(|key| key.chars().count())
                .max()
                .unwrap_or(0);
            Rules { entries, max_chars }
        });
        Self { groups }
    }

    fn convert(&self, text: &str) -> String {
        let mut output = String::with_capacity(text.len());
        let mut offset = 0;
        while offset < text.len() {
            let rest = &text[offset..];
            // OpenCC 先試第一份字典，再在該字典選最長前綴；私人短詞
            // 因此優先於標準字典的較長詞，轉換結果亦不會再次轉換。
            let matched = self.groups.iter().find_map(|group| {
                let end = rest
                    .char_indices()
                    .take(group.max_chars)
                    .last()
                    .map_or(0, |(index, ch)| index + ch.len_utf8());
                rest[..end].char_indices().rev().find_map(|(index, ch)| {
                    let length = index + ch.len_utf8();
                    group
                        .entries
                        .get(&rest[..length])
                        .map(|value| (length, value))
                })
            });
            if let Some((length, value)) = matched {
                output.push_str(value);
                offset += length;
            } else {
                let ch = rest.chars().next().expect("非空文字");
                output.push(ch);
                offset += ch.len_utf8();
            }
        }
        output
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    size: u64,
    modified: FileTime,
}

#[derive(Default)]
struct ConverterCache {
    stamp: Option<[Stamp; 2]>,
    current: Option<Arc<Converter>>,
}

fn file_stamp(path: &std::path::Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(Stamp {
        size: metadata.len(),
        modified: metadata.modified().ok()?,
    })
}

fn converter() -> Option<Arc<Converter>> {
    static CACHE: OnceLock<Mutex<ConverterCache>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(|| Mutex::new(ConverterCache::default()))
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let reload = || {
        let root = if crate::MODULE.load(Ordering::Relaxed).is_null() {
            let executable = std::env::current_exe().ok()?;
            executable.parent()?.parent()?.to_path_buf()
        } else {
            let dll = unsafe { crate::registration::module_path() }.ok()?;
            PathBuf::from(dll).parent()?.parent()?.to_path_buf()
        };
        let dir = root.join("data").join("clipboard_s2t");
        let paths = [dir.join("custom.txt"), dir.join("standard.txt")];
        let before = [file_stamp(&paths[0])?, file_stamp(&paths[1])?];
        if cache.stamp.as_ref() == Some(&before) {
            return cache.current.clone().map(|value| (before, value));
        }
        let custom = std::fs::read_to_string(&paths[0]).ok()?;
        let standard = std::fs::read_to_string(&paths[1]).ok()?;
        if [file_stamp(&paths[0])?, file_stamp(&paths[1])?] != before {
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

    #[test]
    #[ignore = "需先以隔離合成輸入執行 OpenCC，詳見專案驗證紀錄"]
    fn converter_matches_opencc_for_synthetic_input() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let data = root.join("data/clipboard_s2t");
        let reference = root.join("work/opencc-actual");
        let converter = Converter::parse(
            &std::fs::read_to_string(data.join("custom.txt")).unwrap(),
            &std::fs::read_to_string(data.join("standard.txt")).unwrap(),
        );
        let input = std::fs::read_to_string(reference.join("input.txt")).unwrap();
        let expected = std::fs::read_to_string(reference.join("output.txt")).unwrap();
        assert!(
            converter.convert(&input) == expected,
            "與 OpenCC 合成輸入結果不一致"
        );
    }
}
