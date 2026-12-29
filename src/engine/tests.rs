use std::collections::HashMap;
use std::path::Path;

use super::*;
use crate::dictionary::{decode_dictionary_text, Ranking, DICTIONARY_FILES};

#[test]
fn preview_keeps_graphemes_and_counts_crlf_as_one_newline() {
    for mode in [InputMode::Quick, InputMode::Stroke] {
        let twenty = "👩‍💻".repeat(20);
        assert_eq!(preview(&twenty, mode), twenty);
        assert_eq!(
            preview(&format!("{twenty}甲"), mode),
            format!("{twenty}...")
        );
    }
    assert_eq!(
        preview("甲e\u{301}👩‍💻\r\n乙", InputMode::Stroke),
        "甲e\u{301}👩‍💻↵乙"
    );
    assert_eq!(preview("🧑🏽‍💻\r\n字", InputMode::Cangjie), "🧑🏽‍💻↵字");
}

#[test]
fn quick_clipboard_follows_every_public_match_and_keeps_yaml_order() {
    struct Clipboard;
    impl CommandProvider for Clipboard {
        fn clipboard(&self) -> Option<commands::ClipboardSnapshot> {
            Some(commands::ClipboardSnapshot::new(
                "原文測試".into(),
                Some("轉換測試".into()),
            ))
        }
        fn time(&self) -> String {
            String::new()
        }
        fn date(&self) -> String {
            String::new()
        }
    }
    let base = "...\n甲\tzaaav\n乙\tzaav\n";
    let custom = "...\n私人詞條\tzv\n__oxide_clipboard_raw__\tzv\n__oxide_clipboard_s2t__\tzv\n私人預測\tzva\n";
    let dict = Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap());
    let make_session = || {
        let mut session = Session::new(dict.clone());
        session.ascii_mode = false;
        session.input_mode = InputMode::Quick;
        session.command_provider = Arc::new(Clipboard);
        for key in "zv".chars() {
            session.handle(Key::Letter(key));
        }
        session
    };
    let mut session = make_session();
    let items: Vec<_> = (0..session.ui_count())
        .filter_map(|index| session.ui_text(index))
        .collect();
    assert_eq!(
        items,
        ["甲", "乙", "私人詞條", "原文測試", "轉換測試", "私人預測"]
    );
    assert_eq!(
        session.handle(Key::Select(3)).edit,
        Edit::CommitCandidate("原文測試".into())
    );
    assert_eq!(
        make_session().handle(Key::Select(4)).edit,
        Edit::CommitCandidate("轉換測試".into())
    );
}

#[test]
fn audit_newline_marker_preserves_unc_and_unrelated_backslashes() {
    let input = r"\\server\share\folder\\another\n末行";
    assert_eq!(
        decode_dictionary_text(input.into()),
        "\\\\server\\share\\folder\\\\another\n末行",
    );
    assert_eq!(
        decode_dictionary_text(r"\\server\share".into()),
        r"\\server\share"
    );
    assert_eq!(decode_dictionary_text(r"a\\nb\nc".into()), "a\\nb\nc");
}

#[test]
fn audit_oversize_shortcut_does_not_hide_valid_shortcuts() {
    let maximum = "a".repeat(crate::dictionary::MAX_CODE_LEN);
    let custom = format!("...\n超長碼\t{maximum}b\n上限\t{maximum}\n短碼\taa\n");
    let dict = Dictionary::parse([("base", "...\n日\ta\n"), ("custom", &custom)]).unwrap();
    let matches = dict.lookup(
        InputMode::Cangjie,
        &maximum,
        true,
        None,
        &Ranking::default(),
    );
    let terms: Vec<_> = matches.iter().map(|item| dict.text(*item, None)).collect();
    assert_eq!(terms, ["上限"]);
}

fn dictionary() -> Arc<Dictionary> {
    let base = "---\n...\n日\ta\n曰\ta\n昌\taa\n昍\taa\n明\tab\n𠀀\tac\n";
    let custom = "---\n...\n第一行\\n第二行\tzz\n第二個詞\tzz\n";
    Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap())
}

fn chinese() -> Session {
    let mut session = Session::new(dictionary());
    assert_eq!(session.handle(Key::ToggleMode).edit, Edit::None);
    session
}

#[test]
fn smart_composition_switch_is_visible_in_three_supported_schemes() {
    let mut session = chinese();
    for (mode, expected) in [
        (InputMode::Cangjie, Some("關")),
        (InputMode::Quick, Some("開")),
        (InputMode::Stroke, None),
        (InputMode::Jyutping, Some("開")),
    ] {
        session.input_mode = mode;
        let items = session.switch_items();
        let state = items
            .iter()
            .find(|item| item.name == "智能組句")
            .map(|item| item.state);
        assert_eq!(state, expected, "{mode:?}");
    }
}

fn smart_session(mode: InputMode) -> Session {
    let dict = Dictionary::parse([(
        "base",
        "...\n日\ta\n月\tb\n明\tab\n你\tonf\n好\tvnd\n她\tvpd\n",
    )])
    .unwrap();
    let mut session = Session::new(Arc::new(dict));
    session.ascii_mode = false;
    session.input_mode = mode;
    if mode == InputMode::Cangjie {
        session.toggle_option(Switch::Prediction);
    }
    session
}

fn type_keys(session: &mut Session, keys: &str) {
    for ch in keys.chars() {
        session.handle(if ch == '\'' {
            Key::Symbol(ch)
        } else {
            Key::Letter(ch)
        });
    }
}

#[test]
fn f4_remembers_each_input_schemes_prediction_setting() {
    let mut session = chinese();
    session.handle(Key::Menu);
    let row = |session: &Session| session.ui_text(7).unwrap();
    assert_eq!(row(&session), "智能組句　關");
    session.handle(Key::Select(7));
    assert_eq!(row(&session), "智能組句　開");

    session.handle(Key::Select(6));
    assert_eq!(row(&session), "智能組句　開");
    session.handle(Key::Select(7));
    assert_eq!(row(&session), "智能組句　關");
    session.handle(Key::Select(6));
    assert_eq!(row(&session), "候選預測　開");
    session.handle(Key::Select(7));
    assert_eq!(row(&session), "候選預測　關");
    session.handle(Key::Select(6));
    assert_eq!(row(&session), "智能組句　開");
    session.handle(Key::Select(6));
    assert_eq!(row(&session), "智能組句　開");
    session.handle(Key::Select(6));
    assert_eq!(row(&session), "智能組句　關");
    session.handle(Key::Select(6));
    assert_eq!(row(&session), "候選預測　關");
}

#[test]
fn quick_prediction_uses_context_without_changing_smart_sentences_or_stroke() {
    let dictionary = Arc::new(
        Dictionary::parse([
            ("base", "...\n模\tdtak\n在\tqao\n擬\tqpo\n"),
            ("custom", "...\n自訂\tqo\n"),
        ])
        .unwrap(),
    );
    let mut session = Session::local(Dictionaries {
        cangjie: dictionary,
        stroke: None,
        ranking: Arc::new(Ranking::parse("在\n擬\n模\n").unwrap()),
    });
    session.ascii_mode = false;
    session.input_mode = InputMode::Quick;
    let visible = |session: &Session| {
        (0..session.ui_count())
            .filter_map(|index| session.ui_text(index))
            .collect::<Vec<_>>()
    };
    let baseline = ["在", "擬", "自訂"];
    type_keys(&mut session, "dk");
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("模".into()));
    type_keys(&mut session, "qo");
    assert_eq!(visible(&session), ["擬", "在", "自訂"]);
    session.handle(Key::Escape);
    session.handle(Key::Menu);
    assert_eq!(session.ui_count(), 9);
    assert_eq!(session.ui_text(8).as_deref(), Some("候選預測　開"));
    session.handle(Key::Select(8));
    assert_eq!(session.ui_text(8).as_deref(), Some("候選預測　關"));
    assert_eq!(session.ui_text(7).as_deref(), Some("智能組句　開"));
    session.handle(Key::Select(7));
    assert_eq!(session.ui_text(7).as_deref(), Some("智能組句　關"));
    session.handle(Key::Escape);

    type_keys(&mut session, "qo");
    assert_eq!(visible(&session), baseline);
    session.handle(Key::Escape);
    session.handle(Key::Menu);
    session.handle(Key::Select(8));
    session.handle(Key::Menu);
    type_keys(&mut session, "dk");
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("模".into()));
    type_keys(&mut session, "qo");
    assert_eq!(visible(&session), ["擬", "在", "自訂"]);

    session.handle(Key::Menu);
    session.handle(Key::Select(8));
    session.handle(Key::Menu);
    assert_eq!(visible(&session), baseline);
    session.handle(Key::Escape);
    session.handle(Key::Menu);
    session.handle(Key::Select(6));
    assert_eq!(session.ui_count(), 8);
    assert_eq!(session.ui_text(7).as_deref(), Some("候選預測　開"));
    assert!(session.ui_set_selection(8).is_none());
}

#[test]
fn disabled_smart_composition_shows_raw_case_only_past_the_scheme_limit_on_a_miss() {
    let dictionary = Arc::new(
        Dictionary::parse([
            ("base", "...\n日\ta\n"),
            ("custom", "...\n長詞\tffffffffff\n"),
        ])
        .unwrap(),
    );
    for (mode, short_raw, roots) in [
        (InputMode::Cangjie, "AAAAAQ", "日日日日日手"),
        (InputMode::Quick, "AAQ", "日日手"),
    ] {
        let mut session = Session::new(dictionary.clone());
        session.ascii_mode = false;
        session.input_mode = mode;
        if session.smart_mode() {
            session.toggle_option(Switch::Prediction);
        }
        type_keys(&mut session, short_raw);
        assert_eq!(session.preedit(), roots);
        assert_eq!(session.ui_text(0).as_deref(), Some("「輸入錯誤」"));
        session.handle(Key::Letter('Q'));
        assert_eq!(session.preedit(), format!("{short_raw}Q"), "{mode:?}");
        assert_eq!(session.ui_count(), 0, "{mode:?}");

        session.reset_preedit();
        for code in ["fffffffff", "ffffffffff"] {
            session.reset_preedit();
            type_keys(&mut session, code);
            assert_eq!(session.ui_text(0).as_deref(), Some("長詞"), "{mode:?}");
            assert_eq!(session.preedit(), "火".repeat(code.len()), "{mode:?}");
        }
    }
}

