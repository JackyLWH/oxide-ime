//! 只限離線測試，追蹤各搜尋階段最長嘅相符文字前綴。

use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Trace {
    target: String,
    retained: Vec<(usize, usize)>,
    generated: usize,
    ranked: usize,
    survived: usize,
}
thread_local! {static TRACE: RefCell<Option<Trace>> = const { RefCell::new(None) };}

pub(in crate::smart) fn start(target: &str) {
    TRACE.replace(Some(Trace {
        target: target.into(),
        ..Trace::default()
    }));
}
pub(super) fn incoming(search: &Search<'_>, pos: usize, groups: &[Vec<Sentence>; 2]) {
    TRACE.with_borrow_mut(|slot| {
        let Some(t) = slot else { return };
        t.retained.clear();
        for path in groups.iter().flatten() {
            let mut offset = 0;
            if path.words.iter().all(|&word| {
                let text = search.term(word).text(&search.decoder.text);
                if !t.target[offset..].starts_with(text) {
                    return false;
                }
                offset += text.len();
                true
            }) {
                t.survived = t.survived.max(offset);
                if !t.retained.contains(&(pos, offset)) {
                    t.retained.push((pos, offset));
                }
            }
        }
    });
}
pub(super) fn edges(search: &Search<'_>, pos: usize, words: &[Word], ranked: bool) {
    TRACE.with_borrow_mut(|slot| {
        let Some(t) = slot else { return };
        for &(start, offset) in &t.retained {
            if pos != start {
                continue;
            }
            for &word in words {
                let text = search.term(word).text(&search.decoder.text);
                if t.target[offset..].starts_with(text) {
                    let end = offset + text.len();
                    if ranked {
                        t.ranked = t.ranked.max(end);
                    }
                    t.generated = t.generated.max(end);
                }
            }
        }
    });
}
pub(in crate::smart) fn finish() -> [usize; 3] {
    let t = TRACE.take().unwrap();
    [t.generated, t.ranked, t.survived].map(|end| t.target[..end].chars().count())
}
