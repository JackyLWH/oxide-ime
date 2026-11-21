//! 在登入工作階段啟動字庫服務、定期檢查資料和處理指定程式的前景重啟。
pub(super) mod programs;

use std::fs;
use std::path::Path;
use std::process::Child;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use super::{
    broker, broker_command, data, initialise, log_session, profile as registration, project_files,
    require_normal_user, setup, spawn_self, windows,
};
use crate::update::{self, settings};
use crate::win32::hidden_command;

const SETTINGS_POLL: Duration = Duration::from_secs(2);
const UPDATE_POLL: Duration = Duration::from_secs(60);
const FOREGROUND_POLL: Duration = Duration::from_millis(150);
const BROKER_STABLE: Duration = Duration::from_secs(10);
const BROKER_MAX_DELAY: Duration = Duration::from_secs(60);

struct BrokerWatch {
    child: Option<(Child, Instant)>,
    retry_at: Instant,
    delay: Duration,
    replace: bool,
}

impl BrokerWatch {
    fn new(now: Instant, replace: bool) -> Self {
        Self {
            child: None,
            retry_at: now,
            delay: SETTINGS_POLL,
            replace,
        }
    }

    fn poll(&mut self, root: &Path, now: Instant) {
        if let Some((child, started)) = &mut self.child {
            let exit_code = match child.try_wait() {
                Ok(None) => {
                    if now.duration_since(*started) >= BROKER_STABLE {
                        self.retry_at = now;
                        self.delay = SETTINGS_POLL;
                    }
                    return;
                }
                Ok(Some(status)) => status.code(),
                Err(_) => None,
            };
            crate::diagnostics::event(
                crate::diagnostics::Level::Warning,
                "session",
                "broker_stopped",
                &[("exit_code", i64::from(exit_code.unwrap_or(-1)))],
            );
            self.child = None;
        }
        if !self.replace && broker::check(None).is_ok() {
            // 手動重啟可能已交由另一個 Broker 接手。
            self.retry_at = now;
            self.delay = SETTINGS_POLL;
            return;
        }
        if now < self.retry_at {
            return;
        }
        let Ok(Some(_lock)) = windows::Lock::acquire("Restart") else {
            return;
        };
        if !self.replace && broker::check(None).is_ok() {
            return;
        }
        self.retry_at = now + self.delay;
        self.delay = (self.delay * 2).min(BROKER_MAX_DELAY);
        let mut command = broker_command(root);
        if self.replace {
            command.arg("--restart-broker");
        }
        match command.spawn() {
            Ok(child) => {
                self.replace = false;
                self.child = Some((child, now));
                log_session("broker_start_requested", true);
            }
            Err(_) => log_session("broker_start_failed", false),
        }
    }
}

pub(super) fn run(root: &Path, after_upgrade: bool) -> Result<(), String> {
    require_normal_user()?;
    let timeout = if after_upgrade { 10_000 } else { 0 };
    let Some(_lock) = windows::Lock::acquire_for("Session", timeout)? else {
        return Ok(());
    };
    let initialise_sources = || {
        let sources = setup::templates()?;
        initialise(
            root,
            data::DEFAULT_POLICY,
            false,
            sources.as_ref().map(|source| source.path.as_path()),
            false,
        )
    };
    let mut retry_sources = initialise_sources().is_err();
    if retry_sources {
        log_session("setup_sources_deferred", false);
        initialise(root, data::DEFAULT_POLICY, false, None, false)?;
    }
    let mut next_initialise = Instant::now() + UPDATE_POLL;
    let user_data = project_files::user_data(root)?;
    let directory = user_data.join("setting");
    let mut broker_watch = BrokerWatch::new(Instant::now(), after_upgrade);
    log_session("session_started", true);
    let mut programs = programs::Watch::new();
    let mut next_settings = Instant::now();
    let mut next_update = Instant::now();
    let mut next_update_attempt = next_update;
    let mut updater: Option<Child> = None;
    loop {
        let now = Instant::now();
        if now >= next_settings {
            if let Ok(Some(successor)) = super::registration::successor(root) {
                let started = hidden_command(successor)
                    .arg("--session-after-upgrade")
                    .spawn();
                log_session("session_upgrade_requested", started.is_ok());
                if started.is_ok() {
                    return Ok(());
                }
            }
            if retry_sources && now >= next_initialise {
                retry_sources = initialise_sources().is_err();
                log_session("setup_sources_retried", !retry_sources);
                next_initialise = now + UPDATE_POLL;
            }
            broker_watch.poll(root, now);
            programs.reload(&directory);
            next_settings = now + SETTINGS_POLL;
        }
        if let Some(foreground) = programs.ready(now) {
            if registration::profile_is_active() && foreground.is_current() {
                let key = foreground.key;
                let done = restart(root, || {
                    foreground.is_current() && registration::profile_is_active()
                });
                match done {
                    Ok(true) => programs.handled(key),
                    Ok(false) => (),
                    Err(_) => {
                        log_session("auto_restart_failed", false);
                        programs.handled(key);
                    }
                }
            }
        }
        if now >= next_update {
            next_update = now + UPDATE_POLL;
            if updater
                .as_mut()
                .is_some_and(|child| matches!(child.try_wait(), Ok(Some(_)) | Err(_)))
            {
                updater.take();
            }
            if updater.is_none()
                && recover_updates(&user_data, &directory)
                && now >= next_update_attempt
                && update_due(&directory, SystemTime::now())
            {
                match spawn_self("--update-scheduled") {
                    Ok(child) => {
                        updater = Some(child);
                        // 如果無法寫下檢查紀錄，也留時間給網路或資料目錄恢復。
                        next_update_attempt = now + Duration::from_secs(3600);
                    }
                    Err(_) => log_session("update_start_failed", false),
                }
            }
        }
        thread::sleep(if programs.is_empty() {
            SETTINGS_POLL
        } else {
            FOREGROUND_POLL
        });
    }
}

