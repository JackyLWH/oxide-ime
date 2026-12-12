//! 只供隔離 TSF 宿主測試使用的一次性故障注入。
use std::cell::Cell;

thread_local! {
    static ARMED: Cell<u32> = const { Cell::new(0) };
}

#[repr(u32)]
pub(super) enum Point {
    AfterPreeditWrite = 1,
    BeforeCommitWrite = 2,
    AfterCommitWrite = 3,
    TestKeyDown = 4,
    CandidateString = 5,
    BeforeMultilineInsert = 6,
    AfterMultilineInsert = 7,
    Paint = 8,
}

#[doc(hidden)]
#[no_mangle]
pub extern "system" fn OxideImeArmPanicFixture(point: u32) -> u32 {
    super::panic_boundary::run("ArmPanicFixture", u32::MAX, || {
        ARMED.with(|armed| armed.replace(point))
    })
}

pub(super) fn inject(point: Point) {
    let armed = ARMED.with(|armed| {
        if armed.get() != point as u32 {
            return false;
        }
        armed.set(0);
        true
    });
    if armed {
        panic!("合成 TSF 回呼故障");
    }
}
