//! 將 OpenCC 簡轉繁詞組按同文堂的香港用字規則重建為 JSON。
use std::collections::BTreeMap;
#[cfg(any(test, feature = "dictionary-build"))]
use std::collections::HashSet;

use serde::{Deserialize, Serialize};

#[cfg(any(test, feature = "dictionary-build"))]
use super::message;

#[cfg(any(test, feature = "dictionary-build"))]
const TAI_EXCEPTIONS: [&str; 6] = ["臺灣", "臺北", "臺中", "臺南", "臺東", "臺西"];

#[derive(Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct Choice {
    candidates: Vec<String>,
    pub(super) output: String,
}

pub(super) type Choices = BTreeMap<String, Choice>;

#[cfg(any(test, feature = "dictionary-build"))]
struct Resolved {
    phrases: BTreeMap<String, String>,

    choices: Choices,
}

#[cfg(any(test, feature = "dictionary-build"))]
pub(super) struct Build {
    pub(super) json: String,
    pub(super) choices: Choices,
}

#[cfg(any(test, feature = "dictionary-build"))]
struct Rules {
    overrides: BTreeMap<String, String>,
    replacements: Vec<(String, String)>,
    exclusions: HashSet<String>,
}

#[cfg(any(test, feature = "dictionary-build"))]
impl Rules {
    fn parse([overrides, replacements, exclusions]: [&str; 3]) -> Result<Self, String> {
        Ok(Self {
            overrides: serde_json::from_str(overrides).map_err(message)?,
            replacements: serde_json::from_str(replacements).map_err(message)?,
            exclusions: serde_json::from_str(exclusions).map_err(message)?,
        })
    }

    fn apply(&self, source: &str) -> Result<Resolved, String> {
        let mut seen = HashSet::new();
        let mut phrases = BTreeMap::new();

        let mut choices = Choices::new();
        for line in source.trim_start_matches('\u{feff}').lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (key, values) = line.split_once('\t').ok_or("OpenCC 簡轉繁詞組缺少欄位")?;
            let mut values = values.split_whitespace();
            let first = values.next().ok_or("OpenCC 簡轉繁詞組缺少候選")?;
            if key.is_empty()
                || key.chars().any(char::is_whitespace)
                || line.contains('\0')
                || !seen.insert(key)
            {
                return Err(format!("OpenCC 簡轉繁有無效或重複詞條（{key}）"));
            }
            if self.exclusions.contains(key) {
                continue;
            }
            let override_value = self.overrides.get(key);
            let mut value = override_value.cloned().unwrap_or_else(|| first.to_owned());
            for (old, new) in &self.replacements {
                value = value.replace(old, new);
            }
            if !TAI_EXCEPTIONS.iter().any(|part| value.contains(part)) {
                value = value.replace('檯', "枱").replace('臺', "台");
            }
            if value.is_empty() || value.contains('\0') {
                return Err(format!("OpenCC 簡轉繁有無效轉換值（{key}）"));
            }
            if override_value.is_none() {
                if let Some(second) = values.next() {
                    let candidates = [first, second]
                        .into_iter()
                        .chain(values)
                        .map(str::to_owned)
                        .collect();
                    choices.insert(
                        key.to_owned(),
                        Choice {
                            candidates,
                            output: value.clone(),
                        },
                    );
                }
            }
            // 相同的原文及結果仍可保護完整詞組，避免匹配較短的詞。
            phrases.insert(key.to_owned(), value);
        }
        for key in self.overrides.keys().chain(&self.exclusions) {
            if !seen.contains(key.as_str()) {
                return Err(format!("同文堂規則的詞組「{key}」已從 OpenCC 上游移除"));
            }
        }
        Ok(Resolved { phrases, choices })
    }
}

#[cfg(any(test, feature = "dictionary-build"))]
pub(super) fn build(source: &str, rules: [&str; 3]) -> Result<Build, String> {
    let resolved = Rules::parse(rules)?.apply(source)?;
    if resolved.phrases.len() < 40_000 {
        return Err("OpenCC 簡轉繁詞組表不完整".into());
    }
    let json = serde_json::to_string(&resolved.phrases).map_err(message)?;
    Ok(Build {
        json,
        choices: resolved.choices,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generator_reports_the_two_options_and_publishes_only_the_selected_value() {
        let mut source = "升平\t升平 昇平\n".to_owned();
        for number in 0..40_000 {
            source.push_str(&format!("詞{number}\t詞{number}\n"));
        }
        let result = build(&source, ["{}", "[]", "[]"]).unwrap();
        assert_eq!(result.choices["升平"].candidates, ["升平", "昇平"]);
        assert_eq!(result.choices["升平"].output, "升平");
        assert!(result.json.contains("\"升平\":\"升平\""));
    }

    #[test]
    fn keeps_all_unoverridden_options_and_applies_hk_rules_to_the_first() {
        let source = "目標甲\t乾甲 乙甲 丙甲 丁甲\n目標乙\t乾乙 乙乙 丙乙\n";
        let rules = Rules::parse([
            r#"{"目標乙":"乙乙"}"#,
            r#"[["乾","幹"]]"#,
            "[]",
        ])
        .unwrap();
        let result = rules.apply(source).unwrap();
        assert_eq!(result.phrases["目標甲"], "幹甲");
        assert_eq!(
            result.choices["目標甲"].candidates.as_slice(),
            ["乾甲", "乙甲", "丙甲", "丁甲"]
        );
        assert_eq!(result.choices["目標甲"].output, "幹甲");
        assert_eq!(result.phrases["目標乙"], "乙乙");
        assert!(!result.choices.contains_key("目標乙"));
    }

    #[test]
    fn rejects_rules_that_leave_an_invalid_phrase_value() {
        for replacements in [r#"[["文",""]]"#, r#"[["文","\u0000"]]"#] {
            let rules = Rules::parse(["{}", replacements, "[]"]).unwrap();
            assert!(rules.apply("文\t文\n").is_err());
        }
    }

    #[test]
    fn uses_ordered_replacements_and_keeps_protection_words() {
        let rules = Rules {
            overrides: BTreeMap::from([("升平".into(), "昇平".into())]),
            replacements: vec![("乾".into(), "干".into()), ("干".into(), "幹".into())],
            exclusions: HashSet::from(["换发".into()]),
        };
        let source =
            "升平\t升平 昇平\n换发\t換發 換髮\n出外\t出外\n干燥\t乾燥 干燥\n台北\t臺北\n台面\t檯面\n";
        let Resolved {
            phrases: result,
            choices,
        } = rules.apply(source).unwrap();
        assert_eq!(result["升平"], "昇平");
        assert!(!result.contains_key("换发"));
        assert_eq!(result["出外"], "出外");
        assert_eq!(result["干燥"], "幹燥");
        assert_eq!(result["台北"], "臺北");
        assert_eq!(result["台面"], "枱面");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices["干燥"].candidates, ["乾燥", "干燥"]);
        assert_eq!(choices["干燥"].output, "幹燥");
        assert!(rules.apply(&format!("{source}出外\t出外\n")).is_err());
        assert!(rules.apply("出外\t出外\n").is_err());
    }
}