#[test]
fn stroke_prediction_needs_recent_oxide_commits_and_preserves_match_groups() {
    let cangjie = Arc::new(
        Dictionary::parse([("base", "...\n日\ta\n"), ("custom", "...\n私用\ti\n")]).unwrap(),
    );
    let stroke =
        Arc::new(Dictionary::parse_stroke("...\n模\tz\n在\ts\n擬\ts\n的\tsh\n", &cangjie).unwrap());
    let mut session = Session::local(Dictionaries {
        cangjie,
        stroke: Some(stroke),
        ranking: Arc::new(Ranking::parse("在\n擬\n模\n的\n").unwrap()),
    });
    session.ascii_mode = false;
    session.input_mode = InputMode::Stroke;
    type_keys(&mut session, "i");
    let visible = |session: &Session| {
        (0..session.ui_count())
            .filter_map(|index| session.ui_text(index))
            .collect::<Vec<_>>()
    };
    assert_eq!(visible(&session), ["在", "擬", "私用", "的"]);
    session.handle(Key::Escape);
    type_keys(&mut session, "k");
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("模".into()));
    type_keys(&mut session, "i");
    assert_eq!(visible(&session), ["擬", "在", "私用", "的"]);
    session.handle(Key::Menu);
    session.handle(Key::Select(7));
    session.handle(Key::Menu);
    assert_eq!(visible(&session), ["在", "擬", "私用", "的"]);
    session.handle(Key::Escape);
    session.handle(Key::Menu);
    session.handle(Key::Select(7));
    session.handle(Key::Menu);
    type_keys(&mut session, "k");
    assert_eq!(
        session.handle(Key::Select(0)).edit,
        Edit::Commit("模".into())
    );
    session.handle(Key::Space);
    type_keys(&mut session, "i");
    assert_eq!(visible(&session), ["在", "擬", "私用", "的"]);
}

#[test]
fn smart_candidate_splits_display_without_inserting_separators_into_raw_code() {
    smart::with_test_decoder(|| {
        for (mode, code, target, expected) in [
            (InputMode::Quick, "ofvd", "你好", "人火'女木"),
            (InputMode::Jyutping, "sikfaan", "食飯", "sik'faan"),
        ] {
            let mut session = smart_session(mode);
            type_keys(&mut session, code);
            let index = (0..session.ui_count())
                .find(|&index| session.ui_text(index).as_deref() == Some(target))
                .expect("可按詞句選出預期切分");
            session.ui_set_selection(index);
            assert_eq!(session.preedit(), expected);
            assert_eq!(session.handle(Key::Enter).edit, Edit::Commit(code.into()));
        }
    });
}

#[test]
fn jyutping_candidate_annotations_stay_out_of_native_text_and_other_schemes() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        for (code, expected, readings) in [
            ("oxx", "我", &[Some("ngo5")][..]),
            ("lingvv", "〇", &[Some("ling4")][..]),
            ("nganvv'hongvv", "銀行", &[Some("ngan4"), Some("hong4")][..]),
            ("haangvv'louqq", "行路", &[Some("haang4"), Some("lou6")][..]),
            ("seix'baakx", "4白", &[None, Some("baak2")][..]),
        ] {
            type_keys(&mut session, code);
            let index = (0..session.ui_count())
                .find(|&index| session.ui_text(index).as_deref() == Some(expected))
                .expect("原有 TSF 介面可按純文字取到候選");
            session.ui_set_selection(index);
            let view = &session.candidates()[index % session.page_size()];
            assert_eq!(view.text, expected);
            assert_eq!(
                view.readings
                    .iter()
                    .map(Option::as_deref)
                    .collect::<Vec<_>>(),
                readings
            );
            assert_eq!(
                session.handle(Key::Space).edit,
                Edit::Commit(expected.into())
            );
        }
        session.toggle_option(Switch::InputMode);
        type_keys(&mut session, "onf");
        assert_eq!(session.ui_text(0).as_deref(), Some("你"));
        assert!(session
            .candidates()
            .iter()
            .all(|view| view.readings.is_empty()));
    });
}

#[test]
fn smart_separator_keeps_current_candidate_page_and_does_not_duplicate_quotes() {
    smart::with_test_decoder(|| {
        for (mode, first, second, commit, expected) in [
            (InputMode::Quick, "of", "vd", "你好", "人火'女木"),
            (InputMode::Jyutping, "sik", "faan", "食飯", "sik'faan"),
        ] {
            let mut session = smart_session(mode);
            type_keys(&mut session, first);
            assert!(session.current_count() > 0);
            let selected = 1.min(session.current_count() - 1);
            session.ui_set_selection(selected);
            let candidates = session.candidates();
            session.handle(Key::Symbol('\''));
            assert_eq!(session.raw_text(), format!("{first}'"));
            assert_eq!(session.candidates(), candidates);
            assert_eq!(session.ui_selection(), Some(selected));
            session.handle(Key::Backspace);
            assert_eq!(session.raw_text(), first);
            session.handle(Key::Symbol('\''));
            type_keys(&mut session, second);
            let index = (0..session.ui_count())
                .find(|&index| session.ui_text(index).as_deref() == Some(commit))
                .expect("指定分隔後仍能組句");
            session.ui_set_selection(index);
            assert_eq!(session.preedit(), expected);
            assert_eq!(session.handle(Key::Space).edit, Edit::Commit(commit.into()));
        }
    });
}

#[test]
fn smart_selection_notifies_tsf_when_the_displayed_boundaries_change() {
    use crate::smart::{Candidate, Segment};
    let mut session = smart_session(InputMode::Quick);
    session.raw = "aba".into();
    session.matches = [("明日", 2, "明", "日"), ("日月", 1, "日", "月")]
        .map(|(text, split, left, right)| {
            Match::Smart(Candidate {
                text: text.into(),
                parts: vec![
                    Segment {
                        start: 0,
                        end: split,
                        original: left.into(),
                        reading: None,
                    },
                    Segment {
                        start: split,
                        end: 3,
                        original: right.into(),
                        reading: None,
                    },
                ],
                direct: true,
                prediction: false,
            })
        })
        .into();
    assert_eq!(session.preedit(), "日月'日");
    assert_eq!(
        session.handle(Key::Next).edit,
        Edit::Preedit("日'月日".into())
    );
    assert_eq!(
        session.ui_set_selection(0),
        Some(Edit::Preedit("日月'日".into()))
    );
}

#[test]
fn cursor_queries_only_the_codes_to_its_left_and_preserves_the_suffix() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou");
        let whole = session.candidates();
        let mut left = smart_session(InputMode::Jyutping);
        type_keys(&mut left, "nei'ho");
        assert_ne!(whole, left.candidates());

        session.handle(Key::MoveCaret(true));
        assert_eq!(session.candidates(), left.candidates());
        assert_eq!(session.raw_text(), "nei'hou");
        session.handle(Key::Backspace);
        assert_eq!(session.raw_text(), "nei'hu");
        session.handle(Key::Letter('o'));
        assert_eq!(session.raw_text(), "nei'hou");
        session.handle(Key::MoveCaret(false));
        assert_eq!(session.candidates(), whole);
    });
}

#[test]
fn right_boundary_reuses_full_code_splits_and_only_refreshes_candidate_prefixes() {
    smart::with_test_decoder(|| {
        let code = "nei'hou'ngo'dei'jau'sik'faan";
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, code);
        let splits: Vec<_> = code.match_indices('\'').map(|(i, _)| i + 1).collect();
        let leave = smart::with_test_queries(|| {
            session.handle(Key::MoveBoundary(true));
            assert_eq!(
                session.composition.caret(&session.raw),
                *splits.last().unwrap()
            );
        });
        assert!(
            leave.iter().all(|(raw, _)| raw.len() < code.len()),
            "{leave:?}"
        );

        // 改完碼後，第一個右跳需要重新拆全段，之後每次只需刷新左段候選。
        while session.composition.caret(&session.raw) > 2 {
            session.handle(Key::MoveCaret(true));
        }
        session.handle(Key::Backspace);
        session.handle(Key::Letter('e'));
        let mut displayed = Vec::new();
        let queries = smart::with_test_queries(|| {
            for &next in splits.iter().chain([code.len()].iter()) {
                session.handle(Key::MoveBoundary(false));
                assert_eq!(session.composition.caret(&session.raw), next);
                assert_eq!(session.raw, code);
                assert_eq!(session.preedit(), code);
                displayed.push(session.ui_text(0).expect("左段候選已刷新"));
            }
        });
        assert!(
            displayed.windows(2).all(|pair| pair[0] != pair[1]),
            "{displayed:?}"
        );
        let whole: Vec<_> = queries.iter().filter(|(_, readings)| !readings).collect();
        assert_eq!(whole, [&(code.to_owned(), false)], "{queries:?}");
        let prefixes: Vec<_> = queries
            .iter()
            .filter(|(_, readings)| *readings)
            .map(|(raw, _)| raw.as_str())
            .collect();
        let expected: Vec<_> = splits
            .iter()
            .chain([code.len()].iter())
            .map(|&point| code[..point].trim_end_matches('\''))
            .collect();
        assert_eq!(prefixes, expected);
        println!(
            "長碼 {} 碼，{} 次右跳，{} 次拆全段，其餘只查左段。",
            code.len(),
            splits.len() + 1,
            whole.len()
        );
    });
}

#[test]
fn left_boundary_keeps_confirmed_prefix_and_never_solves_the_suffix() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou'ngo'dei");
        for _ in 0..3 {
            session.handle(Key::MoveBoundary(true));
        }
        assert_eq!(session.left_code(), "nei");
        let you = (0..session.ui_count())
            .find(|&index| session.ui_text(index).as_deref() == Some("你"))
            .unwrap();
        session.handle(Key::SelectCandidate(you));
        assert_eq!(session.composition.start(), 4);
        let queries = smart::with_test_queries(|| {
            for _ in 0..4 {
                session.handle(Key::MoveBoundary(true));
            }
        });
        assert!(queries.iter().all(|(_, readings)| *readings), "{queries:?}");
        assert_eq!(session.composition.caret(&session.raw), 4);
        assert_eq!(session.raw, "nei'hou'ngo'dei");
        assert!(session.preedit().starts_with('你'));
        assert_eq!(session.ui_count(), 0);
    });
}

