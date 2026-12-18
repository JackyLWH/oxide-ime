//! 以執行檔及程序建立時間識別新開啟的指定程式。
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::{
    SystemInformation::GetSystemTimeAsFileTime, Threading::GetProcessTimes,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

use super::windows;
use crate::win32::GetForegroundWindow;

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
        let image = windows::process_image(&process)?;
        Some(Self {
            key,
            image_key: path_key(&image),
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
    let process = windows::open_process(pid, 0).ok()?;
    let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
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
        .then(|| {
            (
                ProcessKey {
                    pid,
                    created: filetime(created),
                },
                process,
            )
        })
}

fn filetime(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

fn filetime_now() -> u64 {
    let mut now = FILETIME::default();
    // SAFETY: FILETIME 輸出已配置，系統唔會保存指標。
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    filetime(now)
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
        let since = std::fs::metadata(path)
            .map(|metadata| metadata.last_write_time().max(self.started))
            .unwrap_or(self.started);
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
    fn process_key_and_image_refer_to_the_same_running_program() {
        let pid = std::process::id();
        let (key, handle) = process_key(pid).unwrap();
        assert_eq!(key.pid, pid);
        assert!(key.created > 0 && key.created <= filetime_now());
        assert_eq!(process_key(pid).unwrap().0, key);
        let image = windows::process_image(&handle).unwrap();
        assert_eq!(
            image.canonicalize().unwrap(),
            std::env::current_exe().unwrap().canonicalize().unwrap()
        );
        assert!(process_key(0).is_none());
    }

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
