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

    fn install_group(
        &self,
        update: &Update<'_>,
        names: &[&str],
        verified: &BTreeMap<String, String>,
        mut fetch: impl FnMut(&str) -> Result<String, Failure>,
    ) -> Result<bool, Failure> {
        // 先核對用戶檔案與基準，整組雜湊相同才可略過下載。
        if names.iter().all(|name| {
            self.hashes
                .get(*name)
                .is_some_and(|expected| verified.get(*name) == Some(expected))
        }) {
            return Ok(false);
        }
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
        let tables: Vec<_> = names
            .iter()
            .copied()
            .zip(contents.iter().map(String::as_bytes))
            .collect();
        files::replace(update.data, update.setting, &tables)
    }

    pub(super) fn apply(
        &self,
        update: &Update<'_>,
        names: &[&str],
        verified: &BTreeMap<String, String>,
    ) -> Result<Updated, Failure> {
        let fetch = |path: &str| {
            update.source.get(&format!(
                "https://raw.githubusercontent.com/{REPO}/{}/{path}",
                self.revision
            ))
        };
        let changed = self.install_group(update, names, verified, fetch)?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::public_data::{test_template, CHARACTERS, CUSTOM, PHRASES};
    use std::fs;

    #[test]
    fn pinned_pair_must_download_and_validate_before_publication() {
        let data = crate::tests::fixture_dir("pinned-download");
        let setting = data.join("setting");
        let dir = data.join("dictionaries");
        fs::create_dir(&setting).unwrap();
        fs::create_dir_all(dir.join("t2s")).unwrap();
        let templates =
            crate::project_files::templates(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
        let baseline = files::initial_baseline_bytes(&templates).unwrap();
        fs::write(data.join(".initialized"), &baseline).unwrap();
        fs::write(dir.join(CUSTOM), "自訂").unwrap();
        let pair = [CHARACTERS, PHRASES];
        let original = pair.map(test_template);
        for (name, text) in pair.iter().zip(&original) {
            fs::write(dir.join(name), text).unwrap();
        }
        let update = Update {
            data: &data,
            setting: &setting,
            source: super::super::Download::new(&setting).unwrap(),
        };
        let mut snapshot = Snapshot {
            revision: "0".repeat(40),
            hashes: BTreeMap::new(),
        };
        let new = original.each_ref().map(|s| format!("{s}\n# 驗證\n"));
        for phase in 0..4 {
            for (name, text) in pair.iter().zip(&new) {
                snapshot
                    .hashes
                    .insert(name.to_string(), digest(text.as_bytes()).unwrap());
            }
            if phase == 2 {
                snapshot
                    .hashes
                    .insert(PHRASES.into(), digest(b"invalid").unwrap());
            }
            let verified = files::check_sources(&data, &pair).unwrap();
            let result = snapshot.install_group(&update, &pair, &verified, |path| {
                if path == format!("assets/templates/{CHARACTERS}") {
                    return Ok(new[0].clone());
                }
                assert_eq!(path, format!("assets/templates/{PHRASES}"));
                match phase {
                    0 => Err(Failure::Download("斷線".into())),
                    1 | 2 => Ok("invalid".into()),
                    _ => Ok(new[1].clone()),
                }
            });
            let expected = if phase == 3 {
                assert!(result.unwrap());
                &new
            } else {
                assert!(result.is_err());
                assert_eq!(fs::read(data.join(".initialized")).unwrap(), baseline);
                &original
            };
            for (name, text) in pair.iter().zip(expected) {
                assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), *text);
            }
            assert_eq!(fs::read_to_string(dir.join(CUSTOM)).unwrap(), "自訂");
        }
        let verified = files::check_sources(&data, &pair).unwrap();
        assert!(!snapshot
            .install_group(&update, &pair, &verified, |_| panic!(
                "同組成品相同不應重新下載"
            ))
            .unwrap());
        crate::tests::remove_fixture(&data);
    }
}
