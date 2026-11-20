//! 管理 Oxide IME 的 Windows 事件通道及 JSONL 匯出。
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::ptr;

use serde::Serialize;
use windows_sys::Win32::Foundation::{
    ERROR_EVT_PUBLISHER_METADATA_NOT_FOUND, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER,
    ERROR_NO_MORE_ITEMS, FILETIME, SYSTEMTIME,
};
use windows_sys::Win32::System::{EventLog::*, Time::FileTimeToSystemTime};

use super::windows;
use crate::win32::{hidden_command, wide};

const PROVIDER: &str = "OxideIme";
const OPERATIONAL: &str = "OxideIme/Operational";
const DIAGNOSTIC: &str = "OxideIme/Diagnostic";

struct Handle(EVT_HANDLE);

impl Handle {
    fn open(raw: EVT_HANDLE) -> io::Result<Self> {
        if raw == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(raw))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { EvtClose(self.0) };
    }
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn open_channel(channel: &str) -> io::Result<Handle> {
    Handle::open(unsafe { EvtOpenChannelConfig(0, wide(channel).as_ptr(), 0) })
}

fn enabled(channel: &str) -> io::Result<bool> {
    let config = open_channel(channel)?;
    let mut value = EVT_VARIANT::default();
    let mut used = 0;
    check(unsafe {
        EvtGetChannelConfigProperty(
            config.0,
            EvtChannelConfigEnabled,
            0,
            size_of::<EVT_VARIANT>() as u32,
            &mut value,
            &mut used,
        )
    })?;
    if value.Type != EvtVarTypeBoolean as u32 {
        return Err(invalid_event());
    }
    Ok(unsafe { value.Anonymous.BooleanVal != 0 })
}

pub(crate) fn detailed_enabled() -> io::Result<bool> {
    enabled(DIAGNOSTIC)
}

pub(super) fn set_detailed(enabled: bool) -> io::Result<()> {
    let config = open_channel(DIAGNOSTIC)?;
    let value = EVT_VARIANT {
        Anonymous: EVT_VARIANT_0 {
            BooleanVal: i32::from(enabled),
        },
        Type: EvtVarTypeBoolean as u32,
        Count: 0,
    };
    check(unsafe { EvtSetChannelConfigProperty(config.0, EvtChannelConfigEnabled, 0, &value) })?;
    check(unsafe { EvtSaveChannelConfig(config.0, 0) })
}

pub(super) fn change_detailed(enable: bool, elevated: bool) -> Result<(), String> {
    if elevated {
        set_detailed(enable).map_err(|error| format!("無法更改詳細日誌設定（{error}）"))
    } else {
        // 從開發版開啟維護功能時亦只提升 Windows 系統程式的權限。
        let state = if enable { "true" } else { "false" };
        windows::run_elevated(
            &windows::system_directory()?.join("wevtutil.exe"),
            &format!("sl {DIAGNOSTIC} /e:{state}"),
        )
    }
}

pub(super) fn clear(elevated: bool) -> Result<(), String> {
    let utility = windows::system_directory()?.join("wevtutil.exe");
    for channel in [OPERATIONAL, DIAGNOSTIC] {
        if elevated {
            check(unsafe { EvtClearLog(0, wide(channel).as_ptr(), ptr::null(), 0) })
                .map_err(|error| format!("無法清空 {channel}（{error}）"))?;
        } else {
            windows::run_elevated(&utility, &format!("cl {channel}"))
                .map_err(|error| format!("無法清空 {channel}（{error}）"))?;
        }
    }
    Ok(())
}

