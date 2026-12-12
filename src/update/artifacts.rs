//! 一輪更新只解析一次 main。清單和各組檔案均以同一個不可變修訂下載。
use std::collections::BTreeMap;

use super::{digest, files, message, status, validate, Failure, Update, Updated};
#[cfg(feature = "private-discord")]
use crate::public_data;

const REPO: &str = "JackyLWH/oxide-ime";
const MANIFEST: &str = "assets/dictionary-build/manifest.json";

pub(super) struct Snapshot {
    revision: String,
    hashes: BTreeMap<String, String>,
}

impl Snapshot {
    pub(super) fn fetch(update: &Update<'_>) -> Result<Self, Failure> {
        let revision = update.source.latest(REPO, "main")?;
        let hashes = serde_json::from_str(&revision.file(MANIFEST)?).map_err(message)?;
        Ok(Self {
            revision: revision.sha,
            hashes,
        })
    }

    fn group(
        &self,
        names: &[&str],
        mut fetch: impl FnMut(&str) -> Result<String, Failure>,
    ) -> Result<Vec<String>, Failure> {
        let mut contents = Vec::with_capacity(names.len());
        for name in names {
            let expected = self
                .hashes
                .get(*name)
                .ok_or_else(|| format!("成品清單缺少 {name}"))?;
            let text = fetch(&format!("assets/templates/{name}"))?;
            if digest(text.as_bytes())? != *expected {
                return Err(format!("{name} 的 SHA-256 與成品清單不符").into());
            }
            contents.push(text);
        }
        validate(names, &contents)?;
        Ok(contents)
    }

    pub(super) fn apply(&self, update: &Update<'_>, names: &[&str]) -> Result<Updated, Failure> {
        let fetch = |path: &str| {
            update.source.get(&format!(
                "https://raw.githubusercontent.com/{REPO}/{}/{path}",
                self.revision
            ))
        };
        let contents = self.group(names, fetch)?;
        let tables: Vec<_> = names
            .iter()
            .copied()
            .zip(contents.iter().map(String::as_bytes))
            .collect();
        let changed = files::replace(update.data, update.setting, &tables)?;
        let result = status(changed, &self.revision);
        #[cfg(feature = "private-discord")]
        if names == [public_data::S2T_PHRASES] {
            // 舊有自用通知在確認 GitHub 兩種郵件送達前保留，不在用戶機重建詞表。
            let notice = (|| -> Result<_, Failure> {
                let choices = serde_json::from_str(&fetch("scripts/dictionaries/choices.json")?)
                    .map_err(message)?;
                Ok(super::discord::notify_s2t(
                    update.setting,
                    &update.source.curl,
                    &choices,
                )?)
            })();
            if notice.is_err() {
                crate::diagnostics::event(
                    crate::diagnostics::Level::Warning,
                    "update",
                    "s2t_discord_notify_failed",
                    &[],
                );
            }
        }
        Ok(result)
    }
}
