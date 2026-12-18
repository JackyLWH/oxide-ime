//! 管理 Oxide IME 的 Windows 事件通道及 JSONL 匯出。
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::mem::size_of;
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
        // SAFETY: 每個成功取得嘅事件控制代碼由 Handle 獨佔，只關閉一次。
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
    // SAFETY: 通道名稱以 NUL 結尾，空工作階段指本機。
    Handle::open(unsafe { EvtOpenChannelConfig(0, wide(channel).as_ptr(), 0) })
}

pub(super) fn detailed_enabled() -> io::Result<bool> {
    let config = open_channel(DIAGNOSTIC)?;
    let mut value = EVT_VARIANT::default();
    let mut used = 0;
    // SAFETY: value 按 EVT_VARIANT 對齊，容量以位元組傳入，used 可寫。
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
    // SAFETY: 已檢查 Type 為 EvtVarTypeBoolean 先讀對應 union 成員。
    Ok(unsafe { value.Anonymous.BooleanVal != 0 })
}

pub(super) fn enable_detailed() -> io::Result<()> {
    let config = open_channel(DIAGNOSTIC)?;
    let value = EVT_VARIANT {
        Anonymous: EVT_VARIANT_0 { BooleanVal: 1 },
        Type: EvtVarTypeBoolean as u32,
        Count: 0,
    };
    // SAFETY: value 嘅 Type 同 BooleanVal 相符，設定控制代碼仍開啟。
    check(unsafe { EvtSetChannelConfigProperty(config.0, EvtChannelConfigEnabled, 0, &value) })?;
    // SAFETY: 儲存同一完整設定控制代碼，保留參數為零。
    check(unsafe { EvtSaveChannelConfig(config.0, 0) })
}

pub(super) fn clear(elevated: bool) -> Result<(), String> {
    if !elevated {
        let maintenance =
            std::env::current_exe().map_err(|error| format!("無法定位維護程式（{error}）"))?;
        return windows::run_elevated(&maintenance, "--events clear");
    }
    let failures: Vec<_> = [OPERATIONAL, DIAGNOSTIC]
        .into_iter()
        .filter_map(|channel| {
            // SAFETY: 本機通道名稱有效至返回，空備份路徑表示直接清除。
            check(unsafe { EvtClearLog(0, wide(channel).as_ptr(), ptr::null(), 0) })
                .err()
                .map(|error| format!("無法清空 {channel}（{error}）"))
        })
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

pub(super) fn resource_path() -> io::Result<Option<PathBuf>> {
    // SAFETY: 提供者名稱以 NUL 結尾，傳回嘅 metadata 控制代碼由 Handle 管理。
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
    // SAFETY: fill 提供對齊緩衝區及實際位元組數，成功後先解析。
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
        // SAFETY: 事件及 render context 均由 Handle 借用，fill 管理容量同輸出數量。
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
    // SAFETY: 已核對字串類型，StringVal 非空先喺 Windows 渲染緩衝區有效期內複製。
    unsafe {
        let text = value.Anonymous.StringVal;
        if text.is_null() {
            return None;
        }
        Some(crate::win32::copy_wide(text))
    }
}

fn time_utc(ticks: u64) -> io::Result<String> {
    let filetime = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut time = SYSTEMTIME::default();
    // SAFETY: FILETIME 已初始化，SYSTEMTIME 輸出獨立可寫。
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
        if value.Type != EvtVarTypeUInt32 as u32 {
            return None;
        }
        // SAFETY: 已確認 Type 為 UInt32，先讀對應 union 成員。
        Some(unsafe { value.Anonymous.UInt32Val })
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
        // SAFETY: 已核對事件時間類型為 FileTime。
        time_utc: time_utc(unsafe { time.Anonymous.FileTimeVal })?,
        channel: text(system(EvtSystemChannel))?,
        // SAFETY: 已核對事件編號類型為 UInt16。
        id: unsafe { id.Anonymous.UInt16Val },
        // SAFETY: 已核對記錄序號類型為 UInt64。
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
    // SAFETY: 查詢及通道使用 NUL 結尾 UTF-16，本機查詢結果交由 Handle 管理。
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
        // SAFETY: 系統欄位由 Windows 選取，路徑陣列長度為零。
        Handle::open(unsafe { EvtCreateRenderContext(0, ptr::null(), EvtRenderContextSystem) })?;
    let user =
        // SAFETY: 使用者欄位由 Windows 選取，唔傳入路徑陣列。
        Handle::open(unsafe { EvtCreateRenderContext(0, ptr::null(), EvtRenderContextUser) })?;
    let mut system_buffer = Buffer::new();
    let mut user_buffer = Buffer::new();
    let mut count = 0;
    while count < limit {
        let mut event = 0;
        let mut returned = 0;
        if let Err(error) =
            // SAFETY: 控制代碼陣列容量同要求數量一致，實際筆數由獨立欄位接收。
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
