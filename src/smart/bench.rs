//! 正式字庫嘅獨立查碼及組句量度。
use super::*;
use std::{path::Path, time::Instant};

#[test]
#[ignore = "獨立執行，量度公開字庫及組句器嘅常駐記憶體同解碼時間"]
fn benchmark_resident_tables() {
    use crate::dictionary::{DictionaryStore, InputMode::*};
    use std::hint::black_box;
    use std::time::Duration;
    fn memory(label: &str) {
        let output = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &format!(
                "$p=Get-Process -Id {}; $p.PrivateMemorySize64; $p.WorkingSet64; $p.PeakWorkingSet64", std::process::id())])
            .output().unwrap();
        assert!(output.status.success());
        println!(
            "ram {label} {}",
            String::from_utf8(output.stdout)
                .unwrap()
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        );
    }
    fn timed(label: &str, mut samples: Vec<u128>) {
        samples.sort_unstable();
        println!(
            "ns {label} {} {} {}",
            samples.len(),
            samples[samples.len() / 2],
            samples[samples.len() * 95 / 100]
        );
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    memory("empty");
    let mut store = DictionaryStore::new(root.join("assets/templates"));
    let started = Instant::now();
    let tables = store.dictionaries(Stroke).unwrap();
    let fuzzy = store.fuzzy();
    println!("load dictionary {}", started.elapsed().as_micros());
    let lookup = |mode, code: &str| {
        if mode == Jyutping {
            tables
                .jyutping(&fuzzy, code, true, false, None, None)
                .ordinary
                .into_iter()
                .map(|c| c.text)
                .collect::<Vec<_>>()
        } else {
            let table = tables.table(mode).unwrap();
            table
                .lookup(mode, code, false, None, &tables.ranking)
                .into_iter()
                .map(|i| table.source(i).clone())
                .collect()
        }
    };
    let simple = [
        (Cangjie, "a"),
        (Cangjie, "onf"),
        (Quick, "of"),
        (Quick, "qo"),
        (Stroke, "uiou"),
        (Stroke, "uioi"),
        (Jyutping, "ngo"),
        (Jyutping, "si"),
    ];
    for (mode, code) in simple {
        let started = Instant::now();
        let values = lookup(mode, code);
        println!(
            "first lookup-{mode:?}-{code} {}",
            started.elapsed().as_nanos()
        );
        assert!(!values.is_empty());
        println!("answer {mode:?} {code} {values:?}");
    }
    memory("dictionary");
    let started = Instant::now();
    let decoder = Decoder::build(
        &public_data::test_template(public_data::JYUTPING_WORDS),
        CharModel::load(root),
        &tables.cangjie,
        &fuzzy,
        &tables.ranking,
    )
    .unwrap();
    println!("load decoder {}", started.elapsed().as_micros());
    assert!(decoder.model.is_some());
    memory("decoder");
    for mode in [Cangjie, Quick, Stroke, Jyutping] {
        let mut times = Vec::new();
        for _ in 0..50 {
            for (_, code) in simple.iter().filter(|(m, _)| *m == mode) {
                let t = Instant::now();
                black_box(lookup(mode, code));
                times.push(t.elapsed().as_nanos());
            }
        }
        timed(&format!("lookup-{mode:?}"), times);
    }
    for (mode, codes) in [
        (Cangjie, "onfvnd hqivnd"),
        (Quick, "ofvd ofv qgh ab"),
        (
            Jyutping,
            "neihou sikfaan dnlm gungheifc neixx'houx ngoheoihokhaau",
        ),
    ] {
        let mut times = Vec::new();
        for i in 0..41 {
            for code in codes.split_whitespace() {
                let request = Request {
                    code: code.into(),
                    include_readings: true,
                    ..Request::default()
                };
                let t = Instant::now();
                let result = decoder.decode(
                    mode,
                    &request,
                    false,
                    false,
                    None,
                    t + Duration::from_millis(41),
                );
                let ns = t.elapsed().as_nanos();
                assert!(matches!(result, Decoded::Complete(_)));
                if i == 0 {
                    println!("first {mode:?}-{code} {ns}");
                    println!(
                        "answer {mode:?} {code} {}",
                        serde_json::to_string(result.candidates()).unwrap()
                    );
                } else {
                    times.push(ns);
                }
            }
        }
        timed(&format!("{mode:?}"), times);
    }
    memory("warm");
    // 單碼同通配會展開大量候選，另外量度，避免長列表掩蓋正常輸入。
    for (mode, code) in [
        (Quick, "q"),
        (Stroke, "u"),
        (Stroke, "liu"),
        (Jyutping, "s"),
    ] {
        let reference = lookup(mode, code);
        assert!(!reference.is_empty());
        println!("answer {mode:?} {code} {reference:?}");
        let mut times = Vec::new();
        for _ in 0..20 {
            let t = Instant::now();
            let values = lookup(mode, code);
            times.push(t.elapsed().as_nanos());
            assert_eq!(values, reference);
        }
        timed(&format!("wide-{mode:?}-{code}"), times);
    }
    let started = Instant::now();
    let history = CandidateContext::parse("你可").unwrap();
    let scores = ContextScores::current(history, decoder.next_letters(history));
    let predicted = tables.jyutping(&fuzzy, "ji", true, false, None, scores.as_ref());
    println!("first context {}", started.elapsed().as_nanos());
    let values: Vec<_> = predicted.ordinary.iter().map(|item| &item.text).collect();
    assert!(!values.is_empty());
    println!("answer context {values:?}");
    memory("prediction");
    black_box((&decoder, &store));
}
