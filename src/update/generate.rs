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
        vec![cangjie_yaml(&source("cj3.txt")?, sha)?],
        vec![source("stroke.dict.yaml")?],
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

fn cangjie_yaml(source: &str, sha: &str) -> Result<String, String> {
    let mut lines = source.trim_start_matches('\u{feff}').lines();
    if lines.next() != Some("encode=UTF-8") {
        return Err("Cangjie3-Plus 碼表編碼不符".into());
    }
    let mut lines = lines.skip_while(|line| *line != "[DATA]");
    if lines.next().is_none() {
        return Err("Cangjie3-Plus 缺少碼表正文".into());
    }
    let mut yaml =
        format!("# Cangjie3-Plus，來源修訂 {sha}\n---\nname: cangjie3\nsort: original\n...\n");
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