#[test]
fn boundary_cache_is_invalidated_by_selection_and_fuzzy_change() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou'ngo'dei");
        session.handle(Key::MoveCaret(true));
        session.handle(Key::Previous);
        session.handle(Key::MoveBoundary(true));
        assert!(session.current_count() > 1);
        session.handle(Key::Next);
        let queries = smart::with_test_queries(|| {
            session.handle(Key::MoveBoundary(false));
        });
        assert!(
            queries.contains(&("nei'hou'ngo'dei".into(), false)),
            "{queries:?}"
        );

        session.handle(Key::MoveBoundary(true));
        session.toggle_option(super::options::Switch::Fuzzy);
        let queries = smart::with_test_queries(|| {
            session.handle(Key::MoveBoundary(false));
        });
        assert!(
            queries.contains(&("nei'hou'ngo'dei".into(), false)),
            "{queries:?}"
        );
    });
}

#[test]
fn boundary_keys_do_nothing_with_smart_disabled_or_fall_back_at_timeout() {
    let mut session = smart_session(InputMode::Jyutping);
    smart::with_test_decoder(|| {
        type_keys(&mut session, "nei'hou'ngo");
        session.handle(Key::MoveCaret(true));
        session.toggle_option(super::options::Switch::Prediction);
        let position = session.composition.caret(&session.raw);
        for direction in [true, false] {
            assert_eq!(
                session.handle(Key::MoveBoundary(direction)).edit,
                Edit::None
            );
            assert_eq!(session.composition.caret(&session.raw), position);
        }
        session.toggle_option(super::options::Switch::Prediction);
    });
    smart::with_test_decode_time(std::time::Duration::ZERO, || {
        let queries = smart::with_test_queries(|| {
            session.handle(Key::MoveBoundary(false));
        });
        assert_eq!(session.composition.caret(&session.raw), session.raw.len());
        assert_eq!(session.raw, "nei'hou'ngo");
        assert_eq!(queries[0], (session.raw.clone(), false));
    });

    smart::with_test_decoder(|| {
        let mut invalid = smart_session(InputMode::Jyutping);
        type_keys(&mut invalid, "nei'hou'r");
        invalid.handle(Key::MoveCaret(true));
        invalid.handle(Key::MoveBoundary(false));
        assert_eq!(invalid.composition.caret(&invalid.raw), invalid.raw.len());
        assert_eq!(invalid.raw, "nei'hou'r");
    });
}

#[test]
fn candidate_navigation_steps_across_pages_and_can_jump_to_the_next_page() {
    let mut session = smart_session(InputMode::Jyutping);
    session.limit_chars = false;
    type_keys(&mut session, "a");
    let page_size = session.page_size();
    assert!(session.current_count() > page_size);
    assert_eq!(session.current_selection(), 0);
    session.handle(Key::MovePage(false));
    assert_eq!(
        (session.page(), session.current_selection()),
        (1, page_size)
    );
    session.handle(Key::Previous);
    assert_eq!(
        (session.page(), session.current_selection()),
        (0, page_size - 1)
    );
    session.handle(Key::Next);
    assert_eq!(
        (session.page(), session.current_selection()),
        (1, page_size)
    );
    session.handle(Key::MovePage(true));
    assert_eq!((session.page(), session.current_selection()), (0, 0));
}

#[test]
fn confirming_the_cursor_prefix_does_not_commit_until_the_suffix_is_chosen() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou");
        session.handle(Key::MoveCaret(true));
        let left = (0..session.ui_count())
            .find(|&index| session.ui_text(index).as_deref() == Some("你可"))
            .expect("只用 nei'ho 查字");
        session.ui_set_selection(left);
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::Preedit("你可u".into())
        );
        assert!(session
            .candidates()
            .iter()
            .all(|candidate| candidate.text.starts_with("你可")));
        let right = (0..session.ui_count())
            .find(|&index| session.ui_text(index).as_deref() == Some("你可屋"))
            .expect("右邊嘅 u 仍可選屋");
        assert_eq!(
            session.handle(Key::SelectCandidate(right)).edit,
            Edit::Commit("你可屋".into())
        );
    });
}

#[test]
fn cursor_and_backspace_can_reopen_a_confirmed_part_without_losing_other_codes() {
    smart::with_test_decoder(|| {
        let make_partial = || {
            let mut session = smart_session(InputMode::Jyutping);
            type_keys(&mut session, "nei'hou");
            session.handle(Key::MoveCaret(true));
            let left = (0..session.ui_count())
                .find(|&index| session.ui_text(index).as_deref() == Some("你可"))
                .expect("可確認左邊嘅你可");
            session.handle(Key::SelectCandidate(left));
            session
        };
        let mut session = make_partial();
        session.handle(Key::MoveCaret(true));
        assert_eq!(session.ui_count(), 0, "游標左邊未有待選字碼");
        session.handle(Key::MoveCaret(true));
        assert_eq!(session.raw_text(), "nei'hou");
        assert!(session
            .candidates()
            .iter()
            .any(|candidate| candidate.text == "你可"));
        assert_eq!(session.handle(Key::Escape).edit, Edit::Cancel);
        assert!(!session.is_composing());

        let mut session = make_partial();
        assert_eq!(
            session.handle(Key::Backspace).edit,
            Edit::Preedit("你可".into())
        );
        assert_eq!(session.ui_count(), 1);
        assert_eq!(session.ui_text(0).as_deref(), Some("你可"));
        assert_eq!(
            session.clone().handle(Key::Space).edit,
            Edit::Commit("你可".into())
        );
        session.handle(Key::Backspace);
        assert_eq!(session.raw_text(), "nei'h");
    });
}

#[test]
fn invalid_smart_tail_preserves_the_best_prefix_until_space() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou'r");
        assert_eq!(session.ui_count(), 1);
        assert_eq!(session.ui_text(0).as_deref(), Some("你好　「輸入錯誤」"));
        assert_eq!(session.raw_text(), "nei'hou'r");
        assert_eq!(session.handle(Key::Space).edit, Edit::Commit("你好".into()));
        assert!(!session.is_composing());

        type_keys(&mut session, "nei'hou'n");
        assert!(
            session
                .candidates()
                .iter()
                .any(|row| !row.text.ends_with("「輸入錯誤」")),
            "未打完嘅有效音節仍可查字"
        );
    });
}

#[test]
fn recovering_an_invalid_middle_keeps_the_suffix_and_prefix_readings() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'hou'ra");
        session.handle(Key::MoveCaret(true));
        assert_eq!(session.ui_text(0).as_deref(), Some("你好　「輸入錯誤」"));
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::Preedit("你好a".into())
        );
        assert_eq!(session.raw_text(), "nei'houa");
        let rows = session.candidates();
        assert!(!rows.is_empty());
        for row in rows {
            assert!(row.text.starts_with("你好"));
            assert_eq!(row.readings[0].as_deref(), Some("nei5"));
            assert_eq!(row.readings[1].as_deref(), Some("hou2"));
        }
    });
}

#[test]
fn confirmed_prefix_changes_jyutping_ranking_inside_the_match_group() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        session.dictionaries.as_mut().unwrap().ranking =
            Arc::new(Ranking::parse("而\n以\n").unwrap());
        let index = |session: &Session, text: &str| {
            (0..session.ui_count())
                .position(|index| session.ui_text(index).as_deref() == Some(text))
                .unwrap_or_else(|| panic!("候選缺少 {text}"))
        };
        type_keys(&mut session, "ji");
        let before = index(&session, "以");
        session.handle(Key::Escape);

        type_keys(&mut session, "nei'hoji");
        session.handle(Key::MoveCaret(true));
        session.handle(Key::MoveCaret(true));
        session.handle(Key::SelectCandidate(index(&session, "你可")));
        assert_eq!(session.preedit(), "你可ji");
        let after = index(&session, "你可以");
        assert!(after < before, "以嘅排名由 {before} 變為 {after}");
        assert!(session
            .candidates()
            .iter()
            .all(|row| row.text.starts_with("你可")));
    });
}

#[test]
fn diagnostic_space_commits_only_confirmed_text_on_limit_or_disconnection() {
    let make_partial = || {
        smart::with_test_decoder(|| {
            let mut session = smart_session(InputMode::Jyutping);
            type_keys(&mut session, "nei'hou");
            session.handle(Key::MoveCaret(true));
            let index = (0..session.ui_count())
                .position(|index| session.ui_text(index).as_deref() == Some("你可"))
                .unwrap();
            session.handle(Key::SelectCandidate(index));
            session.handle(Key::Backspace);
            session
        })
    };

    smart::with_test_decoder(|| {
        let mut session = make_partial();
        type_keys(&mut session, "y");
        assert_eq!(session.ui_text(0).as_deref(), Some("你可　「輸入錯誤」"));
        assert_eq!(session.preedit(), "你可y");
        assert_eq!(session.handle(Key::Space).edit, Edit::Commit("你可".into()));
    });

    let mut timed_out = make_partial();
    smart::with_test_decode_time(std::time::Duration::ZERO, || {
        type_keys(&mut timed_out, "yr");
        assert_eq!(timed_out.ui_text(0).as_deref(), Some("你可　「已達上限」"));
        assert_eq!(timed_out.raw_text(), "nei'hoyr");
        assert_eq!(
            timed_out.handle(Key::Space).edit,
            Edit::Commit("你可".into())
        );
    });

    let mut session = make_partial();
    // 測試離開 fixture 後，組句服務無回應。原碼要留到用戶確認。
    type_keys(&mut session, "yr");
    assert_eq!(session.ui_text(0).as_deref(), Some("你可　「字庫未連線」"));
    assert_eq!(session.raw_text(), "nei'hoyr");
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("你可".into()));
    assert!(!session.is_composing());
}

#[test]
fn ordinary_shape_composition_can_be_edited_and_selected_in_parts() {
    let dictionary = Dictionary::parse([("base", "...\n日\ta\n月\tb\n明\tab\n")]).unwrap();
    let mut session = Session::new(Arc::new(dictionary));
    session.ascii_mode = false;
    type_keys(&mut session, "ab");
    assert_eq!(session.ui_text(0).as_deref(), Some("明"));
    session.handle(Key::MoveCaret(true));
    assert_eq!(session.ui_text(0).as_deref(), Some("日"));
    assert_eq!(
        session.handle(Key::Space).edit,
        Edit::Preedit("日月".into())
    );
    assert_eq!(session.ui_text(0).as_deref(), Some("日月"));
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("日月".into()));
}

