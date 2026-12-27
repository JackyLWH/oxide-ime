//! 只由 CI 及開發建置啟用。所有輸入均來自同一次檢查的本機暫存目錄。
use super::{jyutping, message, ranking, s2t, validate, GROUP_FILES};
use crate::public_data::MAX_BYTES;
use std::path::Path;

fn read(path: &Path) -> Result<String, String> {
    crate::project_files::read_text_bounded(path, MAX_BYTES)
        .map_err(|error| format!("{}：{error}", path.display()))
}

pub(crate) fn run(input: &Path, output: &Path, rules: &Path, choices: &Path) -> Result<(), String> {
    let source = |name: &str| read(&input.join(name));
    let rule = |name: &str| read(&rules.join(name));
    let overrides = rule("s2t-rules/STPhrasesMultiOverrideHK.json")?;
    let fonts = rule("s2t-rules/uncommon-fonts.json")?;
    let exclusions = rule("s2t-rules/exclusions.json")?;
    let s2t = s2t::build(&source("STPhrases.txt")?, [&overrides, &fonts, &exclusions])?;
    let yaml = source("jyut6ping3.words.dict.yaml")?;
    let characters = jyutping::build(&source("char.csv")?, &yaml)?;
    let words = jyutping::build_words(&yaml, &source("essay-cantonese.txt")?, &characters)?;
    let sha = source("cj3.sha")?;
    let sha = sha.trim();
    if sha.len() != 40 || !sha.bytes().all(|ch| ch.is_ascii_hexdigit()) {
        return Err("倉頡來源修訂無效".into());
    }
    let groups = [
        vec![cangjie_yaml(&source("cj3.txt")?)?],
        vec![stroke_yaml(&source("stroke.dict.yaml")?)?],
        vec![characters, words],
        vec![source("TSCharacters.txt")?, source("TSPhrases.txt")?],
        vec![s2t.json],
        vec![ranking::build(
            &source("charcount.json")?,
            &rule("naer-112-charcount.csv")?,
        )?],
    ];
    for (&names, values) in GROUP_FILES.iter().zip(&groups) {
        validate(names, values)?;
    }
    for (&names, values) in GROUP_FILES.iter().zip(groups) {
        for (name, value) in names.iter().zip(values) {
            std::fs::write(output.join(name), value).map_err(message)?;
        }
    }
    std::fs::write(
        choices,
        serde_json::to_vec_pretty(&s2t.choices).map_err(message)?,
    )
    .map_err(message)
}

pub(crate) fn words(
    yaml: &Path,
    essay: &Path,
    characters: &Path,
    destination: &Path,
) -> Result<(), String> {
    let contents = jyutping::build_words(&read(yaml)?, &read(essay)?, &read(characters)?)?;
    crate::project_files::write_new_file(destination, contents.as_bytes()).map_err(message)
}

const STROKE_HEADER: &str = r#"# Rime dictionary: stroke
# encoding: utf-8
#
# 五筆畫
# h,s,p,n,z 代表橫、豎、撇、捺、折
#
# 主碼表源自行政院國家發展委員會，CNS11643中文標準交換碼全字庫網站，http://www.cns11643.gov.tw。
# 由 Kunki Chou 整理
#
# 附碼表源自北大中文論壇
# 由孙海峰, 徐孟罗, 唐捺之, 谢振斌諸君整理
#
# 四季的風, 雪齋, Kunki Chou 製作 Rime 輸入方案
#
# 超集擴充數據（至 Ext J）來自宋天
#

---
...

"#;
const CANGJIE_HEADER: &str = r#"# encoding: utf-8
#
# 倉頡三代補完計畫
#
#
# 說明：
# 倉頡三代補完計畫
# 專案網址：https://github.com/Arthurmcarthur/Cangjie3-Plus
# 相關項目：倉頡五代補完計畫
# 專案網址：https://github.com/Jackchows/Cangjie5
#

---
...

"#;

fn stroke_yaml(source: &str) -> Result<String, String> {
    let (_, body) = source.split_once("\n...\n").ok_or("筆劃碼表缺少正文")?;
    Ok(format!("{STROKE_HEADER}{}", body.trim_start_matches('\n')))
}

fn cangjie_yaml(source: &str) -> Result<String, String> {
    let mut lines = source.trim_start_matches('\u{feff}').lines();
    if lines.next() != Some("encode=UTF-8") {
        return Err("Cangjie3-Plus 碼表編碼不符".into());
    }
    let mut lines = lines.skip_while(|line| *line != "[DATA]");
    if lines.next().is_none() {
        return Err("Cangjie3-Plus 缺少碼表正文".into());
    }
    let mut yaml = CANGJIE_HEADER.to_owned();
    let mut count = 0;
    for line in lines.filter(|line| !line.is_empty()) {
        let (code, text) = line
            .split_once([' ', '\t'])
            .ok_or("Cangjie3-Plus 缺少字詞")?;
        // 全形空格也是一個字詞。
        let text = text.trim_matches(|ch: char| ch.is_ascii_whitespace());
        if code.is_empty()
            || code.len() > 6
            || !code.bytes().all(|b| b.is_ascii_lowercase())
            || text.is_empty()
            || text.contains(['\t', '\0'])
        {
            return Err("Cangjie3-Plus 碼表有無效詞條".into());
        }
        yaml.push_str(text);
        yaml.push('\t');
        yaml.push_str(code);
        yaml.push('\n');
        count += 1;
    }
    if count < 70_000 {
        return Err("Cangjie3-Plus 碼表不完整".into());
    }
    Ok(yaml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packaged_headers_and_stroke_body_are_stable() {
        let stroke = include_str!("../../assets/templates/stroke.dict.yaml");
        let cj = include_str!("../../assets/templates/cangjie3.dict.yaml");
        assert!(cj
            .strip_prefix(CANGJIE_HEADER)
            .unwrap()
            .starts_with("日\ta\n"));
        assert!(stroke
            .strip_prefix(STROKE_HEADER)
            .unwrap()
            .starts_with("㐀\tshhsh\n"));
        assert_eq!(stroke_yaml(stroke).unwrap(), stroke);
        assert!(stroke_yaml("no header").is_err());
    }
}
