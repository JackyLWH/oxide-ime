//! 依字型自身的 Unicode cmap 選擇候選字型，不變更系統字型設定。

pub(crate) static PRIMARY: &[u8] = include_bytes!("../assets/fonts/texgyretermes-regular.otf");
pub(crate) static FALLBACK: &[u8] = include_bytes!("../assets/fonts/TW-Kai.ttf");

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        data.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        data.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn cmap(data: &[u8]) -> Option<&[u8]> {
    let count = usize::from(u16_at(data, 4)?);
    for index in 0..count {
        let record = 12usize.checked_add(index.checked_mul(16)?)?;
        if data.get(record..record.checked_add(4)?)? == b"cmap" {
            let start = usize::try_from(u32_at(data, record + 8)?).ok()?;
            let length = usize::try_from(u32_at(data, record + 12)?).ok()?;
            return data.get(start..start.checked_add(length)?);
        }
    }
    None
}

fn format4(table: &[u8], code: u32) -> Option<bool> {
    let code = u16::try_from(code).ok()?;
    let count = usize::from(u16_at(table, 6)?) / 2;
    let end = 14usize;
    let start = end.checked_add(count.checked_mul(2)?)?.checked_add(2)?;
    let delta = start.checked_add(count.checked_mul(2)?)?;
    let ranges = delta.checked_add(count.checked_mul(2)?)?;
    for index in 0..count {
        let offset = index.checked_mul(2)?;
        let last = u16_at(table, end + offset)?;
        if code > last {
            continue;
        }
        let first = u16_at(table, start + offset)?;
        if code < first {
            return Some(false);
        }
        let adjustment = u16_at(table, delta + offset)?;
        let range_offset = usize::from(u16_at(table, ranges + offset)?);
        let glyph = if range_offset == 0 {
            code.wrapping_add(adjustment)
        } else {
            let address = (ranges + offset)
                .checked_add(range_offset)?
                .checked_add(usize::from(code - first).checked_mul(2)?)?;
            let value = u16_at(table, address)?;
            if value == 0 {
                0
            } else {
                value.wrapping_add(adjustment)
            }
        };
        return Some(glyph != 0);
    }
    Some(false)
}

fn format12(table: &[u8], code: u32) -> Option<bool> {
    let count = usize::try_from(u32_at(table, 12)?).ok()?;
    let (mut low, mut high) = (0, count);
    while low < high {
        let middle = low + (high - low) / 2;
        let offset = 16usize.checked_add(middle.checked_mul(12)?)?;
        let first = u32_at(table, offset)?;
        let last = u32_at(table, offset + 4)?;
        if code < first {
            high = middle;
        } else if code > last {
            low = middle + 1;
        } else {
            return Some(u32_at(table, offset + 8)?.checked_add(code - first)? != 0);
        }
    }
    Some(false)
}

pub(crate) fn supports(data: &[u8], ch: char) -> bool {
    let Some(cmap) = cmap(data) else { return false };
    let Some(count) = u16_at(cmap, 2) else {
        return false;
    };
    for index in 0..usize::from(count) {
        let record = 4 + index * 8;
        let Some(platform) = u16_at(cmap, record) else {
            continue;
        };
        let Some(encoding) = u16_at(cmap, record + 2) else {
            continue;
        };
        if platform != 0 && !(platform == 3 && matches!(encoding, 1 | 10)) {
            continue;
        }
        let Some(offset) = u32_at(cmap, record + 4).and_then(|n| usize::try_from(n).ok()) else {
            continue;
        };
        let Some(table) = cmap.get(offset..) else {
            continue;
        };
        let found = match u16_at(table, 0) {
            Some(4) => format4(table, ch as u32),
            Some(12) => format12(table, ch as u32),
            _ => None,
        };
        if found == Some(true) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_fonts_cover_the_expected_characters() {
        assert!(supports(PRIMARY, 'A'));
        assert!(supports(PRIMARY, '1'));
        assert!(!supports(PRIMARY, '日'));
        assert!(supports(FALLBACK, '日'));
        assert!(supports(FALLBACK, '月'));
        assert!(!supports(&[], 'A'));
    }
}