#[test]
fn staged_multiline_candidate_uses_a_single_line_preedit_and_commits_in_full() {
    let mut session = chinese();
    type_keys(&mut session, "zza");
    session.handle(Key::MoveCaret(true));
    let index = (0..session.ui_count())
        .position(|index| session.ui_text(index).as_deref() == Some("第一行↵第二行"))
        .unwrap();
    let selected = session.handle(Key::SelectCandidate(index));
    assert_eq!(selected.edit, Edit::Preedit("第一行↵第二行日".into()));
    assert_eq!(session.ui_text(0).as_deref(), Some("第一行↵第二行日"));
    assert_eq!(
        session.handle(Key::Space).edit,
        Edit::CommitCandidate("第一行\n第二行日".into())
    );
}

#[test]
fn editing_preserves_manual_separators_and_uses_remaining_valid_codes() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        type_keys(&mut session, "nei'ho'hou");
        for _ in 0..4 {
            session.handle(Key::MoveCaret(true));
        }
        for _ in 0..2 {
            session.handle(Key::Backspace);
        }
        assert_eq!(session.raw_text(), "nei''hou");
        for _ in 0..4 {
            session.handle(Key::MoveCaret(false));
        }
        assert_eq!(session.ui_text(0).as_deref(), Some("你好"));

        session.reset_preedit();
        type_keys(&mut session, "nei'hou");
        for _ in 0..4 {
            session.handle(Key::MoveCaret(true));
        }
        let index = (0..session.ui_count())
            .position(|index| session.ui_text(index).as_deref() == Some("你"))
            .unwrap();
        session.handle(Key::SelectCandidate(index));
        assert_eq!(session.preedit(), "你hou");
        for _ in 0..3 {
            session.handle(Key::Backspace);
        }
        assert_eq!(session.ui_text(0).as_deref(), Some("你"));
        assert_eq!(session.handle(Key::Space).edit, Edit::Commit("你".into()));
    });
}

#[test]
fn a_partial_double_tone_still_matches_an_incomplete_tail_syllable() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Jyutping);
        session.fuzzy_enabled = false;
        type_keys(&mut session, "nyunx");
        assert!(
            (0..session.ui_count()).any(|index| session.ui_text(index).as_deref() == Some("暖"))
        );

        session.reset_preedit();
        type_keys(&mut session, "nei'nyunxx");
        session.handle(Key::MoveCaret(true));
        assert_eq!(session.raw_text(), "nei'nyunxx");
        assert!(!session.matches.is_empty(), "{:?}", session.candidates());
    });
}

#[test]
fn homophone_search_and_caret_editing_keep_the_confirmed_prefix() {
    let dictionary = Dictionary::parse([("base", "...\n日\ta\n月\tb\n明\tab\n")]).unwrap();
    let mut session = Session::new(Arc::new(dictionary));
    session.ascii_mode = false;
    type_keys(&mut session, "ab");
    session.handle(Key::MoveCaret(true));
    session.handle(Key::Space);
    session.handle(Key::Letter('z'));
    assert_eq!(session.preedit(), "日月z");
    let results = session.candidates();
    assert!(session.homophone_anchor().is_some());
    session.handle(Key::MoveCaret(true));
    assert_eq!(session.ui_text(0).as_deref(), Some("日月"));
    session.handle(Key::MoveCaret(false));
    assert_eq!(session.candidates(), results);
}

#[test]
fn smart_separator_preserves_the_current_choice() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Quick);
        type_keys(&mut session, "ofvd");
        let sentence = (0..session.ui_count())
            .find(|&index| session.ui_text(index).as_deref() == Some("你好"))
            .unwrap();
        let index = (sentence + 1) % session.ui_count();
        session.ui_set_selection(index);
        let before = session.candidates();
        session.handle(Key::Symbol('\''));
        assert_eq!(session.raw_text(), "ofvd'");
        assert_eq!(session.ui_selection(), Some(index));
        assert_eq!(session.candidates(), before);
    });
}

#[test]
fn smart_refresh_requests_a_preedit_update_if_the_old_candidate_had_no_boundaries() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Quick);
        type_keys(&mut session, "ofvd");
        session.matches = vec![Match::Remote {
            preview: Arc::from("舊候選"),
            snapshot: 1,
            index: 0,
        }]
        .into();
        session.selected = 0;
        assert_eq!(session.preedit(), "人火女木");
        assert_eq!(
            session.refresh_remote_selection().edit,
            Edit::CandidatesRefreshed(Some("人火'女木".into()))
        );
    });
}

#[test]
fn cangjie_smart_falls_back_on_short_misses_and_runs_alongside_long_predictions() {
    smart::with_test_decoder(|| {
        let dictionary = Dictionary::parse([(
            "base",
            "...\n你\tonf\n好\tvnd\n五\tonfba\n測\tonfvna\n長\tonfvnda\n",
        )])
        .unwrap();
        let mut session = Session::new(Arc::new(dictionary));
        session.ascii_mode = false;
        session.toggle_option(Switch::Prediction);
        for code in ["onf", "onfba", "onfvn"] {
            session.reset_preedit();
            type_keys(&mut session, code);
            assert!(!session.matches.is_empty());
            assert!(session
                .matches
                .iter()
                .all(|item| matches!(item, Match::Local(_))));
            assert!(!session.preedit().contains('\''));
        }
        session.reset_preedit();
        type_keys(&mut session, "onfd");
        assert!(session
            .matches
            .iter()
            .any(|item| matches!(item, Match::Smart(_))));
        assert!(session.preedit().contains('\''));
        session.reset_preedit();
        type_keys(&mut session, "onfvnd");
        assert_eq!(session.ui_text(0).as_deref(), Some("你好"));
        assert_eq!(session.preedit(), "人弓火'女弓木");
        assert_eq!(session.page_size(), 2);
        session.toggle_option(Switch::Prediction);
        assert_eq!(session.ui_text(0).as_deref(), Some("長"));
    });
}

#[test]
fn editor_preserves_original_codes_on_disable() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Quick);
        type_keys(&mut session, "a'b");
        assert_eq!(session.ui_text(0).as_deref(), Some("日月"));
        session.handle(Key::MoveCaret(true));
        assert_eq!(session.raw_text(), "a'b");
        session.toggle_option(Switch::Prediction);
        assert_eq!(session.handle(Key::Enter).edit, Edit::Commit("a'b".into()));
        type_keys(&mut session, "ofvd");
        assert!(session.matches.is_empty());
    });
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
    session.handle(Key::Next);
    assert_eq!(session.page(), 0);
    session.handle(Key::Next);
    assert_eq!(session.page(), 1);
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
        .local_dictionary()
        .lookup(InputMode::Cangjie, "ac", true, None, &Ranking::default())
        .iter()
        .any(|&i| session.local_dictionary().text(i, None) == "𠀀"));
}

#[test]
fn cangjie_ranks_complete_and_prefix_matches_before_deduplication() {
    let dictionary = Dictionary::parse([(
        "test",
        "...\n冉\tabc\n苒\taz\n會\ta\n我\ta\n人\tac\n好\tad\n我\tab\n",
    )])
    .unwrap();
    let ranking = Ranking::parse("我\n好\n人\n會\n").unwrap();
    let matches = dictionary.lookup(InputMode::Cangjie, "a", true, None, &ranking);
    let result: Vec<_> = matches
        .iter()
        .map(|&item| dictionary.text(item, None))
        .collect();
    assert_eq!(result, ["我", "會", "好", "人", "冉", "苒"]);
}

#[test]
fn cangjie_space_commits_the_selected_exact_match_immediately() {
    let mut session = chinese();
    session.handle(Key::Letter('a'));
    assert_eq!(session.ui_text(0).as_deref(), Some("日"));
    assert_eq!(session.ui_text(1).as_deref(), Some("曰"));
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("日".into()));
    assert!(!session.is_composing());
    assert_eq!(session.ui_count(), 0);
    session.handle(Key::Letter('a'));
    session.handle(Key::Next);
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("曰".into()));
    assert!(!session.is_composing());
}

#[test]
fn cangjie_completes_both_tables_before_predictions() {
    let dictionary = Dictionary::parse([
        ("base", "...\n日\ta\n曰\ta\n昌\taa\n"),
        ("custom", "...\n私人詞條\ta\n私人預測\tab\n"),
    ])
    .unwrap();
    let mut session = Session::new(Arc::new(dictionary));
    session.ascii_mode = false;
    session.handle(Key::Letter('a'));
    let visible: Vec<_> = (0..session.ui_count())
        .map(|index| session.ui_text(index).unwrap())
        .collect();
    assert_eq!(visible, ["日", "曰", "私人詞條", "昌", "私人預測"]);
    assert_eq!(session.page_size(), 2);
    assert_eq!(
        session.handle(Key::SelectCandidate(2)).edit,
        Edit::CommitCandidate("私人詞條".into())
    );
}

#[test]
fn quick_uses_both_tables_and_commits_page_two_in_full() {
    let base = "...\n吧\to\n你\tonf\n他\tof\n但\toabf\n倆\toakf\n俄\tohqf\n仁\toaxf\n代\toif\n件\tohqdf\n任\tohgf\n";
    let custom = "...\n自訂長文超過四字\\n下一行\tofextra\n你\tof\n__oxide_time__\tztime\n";
    let dictionary = Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap());
    let ranking = Arc::new(Ranking::parse("你\n他\n任\n").unwrap());
    let mut session = Session::local(Dictionaries {
        cangjie: dictionary,
        stroke: None,
        ranking,
    });
    session.handle(Key::ToggleMode);
    session.handle(Key::Menu);
    session.handle(Key::Select(6));
    assert_eq!(session.switch_items()[6].state, "速成");
    session.handle(Key::Menu);

    session.handle(Key::Letter('o'));
    assert_eq!(session.ui_text(0).as_deref(), Some("吧"));
    assert_eq!(session.ui_text(1).as_deref(), Some("你"));
    assert_eq!(
        session.ui_text(10).as_deref(),
        Some("自訂長文超過四字↵下一行")
    );
    session.handle(Key::Letter('f'));
    assert_eq!(session.candidates().len(), 9);
    assert_eq!(session.ui_text(2).as_deref(), Some("任"));
    assert!(!session.candidates().last().unwrap().selected);
    for _ in 0..9 {
        session.handle(Key::Next);
    }
    assert_eq!(session.page(), 1);
    assert_eq!(session.candidates()[0].text, "自訂長文超過四字↵下一行");
    assert_eq!(
        session.handle(Key::Select(0)).edit,
        Edit::CommitCandidate("自訂長文超過四字\n下一行".into())
    );
    session.handle(Key::Letter('o'));
    session.handle(Key::Letter('f'));
    assert_eq!(
        session.handle(Key::Select(8)).edit,
        Edit::Commit("件".into())
    );
    assert_eq!(session.input_mode, InputMode::Quick);
}

