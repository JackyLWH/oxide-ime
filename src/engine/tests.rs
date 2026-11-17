use super::*;
use std::collections::HashMap;

fn dictionary() -> Arc<Dictionary> {
    let base = "---\n...\n日\ta\n曰\ta\n昌\taa\n昍\taa\n明\tab\n𠀀\tac\n";
    let custom = "---\n...\n第一行\\n第二行\taz\n第二個詞\taz\n";
    Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap())
}

fn chinese() -> Session {
    let mut session = Session::new(dictionary());
    assert_eq!(session.handle(Key::ToggleMode).edit, Edit::None);
    session
}

#[test]
fn original_order_completion_filter_and_paging() {
    let mut session = chinese();
    assert_eq!(
        session.handle(Key::Letter('a')).edit,
        Edit::Preedit("日".into())
    );
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["日", "曰"]
    );
    assert!(session.has_next_page());
    session.handle(Key::NextPage);
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["昌", "昍"]
    );
    assert_eq!(
        session.handle(Key::Select(1)).edit,
        Edit::Commit("昍".into())
    );
    assert!(!session.is_composing());
    assert!(!session
        .dictionary
        .lookup("ac", true, false)
        .iter()
        .any(|&i| session.dictionary.text(i, false) == "𠀀"));
}

#[test]
fn backspace_escape_and_ascii_transition_preserve_raw_case() {
    let mut session = chinese();
    session.handle(Key::Letter('A'));
    session.handle(Key::Letter('b'));
    assert_eq!(
        session.handle(Key::Backspace).edit,
        Edit::Preedit("日".into())
    );
    assert_eq!(
        session.handle(Key::ToggleMode).edit,
        Edit::Commit("A".into())
    );
    assert!(session.ascii_mode);
    assert!(!session.handle(Key::Letter('x')).handled);
    session.handle(Key::ToggleMode);
    session.handle(Key::Letter('a'));
    assert_eq!(session.handle(Key::Escape).edit, Edit::Cancel);
    assert!(!session.is_composing());
}

#[test]
fn multiline_is_not_truncated_when_selected() {
    let long = format!("{}\\n第二行", "長".repeat(2000));
    let table = format!("---\n...\n{long}\tzz\n");
    let dictionary = Arc::new(Dictionary::parse([("custom", table.as_str())]).unwrap());
    let mut session = Session::new(dictionary);
    session.handle(Key::ToggleMode);
    session.handle(Key::Letter('z'));
    session.handle(Key::Letter('z'));
    let view = session.candidates();
    assert_eq!(view[0].text.chars().count(), PREVIEW_LIMIT + 1);
    assert!(view[0].text.ends_with('…'));
    assert_eq!(
        session.handle(Key::Space).edit,
        Edit::Commit(format!("{}\n第二行", "長".repeat(2000)))
    );
    assert_eq!(decode_dictionary_text(r"a\\nb\nc"), "a\\nb\nc");
}

#[test]
fn real_dictionary_matches_observed_rime_candidates() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("data")
        .join(DICTIONARY_FILES[0]);
    let base = std::fs::read_to_string(path).unwrap();
    let dictionary = Dictionary::parse([(DICTIONARY_FILES[0], base.as_str())]).unwrap();
    let expected: HashMap<&str, [&str; 2]> = HashMap::from([
        ("a", ["日", "曰"]),
        ("aa", ["昌", "昍"]),
        ("ab", ["明", "冐"]),
        ("b", ["月", "㸓"]),
    ]);
    for (code, texts) in expected {
        let found = dictionary
            .lookup(code, true, false)
            .iter()
            .take(2)
            .map(|&i| dictionary.text(i, false))
            .collect::<Vec<_>>();
        assert_eq!(found, texts);
    }
}

#[test]
fn lookup_keeps_order_when_duplicates_come_from_different_codes_and_tables() {
    let base = "---\n...\n甲\ta\n乙\tab\n甲\tac\n髮\tad\n发\tae\n";
    let custom = "---\n...\n乙\ta\n";
    let dictionary = Dictionary::parse([("base", base), ("custom", custom)]).unwrap();
    let results = |simplified| {
        dictionary
            .lookup("a", true, simplified)
            .into_iter()
            .map(|index| dictionary.text(index, simplified))
            .collect::<Vec<_>>()
    };
    assert_eq!(results(false), ["甲", "乙", "髮", "发"]);
    assert_eq!(results(true), ["甲", "乙", "发"]);
}

#[test]
fn simplified_candidates_keep_multiple_forms_and_their_original_source() {
    let table = "---\n...\n钁\ta\n鐝\tab\n";
    let dictionary = Dictionary::parse([("test", table)]).unwrap();
    let matches = dictionary.lookup("a", true, true);
    assert_eq!(
        matches
            .iter()
            .map(|&item| dictionary.text(item, true))
            .collect::<Vec<_>>(),
        ["镢", "䦆"]
    );
    assert!(matches
        .iter()
        .all(|&item| dictionary.original(item) == "钁"));
}

#[test]
fn f4_switches_filter_and_only_converts_in_simplified_mode() {
    let table = "---\n...\n髮\ta\n发\ta\n𠀀\ta\n";
    let dictionary = Arc::new(Dictionary::parse([("test", table)]).unwrap());
    let mut session = Session::new(dictionary);
    session.handle(Key::ToggleMode);
    session.handle(Key::Letter('a'));
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["髮", "发"]
    );
    session.handle(Key::Menu);
    assert!(session.menu_open);
    assert_eq!(session.switch_items().len(), 6);
    session.handle(Key::Select(2)); // 繁 → 簡；重複的「发」合併。
    assert_eq!(session.candidates()[0].text, "发");
    assert!(!session.has_next_page());
    session.handle(Key::Select(1)); // 香港字 → 全字。
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["发", "𠀀"]
    );
    session.handle(Key::Select(2)); // 回到繁體時原文直出，無簡轉繁。
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["髮", "发"]
    );
    session.handle(Key::Escape);
    assert!(!session.menu_open);
    assert_eq!(
        session.handle(Key::Select(1)).edit,
        Edit::Commit("发".into())
    );
}

