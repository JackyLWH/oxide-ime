//! 將 Windows 按鍵轉成輸入引擎辨識的操作。
pub(super) mod dispatch;

use crate::engine::Key;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::GetMessageTime;

#[derive(Clone, Copy, Default)]
pub(super) struct Modifiers {
    shift: bool,
    ctrl: bool,
    alt: bool,
    win: bool,
    caps: bool,
    num_lock: bool,
}

impl Modifiers {
    pub(super) fn can_toggle_shift(self) -> bool {
        !self.ctrl && !self.alt && !self.win
    }

    pub(super) fn plain(self) -> bool {
        self.can_toggle_shift() && !self.shift
    }
}

pub(super) fn modifiers() -> Modifiers {
    // SAFETY: 喺輸入執行緒同步查詢虛擬鍵狀態，冇傳入緩衝區。
    unsafe {
        Modifiers {
            shift: GetKeyState(0x10) < 0,
            ctrl: GetKeyState(0x11) < 0,
            alt: GetKeyState(0x12) < 0,
            win: GetKeyState(0x5b) < 0 || GetKeyState(0x5c) < 0,
            caps: GetKeyState(0x14) & 1 != 0,
            num_lock: GetKeyState(0x90) & 1 != 0,
        }
    }
}

pub(super) fn shift_key(key: usize) -> bool {
    matches!(key, 0x10 | 0xa0 | 0xa1)
}

const EXTENDED_OR_FAKE: isize = (1 << 24) | (1 << 25);
const PREVIOUSLY_DOWN: isize = 1 << 30;
const KEY_RELEASED: u32 = (1 << 30) | (1 << 31);

#[derive(Clone, Copy)]
pub(super) struct KeyMessage {
    pub(super) key: usize,
    flags: isize,
    time: i32,
}

impl KeyMessage {
    pub(super) fn capture(key: usize, flags: isize) -> Self {
        Self {
            key,
            flags,
            // SAFETY: 只讀取目前執行緒嘅訊息時間。
            time: unsafe { GetMessageTime() },
        }
    }

    pub(super) fn initial_press_time(self) -> Option<u32> {
        (self.flags & PREVIOUSLY_DOWN == 0).then_some(self.time as u32)
    }

    fn scancode(self) -> u8 {
        (self.flags >> 16) as u8
    }

    fn shift_side(self) -> Option<u8> {
        if self.flags & EXTENDED_OR_FAKE != 0 {
            None
        } else if self.key == 0xa1 || self.scancode() == 0x36 {
            Some(2)
        } else {
            Some(1)
        }
    }

    fn is_native_shift_release(self) -> bool {
        shift_key(self.key)
            && self.flags & EXTENDED_OR_FAKE == 0
            && self.flags as u32 & KEY_RELEASED == KEY_RELEASED
            && matches!(self.scancode(), 0x2a | 0x36)
    }

    fn is_keypad_enter(self) -> bool {
        self.key == 0x0d && self.flags & (1 << 24) != 0
    }

    fn is_keypad_navigation(self) -> bool {
        self.flags & EXTENDED_OR_FAKE == 0
            && matches!(
                (self.key, self.scancode()),
                (0x2d, 0x52)
                    | (0x23, 0x4f)
                    | (0x28, 0x50)
                    | (0x22, 0x51)
                    | (0x25, 0x4b)
                    | (0x0c, 0x4c)
                    | (0x27, 0x4d)
                    | (0x24, 0x47)
                    | (0x26, 0x48)
                    | (0x21, 0x49)
                    | (0x2e, 0x53)
            )
    }
}

pub(super) const SHIFT_TAP_WAIT: Duration = Duration::from_millis(25);

struct PendingShiftRelease {
    at: Instant,
    sides: u8,
    time: i32,
    toggle: bool,
}

#[derive(Default)]
pub(super) struct ShiftTap {
    down: u8,
    alone: bool,
    pending: Option<PendingShiftRelease>,
    suspended: u8,
}