#[test]
fn jyutping_is_a_persistent_scheme_with_phonetic_preedit() {
    let dictionary = dictionary();
    let mut session = Session::local(Dictionaries {
        cangjie: dictionary,
        stroke: None,
        ranking: Arc::new(Ranking::parse("我\n").unwrap()),
    });
    session.handle(Key::ToggleMode);
    session.handle(Key::Menu);
    for expected in ["速成", "筆劃", "粵拼"] {
        session.handle(Key::Select(6));
        assert_eq!(session.switch_items()[6].state, expected);
    }
    session.handle(Key::Menu);
    for letter in "NGOXX".chars() {
        session.handle(Key::Letter(letter));
    }
    assert_eq!(session.preedit(), "ngoxx");
    assert_eq!(session.page_size(), 9);
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("我".into()));
    session.handle(Key::ToggleMode);
    session.handle(Key::ToggleMode);
    assert_eq!(session.input_mode, InputMode::Jyutping);
    session.handle(Key::Letter('n'));
    assert_eq!(session.preedit(), "n");
    assert_ne!(session.ui_text(0).as_deref(), Some("「輸入錯誤」"));
}

#[test]
fn jyutping_custom_candidates_follow_ordinary_matches_and_use_number_nine() {
    let test_data = crate::homophone::Data::from_public_json(&crate::public_data::test_template(
        crate::public_data::JYUTPING,
    ))
    .unwrap();
    let no_rules = crate::homophone::Fuzzy::for_data("rules: []\n", Arc::new(test_data)).unwrap();
    let custom = "...\n我\tngoxx\n自訂粵拼\\n第二行\tngoxx\n一\tzzdemo\n二\tzzdemo\n三\tzzdemo\n四\tzzdemo\n五\tzzdemo\n六\tzzdemo\n七\tzzdemo\n八\tzzdemo\n九\tzzdemo\n十\tzzdemoz\n";
    let base = "...\n我\thqi\n";
    let mut session = Session::local(Dictionaries {
        cangjie: Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap()),
        stroke: None,
        ranking: Arc::new(Ranking::parse("我\n").unwrap()),
    });
    session.set_fuzzy(no_rules);
    session.ascii_mode = false;
    session.input_mode = InputMode::Jyutping;
    for letter in "ngoxx".chars() {
        session.handle(Key::Letter(letter));
    }
    let first_search: Vec<_> = (0..session.ui_count())
        .map(|index| session.ui_text(index).unwrap())
        .collect();
    assert_eq!(first_search.first().map(String::as_str), Some("我"));
    assert_eq!(first_search.iter().filter(|text| *text == "我").count(), 1);
    let custom_index = first_search
        .iter()
        .position(|text| text == "自訂粵拼↵第二行")
        .expect("粵拼漏掉自訂詞條");
    assert_eq!(
        session.handle(Key::SelectCandidate(custom_index)).edit,
        Edit::CommitCandidate("自訂粵拼\n第二行".into())
    );

    for letter in "zzdemo".chars() {
        session.handle(Key::Letter(letter));
    }
    assert_eq!(session.candidates().len(), 9);
    assert_eq!(
        session.handle(Key::Select(8)).edit,
        Edit::CommitCandidate("九".into())
    );
    for letter in "zzdemo".chars() {
        session.handle(Key::Letter(letter));
    }
    for _ in 0..9 {
        session.handle(Key::Next);
    }
    assert_eq!(session.page(), 1);
    assert_eq!(
        session.handle(Key::Select(0)).edit,
        Edit::CommitCandidate("十".into())
    );
}

#[test]
fn stroke_wildcard_matches_exactly_one_stroke_and_ranks_exact_then_predictions() {
    let cangjie = dictionary();
    let stroke = Arc::new(
        Dictionary::parse_stroke(
            "...\n三\thhh\n十\ths\n二\thh\n一\th\n主\tnhhsh\n本\thspnh\n丿\tp\n",
            &cangjie,
        )
        .unwrap(),
    );
    let ranking = Arc::new(Ranking::parse("本\n二\n十\n三\n一\n").unwrap());
    let mut session = Session::local(Dictionaries {
        cangjie,
        stroke: Some(stroke),
        ranking,
    });
    session.handle(Key::ToggleMode);
    session.handle(Key::Menu);
    session.handle(Key::Select(6));
    session.handle(Key::Select(6));
    assert_eq!(session.switch_items()[6].state, "筆劃");
    session.handle(Key::Menu);
    assert_eq!(
        session.handle(Key::Letter('u')).edit,
        Edit::Preedit("一".into())
    );
    assert_eq!(session.ui_text(0).as_deref(), Some("一"));
    assert_eq!(
        session.handle(Key::Numpad('6')).edit,
        Edit::Preedit("一＊".into())
    );
    let view: Vec<_> = session
        .candidates()
        .into_iter()
        .map(|item| item.text)
        .collect();
    assert_eq!(view, ["二", "十", "本", "三"]);
    assert_eq!(
        session.handle(Key::Letter('h')).edit,
        Edit::Preedit("u6h".into())
    );
    assert_eq!(
        session.handle(Key::Backspace).edit,
        Edit::Preedit("一＊".into())
    );
    assert_eq!(session.handle(Key::Enter).edit, Edit::Commit("u6".into()));

    session.handle(Key::Numpad('7'));
    session.handle(Key::Letter('l'));
    session.handle(Key::Numpad('7'));
    assert_eq!(session.ui_count(), 1);
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("三".into()));
}

#[test]
fn shared_shortcuts_keep_their_full_codes_in_every_scheme() {
    let base = "...\n你\tonf\n書\tmynote\n";
    let custom = "...\n自訂長文\\n第二行\tmynote\n共用筆劃\tui\n個人通配\tl\n";
    let cangjie = Arc::new(Dictionary::parse([("base", base), ("custom", custom)]).unwrap());
    let stroke = Arc::new(Dictionary::parse_stroke("...\n十\ths\n工\thsh\n", &cangjie).unwrap());
    let ranking = Arc::new(Ranking::parse("工\n十\n書\n你\n").unwrap());
    let view = Dictionaries {
        cangjie,
        stroke: Some(stroke),
        ranking,
    };
    for mode in [
        InputMode::Cangjie,
        InputMode::Quick,
        InputMode::Stroke,
        InputMode::Jyutping,
    ] {
        let mut session = Session::local(view.clone());
        session.ascii_mode = false;
        session.input_mode = mode;
        for key in "mynote".chars() {
            assert!(session.handle(Key::Letter(key)).handled);
        }
        assert_eq!(
            session
                .handle(Key::SelectCandidate(session.ui_count() - 1))
                .edit,
            Edit::CommitCandidate("自訂長文\n第二行".into())
        );
    }
    let texts = |mode, code| {
        let table = view.table(mode).unwrap();
        table
            .lookup(mode, code, true, None, &view.ranking)
            .into_iter()
            .map(|item| table.text(item, None).into_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(texts(InputMode::Quick, "of"), ["你"]);
    assert_eq!(texts(InputMode::Stroke, "ui"), ["十", "共用筆劃", "工"]);
    assert_eq!(texts(InputMode::Stroke, "78"), ["十", "工"]);
    assert!(texts(InputMode::Stroke, "l").contains(&"個人通配".to_owned()));
    assert!(!texts(InputMode::Stroke, "6").contains(&"個人通配".to_owned()));
}

#[test]
fn quick_completes_custom_matches_before_public_predictions() {
    let base = "...\n日\ta\n目\tabu\n";
    let custom = "...\n私人詞條\ta\n私人預測\tax\n";
    let mut session = Session::new(Arc::new(
        Dictionary::parse([("base", base), ("custom", custom)]).unwrap(),
    ));
    session.ascii_mode = false;
    session.input_mode = InputMode::Quick;
    session.handle(Key::Letter('a'));
    let results: Vec<_> = (0..session.ui_count())
        .map(|index| session.ui_text(index).unwrap())
        .collect();
    assert_eq!(results, ["日", "私人詞條", "目", "私人預測"]);
}

#[test]
fn jyutping_interleaves_matches_and_deduplicates_at_the_new_priority() {
    let data = crate::homophone::Data::from_json(
        r#"{"安":{"aa1":"常用"},"愛":{"aai3":"預設"},"押":{"aap3":"預設"},"呀":{"ngaa1":"棄用"}}"#,
    )
    .unwrap();
    let fuzzy =
        crate::homophone::Fuzzy::for_data("rules: ['derive/^ngaa/aa/']\n", Arc::new(data)).unwrap();
    let mut session = Session::new(Arc::new(
        Dictionary::parse([
            ("base", "...\n安\ta\n"),
            (
                "custom",
                "...\n安\taa\n愛\taa\n私人詞\taa\n押\taap\n私人預測\taaz\n",
            ),
        ])
        .unwrap(),
    ));
    session.set_fuzzy(fuzzy);
    session.ascii_mode = false;
    session.input_mode = InputMode::Jyutping;
    session.handle(Key::Letter('a'));
    session.handle(Key::Letter('a'));
    let results: Vec<_> = (0..session.ui_count())
        .map(|index| session.ui_text(index).unwrap())
        .collect();
    assert_eq!(results, ["安", "呀", "愛", "私人詞", "押", "私人預測"]);
    assert_eq!(
        session.handle(Key::Select(2)).edit,
        Edit::CommitCandidate("愛".into())
    );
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
    let dictionary =
        Arc::new(Dictionary::parse([("base", "...\n日\ta\n"), ("custom", &table)]).unwrap());
    let mut session = Session::new(dictionary);
    session.handle(Key::ToggleMode);
    session.handle(Key::Letter('z'));
    session.handle(Key::Letter('z'));
    let view = session.candidates();
    assert_eq!(view[0].text.chars().count(), PREVIEW_LIMIT + 1);
    assert!(view[0].text.ends_with('…'));
    assert_eq!(
        session.handle(Key::Space).edit,
        Edit::CommitCandidate(format!("{}\n第二行", "長".repeat(2000)))
    );
    assert_eq!(decode_dictionary_text(r"a\\nb\nc".into()), "a\\nb\nc");
}

#[test]
fn real_dictionary_ranks_matches_within_the_same_completeness() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/templates");
    let base = std::fs::read_to_string(directory.join(DICTIONARY_FILES[0])).unwrap();
    let dictionary = Dictionary::parse([(DICTIONARY_FILES[0], base.as_str())]).unwrap();
    let ranking = Ranking::parse(&crate::public_data::test_template(
        crate::public_data::RANKING,
    ))
    .unwrap();
    let expected: HashMap<&str, [&str; 2]> = HashMap::from([
        ("a", ["日", "曰"]),
        ("aa", ["昌", "昍"]),
        ("ab", ["明", "冐"]),
        ("b", ["月", "同"]),
    ]);
    for (code, texts) in expected {
        let found = dictionary
            .lookup(InputMode::Cangjie, code, true, None, &ranking)
            .iter()
            .take(2)
            .map(|&i| dictionary.text(i, None))
            .collect::<Vec<_>>();
        assert_eq!(found, texts);
    }
    let mut session = Session::local(Dictionaries {
        cangjie: Arc::new(dictionary),
        stroke: None,
        ranking: Arc::new(ranking),
    });
    session.handle(Key::ToggleMode);
    for key in "kb".chars() {
        session.handle(Key::Letter(key));
    }
    assert_eq!(session.ui_text(1).as_deref(), Some("冇"));
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("有".into()));
    for key in "kb".chars() {
        session.handle(Key::Letter(key));
    }
    assert_eq!(
        session.handle(Key::SelectCandidate(1)).edit,
        Edit::Commit("冇".into())
    );
    for key in "onf".chars() {
        session.handle(Key::Letter(key));
    }
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("你".into()));
}

