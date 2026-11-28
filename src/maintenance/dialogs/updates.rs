//! 手動更新的進度及結果，與背景檢查的非置頂通知。
use std::path::Path;
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::thread;
use std::{ffi::OsStr, io, ptr};

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::{Controls::*, WindowsAndMessaging::*};

use super::{native, settings, windows};
use crate::update::{self, release::ReleaseCheck, GroupStatus, Report};
use crate::win32::wide;

fn with_progress<T: Send>(
    heading: &str,
    steps: usize,
    work: impl FnOnce(&Sender<(usize, String)>) -> T + Send,
) -> Result<T, String> {
    thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        let worker = scope.spawn(move || work(&send));
        let task = native::Task {
            heading,
            body: "正在準備…",
            buttons: TDCBF_OK_BUTTON,
            flags: TDF_CALLBACK_TIMER
                | if steps == 0 {
                    TDF_SHOW_MARQUEE_PROGRESS_BAR
                } else {
                    TDF_SHOW_PROGRESS_BAR
                },
            width: 240,
            ..Default::default()
        };
        let dialog = task.show(|window, event, _, _| {
            match event {
                TDN_CREATED => unsafe {
                    SendMessageW(window, TDM_ENABLE_BUTTON as u32, IDOK as usize, 0);
                    if steps == 0 {
                        SendMessageW(window, TDM_SET_PROGRESS_BAR_MARQUEE as u32, 1, 0);
                    } else {
                        SendMessageW(
                            window,
                            TDM_SET_PROGRESS_BAR_RANGE as u32,
                            0,
                            (steps as isize) << 16,
                        );
                    }
                },
                TDN_TIMER => loop {
                    match receive.try_recv() {
                        Ok((done, status)) => unsafe {
                            SendMessageW(window, TDM_SET_PROGRESS_BAR_POS as u32, done, 0);
                            SendMessageW(
                                window,
                                TDM_SET_ELEMENT_TEXT as u32,
                                TDE_CONTENT as usize,
                                wide(&status).as_ptr() as isize,
                            );
                        },
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => unsafe {
                            if steps != 0 {
                                SendMessageW(window, TDM_SET_PROGRESS_BAR_POS as u32, steps, 0);
                            }
                            SendMessageW(window, TDM_ENABLE_BUTTON as u32, IDOK as usize, 1);
                            PostMessageW(window, TDM_CLICK_BUTTON as u32, IDOK as usize, 0);
                            break;
                        },
                    }
                },
                _ => (),
            }
            0
        });
        let result = worker.join().map_err(|_| "背景更新程序異常結束")?;
        dialog?;
        Ok(result)
    })
}

pub(super) fn dictionaries(root: &Path, setting: &Path, installed: bool) -> Result<(), String> {
    let total = update::settings::GROUPS.len();
    let result = with_progress("更新詞庫", total, |send| {
        update::run(root, |progress| {
            let verb = if progress.enabled {
                "正在檢查"
            } else {
                "已停用"
            };
            let _ = send.send((
                progress.index,
                format!("{} / {total}　{verb}{}", progress.index + 1, progress.label),
            ));
        })
    })?;
    report(&result.unwrap_or_else(Report::not_run), setting, installed)
}

fn report(report: &Report, setting: &Path, installed: bool) -> Result<(), String> {
    let mut body = String::new();
    for group in &report.0 {
        let result = match &group.status {
            GroupStatus::Changed(files) => format!(
                "已取消此組更新，檔案已更改或刪除（{}）。可在<a href=\"settings\">定期更新設定</a>中停用此組更新。",
                native::escape(&files.join("、"))
            ),
            status => native::escape(&status.popup_text()),
        };
        body.push_str(&format!("{}　{result}\n\n", group.label));
    }
    native::Task {
        heading: if report.failed() {
            "詞庫更新結果"
        } else {
            "詞庫更新完成"
        },
        body: body.trim_end(),
        footer: "<a href=\"settings\">定期更新設定…</a>",
        buttons: TDCBF_CLOSE_BUTTON,
        flags: TDF_ENABLE_HYPERLINKS | TDF_ALLOW_DIALOG_CANCELLATION,
        width: 322,
        ..Default::default()
    }
    .show(|window, event, _, _| {
        if event == TDN_HYPERLINK_CLICKED {
            if let Err(error) = settings::updates_for(window, setting, installed) {
                windows::show_message(window, &error, 0x10);
            }
        }
        0
    })
    .map(|_| ())
}

