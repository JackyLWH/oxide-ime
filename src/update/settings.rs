//! 維護設定視窗、排程及手動檢查共用的文字設定。
use std::fs;
use std::io;
use std::path::Path;

pub(crate) const POLICY: &str = "update-policy.txt";
pub(crate) const INTERVAL: &str = "update-interval.txt";
pub(crate) const GROUPS: [&str; 6] = ["cangjie", "stroke", "jyutping", "opencc", "s2t", "ranking"];
pub(crate) const LABELS: [&str; GROUPS.len()] =
    ["倉頡", "筆劃", "粵拼", "繁轉簡", "簡轉繁", "常用字及字頻"];
pub(crate) const PERIODS: [u64; 5] = [7, 1, 14, 30, 0];
pub(crate) const DEFAULT_PERIOD: u64 = 30;

pub(crate) struct Policy {
    pub(crate) selected: [bool; GROUPS.len()],
    pub(crate) valid: bool,
}

impl Policy {
    pub(crate) fn default_for(installed: bool) -> Self {
        Self {
            selected: [installed, true, true, true, true, false],
            valid: true,
        }
    }
}

pub(crate) fn read_policy(setting: &Path) -> io::Result<Policy> {
    let value = fs::read_to_string(setting.join(POLICY))?;
    let mut policy = Policy {
        selected: [false; GROUPS.len()],
        valid: true,
    };
    for key in value
        .trim_start_matches('\u{feff}')
        .split_ascii_whitespace()
    {
        if let Some(index) = GROUPS.iter().position(|group| *group == key) {
            policy.selected[index] = true;
        } else {
            // 設定視窗仍可顯示及修正其他已知選項。
            policy.valid = false;
        }
    }
    Ok(policy)
}

pub(crate) fn read_interval(setting: &Path) -> io::Result<u64> {
    Ok(match fs::read_to_string(setting.join(INTERVAL)) {
        Ok(value) => value
            .trim_start_matches('\u{feff}')
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|days| PERIODS.contains(days))
            .unwrap_or(DEFAULT_PERIOD),
        Err(error) if error.kind() == io::ErrorKind::NotFound => DEFAULT_PERIOD,
        Err(error) => return Err(error),
    })
}