impl ShiftTap {
    pub(super) fn press(&mut self, message: KeyMessage, mods: Modifiers) {
        let Some(side) = message.shift_side() else {
            self.cancel_tap();
            return;
        };
        // 放開順序決定 Windows 在小鍵盤放開，或實體 Shift 放開前補回 Shift。
        let restored = self.suspended & side != 0;
        self.suspended &= !side;
        if restored {
            self.down |= side;
            self.cancel_tap();
        } else if self.down & side == 0 {
            self.alone =
                self.down == 0 && message.flags & PREVIOUSLY_DOWN == 0 && mods.can_toggle_shift();
            self.down |= side;
        }
    }

    pub(super) fn cancel_tap(&mut self) {
        self.alone = false;
    }

    pub(super) fn test_release(&mut self, message: KeyMessage, mods: Modifiers) -> bool {
        if self.wants_release(message, mods) {
            return true;
        }
        // TSF 可能不再送出未攔截按鍵的 OnKeyUp。
        self.release(message, mods)
    }

    pub(super) fn release(&mut self, message: KeyMessage, mods: Modifiers) -> bool {
        let toggle = self.wants_release(message, mods);
        if let Some(side) = message.shift_side() {
            self.down &= !side;
            self.suspended &= !side;
        }
        self.cancel_tap();
        toggle
    }

    pub(super) fn defer_release(&mut self, message: KeyMessage, mods: Modifiers) -> Option<bool> {
        if !mods.num_lock || !message.is_native_shift_release() {
            return None;
        }
        let side = message.shift_side()?;
        if self.down & side == 0 {
            return None;
        }
        // Windows 放開 Shift 時會先送出相同的訊息，再送數字鍵盤的導航鍵。
        let toggle = self.wants_release(message, mods);
        let pending = self.pending.get_or_insert(PendingShiftRelease {
            at: Instant::now(),
            sides: 0,
            time: message.time,
            toggle,
        });
        pending.sides |= side;
        Some(pending.toggle)
    }

    pub(super) fn before_message(&mut self, message: KeyMessage, down: bool) -> Option<bool> {
        let pending = self.pending.as_ref()?;
        let same_time = pending.time == message.time;
        if same_time && !down && message.is_native_shift_release() {
            // 保留同一訊息的第二個 TSF 回呼及雙 Shift 的相鄰放開。
            return None;
        }
        // Windows 喺小鍵盤按落同放開時都可能補送 Shift 放開。
        // TSF 重複試探用訊息時間辨認，合成小鍵盤時序用實際到達時間辨認。
        let keypad = message.is_keypad_navigation() && pending.at.elapsed() < SHIFT_TAP_WAIT;
        self.finish_release(keypad)
    }

    pub(super) fn finish_release(&mut self, keypad: bool) -> Option<bool> {
        let pending = self.pending.take()?;
        self.down &= !pending.sides;
        self.cancel_tap();
        if keypad {
            // 合成放開並未釋放實體 Shift，稍後補送的按下仍屬於同一按鍵。
            self.suspended |= pending.sides;
        }
        Some(pending.toggle && !keypad)
    }

    fn wants_release(&self, message: KeyMessage, mods: Modifiers) -> bool {
        self.alone && message.shift_side() == Some(self.down) && mods.can_toggle_shift()
    }
}

fn letter_for_key(key: usize, uppercase: bool) -> Option<Key> {
    (0x41..=0x5a).contains(&key).then(|| {
        let letter = key as u8 as char;
        Key::Letter(if uppercase {
            letter
        } else {
            letter.to_ascii_lowercase()
        })
    })
}