#[test]
fn lookup_keeps_order_when_duplicates_come_from_different_codes_and_tables() {
    let base = "---\n...\n甲\ta\n乙\tab\n甲\tac\n髮\tad\n发\tae\n";
    let custom = "---\n...\n乙\ta\n";
    let dictionary = Dictionary::parse([("base", base), ("custom", custom)]).unwrap();
    let converter = crate::simplify::current();
    let results = |simplified: bool| {
        let simplified = simplified.then_some(converter.as_ref());
        dictionary
            .lookup(
                InputMode::Cangjie,
                "a",
                true,
                simplified,
                &Ranking::default(),
            )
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
    let converter = crate::simplify::current();
    let matches = dictionary.lookup(
        InputMode::Cangjie,
        "a",
        true,
        Some(&converter),
        &Ranking::default(),
    );
    assert_eq!(
        matches
            .iter()
            .map(|&item| dictionary.text(item, Some(&converter)))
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
    assert_eq!(
        session
            .switch_items()
            .iter()
            .map(|item| item.name)
            .collect::<Vec<_>>(),
        [
            "繁簡",
            "字集",
            "字形",
            "標點",
            "模糊音",
            "預設模式",
            "輸入方案",
            "智能組句",
        ]
    );
    assert_eq!(session.ui_count(), 8);
    assert!(session.ui_set_selection(8).is_none());
    assert_eq!(session.switch_items()[2].state, "半形");
    assert_eq!(session.switch_items()[3].state, ".,");
    assert_eq!(session.switch_items()[4].state, "開");
    assert_eq!(session.switch_items()[5].state, "英");
    session.handle(Key::Select(4));
    assert_eq!(session.switch_items()[4].state, "關");
    session.handle(Key::Select(5));
    assert_eq!(session.switch_items()[5].state, "中");
    assert!(!session.startup_ascii);
    assert!(!session.ascii_mode);
    session.handle(Key::Select(0)); // 繁轉簡後，重複的「发」合併。
    assert_eq!(session.candidates()[0].text, "发");
    assert_eq!(session.current_count(), 1);
    session.handle(Key::Select(1)); // 香港字切換到全字。
    assert_eq!(
        session
            .candidates()
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>(),
        ["发", "𠀀"]
    );
    session.handle(Key::Select(0)); // 回到繁體時使用原文。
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
fn simplification_shortcut_preserves_composition_and_homophone_source() {
    let table = "---\n...\n國\ta\n";
    let dictionary = Arc::new(Dictionary::parse([("test", table)]).unwrap());
    let mut session = Session::new(dictionary);
    session.handle(Key::ToggleMode);
    session.handle(Key::Letter('a'));
    session.handle(Key::Letter('z'));
    assert!(session.ui_text(0).unwrap().starts_with("國 "));
    assert_eq!(
        session.handle(Key::ToggleSimplification).edit,
        Edit::Preedit("日z".into())
    );
    assert_eq!(session.raw_text(), "az");
    assert!(session.ui_text(0).unwrap().starts_with("国 "));
    session.handle(Key::ToggleSimplification);
    assert!(session.ui_text(0).unwrap().starts_with("國 "));
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("國".into()));
    session.handle(Key::ToggleSimplification);
    session.handle(Key::Letter('a'));
    assert_eq!(session.handle(Key::Space).edit, Edit::Commit("国".into()));
}

#[test]
fn punctuation_candidates_and_full_width_follow_switches() {
    let mut session = chinese();
    assert!(!session.handle(Key::Symbol('.')).handled);
    session.toggle_option(Switch::AsciiPunct);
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
    session.toggle_option(Switch::FullShape);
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
fn homophone_sessions_keep_source_comments_and_check_exact_tones() {
    let table = "---\n...\n日\ta\n𠄏\taz\n測試詞\tazx\n";
    let make_session = |code: &str| {
        let mut session = Session::new(Arc::new(Dictionary::parse([("test", table)]).unwrap()));
        session.ascii_mode = false;
        session.limit_chars = false;
        for ch in code.chars() {
            session.handle(Key::Letter(ch));
        }
        session
    };
    let common = make_session("az");
    assert!(common
        .ui_text(0)
        .unwrap()
        .starts_with("日 \"jat6, mat6, jat2, mik6\""));
    let view = common.candidates();
    assert_eq!(view[0].readings[0].as_deref(), Some("jat6"));
    assert_eq!(view[0].readings.len(), view[0].text.graphemes(true).count());
    let exact = make_session("azx");
    assert!(exact
        .candidates()
        .iter()
        .all(|x| x.readings[0].as_deref() == Some("jat6")));
    assert!(exact.ui_text(0).unwrap().starts_with("日 \"jat6\""));
    assert!(!exact
        .matches
        .iter()
        .any(|item| matches!(item, Match::Homophone { text, .. } if &**text == "一")));
    assert_eq!(make_session("azxxxxx").candidates()[0].text, "「輸入錯誤」");
}

#[test]
fn smart_left_boundary_without_a_split_can_leave_homophone_view() {
    smart::with_test_decoder(|| {
        let mut session = smart_session(InputMode::Cangjie);
        type_keys(&mut session, "az");
        let source = session.ui_text(0).unwrap();
        assert!(source.starts_with("日 \"jat6"));
        session.handle(Key::MoveBoundary(true));
        assert_eq!(session.composition.caret(&session.raw), 0);
        assert_eq!(session.raw, "az");
        session.handle(Key::MoveCaret(false));
        session.handle(Key::MoveCaret(false));
        assert_eq!(session.ui_text(0).as_deref(), Some(source.as_str()));
    });
}

#[test]
fn cangjie_uses_nine_slots_for_both_homophone_pages_and_two_for_normal_matches() {
    let mut ortho = chinese();
    ortho.handle(Key::Letter('a'));
    assert_eq!(ortho.page_size(), 2);
    let data = crate::homophone::Data::from_json(
        r#"{
            "日":{"jat6":"預設"},"一":{"jat6":"常用"},"二":{"jat6":"常用"},
            "三":{"jat6":"常用"},"四":{"jat6":"常用"},"五":{"jat6":"常用"},
            "六":{"jat6":"常用"},"七":{"jat6":"常用"},"八":{"jat6":"常用"},
            "九":{"jat6":"常用"},"十":{"jat6":"常用"},"百":{"jat6":"常用"}
        }"#,
    )
    .unwrap();
    let fuzzy = crate::homophone::Fuzzy::for_data("rules: []\n", Arc::new(data)).unwrap();
    for lookup in ["az", "azx"] {
        let mut session = chinese();
        session.set_fuzzy(fuzzy.clone());
        for letter in lookup.chars() {
            session.handle(Key::Letter(letter));
        }
        assert_eq!(session.candidates().len(), 9);
        assert_eq!(
            session.clone().handle(Key::Select(8)).edit,
            Edit::Commit("八".into())
        );
        for _ in 0..9 {
            session.handle(Key::Next);
        }
        assert_eq!(session.page(), 1);
        assert_eq!(
            session.handle(Key::Select(0)).edit,
            Edit::Commit("九".into())
        );
    }
}

#[test]
fn homophone_preedit_follows_the_active_mode_and_original_character() {
    let cangjie = Arc::new(
        Dictionary::parse([
            (
                "test",
                "...\n國\twirm\n國\twttm\n國\twgr\n或\tirm\n国\twmyi\n",
            ),
            ("custom", "...\n國\thsp\n"),
        ])
        .unwrap(),
    );
    let stroke = Arc::new(
        Dictionary::parse_stroke("...\n國\tszhn\n國\tszhzn\n或\ths\n国\tsp\n", &cangjie).unwrap(),
    );
    let tables = Dictionaries {
        cangjie,
        stroke: Some(stroke),
        ranking: Arc::default(),
    };
    let data = crate::homophone::Data::from_json(
        r#"{"國":{"gwok3":"預設"},"或":{"gwok3":"預設"},"国":{"gwok1":"預設"}}"#,
    )
    .unwrap();
    let fuzzy = crate::homophone::Fuzzy::for_data("rules: []\n", Arc::new(data)).unwrap();
    for (mode, input, source_roots, nested_roots) in [
        (
            InputMode::Cangjie,
            "wirm",
            "田戈口一 田廿廿一 田土口 竹尸心",
            "戈口一",
        ),
        (InputMode::Quick, "wm", "田一 田口 竹尸心", "戈一"),
        (InputMode::Stroke, "8574", "丨乛一丶 丨乛一乛丶", "一丨"),
    ] {
        let mut session = Session::local(tables.clone());
        session.input_mode = mode;
        session.ascii_mode = false;
        session.simplification = true;
        session.set_fuzzy(fuzzy.clone());
        for key in input.chars() {
            session.handle(if mode == InputMode::Stroke {
                Key::Numpad(key)
            } else {
                Key::Letter(key)
            });
        }
        assert_eq!(session.ui_text(0).as_deref(), Some("国"));
        assert_eq!(
            session.handle(Key::Letter('z')).edit,
            Edit::Preedit(format!("{source_roots}z").into()),
            "{mode:?} Z"
        );
        assert_eq!(session.ui_text(0).as_deref(), Some("国 \"gwok3\" 嘅同音字"));
        assert_eq!(
            session.handle(Key::Letter('x')).edit,
            Edit::Preedit(format!("{source_roots}zx").into()),
            "{mode:?} X"
        );
        assert_eq!(
            session.ui_text(0).as_deref(),
            Some("国 \"gwok3\" 嘅完全同音字")
        );
        session.handle(Key::Next);
        assert_eq!(session.ui_selection(), Some(1));
        assert_eq!(
            session.handle(Key::Letter('z')).edit,
            Edit::Preedit(format!("{nested_roots}zxz").into()),
            "{mode:?} 巢狀 Z"
        );
        assert_eq!(session.handle(Key::Space).edit, Edit::Commit("或".into()));
        assert_eq!(session.input_mode, mode);
    }
}

#[test]
fn stroke_homophone_preedit_preserves_custom_shortcut_letters() {
    let cangjie = Arc::new(
        Dictionary::parse([("test", "...\n日\ta\n"), ("custom", "...\n越\ths\n")]).unwrap(),
    );
    let stroke = Arc::new(Dictionary::parse_stroke("...\n日\th\n", &cangjie).unwrap());
    let mut session = Session::local(Dictionaries {
        cangjie,
        stroke: Some(stroke),
        ranking: Arc::default(),
    });
    session.input_mode = InputMode::Stroke;
    session.ascii_mode = false;
    session.handle(Key::Letter('h'));
    session.handle(Key::Letter('s'));
    assert_eq!(session.ui_text(0).as_deref(), Some("越"));
    assert_eq!(
        session.handle(Key::Letter('z')).edit,
        Edit::Preedit("hsz".into())
    );
    assert_eq!(
        session.handle(Key::Letter('x')).edit,
        Edit::Preedit("hszx".into())
    );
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
    let nested = session
        .match_text(&session.matches[session.selected])
        .into_owned();
    assert_ne!(nested, "日");
    session.handle(Key::Letter('z'));
    assert!(session.preedit().ends_with("zz"));
    assert_eq!(&*session.homophone_anchor().unwrap().source, nested);
    assert!(session
        .ui_text(0)
        .unwrap()
        .starts_with(&format!("{nested} ")));
    session.handle(Key::Backspace);
    assert_eq!(session.ui_selection(), Some(1));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"jat6\""));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"mat6\""));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"jat2\""));
    session.handle(Key::Letter('x'));
    assert!(session.ui_text(0).unwrap().starts_with("日 \"mik6\""));
    assert_eq!(
        session.handle(Key::Letter('x')).edit,
        Edit::Preedit("日zxxxxx".into())
    );
    assert_eq!(session.candidates()[0].text, "「輸入錯誤」");
    session.handle(Key::Backspace);
    assert!(session.ui_text(0).unwrap().starts_with("日 \"mik6\""));
    session.handle(Key::Escape);
    assert!(!session.is_composing());
    assert!(session.homophone_frames.is_empty());
}