pub(super) fn resource_path() -> io::Result<Option<PathBuf>> {
    let provider = match Handle::open(unsafe {
        EvtOpenPublisherMetadata(0, wide(PROVIDER).as_ptr(), ptr::null(), 0, 0)
    }) {
        Ok(provider) => provider,
        Err(error)
            if matches!(
                error.raw_os_error().map(|code| code as u32),
                Some(ERROR_EVT_PUBLISHER_METADATA_NOT_FOUND | ERROR_FILE_NOT_FOUND)
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let mut buffer = Buffer::new();
    let values = buffer.fill(|size, pointer, used, _| unsafe {
        EvtGetPublisherMetadataProperty(
            provider.0,
            EvtPublisherMetadataResourceFilePath,
            0,
            size,
            pointer,
            used,
        )
    })?;
    let path = os_string(&values[0]).ok_or_else(invalid_event)?;
    if path.is_empty() {
        return Err(invalid_event());
    }
    windows::expand_environment(&path)
        .map(PathBuf::from)
        .map(Some)
}

pub(super) fn install_manifest(manifest: &Path, resource: &Path) -> Result<(), String> {
    let resource_arg = |prefix: &str| {
        let mut value = OsString::from(prefix);
        value.push(resource);
        value
    };
    manifest_command(&[
        OsStr::new("im"),
        manifest.as_os_str(),
        &resource_arg("/rf:"),
        &resource_arg("/mf:"),
    ])
}

pub(super) fn remove_manifest(manifest: &Path) -> Result<(), String> {
    manifest_command(&[OsStr::new("um"), manifest.as_os_str()])
}

fn manifest_command(args: &[&OsStr]) -> Result<(), String> {
    let output = hidden_command(windows::system_directory()?.join("wevtutil.exe"))
        .args(args)
        .output()
        .map_err(|error| format!("無法執行 Windows 事件登錄工具（{error}）"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("Windows 事件資訊清單操作失敗（{}）", output.status))
    }
}

fn invalid_event() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Windows 事件資料格式無效")
}

// Windows 將 EVT_VARIANT 與字串內容一併寫在同一個對齊的緩衝區。
struct Buffer(Vec<EVT_VARIANT>);

impl Buffer {
    fn new() -> Self {
        Self(vec![EVT_VARIANT::default(); 32])
    }

    fn fill(
        &mut self,
        read: impl Fn(u32, *mut EVT_VARIANT, *mut u32, *mut u32) -> i32,
    ) -> io::Result<&[EVT_VARIANT]> {
        let mut used = 0;
        let mut properties = 1;
        loop {
            let size = (self.0.len() * size_of::<EVT_VARIANT>()) as u32;
            let result = read(size, self.0.as_mut_ptr(), &mut used, &mut properties);
            if result != 0 {
                return self.0.get(..properties as usize).ok_or_else(invalid_event);
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || used <= size {
                return Err(error);
            }
            self.0.resize(
                (used as usize).div_ceil(size_of::<EVT_VARIANT>()),
                EVT_VARIANT::default(),
            );
        }
    }

    fn render(&mut self, context: &Handle, event: &Handle) -> io::Result<&[EVT_VARIANT]> {
        self.fill(|size, pointer, used, count| unsafe {
            EvtRender(
                context.0,
                event.0,
                EvtRenderEventValues,
                size,
                pointer.cast(),
                used,
                count,
            )
        })
    }
}

fn os_string(value: &EVT_VARIANT) -> Option<OsString> {
    if value.Type != EvtVarTypeString as u32 {
        return None;
    }
    // 由 Windows 保證字串隨渲染緩衝區存活並以 NUL 結束。
    unsafe {
        let text = value.Anonymous.StringVal;
        if text.is_null() {
            return None;
        }
        let length = (0..).take_while(|offset| *text.add(*offset) != 0).count();
        Some(OsString::from_wide(std::slice::from_raw_parts(
            text, length,
        )))
    }
}

fn time_utc(ticks: u64) -> io::Result<String> {
    let filetime = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    check(unsafe { FileTimeToSystemTime(&filetime, &mut time) })?;
    Ok(format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:07}Z",
        time.wYear,
        time.wMonth,
        time.wDay,
        time.wHour,
        time.wMinute,
        time.wSecond,
        ticks % 10_000_000,
    ))
}

#[derive(Serialize)]
struct Record {
    time_utc: String,
    channel: String,
    id: u16,
    record: u64,
    pid: Option<u32>,
    tid: Option<u32>,
    release: String,
    host: String,
    component: String,
    operation: String,
    details: serde_json::Value,
}

