//! 以執行檔及程序建立時間識別新開啟的指定程式。
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::tsf::ffi::Raw;
use crate::win32::GetForegroundWindow;

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn GetProcessTimes(
        process: Raw,
        created: *mut u64,
        exited: *mut u64,
        kernel: *mut u64,
        user: *mut u64,
    ) -> i32;
    fn QueryFullProcessImageNameW(
        process: Raw,
        flags: u32,
        path: *mut u16,
        length: *mut u32,
    ) -> i32;
    fn GetSystemTimeAsFileTime(time: *mut u64);
}

#[link(name = "user32")]
extern "system" {
    fn IsWindowVisible(window: Raw) -> i32;
    fn IsIconic(window: Raw) -> i32;
    fn GetWindowThreadProcessId(window: Raw, pid: *mut u32) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct ProcessKey {
    pid: u32,
    created: u64,
}

pub(super) struct Process {
    pub(super) key: ProcessKey,
    image_key: Option<String>,
}

impl Process {
    fn foreground() -> Option<Self> {
        let pid = foreground_pid()?;
        let (key, process) = process_key(pid)?;
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        // SAFETY: 路徑容量以 UTF-16 單元計算，程序控制代碼仍開啟。
        if unsafe {
            QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut length)
        } == 0
        {
            return None;
        }
        let image = OsString::from_wide(&path[..length as usize]);
        Some(Self {
            key,
            image_key: path_key(Path::new(&image)),
        })
    }

    pub(super) fn is_current(&self) -> bool {
        foreground_pid() == Some(self.key.pid)
            && process_key(self.key.pid).is_some_and(|(key, _)| key == self.key)
    }
}

fn foreground_pid() -> Option<u32> {
    // SAFETY: 前景 HWND 只供即時查詢，PID 輸出可寫。
    unsafe {
        let window = GetForegroundWindow();
        if window.is_null() || IsWindowVisible(window) == 0 || IsIconic(window) != 0 {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        (pid != 0).then_some(pid)
    }
}

fn process_key(pid: u32) -> Option<(ProcessKey, OwnedHandle)> {
    // SAFETY: 以系統 PID 開啟查詢控制代碼，先檢查空值。
    let raw = unsafe { OpenProcess(0x1000, 0, pid) }; // PROCESS_QUERY_LIMITED_INFORMATION
    if raw.is_null() {
        return None;
    }
    // SAFETY: 成功開啟程序後只轉移一次控制代碼。
    let process = unsafe { OwnedHandle::from_raw_handle(raw) };
    let (mut created, mut exited, mut kernel, mut user) = (0, 0, 0, 0);
    // SAFETY: 四個 FILETIME 輸出互相獨立，程序控制代碼仍有效。
    (unsafe {
        GetProcessTimes(
            process.as_raw_handle(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    } != 0)
        .then_some((ProcessKey { pid, created }, process))
}

fn filetime_now() -> u64 {
    let mut now = 0;
    // SAFETY: FILETIME 輸出已配置，系統唔會保存指標。
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    now
}

const LOL_IMAGE: &str = "league of legends.exe";

pub(in crate::maintenance) fn path_key(path: &Path) -> Option<String> {
    if path.to_str()?.eq_ignore_ascii_case(LOL_IMAGE) {
        return Some(LOL_IMAGE.to_owned());
    }
    if !path.is_absolute()
        || !path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return None;
    }
    let path = path.to_str()?.replace('/', "\\");
    let path = path.strip_prefix(r"\\?\").unwrap_or(&path);
    Some(path.to_lowercase())
}

pub(in crate::maintenance) const RULES_FILE: &str = "restart-programs.json";
pub(in crate::maintenance) const MAX_RULES: usize = 128;
pub(in crate::maintenance) const MAX_DELAY_MS: u64 = 600_000;
pub(in crate::maintenance) const DEFAULT_DELAY_MS: u64 = 1_500;

#[derive(Deserialize, Serialize)]
pub(in crate::maintenance) struct Rule {
    pub(in crate::maintenance) path: PathBuf,
    pub(in crate::maintenance) delay_ms: u64,
}

pub(in crate::maintenance) fn load_rules(directory: &Path) -> io::Result<Vec<Rule>> {
    const MAX_BYTES: u64 = 256 * 1024;
    let file = match File::open(directory.join(RULES_FILE)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "指定程式設定超出大小上限",
        ));
    }
    Ok(serde_json::from_slice(
        bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes),
    )?)
}