#[test]
fn homophone_history_restores_remote_previews_after_reordering() {
    let remote = |preview: &str, index| Match::Remote {
        preview: Arc::from(preview),
        snapshot: 0,
        index,
    };
    let truncated = "字".repeat(PREVIEW_LIMIT) + "…";
    for displayed in ["短候選", &truncated] {
        let mut session = Session::sandboxed();
        session.raw.push('a');
        session.matches = vec![remote("甲", 0), remote(displayed, 1)].into();
        session.selected = 1;
        session.advance_homophone('b');

        session.homophone_frames.pop();
        session.matches = vec![remote("甲", 0), remote("乙", 1), remote(displayed, 2)].into();
        session.restore_homophone_selection();
        assert_eq!(session.selected, 2);
    }
}

#[test]
fn xz_keeps_cangjie_completions_without_starting_homophone_search() {
    let table = "---\n...\n曰\txa\n難題\txza\n";
    let mut session = Session::new(Arc::new(Dictionary::parse([("test", table)]).unwrap()));
    session.ascii_mode = false;
    for code in ["xz", "XZ"] {
        for letter in code.chars() {
            session.handle(Key::Letter(letter));
        }
        assert!(session.homophone_anchor().is_none());
        assert_eq!(session.ui_text(0).as_deref(), Some("難題"));
        session.handle(Key::Escape);
    }
    for letter in "xaz".chars() {
        session.handle(Key::Letter(letter));
    }
    assert_eq!(session.homophone_anchor().unwrap().source.as_ref(), "曰");
}

#[test]
fn dynamic_commands_keep_snapshot_order_and_full_clipboard_text() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeCommands(AtomicUsize);
    impl CommandProvider for FakeCommands {
        fn clipboard(&self) -> Option<commands::ClipboardSnapshot> {
            let count = self.0.fetch_add(1, Ordering::SeqCst) + 1;
            Some(commands::ClipboardSnapshot::new(
                format!(
                    "合成简体\\n字面反斜線\n第二行🙂{}第{count}次",
                    "長".repeat(40)
                )
                .into(),
                Some(format!("合成繁體\n第二行🙂第{count}次").into()),
            ))
        }
        fn time(&self) -> String {
            "04:05:06".into()
        }
        fn date(&self) -> String {
            "07/08/2026".into()
        }
    }

    let table = "---\n...\n其他\tz\n__oxide_clipboard_raw__\tzv\n__oxide_clipboard_s2t__\tzv\n__oxide_time__\tztime\n__oxide_date__\tzdate\n";
    let provider = Arc::new(FakeCommands(AtomicUsize::new(0)));
    let mut session = Session::new(Arc::new(Dictionary::parse([("test", table)]).unwrap()));
    session.ascii_mode = false;
    session.command_provider = provider.clone();
    session.handle(Key::Letter('z'));
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    assert_eq!(session.ui_text(0).unwrap(), "其他");
    assert!(session.ui_text(1).unwrap().starts_with("合成简体"));
    assert_eq!(session.ui_text(3).unwrap(), "04:05:06 時間");
    assert_eq!(session.ui_text(4).unwrap(), "07/08/2026 日期");
    assert!(session.ui_text(1).unwrap().ends_with('…'));
    session.handle(Key::Letter('v'));
    session.handle(Key::Backspace);
    session.handle(Key::Letter('v'));
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    assert!(session.ui_text(1).unwrap().starts_with("合成繁體"));
    session.handle(Key::ToggleSimplification);
    assert!(session.ui_text(0).unwrap().starts_with("合成简体"));
    assert!(session.ui_text(1).unwrap().starts_with("合成繁體"));
    let Match::Generated {
        text: simplified, ..
    } = &session.matches[0]
    else {
        panic!("缺少剪貼簿候選")
    };
    let simplified = simplified.clone();
    session.handle(Key::Backspace);
    session.handle(Key::Letter('v'));
    let Match::Generated { text, .. } = &session.matches[0] else {
        panic!("缺少剪貼簿候選")
    };
    assert!(Arc::ptr_eq(text, &simplified));
    session.handle(Key::ToggleSimplification);
    let expected = format!("合成简体\\n字面反斜線\n第二行🙂{}第1次", "長".repeat(40));
    assert_eq!(
        session.handle(Key::Space).edit,
        Edit::CommitCandidate(expected)
    );
    assert_eq!(provider.0.load(Ordering::SeqCst), 1);
    session.handle(Key::Letter('z'));
    session.handle(Key::Letter('v'));
    assert_eq!(provider.0.load(Ordering::SeqCst), 2);
    assert_eq!(
        session.handle(Key::Select(1)).edit,
        Edit::CommitCandidate("合成繁體\n第二行🙂第2次".into())
    );

    for (code, expected) in [("ztime", "04:05:06"), ("zdate", "07/08/2026")] {
        for ch in code.chars() {
            session.handle(Key::Letter(ch));
        }
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::Commit(expected.into())
        );
    }
}

#[test]
fn unavailable_or_identical_clipboard_candidates_are_handled_like_rime() {
    struct FakeCommands(bool);
    impl CommandProvider for FakeCommands {
        fn clipboard(&self) -> Option<commands::ClipboardSnapshot> {
            self.0
                .then(|| commands::ClipboardSnapshot::new("合成🙂".into(), Some("合成🙂".into())))
        }
        fn time(&self) -> String {
            String::new()
        }
        fn date(&self) -> String {
            String::new()
        }
    }
    let table = "---\n...\n__oxide_clipboard_raw__\tzv\n__oxide_clipboard_s2t__\tzv\n";
    let dictionary =
        Arc::new(Dictionary::parse([("base", "...\n日\ta\n"), ("custom", table)]).unwrap());
    let view = Dictionaries {
        cangjie: dictionary.clone(),
        stroke: Some(Arc::new(
            Dictionary::parse_stroke("...\n一\th\n", &dictionary).unwrap(),
        )),
        ranking: Arc::default(),
    };
    for (mode, clipboard_key, other_key) in [
        (InputMode::Cangjie, 'v', 'c'),
        (InputMode::Quick, 'v', 'c'),
        (InputMode::Stroke, 'v', 'c'),
        (InputMode::Jyutping, 'c', 'v'),
    ] {
        let mut session = Session::local(view.clone());
        session.input_mode = mode;
        session.ascii_mode = false;
        session.command_provider = Arc::new(FakeCommands(true));
        session.handle(Key::Letter('z'));
        session.handle(Key::Letter(other_key));
        assert!((0..session.ui_count())
            .all(|index| session.ui_text(index).as_deref() != Some("合成🙂")));
        session.handle(Key::Escape);
        session.handle(Key::Letter('z'));
        session.handle(Key::Letter(clipboard_key));
        assert_eq!(session.ui_count(), 2);
        assert_eq!(session.ui_text(0), session.ui_text(1));
        assert_eq!(
            session.handle(Key::Select(1)).edit,
            Edit::CommitCandidate("合成🙂".into())
        );
    }

    let mut session = Session::new(dictionary);
    session.ascii_mode = false;
    session.command_provider = Arc::new(FakeCommands(false));
    session.handle(Key::Letter('z'));
    session.handle(Key::Letter('v'));
    assert_eq!(session.candidates()[0].text, "「輸入錯誤」");
    assert_eq!(session.handle(Key::Space).edit, Edit::Cancel);
}

