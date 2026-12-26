//! 公開語料的離線整句量度，使用相同詞格比較三種模型評分。
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;

#[derive(Deserialize)]
struct Case {
    split: String,
    domain: String,
    mode: String,
    code: String,
    text: String,
    #[serde(default)]
    context: String,
}

#[derive(Default)]
struct Counts {
    n: usize,
    first: usize,
    top2: usize,
    top9: usize,
    top27: usize,
    reciprocal_rank: f64,
    present: usize,
    edits: usize,
    characters: usize,
    micros: Vec<f64>,
}

#[test]
#[ignore = "需以 OXIDE_SMART_BENCHMARK 指定公開的獨立語料案例 JSON"]
fn benchmark_held_out_sentences() {
    let inputs = std::env::var_os("OXIDE_SMART_BENCHMARK").expect("指定評測輸入");
    let cases: Vec<Case> = serde_json::from_slice(&std::fs::read(inputs).unwrap()).unwrap();
    let started = Instant::now();
    let experimental = std::env::var_os("OXIDE_SMART_MODEL").map(|path| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/templates");
        let dictionary = Dictionary::load(&root.join("cangjie3.dict.yaml"), None).unwrap();
        let ranking = Ranking::parse(&public_data::test_template(public_data::RANKING)).unwrap();
        let words = public_data::test_template(public_data::JYUTPING_WORDS);
        let model = CharModel::parse(std::fs::read(path).unwrap()).unwrap();
        Decoder::build(
            &words,
            Some(model.into()),
            &dictionary,
            &Fuzzy::standard(),
            &ranking,
        )
        .unwrap()
    });
    let decoder = experimental
        .as_ref()
        .unwrap_or_else(|| super::tests::decoder());
    let load = started.elapsed();
    let data = decoder.model.as_ref().expect("需安裝候選模型");
    let weights = std::env::var("OXIDE_SMART_WEIGHTS").unwrap_or_default();
    let profiles: Vec<_> = weights
        .split_whitespace()
        .map(|pair| {
            let (language, prior) = pair.split_once('/').expect("語言分數／詞頻");
            let language_weight: f32 = language.parse().expect("語言分數權重");
            let prior_weight: f32 = prior.parse().expect("詞頻權重");
            (
                format!("lm{language}-prior{prior}"),
                language_weight,
                prior_weight,
            )
        })
        .collect();
    println!("冷載入 {:.1} ms", load.as_secs_f64() * 1000.0);
    let mut scores = BTreeMap::<String, Counts>::new();
    let audit = std::env::var_os("OXIDE_AUDIT_PUBLIC").is_some();
    let export = std::env::var_os("OXIDE_EXPORT_PUBLIC").is_some();
    let trace = std::env::var_os("OXIDE_BENCH_ROWS").is_some();
    for (index, case) in cases.iter().enumerate() {
        let mode = match case.mode.as_str() {
            "cangjie" => InputMode::Cangjie,
            "quick" => InputMode::Quick,
            "jyutping" => InputMode::Jyutping,
            _ => panic!("案例方案無效"),
        };
        let request = Request {
            context: if case.context.is_empty() {
                CandidateContext::default()
            } else {
                CandidateContext::parse(&case.context).unwrap()
            },
            code: case.code.clone(),
            include_readings: mode == InputMode::Jyutping,
            ..Request::default()
        };
        let release = decoder.scoring(mode).unwrap();
        let production = [(
            "production".into(),
            release.language_weight,
            release.prior_weight,
        )];
        for (name, language_weight, prior_weight) in if profiles.is_empty() {
            &production[..]
        } else {
            &profiles
        } {
            let scoring = Scoring {
                data,
                language_weight: *language_weight,
                prior_weight: *prior_weight,
            };
            if audit {
                search::audit::start(&case.text);
            }
            let started = Instant::now();
            let result = decoder.decode_with(
                mode,
                &request,
                false,
                false,
                None,
                started + Duration::from_millis(if audit { 1000 } else { 41 }),
                Some(scoring),
            );
            let elapsed = started.elapsed().as_secs_f64() * 1_000_000.0;
            if audit || export {
                let steps = if audit {
                    search::audit::finish()
                } else {
                    [0; 3]
                };
                let texts: Vec<_> = result
                    .candidates()
                    .iter()
                    .map(|c| (&c.text, c.direct, c.prediction))
                    .collect();
                println!(
                    "audit {}",
                    serde_json::to_string(&(index, steps, texts)).unwrap()
                );
            }
            if trace {
                let rank = result
                    .candidates()
                    .iter()
                    .position(|c| c.text == case.text)
                    .map_or(0, |i| i + 1);
                let timeout = matches!(result, Decoded::Exhausted(_));
                println!("row\t{index}\t{name}\t{rank}\t{elapsed:.1}\t{timeout}");
            }
            let result = result.candidates();
            let group = format!("{}/{}/{}/{name}", case.split, case.domain, case.mode);
            let counts = scores.entry(group).or_default();
            let first = result.first().map_or("", |item| item.text.as_str());
            counts.n += 1;
            counts.first += usize::from(first == case.text);
            if let Some(index) = result.iter().position(|item| item.text == case.text) {
                counts.top2 += usize::from(index < 2);
                counts.top9 += usize::from(index < 9);
                counts.top27 += 1;
                counts.reciprocal_rank += 1.0 / (index + 1) as f64;
            }
            counts.present += usize::from(!result.is_empty());
            counts.edits += distance(first, &case.text);
            counts.characters += case.text.chars().count();
            counts.micros.push(elapsed);
        }
    }
    println!("group\tsamples\ttop1\ttop2\ttop9\ttop27\tmrr\tcoverage\tchar_error\tp50_us\tp95_us\tp99_us");
    for (group, mut c) in scores {
        c.micros.sort_unstable_by(f64::total_cmp);
        let percentile = |p: usize| c.micros[((c.micros.len() - 1) * p + 50) / 100];
        let ratio = |n: usize| (n as f64 / c.n as f64) * 100.0;
        println!(
            "{group}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.4}\t{:.2}\t{:.2}\t{:.1}\t{:.1}\t{:.1}",
            c.n,
            ratio(c.first),
            ratio(c.top2),
            ratio(c.top9),
            ratio(c.top27),
            c.reciprocal_rank / c.n as f64,
            ratio(c.present),
            c.edits as f64 * 100.0 / c.characters as f64,
            percentile(50),
            percentile(95),
            percentile(99)
        );
    }
    for (mode, code) in [
        (InputMode::Quick, "ofvd".repeat(18)),
        (InputMode::Jyutping, "ghfc".repeat(18)),
    ] {
        let request = Request {
            code,
            include_readings: mode == InputMode::Jyutping,
            ..Request::default()
        };
        let started = Instant::now();
        let candidates = decoder.decode(
            mode,
            &request,
            true,
            false,
            None,
            started + Duration::from_millis(41),
        );
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        match candidates {
            super::Decoded::Complete(candidates) => {
                println!("長輸入 {mode:?}：{elapsed:.2} ms，{} 項", candidates.len());
                assert!(candidates.iter().all(|item| item.valid(&request)));
            }
            super::Decoded::Exhausted(limit) => {
                println!("長輸入 {mode:?}：{elapsed:.2} ms，已達上限（{limit:?}）");
            }
            super::Decoded::InvalidTail { prefix } => {
                println!(
                    "長輸入 {mode:?}：{elapsed:.2} ms，前段涵蓋 {} 個字",
                    prefix.parts.len()
                );
            }
        }
    }
}

fn distance(left: &str, right: &str) -> usize {
    let right: Vec<_> = right.chars().collect();
    let mut row: Vec<_> = (0..=right.len()).collect();
    for (index, character) in left.chars().enumerate() {
        let mut previous = row[0];
        row[0] = index + 1;
        for (position, &target) in right.iter().enumerate() {
            let old = row[position + 1];
            row[position + 1] = (row[position] + 1)
                .min(old + 1)
                .min(previous + usize::from(character != target));
            previous = old;
        }
    }
    row[right.len()]
}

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
                    t + Duration::from_secs(2),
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