fn symbol_for_key(key: usize, shift: bool) -> Option<char> {
    let (plain, shifted) = match key {
        0x30..=0x39 => {
            let index = key - 0x30;
            return Some(if shift {
                b")!@#$%^&*("[index]
            } else {
                b'0' + index as u8
            } as char);
        }
        0x60..=0x69 => return Some((b'0' + (key - 0x60) as u8) as char),
        0xba => (';', ':'),
        0xbb => ('=', '+'),
        0xbc => (',', '<'),
        0xbd => ('-', '_'),
        0xbe => ('.', '>'),
        0xbf => ('/', '?'),
        0xc0 => ('`', '~'),
        0xdb => ('[', '{'),
        0xdc => ('\\', '|'),
        0xdd => (']', '}'),
        0xde => ('\'', '"'),
        0x6a => ('*', '*'),
        0x6b => ('+', '+'),
        0x6d => ('-', '-'),
        0x6e => ('.', '.'),
        0x6f => ('/', '/'),
        _ => return None,
    };
    Some(if shift { shifted } else { plain })
}

pub(super) fn translate_key(
    key: usize,
    modifiers: Modifiers,
    composing: bool,
    menu_open: bool,
    stroke_input: bool,
    keypad_navigation: bool,
    keypad_enter: bool,
) -> Option<Key> {
    let Modifiers {
        shift,
        ctrl,
        alt,
        win,
        caps,
        ..
    } = modifiers;
    // 繁簡快捷鍵在組字中也要先於其他組字按鍵限制處理。
    if ctrl && !shift && !alt && !win && key == 0xbf {
        return Some(Key::ToggleSimplification);
    }
    if ctrl && !alt && !win && ((shift && (0x32..=0x34).contains(&key)) || (!shift && key == 0xc0))
    {
        return None;
    }
    if !ctrl && !shift && !alt && !win && key == 0x73 && !composing {
        return Some(Key::Menu);
    }
    if stroke_input && !menu_open && !ctrl && !shift && !alt && !win && (0x64..=0x69).contains(&key)
    {
        return Some(Key::Numpad((b'0' + (key - 0x60) as u8) as char));
    }
    if composing && !menu_open && !shift && !alt && !win && !keypad_navigation {
        match (ctrl, key) {
            (false, 0x25 | 0x27) => return Some(Key::MoveCaret(key == 0x25)),
            (true, 0x25 | 0x27) => return Some(Key::MoveBoundary(key == 0x25)),
            (true, 0x26 | 0x28) => return Some(Key::MovePage(key == 0x26)),
            _ => {}
        }
    }
    if composing {
        // Caps Lock 必須交給系統切換狀態；單獨 Shift 由 key sink 處理。
        if key == 0x14 || shift_key(key) {
            return None;
        }
        if ctrl || alt || win {
            return Some(Key::Block);
        }
        if let Some(letter) = letter_for_key(key, shift ^ caps) {
            return Some(letter);
        }
        if shift {
            return Some(Key::Block);
        }
        return Some(match key {
            0x08 => Key::Backspace,
            0x1b => Key::Escape,
            0x0d if stroke_input && keypad_enter && !menu_open => Key::Space,
            0x0d => Key::Enter,
            0x20 => Key::Space,
            0x31..=0x39 => Key::Select(key - 0x31),
            0x25 | 0x26 => Key::Previous,
            0x27 | 0x28 => Key::Next,
            0xde => Key::Symbol('\''),
            _ => Key::Block,
        });
    }
    if win {
        return None;
    }
    if menu_open {
        if ctrl || alt || shift {
            return None;
        }
        return Some(match key {
            0x31..=0x39 => Key::Select(key - 0x31),
            0x61..=0x69 => Key::Select(key - 0x61),
            0x1b => Key::Escape,
            0x0d => Key::Enter,
            0x20 => Key::Space,
            0x21 | 0x25 | 0x26 => Key::Previous,
            0x22 | 0x27 | 0x28 => Key::Next,
            _ => Key::Block,
        });
    }
    if ctrl || alt {
        return None;
    }
    if key == 0x20 {
        Some(Key::Space)
    } else {
        letter_for_key(key, shift ^ caps).or_else(|| symbol_for_key(key, shift).map(Key::Symbol))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composing_plain_horizontal_arrows_move_the_raw_caret() {
        for (vk, left) in [(0x25, true), (0x27, false)] {
            assert_eq!(
                translate_key(vk, Modifiers::default(), true, false),
                Some(Key::MoveCaret(left))
            );
        }
    }

    #[test]
    fn directional_shortcuts_have_distinct_compose_and_menu_actions() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (key, expected) in [
            (0x25, Key::MoveBoundary(true)),
            (0x27, Key::MoveBoundary(false)),
            (0x26, Key::MovePage(true)),
            (0x28, Key::MovePage(false)),
        ] {
            assert_eq!(translate_key(key, ctrl, true, false), Some(expected));
            assert_ne!(translate_key(key, ctrl, true, true), Some(expected));
            assert_eq!(translate_key(key, ctrl, false, false), None);
            assert_eq!(
                super::translate_key(key, ctrl, true, false, false, true, false),
                Some(Key::Block)
            );
        }
        assert_eq!(
            translate_key(0x26, Modifiers::default(), true, false),
            Some(Key::Previous)
        );
        assert_eq!(
            translate_key(0x28, Modifiers::default(), true, false),
            Some(Key::Next)
        );
        assert_eq!(
            translate_key(0x25, Modifiers::default(), true, true),
            Some(Key::Previous)
        );
    }

    #[test]
    fn releasing_shift_before_the_keypad_key_does_not_toggle_mode() {
        let mut tap = ShiftTap::default();
        let mods = Modifiers {
            num_lock: true,
            ..Modifiers::default()
        };
        let shift_down = |time| KeyMessage {
            key: 0x10,
            flags: 0x002a_0001,
            time,
        };
        let shift_up = |time| KeyMessage {
            flags: 0xc02a_0001u32 as i32 as isize,
            ..shift_down(time)
        };
        tap.press(shift_down(10), mods);
        assert_eq!(tap.defer_release(shift_up(20), mods), Some(true));
        assert_eq!(
            tap.before_message(
                KeyMessage {
                    key: 0x2e,
                    flags: 0x0053_0001,
                    time: 20,
                },
                true,
            ),
            Some(false)
        );
        // 小鍵盤小數點仍按住時，放開實體 Shift 會先補送 Shift down。
        tap.press(shift_down(30), mods);
        assert_eq!(tap.defer_release(shift_up(30), mods), Some(false));
        assert_eq!(tap.finish_release(false), Some(false));
        tap.press(shift_down(40), mods);
        assert_eq!(tap.defer_release(shift_up(50), mods), Some(true));
    }

    #[test]
    fn overlapping_keypad_releases_do_not_toggle_shift_mode() {
        let mods = Modifiers {
            num_lock: true,
            ..Modifiers::default()
        };
        let mut tap = ShiftTap::default();
        // Replay the Windows VM messages for Shift held across Numpad1 + Numpad2.
        let events = [
            (10, 0x10, 0x002a_0001),
            (20, 0x10, 0xc02a_0001),
            (20, 0x23, 0x004f_0001),
            (20, 0x10, 0x002a_0001),
            (20, 0x10, 0xc02a_0001),
            (20, 0x28, 0x0050_0001),
            (30, 0x10, 0x002a_0001),
            (30, 0x10, 0xc02a_0001),
            (30, 0x23, 0xc04f_0001),
            (30, 0x10, 0x002a_0001),
            (30, 0x10, 0xc02a_0001),
            (30, 0x28, 0xc050_0001),
            (40, 0x10, 0x002a_0001),
            (40, 0x10, 0xc02a_0001),
        ];
        for (time, key, flags) in events {
            let down = flags & (1u32 << 31) == 0;
            let message = KeyMessage {
                key,
                time,
                flags: flags as i32 as isize,
            };
            assert_ne!(
                tap.before_message(message, down),
                Some(true),
                "{key:#x}, {flags:#x}"
            );
            if shift_key(key) {
                if down {
                    tap.press(message, mods);
                } else {
                    tap.defer_release(message, mods);
                }
            } else if down {
                tap.cancel_tap();
            }
        }
        assert_ne!(tap.finish_release(false), Some(true));

        // A later real Shift tap must still work.
        let message = KeyMessage {
            key: 0x10,
            flags: 0x002a_0001,
            time: 50,
        };
        tap.press(message, mods);
        let release = KeyMessage {
            flags: 0xc02a_0001u32 as i32 as isize,
            time: 60,
            ..message
        };
        assert_eq!(tap.defer_release(release, mods), Some(true));
        assert_eq!(tap.finish_release(false), Some(true));
    }

    #[test]
    fn keypad_chord_does_not_require_equal_tsf_message_times() {
        let mods = Modifiers {
            num_lock: true,
            ..Modifiers::default()
        };
        type KeyTrace = (i32, usize, u32);
        let traces: &[(&str, &[KeyTrace])] = &[
            (
                "Explorer.EXE",
                &[
                    (2936140, 16, 0xc02a0001),
                    (2936359, 35, 0x4f0001),
                    (2936421, 35, 0xc04f0001),
                    (2936484, 16, 0x2a0002),
                    (2937031, 16, 0xc02a0001),
                ],
            ),
            (
                "notepad++.exe",
                &[
                    (2943437, 16, 0xc02a0001),
                    (2943453, 35, 0x4f0001),
                    (2943515, 35, 0xc04f0001),
                    (2943578, 16, 0x2a0002),
                    (2944343, 16, 0xc02a0001),
                ],
            ),
        ];
        for &(host, events) in traces {
            let mut tap = ShiftTap::default();
            tap.press(
                KeyMessage {
                    key: 0x10,
                    flags: 0x002a_0001,
                    time: 1,
                },
                mods,
            );
            for &(time, key, flags) in events {
                let down = flags & (1 << 31) == 0;
                let message = KeyMessage {
                    key,
                    flags: flags as i32 as isize,
                    time,
                };
                assert_ne!(
                    tap.before_message(message, down),
                    Some(true),
                    "{host} at {time}"
                );
                if shift_key(key) {
                    if down {
                        tap.press(message, mods);
                    } else {
                        tap.defer_release(message, mods);
                    }
                } else if down {
                    tap.cancel_tap();
                }
            }
            assert_ne!(
                tap.finish_release(false),
                Some(true),
                "{host} on real Shift release"
            );
        }
    }

    fn translate_key(
        key: usize,
        modifiers: Modifiers,
        composing: bool,
        menu_open: bool,
    ) -> Option<Key> {
        super::translate_key(key, modifiers, composing, menu_open, false, false, false)
    }

    #[test]
    fn control_slash_toggles_simplification_during_and_outside_composition() {
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for (composing, menu_open) in [(false, false), (true, false), (false, true)] {
            assert_eq!(
                translate_key(0xbf, control, composing, menu_open),
                Some(Key::ToggleSimplification)
            );
        }
        assert_eq!(
            translate_key(
                0xbf,
                Modifiers {
                    alt: true,
                    ..control
                },
                true,
                false
            ),
            Some(Key::Block)
        );
    }

    #[test]
    fn removed_shortcuts_pass_through_in_all_normal_states() {
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        let control_shift = Modifiers {
            shift: true,
            ..control
        };
        for (composing, menu_open) in [(false, false), (true, false), (false, true)] {
            for key in 0x32..=0x34 {
                assert_eq!(
                    translate_key(key, control_shift, composing, menu_open),
                    None
                );
            }
            assert_eq!(translate_key(0xc0, control, composing, menu_open), None);
        }
        assert_eq!(
            translate_key(0xc0, Modifiers::default(), false, false),
            Some(Key::Symbol('`'))
        );
    }

    #[test]
    fn composing_keys_are_limited_without_changing_inactive_shortcuts() {
        assert_eq!(
            translate_key(0x41, Modifiers::default(), false, false),
            Some(Key::Letter('a'))
        );
        assert_eq!(
            translate_key(
                0x41,
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                false,
                false
            ),
            Some(Key::Letter('A'))
        );
        let control = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        for key in [0x56, 0x5a] {
            assert_eq!(translate_key(key, control, false, false), None);
            assert_eq!(translate_key(key, control, true, false), Some(Key::Block));
        }
        assert_eq!(
            translate_key(0x1b, Modifiers::default(), true, false),
            Some(Key::Escape)
        );
        assert_eq!(
            translate_key(0x31, Modifiers::default(), true, false),
            Some(Key::Select(0))
        );
        assert_eq!(
            translate_key(0x70, Modifiers::default(), false, false),
            None
        );
        assert_eq!(
            translate_key(0x73, Modifiers::default(), false, false),
            Some(Key::Menu)
        );
        assert_eq!(
            translate_key(0x35, Modifiers::default(), false, true),
            Some(Key::Select(4))
        );
        assert_eq!(
            translate_key(0x36, Modifiers::default(), false, true),
            Some(Key::Select(5))
        );
        assert_eq!(
            translate_key(0xbf, Modifiers::default(), false, false),
            Some(Key::Symbol('/'))
        );
        for key in [
            0x09, 0x21, 0x22, 0x30, 0x60, 0x61, 0x69, 0x6a, 0x6b, 0x6d, 0x6e, 0x6f, 0x73, 0xbe,
            0xbf,
        ] {
            assert_eq!(
                translate_key(key, Modifiers::default(), true, false),
                Some(Key::Block),
                "{key:#x}"
            );
        }
        assert_eq!(translate_key(0x14, Modifiers::default(), true, false), None);
        assert_eq!(
            translate_key(0x08, Modifiers::default(), true, false),
            Some(Key::Backspace)
        );
        assert_eq!(
            translate_key(0x28, Modifiers::default(), true, false),
            Some(Key::Next)
        );
    }

    #[test]
    fn keypad_enter_confirms_only_during_stroke_composition() {
        for keypad in [false, true] {
            let message = KeyMessage {
                key: 0x0d,
                flags: 0x001c0001 | if keypad { 1 << 24 } else { 0 },
                time: 0,
            };
            assert_eq!(message.is_keypad_enter(), keypad);
            for stroke in [false, true] {
                for composing in [false, true] {
                    for menu in [false, true] {
                        let expected = if composing && !menu && stroke && keypad {
                            Some(Key::Space)
                        } else if composing || menu {
                            Some(Key::Enter)
                        } else {
                            None
                        };
                        assert_eq!(
                            super::translate_key(
                                message.key,
                                Modifiers::default(),
                                composing,
                                menu,
                                stroke,
                                message.is_keypad_navigation(),
                                message.is_keypad_enter(),
                            ),
                            expected
                        );
                    }
                }
            }
            for mods in [
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    alt: true,
                    ..Modifiers::default()
                },
                Modifiers {
                    win: true,
                    ..Modifiers::default()
                },
            ] {
                assert_eq!(
                    super::translate_key(message.key, mods, true, false, true, false, keypad),
                    Some(Key::Block)
                );
            }
        }
    }

    #[test]
    fn stroke_numpad_keys_are_distinct_from_selection_and_navigation() {
        for key in 0x64..=0x69 {
            let digit = (b'0' + (key - 0x60) as u8) as char;
            for composing in [false, true] {
                assert_eq!(
                    super::translate_key(
                        key,
                        Modifiers::default(),
                        composing,
                        false,
                        true,
                        false,
                        false
                    ),
                    Some(Key::Numpad(digit))
                );
            }
            assert_eq!(
                super::translate_key(
                    key - 0x30,
                    Modifiers::default(),
                    true,
                    false,
                    true,
                    false,
                    false
                ),
                Some(Key::Select(key - 0x61))
            );
        }
        assert_eq!(
            super::translate_key(0x25, Modifiers::default(), true, false, true, false, false),
            Some(Key::MoveCaret(true))
        );
    }
}