#[test]
fn clipboard_text_can_equal_the_error_label_or_contain_supplementary_characters() {
    struct FakeCommands(&'static str);
    impl CommandProvider for FakeCommands {
        fn clipboard(&self) -> Option<commands::ClipboardSnapshot> {
            Some(commands::ClipboardSnapshot::new(self.0.into(), None))
        }
        fn time(&self) -> String {
            String::new()
        }
        fn date(&self) -> String {
            String::new()
        }
    }
    let table = "---\n...\n__oxide_clipboard_raw__\tzv\n";
    let dictionary = Arc::new(Dictionary::parse([("test", table)]).unwrap());
    for raw in ["「輸入錯誤」", "𠀀🙂\n第二行"] {
        let mut session = Session::new(dictionary.clone());
        session.ascii_mode = false;
        session.limit_chars = true;
        session.command_provider = Arc::new(FakeCommands(raw));
        session.handle(Key::Letter('z'));
        session.handle(Key::Letter('v'));
        assert_eq!(
            session.handle(Key::Space).edit,
            Edit::CommitCandidate(raw.into())
        );
    }
}

#[test]
fn dynamic_command_candidates_match_isolated_rime() {
    struct FakeCommands;
    impl CommandProvider for FakeCommands {
        fn clipboard(&self) -> Option<commands::ClipboardSnapshot> {
            Some(commands::ClipboardSnapshot::new(
                "合成简体\n第二行🙂".into(),
                Some("合成繁體\n第二行🙂".into()),
            ))
        }
        fn time(&self) -> String {
            "04:05:06".into()
        }
        fn date(&self) -> String {
            "07/08/2026".into()
        }
    }
    let base = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("data/dictionaries")
            .join(DICTIONARY_FILES[0]),
    )
    .unwrap();
    let custom = "---\n...\n__oxide_clipboard_raw__\tzv\n__oxide_clipboard_s2t__\tzv\n__oxide_time__\tztime\n__oxide_date__\tzdate\n";
    let dictionary =
        Arc::new(Dictionary::parse([("base", base.as_str()), ("custom", custom)]).unwrap());
    let mut case = None;
    let mut expected = Vec::<String>::new();
    let check = |case: Option<&str>, expected: &[String]| {
        let Some(code) = case else {
            return;
        };
        let mut session = Session::new(dictionary.clone());
        session.ascii_mode = false;
        session.command_provider = Arc::new(FakeCommands);
        for ch in code.chars() {
            session.handle(Key::Letter(ch));
        }
        let actual: Vec<_> = session
            .matches
            .iter()
            // 公用碼表在 zd 另有片假名。細分碼只比對動態候選的順序。
            .filter(|item| code == "z" || matches!(item, Match::Generated { .. }))
            .map(|item| session.match_text(item).into_owned())
            .collect();
        if code == "z" {
            // 新版依碼表與常用字排序，保留同一批候選。
            let mut actual = actual;
            let mut expected = expected.to_vec();
            actual.sort();
            expected.sort();
            assert_eq!(actual, expected, "參考碼 {code}");
        } else {
            assert_eq!(actual, expected, "參考碼 {code}");
        }
    };
    for line in include_str!("../../tests/fixtures/commands-rime.tsv").lines() {
        if let Some(code) = line.strip_prefix("@\t") {
            check(case, &expected);
            expected.clear();
            case = Some(code);
        } else {
            let (text, _) = line.split_once('\t').unwrap();
            expected.push(decode_dictionary_text(text.into()).into_owned());
        }
    }
    check(case, &expected);
}

#[test]
fn jyutping_context_is_independent_and_survives_one_confirmed_character() {
    smart::with_test_decoder(|| {
        let mut s = smart_session(InputMode::Jyutping);
        assert_eq!(s.switches().len(), 9);
        s.candidate_context.record("我想");
        assert_eq!(s.lookup_context(), s.candidate_context);
        type_keys(&mut s, "nei'ho");
        s.handle(Key::MoveCaret(true));
        s.handle(Key::MoveCaret(true));
        let index = (0..s.ui_count())
            .position(|i| s.ui_text(i).as_deref() == Some("你"))
            .unwrap();
        s.handle(Key::SelectCandidate(index));
        assert_eq!(s.lookup_context().chars().collect::<String>(), "想你");
        s.handle(Key::Escape);
        assert!(s.lookup_context().is_empty());
        s.handle(Key::Menu);
        s.handle(Key::Select(8));
        assert_eq!(s.ui_text(8).as_deref(), Some("候選預測　關"));
        assert!(s.prediction.enabled(InputMode::Jyutping));
        assert!(s.prediction.context_enabled(InputMode::Quick));
        assert!(!s.prediction.context_enabled(InputMode::Jyutping));
    });
}

#[test]
#[ignore = "由 scripts/eval 產生測試資料，獨立執行"]
fn benchmark_jyutping() {
    measure_jyutping(true);
}

#[test]
#[ignore = "沿用相同案例，只喺測試工作階段關閉模糊音"]
fn benchmark_exact_jyutping() {
    measure_jyutping(false);
}

fn measure_jyutping(fuzzy_enabled: bool) {
    #[derive(serde::Deserialize)]
    struct Case {
        y: Vec<String>,
        context: String,
        kind: String,
    }
    let root = std::path::Path::new("work/current");
    let rows: Vec<Case> =
        serde_json::from_slice(&std::fs::read(root.join("cases.json")).unwrap()).unwrap();
    let filename = if fuzzy_enabled {
        "oxide.jsonl"
    } else {
        "oxide_no_fuzzy.jsonl"
    };
    let mut out = std::io::BufWriter::new(std::fs::File::create(root.join(filename)).unwrap());
    use std::io::Write;
    crate::smart::offline_accuracy(|| {
        smart::with_test_decoder(|| {
            let mut base = Session::new(Arc::new(
                Dictionary::load(
                    std::path::Path::new("assets/templates/cangjie3.dict.yaml"),
                    None,
                )
                .unwrap(),
            ));
            base.ascii_mode = false;
            base.input_mode = InputMode::Jyutping;
            base.limit_chars = true;
            base.fuzzy_enabled = fuzzy_enabled;
            base.set_fuzzy(crate::smart::tests::template_fuzzy());
            base.dictionaries.as_mut().unwrap().ranking = Arc::new(
                Ranking::parse(
                    &std::fs::read_to_string("assets/templates/common-rank.txt").unwrap(),
                )
                .unwrap(),
            );
            for round in 0..2 {
                for (i, row) in rows.iter().enumerate() {
                    let history = row.kind == "前文";
                    for j in 0..if history { 2 } else { 3 } {
                        let mut session = base.clone();
                        if history {
                            if j == 0 {
                                session.prediction.toggle_candidates(InputMode::Jyutping);
                            }
                            session.candidate_context.record(&row.context);
                        }
                        session.raw = row.y[if history { 0 } else { j }].clone();
                        let start = std::time::Instant::now();
                        session.refresh();
                        let texts: Vec<_> =
                            session.candidates().into_iter().map(|x| x.text).collect();
                        let us = start.elapsed().as_secs_f64() * 1e6;
                        let status = match session.lookup_failure {
                            Some(LookupFailure::SearchLimit) => "time",
                            Some(LookupFailure::Unavailable) => "offline",
                            None if session.shows_lookup_message() || texts.is_empty() => "empty",
                            None => "ok",
                        };
                        serde_json::to_writer(&mut out, &(round, i, j, status, us, texts)).unwrap();
                        writeln!(out).unwrap();
                    }
                }
            }
        })
    });
}

#[test]
#[ignore = "四組讀音評分對照，輸出只供本機審閱"]
fn reading_experiment() {
    use std::io::Write;
    #[derive(serde::Deserialize)]
    struct Case {
        y: Vec<String>,
        kind: String,
        text: String,
        group: String,
    }
    let rows: Vec<Case> =
        serde_json::from_slice(&std::fs::read("work/reading/cases.json").unwrap()).unwrap();
    std::fs::create_dir_all("work/reading").unwrap();
    let mut out =
        std::io::BufWriter::new(std::fs::File::create("work/reading/results.jsonl").unwrap());
    crate::smart::offline_accuracy(|| {
        smart::with_test_decoder(|| {
            let fuzzy_enabled = true;
            let mut base = Session::new(Arc::new(
                Dictionary::load(
                    std::path::Path::new("assets/templates/cangjie3.dict.yaml"),
                    None,
                )
                .unwrap(),
            ));
            base.ascii_mode = false;
            base.input_mode = InputMode::Jyutping;
            base.limit_chars = true;
            base.fuzzy_enabled = fuzzy_enabled;
            base.set_fuzzy(crate::smart::tests::template_fuzzy());
            base.dictionaries.as_mut().unwrap().ranking = Arc::new(
                Ranking::parse(
                    &std::fs::read_to_string("assets/templates/common-rank.txt").unwrap(),
                )
                .unwrap(),
            );

            let mut indices = Vec::new();
            for group in ["cantonese", "chinese"] {
                for kind in ["句", "2", "3", "4"] {
                    let mut ids: Vec<_> = rows
                        .iter()
                        .enumerate()
                        .filter_map(|(i, r)| (r.group == group && r.kind == kind).then_some(i))
                        .collect();
                    if kind != "句" {
                        ids.sort_by_cached_key(|&i| {
                            rows[i].text.bytes().fold(14695981039346656037u64, |h, b| {
                                (h ^ u64::from(b)).wrapping_mul(1099511628211)
                            })
                        });
                        ids.truncate(500);
                    }
                    indices.extend(ids);
                }
            }
            for round in 0..2 {
                for (pos, &i) in indices.iter().enumerate() {
                    for j in 0..3 {
                        for fuzzy in [true, false] {
                            for step in 0..4 {
                                let arm = ((pos + j + if round == 0 { step } else { 3 - step }) % 4)
                                    as u8;
                                crate::smart::READING_ARM.set(arm);
                                let mut session = base.clone();
                                session.fuzzy_enabled = fuzzy;
                                session.raw = rows[i].y[j].clone();
                                let start = std::time::Instant::now();
                                session.refresh();
                                let texts: Vec<_> =
                                    session.candidates().into_iter().map(|x| x.text).collect();
                                let us = start.elapsed().as_secs_f64() * 1e6;
                                assert!(session.lookup_failure.is_none());
                                let rank = if session.shows_lookup_message() {
                                    0
                                } else {
                                    texts
                                        .iter()
                                        .position(|t| *t == rows[i].text)
                                        .map_or(0, |k| k + 1)
                                };
                                serde_json::to_writer(
                                    &mut out,
                                    &(round, i, j, fuzzy, arm, rank, us),
                                )
                                .unwrap();
                                writeln!(out).unwrap();
                            }
                        }
                    }
                }
            }
            crate::smart::READING_ARM.set(0);
        })
    });
    out.flush().unwrap();
}