#[test]
fn punctuation_candidates_and_full_width_follow_switches() {
    let mut session = chinese();
    assert!(!session.handle(Key::Symbol('.')).handled);
    session.handle(Key::ToggleOption(5));
    assert_eq!(
        session.handle(Key::Symbol('.')).edit,
        Edit::Insert("。".into())
    );
    assert_eq!(
        session.handle(Key::Symbol('\'')).edit,
        Edit::Insert("‘".into())
    );
    assert_eq!(
        session.handle(Key::Symbol('\'')).edit,
        Edit::Insert("’".into())
    );
    assert_eq!(
        session.handle(Key::Symbol('[')).edit,
        Edit::Preedit("「".into())
    );
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["「", "【"]
    );
    assert_eq!(session.handle(Key::Next).edit, Edit::Preedit("【".into()));
    assert_eq!(
        session.handle(Key::Letter('a')).edit,
        Edit::Preedit("【日".into())
    );
    assert_eq!(
        session.handle(Key::Backspace).edit,
        Edit::Preedit("【".into())
    );
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("【".into()));
    session.handle(Key::ToggleOption(4));
    assert_eq!(
        session.handle(Key::Symbol('1')).edit,
        Edit::Insert("１".into())
    );
    session.handle(Key::ToggleMode);
    assert_eq!(
        session.handle(Key::Letter('A')).edit,
        Edit::Insert("Ａ".into())
    );
    assert_eq!(
        session.handle(Key::Symbol('.')).edit,
        Edit::Insert("．".into())
    );
}

#[test]
fn homophone_sessions_match_rime_candidates_and_readings() {
    let base = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data")
            .join(DICTIONARY_FILES[0]),
    )
    .unwrap();
    let dictionary = Arc::new(Dictionary::parse([("base", base.as_str())]).unwrap());
    let mut case = None;
    let mut expected = Vec::<(String, String)>::new();
    let check = |case: Option<(&str, bool, bool)>, expected: &[(String, String)]| {
        let Some((code, restricted, simplified)) = case else {
            return;
        };
        let mut session = Session::new(dictionary.clone());
        session.ascii_mode = false;
        session.limit_chars = restricted;
        session.simplification = simplified;
        for ch in code.chars() {
            session.handle(Key::Letter(ch));
        }
        let actual = session
            .matches
            .iter()
            .map(|item| match item {
                Match::Homophone { text, comment, .. } => (text.to_string(), comment.to_string()),
                _ => panic!("{code} 沒有進入同音搜尋"),
            })
            .collect::<Vec<_>>();
        if expected.len() == 1 && expected[0].0 == "「輸入錯誤」" {
            assert!(actual.is_empty(), "{code} 應為無效讀音");
            assert_eq!(session.candidates()[0].text, "「輸入錯誤」");
        } else {
            assert_eq!(actual, expected, "參考碼 {code}");
        }
    };
    for line in include_str!("../../tests/fixtures/homophone-rime.tsv").lines() {
        if let Some(header) = line.strip_prefix("@\t") {
            check(case, &expected);
            expected.clear();
            let mut fields = header.split('\t');
            case = Some((
                fields.next().unwrap(),
                fields.next().unwrap() == "1",
                fields.next().unwrap() == "1",
            ));
        } else {
            let (text, comment) = line.split_once('\t').unwrap();
            expected.push((text.to_owned(), comment.to_owned()));
        }
    }
    check(case, &expected);
}

#[test]
fn homophone_history_restores_highlights_and_nested_sources() {
    let table = "---\n...\n日\ta\n曰\ta\n曰\txa\n一\tm\n";
    let mut session = Session::new(Arc::new(Dictionary::parse([("test", table)]).unwrap()));
    session.ascii_mode = false;
    session.handle(Key::Letter('a'));
    session.handle(Key::Next);
    assert_eq!(
        session.handle(Key::Letter('z')).edit,
        Edit::Preedit("日 難日z".into())
    );
    assert!(session
        .ui_text(0)
        .unwrap()
        .starts_with("曰 \"joek6, jyut6\""));
    session.handle(Key::Backspace);
    assert_eq!(session.ui_selection(), Some(1));

    session.handle(Key::Previous);
    session.handle(Key::Letter('z'));
    assert_eq!(session.preedit(), "日z");
    session.handle(Key::Next);
    assert_eq!(session.match_text(&session.matches[session.selected]), "一");
    session.handle(Key::Letter('z'));
    assert_eq!(session.preedit(), "一zz");
    assert!(session.ui_text(0).unwrap().starts_with("一 "));
    session.handle(Key::Backspace);
    assert_eq!(session.ui_selection(), Some(1));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"jat6\""));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"mik6\""));
    assert_eq!(
        session.handle(Key::Letter('x')).edit,
        Edit::Preedit("日重難難難".into())
    );
    assert_eq!(session.candidates()[0].text, "「輸入錯誤」");
    session.handle(Key::Backspace);
    assert!(session.ui_text(0).unwrap().starts_with("日 \"mik6\""));
    session.handle(Key::Escape);
    assert!(!session.is_composing());
    assert!(session.homophone_frames.is_empty());
}
