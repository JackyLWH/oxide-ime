//! 公開語料的離線整句量度，使用相同詞格比較三種模型評分。
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::*;

struct Comparison<'a> {
    data: &'a Bigram,
    weight: f32,
}

impl LanguageModel for Comparison<'_> {
    fn adjust(&self, previous: Option<u32>, current: Option<u32>, prior: f32) -> f32 {
        if self.weight.is_sign_negative() {
            self.data.probability(previous, current) - prior
        } else {
            Mixed {
                data: self.data,
                weight: self.weight,
            }
            .adjust(previous, current, prior)
        }
    }
}

#[derive(Deserialize)]
struct Case {
    split: String,
    domain: String,
    mode: String,
    code: String,
    text: String,
}

#[derive(Default)]
struct Counts {
    n: usize,
    first: usize,
    first_page: usize,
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
    let decoder = super::tests::decoder();
    let load = started.elapsed();
    let model = decoder.model.as_ref().expect("需安裝公開模型");
    println!("冷載入 {:.1} ms", load.as_secs_f64() * 1000.0);
    let mut scores = BTreeMap::<String, Counts>::new();
    let models = [
        ("frequency", 0.0),
        ("bigram", -1.0),
        ("mix025", 0.25),
        ("mix050", 0.5),
        ("mix100", 1.0),
    ];
    for case in &cases {
        let mode = match case.mode.as_str() {
            "quick" => InputMode::Quick,
            "jyutping" => InputMode::Jyutping,
            _ => panic!("案例方案無效"),
        };
        let request = Request {
            code: case.code.clone(),
            locked: Vec::new(),
            position: None,
            include_base: false,
        };
        for (name, weight) in models {
            let scoring = Comparison {
                data: model,
                weight,
            };
            let started = Instant::now();
            let result = decoder.decode_with(
                mode,
                &request,
                false,
                false,
                None,
                started + Duration::from_millis(26),
                Some(&scoring),
            );
            let elapsed = started.elapsed().as_secs_f64() * 1_000_000.0;
            let group = format!("{}/{}/{}/{name}", case.split, case.domain, case.mode);
            let counts = scores.entry(group).or_default();
            let first = result.first().map_or("", |item| item.text.as_str());
            counts.n += 1;
            counts.first += usize::from(first == case.text);
            counts.first_page +=
                usize::from(result.iter().take(9).any(|item| item.text == case.text));
            counts.present += usize::from(!result.is_empty());
            counts.edits += distance(first, &case.text);
            counts.characters += case.text.chars().count();
            counts.micros.push(elapsed);
        }
    }
    println!("group\tsamples\ttop1\ttop9\tcoverage\tchar_error\tp50_us\tp95_us\tp99_us");
    for (group, mut c) in scores {
        c.micros.sort_unstable_by(f64::total_cmp);
        let percentile = |p: usize| c.micros[((c.micros.len() - 1) * p + 50) / 100];
        let ratio = |n: usize| (n as f64 / c.n as f64) * 100.0;
        println!(
            "{group}\t{}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.1}\t{:.1}\t{:.1}",
            c.n,
            ratio(c.first),
            ratio(c.first_page),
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
            locked: Vec::new(),
            position: None,
            include_base: false,
        };
        let started = Instant::now();
        let candidates = decoder.decode(
            mode,
            &request,
            true,
            false,
            None,
            started + Duration::from_millis(26),
        );
        println!(
            "上限 {mode:?}：{:.2} ms，{} 項",
            started.elapsed().as_secs_f64() * 1000.0,
            candidates.len()
        );
        assert!(candidates.iter().all(|item| item.valid(&request)));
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