fn record(system: &[EVT_VARIANT], fields: &[EVT_VARIANT]) -> io::Result<Record> {
    if system.len() != EvtSystemPropertyIdEND as usize {
        return Err(invalid_event());
    }
    let system = |index: EVT_SYSTEM_PROPERTY_ID| &system[index as usize];
    let text = |value: &EVT_VARIANT| {
        os_string(value)
            .and_then(|value| value.into_string().ok())
            .ok_or_else(invalid_event)
    };
    let id = system(EvtSystemEventID);
    let index = system(EvtSystemEventRecordId);
    let time = system(EvtSystemTimeCreated);
    let process = |field| {
        let value = system(field);
        (value.Type == EvtVarTypeUInt32 as u32).then_some(unsafe { value.Anonymous.UInt32Val })
    };
    if id.Type != EvtVarTypeUInt16 as u32
        || index.Type != EvtVarTypeUInt64 as u32
        || time.Type != EvtVarTypeFileTime as u32
    {
        return Err(invalid_event());
    }
    let [release, host, component, operation, details] = fields else {
        return Err(invalid_event());
    };
    Ok(Record {
        time_utc: time_utc(unsafe { time.Anonymous.FileTimeVal })?,
        channel: text(system(EvtSystemChannel))?,
        id: unsafe { id.Anonymous.UInt16Val },
        record: unsafe { index.Anonymous.UInt64Val },
        pid: process(EvtSystemProcessID),
        tid: process(EvtSystemThreadID),
        release: text(release)?,
        host: text(host)?,
        component: text(component)?,
        operation: text(operation)?,
        details: serde_json::from_str(&text(details)?)?,
    })
}

fn query(hours: u32) -> io::Result<Handle> {
    let age = u64::from(hours) * 3_600_000;
    let mut xml = String::from("<QueryList><Query Id=\"0\">");
    for channel in [OPERATIONAL, DIAGNOSTIC] {
        xml.push_str(&format!(
            "<Select Path=\"{channel}\">*[System[Provider[@Name='{PROVIDER}'] and \
             TimeCreated[timediff(@SystemTime) &lt;= {age}]]]</Select>"
        ));
    }
    xml.push_str("</Query></QueryList>");
    Handle::open(unsafe {
        EvtQuery(
            0,
            ptr::null(),
            wide(&xml).as_ptr(),
            EvtQueryChannelPath | EvtQueryReverseDirection,
        )
    })
}

pub(super) fn write_jsonl(mut output: impl Write, hours: u32, limit: u32) -> io::Result<u32> {
    let query = query(hours)?;
    let system =
        Handle::open(unsafe { EvtCreateRenderContext(0, ptr::null(), EvtRenderContextSystem) })?;
    let user =
        Handle::open(unsafe { EvtCreateRenderContext(0, ptr::null(), EvtRenderContextUser) })?;
    let mut system_buffer = Buffer::new();
    let mut user_buffer = Buffer::new();
    let mut count = 0;
    while count < limit {
        let mut event = 0;
        let mut returned = 0;
        if let Err(error) =
            check(unsafe { EvtNext(query.0, 1, &mut event, 5_000, 0, &mut returned) })
        {
            if error.raw_os_error() == Some(ERROR_NO_MORE_ITEMS as i32) {
                break;
            }
            return Err(error);
        }
        let event = Handle::open(event)?;
        let record = record(
            system_buffer.render(&system, &event)?,
            user_buffer.render(&user, &event)?,
        )?;
        serde_json::to_writer(&mut output, &record)?;
        output.write_all(b"\n")?;
        count += 1;
    }
    output.flush()?;
    Ok(count)
}

pub(super) fn validate_range(hours: u32, limit: u32) -> Result<(), String> {
    if (1..=720).contains(&hours) && (1..=10_000).contains(&limit) {
        Ok(())
    } else {
        Err("日誌範圍須為 1 至 720 小時及 1 至 10000 筆".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetime_keeps_utc_and_submillisecond_precision() {
        assert_eq!(
            time_utc(116_444_736_001_234_567).unwrap(),
            "1970-01-01T00:00:00.1234567Z"
        );
    }
}
