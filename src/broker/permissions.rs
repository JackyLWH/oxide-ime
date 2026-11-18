//! 依 Windows 確認的 AppContainer SID 保存個別詞典授權。
use super::pipe::{last_error, sid_string, token_information, wide, Handle, Raw};
use std::ffi::OsStr;
use std::ptr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const HKCU: Raw = 0x8000_0001u32 as i32 as isize as Raw;

#[link(name = "advapi32")]
extern "system" {
    fn ImpersonateNamedPipeClient(pipe: Raw) -> i32;
    fn OpenThreadToken(thread: Raw, access: u32, open_as_self: i32, token: *mut Raw) -> i32;
    fn RevertToSelf() -> i32;
    fn RegGetValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: Raw,
        size: *mut u32,
    ) -> i32;
    fn RegSetKeyValueW(
        key: Raw,
        subkey: *const u16,
        name: *const u16,
        kind: u32,
        data: *const u32,
        size: u32,
    ) -> i32;
}

#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentThread() -> Raw;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Raw;
    fn QueryFullProcessImageNameW(process: Raw, flags: u32, name: *mut u16, size: *mut u32) -> i32;
}

#[link(name = "user32")]
extern "system" {
    fn GetForegroundWindow() -> Raw;
    fn GetWindowThreadProcessId(window: Raw, pid: *mut u32) -> u32;
    fn EnumChildWindows(
        window: Raw,
        callback: unsafe extern "system" fn(Raw, isize) -> i32,
        data: isize,
    ) -> i32;
    fn MessageBoxW(owner: Raw, text: *const u16, caption: *const u16, style: u32) -> i32;
}

struct Impersonation;

impl Drop for Impersonation {
    fn drop(&mut self) {
        // 此執行緒若不能還原，不得再以錯誤身分存取資料。
        if unsafe { RevertToSelf() } == 0 {
            std::process::abort();
        }
    }
}

pub(super) fn client_sid(pipe: &Handle) -> Result<Option<String>, String> {
    if unsafe { ImpersonateNamedPipeClient(pipe.0) } == 0 {
        return Err(last_error());
    }
    let identity = Impersonation;
    let mut raw = ptr::null_mut();
    if unsafe { OpenThreadToken(GetCurrentThread(), 8, 1, &mut raw) } == 0 {
        return Err(last_error());
    }
    let token = Handle::new(raw)?;
    drop(identity);
    let info = token_information(&token, 31)?; // TokenAppContainerSid
    match info[0] as Raw {
        sid if sid.is_null() => Ok(None),
        sid => sid_string(sid).map(Some),
    }
}

fn is_foreground(pid: u32) -> bool {
    unsafe extern "system" fn match_child(window: Raw, parameter: isize) -> i32 {
        let (target, found) = &mut *(parameter as *mut (u32, bool));
        let mut owner = 0;
        GetWindowThreadProcessId(window, &mut owner);
        *found = owner == *target;
        i32::from(!*found)
    }

    let window = unsafe { GetForegroundWindow() };
    if window.is_null() {
        return false;
    }
    let mut owner = 0;
    unsafe { GetWindowThreadProcessId(window, &mut owner) };
    if owner == pid {
        return true;
    }
    // UWP 視窗可能由 ApplicationFrameHost 管理。
    let mut result = (pid, false);
    unsafe {
        EnumChildWindows(
            window,
            match_child,
            (&mut result as *mut (u32, bool)) as isize,
        )
    };
    result.1
}

fn executable(pid: u32) -> Result<String, String> {
    let process = Handle::new(unsafe { OpenProcess(0x1000, 0, pid) })?;
    let mut path = vec![0; 32768];
    let mut len = path.len() as u32;
    if unsafe { QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) } == 0 {
        return Err(last_error());
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    // 移除可能令對話框內容失真的控制字元。
    Ok(path
        .chars()
        .filter(|ch| {
            !ch.is_control() && !matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect())
}

pub(super) struct Permissions {
    key: Vec<u16>,
    prompt: Mutex<Option<Instant>>,
}

impl Permissions {
    pub(super) fn new(project_id: u64) -> Self {
        Self {
            key: wide(OsStr::new(&format!(
                r"Software\RustIme\{project_id:016x}\SandboxDictionaries"
            ))),
            prompt: Mutex::new(None),
        }
    }

    pub(super) fn enabled(&self, sid: &str) -> bool {
        let value = wide(OsStr::new(sid));
        let mut data = 0u32;
        let mut size = 4;
        let rc = unsafe {
            RegGetValueW(
                HKCU,
                self.key.as_ptr(),
                value.as_ptr(),
                0x10,
                ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        rc == 0 && size == 4 && data == 1
    }

    pub(super) fn write(&self, sid: &str, enabled: bool) -> Result<(), String> {
        let value = wide(OsStr::new(sid));
        let data = u32::from(enabled);
        let rc = unsafe { RegSetKeyValueW(HKCU, self.key.as_ptr(), value.as_ptr(), 4, &data, 4) };
        if rc == 0 {
            Ok(())
        } else {
            Err(format!("無法保存私人詞典授權（{rc}）"))
        }
    }

    pub(super) fn ask(&self, pid: u32, sid: &str) -> Result<(), String> {
        if !is_foreground(pid) {
            return Err("只有目前的前景應用可要求變更授權".into());
        }
        // 一次只准有一個受信任的確認視窗，也限制重複提示。
        let mut prompt = self.prompt.try_lock().map_err(|_| "已有授權視窗")?;
        if prompt.is_some_and(|last| last.elapsed() < Duration::from_secs(2)) {
            return Err("請稍後再變更授權".into());
        }
        let path = executable(pid)?;
        let enabled = self.enabled(sid);
        let action = if enabled { "關閉" } else { "開啟" };
        let risk = if enabled {
            ""
        } else {
            "\n\n開啟後，這個應用可透過查碼讀取私人詞條，亦可取得私人轉換規則套用後的結果。"
        };
        let text = wide(OsStr::new(&format!(
            "要為這個沙盒應用{action}私人詞典嗎？\n\n{path}\n{sid}{risk}"
        )));
        let caption = wide(OsStr::new("Rust IME 私人詞典授權"));
        let result = unsafe {
            MessageBoxW(
                ptr::null_mut(),
                text.as_ptr(),
                caption.as_ptr(),
                0x0001_0124,
            )
        }; // YESNO | ICONQUESTION | DEFBUTTON2 | SETFOREGROUND
        if result == 6 {
            if let Err(error) = self.write(sid, !enabled) {
                let error = wide(OsStr::new(&error));
                unsafe { MessageBoxW(ptr::null_mut(), error.as_ptr(), caption.as_ptr(), 0x10) };
            }
        }
        *prompt = Some(Instant::now());
        Ok(())
    }
}