struct Monitored {
    since: u64,
    delay: Duration,
}

#[derive(Default)]
struct Focus {
    pending: Option<(ProcessKey, Instant)>,
}

impl Focus {
    fn ready(&mut self, key: ProcessKey, now: Instant, delay: Duration) -> bool {
        let since = match self.pending {
            Some((focused, since)) if focused == key => since,
            _ => {
                self.pending = Some((key, now));
                now
            }
        };
        now.duration_since(since) >= delay
    }
}

pub(super) struct Watch {
    started: u64,
    rules: HashMap<String, Monitored>,
    handled: HashSet<ProcessKey>,
    focus: Focus,
    process: Option<Process>,
}

impl Watch {
    pub(super) fn new() -> Self {
        Self {
            started: filetime_now(),
            rules: HashMap::new(),
            handled: HashSet::new(),
            focus: Focus::default(),
            process: None,
        }
    }

    pub(super) fn reload(&mut self, directory: &Path) {
        let Ok(loaded) = load_rules(directory) else {
            return;
        };
        let path = directory.join(RULES_FILE);
        let modified = std::fs::metadata(path)
            .ok()
            .and_then(|metadata| metadata.modified().ok())
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .and_then(|elapsed| u64::try_from(elapsed.as_nanos() / 100).ok())
            .and_then(|unix| unix.checked_add(116_444_736_000_000_000))
            .unwrap_or(self.started);
        let since = modified.max(self.started);
        let mut rules = HashMap::new();
        for rule in loaded.into_iter().take(MAX_RULES) {
            if let Some(path) = path_key(&rule.path).filter(|_| rule.delay_ms <= MAX_DELAY_MS) {
                let since = self.rules.get(&path).map_or(since, |old| old.since);
                rules.insert(
                    path,
                    Monitored {
                        since,
                        delay: Duration::from_millis(rule.delay_ms),
                    },
                );
            }
        }
        self.rules = rules;
        self.handled
            .retain(|key| process_key(key.pid).is_some_and(|(live, _)| live == *key));
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub(super) fn ready(&mut self, now: Instant) -> Option<&Process> {
        if self.is_empty() {
            self.focus.pending = None;
            return None;
        }
        if !self.process.as_ref().is_some_and(Process::is_current) {
            self.process = Process::foreground();
        }
        let eligible = self.process.as_ref().and_then(|process| {
            let image = process.image_key.as_deref()?;
            let rule = self.rules.get(image).or_else(|| {
                let name = image.rsplit('\\').next()?;
                (name == LOL_IMAGE)
                    .then(|| self.rules.get(LOL_IMAGE))
                    .flatten()
            })?;
            (process.key.created >= rule.since && !self.handled.contains(&process.key))
                .then_some((process, rule.delay))
        });
        let Some((process, delay)) = eligible else {
            self.focus.pending = None;
            return None;
        };
        self.focus.ready(process.key, now, delay).then_some(process)
    }

    pub(super) fn handled(&mut self, key: ProcessKey) {
        self.handled.insert(key);
        self.focus.pending = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_data_directory_has_no_restart_rules() {
        let directory = crate::tests::fixture_dir("default-restart-programs");
        let rules = load_rules(&directory).unwrap();
        crate::tests::remove_fixture(&directory);
        assert!(rules.is_empty());
    }

    #[test]
    fn foreground_wait_restarts_when_focus_changes_and_supports_zero() {
        let mut focus = Focus::default();
        let program = ProcessKey { pid: 3, created: 5 };
        let reused_pid = ProcessKey { pid: 3, created: 6 };
        let since = Instant::now();
        let delay = Duration::from_millis(1500);
        assert!(!focus.ready(program, since, delay));
        assert!(!focus.ready(program, since + Duration::from_secs(1), delay));
        assert!(focus.ready(program, since + delay, delay));
        assert!(!focus.ready(reused_pid, since + delay, delay));
        assert!(focus.ready(reused_pid, since + delay, Duration::ZERO));
        focus.pending = None;
        assert!(!focus.ready(program, since + delay * 2, delay));
        assert_ne!(
            path_key(Path::new(r"C:\one\Game.exe")),
            path_key(Path::new(r"C:\two\Game.exe"))
        );
    }
}