pub(super) fn notify_scheduled(
    report: &Report,
    setting: &Path,
    installed: bool,
) -> Result<(), String> {
    const DIALOG: u16 = 105;
    const BODY: i32 = 150;
    const SETTINGS: i32 = 151;
    const USER: i32 = (2 * std::mem::size_of::<isize>()) as i32;

    struct Notice<'a> {
        text: String,
        setting: &'a Path,
        installed: bool,
    }

    unsafe extern "system" fn event(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> isize {
        if message == WM_INITDIALOG {
            SetWindowLongPtrW(window, USER, lparam as _);
            let state = &*(lparam as *const Notice<'_>);
            native::set_icon(window);
            SetDlgItemTextW(window, BODY, wide(&state.text).as_ptr());
            SetDlgItemTextW(window, SETTINGS, wide("<a>定期更新設定…</a>").as_ptr());
            return 0;
        }
        match message {
            WM_CLOSE => DestroyWindow(window) as isize,
            WM_COMMAND if (wparam & 0xffff) as i32 == IDCANCEL => DestroyWindow(window) as isize,
            WM_NOTIFY if lparam != 0 => {
                let notice = &*(lparam as *const NMHDR);
                if notice.idFrom == SETTINGS as usize && matches!(notice.code, NM_CLICK | NM_RETURN)
                {
                    let state = &*(GetWindowLongPtrW(window, USER) as *const Notice<'_>);
                    if let Err(error) =
                        settings::updates_for(window, state.setting, state.installed)
                    {
                        windows::show_message(window, &error, MB_ICONERROR);
                    }
                    return 1;
                }
                0
            }
            _ => 0,
        }
    }

    let state = Notice {
        text: report.popup_summary().replace('\n', "\r\n"),
        setting,
        installed,
    };
    let controls = INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LINK_CLASS,
    };
    unsafe {
        if InitCommonControlsEx(&controls) == 0 {
            return Err(io::Error::last_os_error().to_string());
        }
        let window = CreateDialogParamW(
            native::module(),
            native::resource(DIALOG),
            ptr::null_mut(),
            Some(event),
            ptr::from_ref(&state) as isize,
        );
        if window.is_null() {
            return Err(format!(
                "無法顯示定期更新結果（{}）",
                io::Error::last_os_error()
            ));
        }
        // 先建立隱藏的非模態視窗，再以 Windows 明確不啟用的方式顯示。
        ShowWindow(window, SW_SHOWNOACTIVATE);
        native::message_loop(window, |_| false)
    }
}

pub(super) fn program(release: &str) -> Result<(), String> {
    let result = with_progress("檢查更新", 0, |_| update::release::check(release))?;
    let (heading, body, footer) = match result {
        Ok(ReleaseCheck::Available(latest)) => (
            "有新版本可供下載",
            format!("目前版本　{release}\n最新版本　{latest}"),
            "<a href=\"release\">開啟 GitHub 發佈頁</a>",
        ),
        Ok(ReleaseCheck::Current(latest)) => (
            "目前已是最新版本",
            format!("目前版本　{release}\n已發佈版本　{latest}"),
            "",
        ),
        Ok(ReleaseCheck::Unpublished) => {
            ("目前沒有公開發佈版本", format!("目前版本　{release}"), "")
        }
        Err(reason) => ("未能檢查程式更新", reason, ""),
    };
    native::Task {
        heading,
        body: &native::escape(&body),
        footer,
        flags: TDF_ENABLE_HYPERLINKS | TDF_ALLOW_DIALOG_CANCELLATION,
        buttons: TDCBF_CLOSE_BUTTON,
        ..Default::default()
    }
    .show(|window, event, _, _| {
        if event == TDN_HYPERLINK_CLICKED {
            if let Err(error) = native::open(OsStr::new(update::release::PAGE)) {
                windows::show_message(window, &error, 0x10);
            }
        }
        0
    })
    .map(|_| ())
}
