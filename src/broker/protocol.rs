//! RI01 的長度欄位、文字編碼與封包上限。
use std::{borrow::Cow, time::Duration};

use crate::smart::CandidateContext;

pub(super) const MAX_PREFIX: usize = crate::dictionary::MAX_CODE_LEN;
pub(super) const MAX_BODY: usize = 64 * 1024 * 1024;
// 筆劃單一通配碼可涵蓋十萬以上的異體與延伸區字。
pub(super) const MAX_COUNT: usize = 250_000;
pub(super) const STROKE_PAGE_SIZE: usize = 9;
pub(super) const LOOKUP_MODE_SHIFT: u8 = 2;
pub(super) const RAW_STROKE_KEYS: u8 = 0x10;
pub(super) const LOOKUP_CONTEXT: u8 = 0x20;
pub(super) const MAX_CONTEXT_REQUEST: usize = MAX_PREFIX + 1 + CandidateContext::MAX_BYTES;
pub(super) const SMART_MODES: u8 = 0x20;
pub(super) const MODERN_MODES: u8 = 0x40;
pub(super) const EXTENDED_MODES: u8 = 0x80;
pub(super) const INDEPENDENT_MODES: u8 = EXTENDED_MODES | MODERN_MODES | SMART_MODES;
pub(super) const HOMOPHONE_NO_FUZZY: u8 = 0x80;
pub(super) const JYUTPING_NO_FUZZY: u8 = 4;
pub(super) const JYUTPING_MATCH_ORDER: u8 = 8;
pub(super) const JYUTPING_READINGS: u8 = 16;
pub(super) const TIMEOUT: Duration = Duration::from_millis(750);
pub(super) const SMART_TIMEOUT: Duration = Duration::from_millis(50);
pub(super) const SMART_SERVER_TIMEOUT: Duration = Duration::from_millis(45);
pub(super) const SMART_REPLY_RESERVE: Duration = Duration::from_millis(4);
pub(super) const MAX_SMART_REQUEST: usize = 16 * 1024;
pub(super) const MAX_SMART_CANDIDATES: usize = 512 * 1024;
pub(super) const MAX_SMART_BASE: usize = 2 * 1024 * 1024;
pub(super) const MAX_SMART_BODY: usize = 8 + MAX_SMART_BASE + MAX_SMART_CANDIDATES;
pub(super) const MAGIC: &[u8; 4] = b"RI01";

#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum Status {
    Success = 0,
    TooLarge = 1,
    Busy = 3,
    Invalid = 4,
}

impl Status {
    pub(super) fn message(code: u32) -> &'static str {
        match code {
            n if n == Self::TooLarge as u32 => "查字要求過長",
            n if n == Self::Busy as u32 => "字庫服務正處理其他大型轉換",
            n if n == Self::Invalid as u32 => "查字要求無效",
            _ => "字庫未能處理查詢",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Operation {
    LegacyLookup = 0,
    Resolve = 1,
    Reverse = 3,
    Lookup = 4,
    ConvertClipboard = 5,
    ReverseMatch = 6,
    Jyutping = 8,
    Homophones = 9,
    Modes = 10,
    StrokePageLookup = 11,
    StrokePage = 12,
    LookupWithPadding = 13,
    JyutpingLookup = 14,
    SmartLookup = 15,
}

impl TryFrom<u8> for Operation {
    type Error = String;

    fn try_from(value: u8) -> Result<Self, String> {
        let operation = match value {
            0 => Self::LegacyLookup,
            1 => Self::Resolve,
            3 => Self::Reverse,
            4 => Self::Lookup,
            5 => Self::ConvertClipboard,
            6 => Self::ReverseMatch,
            8 => Self::Jyutping,
            9 => Self::Homophones,
            10 => Self::Modes,
            11 => Self::StrokePageLookup,
            12 => Self::StrokePage,
            13 => Self::LookupWithPadding,
            14 => Self::JyutpingLookup,
            15 => Self::SmartLookup,
            _ => return Err("查字要求無效".into()),
        };
        Ok(operation)
    }
}

pub(super) fn read_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().expect("四位元組"))
}

pub(super) fn encode_lookup_context(
    flags: u8,
    code: &str,
    history: CandidateContext,
) -> (u8, Cow<'_, [u8]>) {
    if history.is_empty() {
        return (flags, Cow::Borrowed(code.as_bytes()));
    }
    let text: String = history.chars().collect();
    let mut payload = text.into_bytes();
    payload.push(0);
    payload.extend_from_slice(code.as_bytes());
    (flags | LOOKUP_CONTEXT, Cow::Owned(payload))
}

