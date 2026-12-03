//! 發行元件的檔名規則，供安裝管理、字庫服務及維護程式查找共用。
use std::path::{Path, PathBuf};

#[derive(Clone, Copy)]
pub(crate) enum Binary {
    Dll64,
    Dll32,
    Broker,
    Maintenance,
}

impl Binary {
    pub(crate) const ALL: [Self; 4] = [Self::Dll64, Self::Dll32, Self::Broker, Self::Maintenance];

    fn parts(self) -> (&'static str, &'static str) {
        match self {
            Self::Dll64 => ("oxide_ime_", ".dll"),
            Self::Dll32 => ("oxide_ime_", "_x86.dll"),
            Self::Broker => ("oxide_ime_broker_", ".exe"),
            Self::Maintenance => ("oxide_ime_maintenance_", ".exe"),
        }
    }

    pub(crate) fn path(self, directory: &Path, release: &str) -> PathBuf {
        let (prefix, suffix) = self.parts();
        directory.join(format!("{prefix}{release}{suffix}"))
    }

    pub(crate) fn release(self, name: &str) -> Option<&str> {
        let (prefix, suffix) = self.parts();
        let release = name.strip_prefix(prefix)?.strip_suffix(suffix)?;
        valid_release(release).then_some(release)
    }

    pub(crate) fn matches(self, path: &Path) -> bool {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| self.release(&name.to_ascii_lowercase()).is_some())
    }
}

fn valid_release(release: &str) -> bool {
    let Some(version) = release.strip_prefix('v') else {
        return false;
    };
    let mut parts = version.split('.');
    let major = parts.next().unwrap_or("");
    let minor = parts.next().unwrap_or("");
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    !major.starts_with('0')
        && numeric(major)
        && numeric(minor)
        && parts.next().is_none_or(numeric)
        && parts.next().is_none()
}