fn recover_updates(data: &Path, setting: &Path) -> bool {
    match update::recover_pending(data, setting) {
        Ok(ready) => ready,
        Err(_) => {
            log_session("update_recovery_failed", false);
            false
        }
    }
}

fn update_due(directory: &Path, now: SystemTime) -> bool {
    let Ok(policy) = settings::read_policy(directory) else {
        return false;
    };
    if !policy.valid || !policy.selected.contains(&true) {
        return false;
    }
    let days = settings::read_interval(directory).unwrap_or(settings::DEFAULT_PERIOD);
    if days == 0 {
        return false;
    }
    let last = [data::REPORT, settings::POLICY]
        .into_iter()
        .filter_map(|file| fs::metadata(directory.join(file)).ok()?.modified().ok())
        .next();
    last.and_then(|last| now.duration_since(last).ok())
        .is_some_and(|elapsed| elapsed >= Duration::from_secs(days * 86_400))
}

pub(super) fn restart(root: &Path, still_requested: impl Fn() -> bool) -> Result<bool, String> {
    require_normal_user()?;
    let Some(_lock) = windows::Lock::acquire("Restart")? else {
        return Ok(false);
    };
    if !still_requested() {
        return Ok(false);
    }
    let mut child = broker_command(root)
        .arg("--restart-broker")
        .spawn()
        .map_err(|error| format!("字庫服務未能重新啟動（{error}）"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    let ready = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            return Err(format!("字庫服務未能重新啟動（{status}）"));
        }
        if broker::check(Some(child.id())).is_ok() {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(120));
    };
    log_session("broker_restarted", ready);
    if !ready {
        return Err("字庫服務未能重新啟動".into());
    }
    if !still_requested() {
        return Ok(false);
    }
    let run_profile = |operation| {
        spawn_self(operation)?
            .wait()
            .map(|status| status.success())
            .map_err(|error| error.to_string())
    };
    let released = run_profile("--release-profile");
    let activated = run_profile("--activate-profile");
    log_session("profile_restarted", matches!(activated, Ok(true)));
    if !activated? {
        return Err("Windows 未能重新啟用 Oxide IME。可按 Win+Space 選取。".into());
    }
    if !released? {
        return Err("Oxide IME 已啟用。Windows 未能釋放先前的輸入服務。".into());
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_policy_and_interval_respect_scheduling_settings() {
        let setting = crate::tests::fixture_dir("audit-update-schedule-bom");
        let now = SystemTime::now() + Duration::from_secs(8 * 86_400);
        fs::write(setting.join(settings::POLICY), "\u{feff}ranking\r\n").unwrap();
        fs::write(setting.join(settings::INTERVAL), "\u{feff}0\r\n").unwrap();
        assert!(!update_due(&setting, now));
        fs::write(setting.join(settings::INTERVAL), "\u{feff}1\r\n").unwrap();
        assert!(update_due(&setting, now));
        fs::write(setting.join(settings::POLICY), "\u{feff}\r\n").unwrap();
        assert!(!update_due(&setting, now));
        crate::tests::remove_fixture(&setting);
    }
}