pub(super) fn decode_lookup_context(
    flags: u8,
    payload: &[u8],
) -> Result<(&[u8], CandidateContext), String> {
    if flags & LOOKUP_CONTEXT == 0 {
        return Ok((payload, CandidateContext::default()));
    }
    let invalid = "候選前文資料無效";
    let split = payload.iter().position(|&byte| byte == 0).ok_or(invalid)?;
    let code = &payload[split + 1..];
    if split > CandidateContext::MAX_BYTES || code.len() > MAX_PREFIX {
        return Err(invalid.into());
    }
    let text = std::str::from_utf8(&payload[..split]).map_err(|_| invalid)?;
    Ok((code, CandidateContext::parse(text).ok_or(invalid)?))
}

fn take_text<'a>(body: &mut &'a [u8]) -> Result<&'a str, String> {
    let (length, rest) = body.split_at_checked(4).ok_or("候選資料不完整")?;
    let (text, rest) = rest
        .split_at_checked(read_u32(length) as usize)
        .ok_or("候選資料不完整")?;
    *body = rest;
    std::str::from_utf8(text).map_err(|_| "候選文字編碼無效".into())
}

pub(super) fn split_texts(mut body: &[u8], count: usize) -> Result<(Vec<&str>, &[u8]), String> {
    if count > MAX_COUNT || count > body.len() / 4 {
        return Err("候選資料數量無效".into());
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        entries.push(take_text(&mut body)?);
    }
    Ok((entries, body))
}

pub(super) fn decode_response(body: &[u8], count: usize) -> Result<Vec<&str>, String> {
    let (entries, remaining) = split_texts(body, count)?;
    if !remaining.is_empty() {
        return Err("候選資料有多餘內容".into());
    }
    Ok(entries)
}

pub(super) fn decode_single(
    mut body: &[u8],
    count: usize,
    invalid: &str,
) -> Result<String, String> {
    if count != 1 {
        return Err(invalid.to_owned());
    }
    let text = take_text(&mut body)?;
    if !body.is_empty() {
        return Err("候選資料有多餘內容".into());
    }
    Ok(text.to_owned())
}

pub(super) fn add_text(body: &mut Vec<u8>, text: &str) -> Result<(), String> {
    if body
        .len()
        .checked_add(4)
        .and_then(|size| size.checked_add(text.len()))
        .is_none_or(|size| size > MAX_BODY)
    {
        return Err("候選資料過長".into());
    }
    body.extend_from_slice(&(text.len() as u32).to_le_bytes());
    body.extend_from_slice(text.as_bytes());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stroke_context_preserves_legacy_queries_and_limits_new_queries_to_two_han_characters() {
        let (flags, payload) = encode_lookup_context(1, "u7", CandidateContext::default());
        assert_eq!(flags, 1);
        assert_eq!(&*payload, b"u7");
        assert!(decode_lookup_context(flags, &payload).unwrap().1.is_empty());

        let history = CandidateContext::parse("𠵱模").unwrap();
        let (flags, payload) = encode_lookup_context(1, "uk", history);
        let (code, history) = decode_lookup_context(flags, &payload).unwrap();
        assert_eq!(code, b"uk");
        assert_eq!(history.chars().collect::<String>(), "𠵱模");
        for invalid in ["模擬器\0u", "英A\0u", "\0u", "模u"] {
            assert!(decode_lookup_context(flags, invalid.as_bytes()).is_err());
        }
    }

    #[test]
    fn smart_lookup_has_a_distinct_operation_number() {
        let operation = Operation::try_from(15).expect("智能組句查詢操作");
        assert_ne!(operation, Operation::Lookup);
        assert_ne!(operation, Operation::JyutpingLookup);
    }

    #[test]
    fn candidate_protocol_rejects_truncated_or_oversized_data() {
        let mut body = Vec::new();
        body.extend_from_slice(&3u32.to_le_bytes());
        body.extend_from_slice("日".as_bytes());
        assert_eq!(decode_response(&body, 1).unwrap(), ["日"]);
        assert_eq!(decode_single(&body, 1, "無效").unwrap(), "日");
        assert!(decode_response(&body[..6], 1).is_err());
        assert!(decode_response(&body, 2).is_err());
        assert!(decode_response(&body, 0).is_err());
        assert!(decode_response(&body, MAX_COUNT + 1).is_err());
    }
}
