//! 量度字型、安排候選及頁碼，並計算視窗位置。
use crate::engine::SWITCH_ROWS;
use std::ptr;
use unicode_segmentation::UnicodeSegmentation;

use super::super::{
    font,
    gdi::{create_font, DeleteObject, SelectObject, ANTIALIASED_QUALITY},
};
use super::emoji::{has_emoji_presentation, EmojiRenderer};
use super::placement::{fallback_rect, fit_to_monitor, fit_toast, monitor_work_area};
use super::{
    wide, CandidateWindow, GetDeviceCaps, PaintItem, PaintPage, PaintReading, PaintRun, PanelItem,
    Raw, Rect, ReleaseDC, Size, WindowContent, LOGPIXELSY,
};

#[link(name = "gdi32")]
extern "system" {
    fn GetTextExtentPoint32W(dc: Raw, text: *const u16, count: i32, size: *mut Size) -> i32;
    fn GetTextFaceW(dc: Raw, count: i32, face: *mut u16) -> i32;
    fn GetFontData(dc: Raw, table: u32, offset: u32, data: Raw, bytes: u32) -> u32;
}

pub(super) const PANEL_FONT_POINTS: i32 = 17;
const EMOJI_FONT_POINTS: i32 = 19;

pub(super) struct CandidateFont {
    pub(super) handle: Raw,
    pub(super) cmap: Vec<u8>,
}

impl Drop for CandidateFont {
    fn drop(&mut self) {
        // SAFETY: 只刪除此物件建立嘅字體，繪製程式已還原 DC 原字體。
        unsafe { DeleteObject(self.handle) };
    }
}

fn candidate_font(ch: char, fonts: &[CandidateFont], fallback: Raw) -> Raw {
    fonts
        .iter()
        .find(|face| font::supports(&face.cmap, ch))
        .map_or(fallback, |face| face.handle)
}

// SAFETY: DC 必須已選入有效字體，文字長度以 UTF-16 單元傳入。
unsafe fn measure(dc: Raw, font: Raw, text: &[u16]) -> Size {
    if !font.is_null() {
        SelectObject(dc, font);
    }
    let mut size = Size::default();
    GetTextExtentPoint32W(dc, text.as_ptr(), text.len() as i32, &mut size);
    size
}

// SAFETY: 所用 DC 同後備字體須涵蓋整次測量，字型控制代碼由字型快取持有。
unsafe fn candidate_runs(
    text: &str,
    fonts: &[CandidateFont],
    fallback: Raw,
    emoji: &mut EmojiRenderer,
    pixels: i32,
) -> Vec<PaintRun> {
    let mut runs: Vec<PaintRun> = Vec::new();
    for grapheme in text.graphemes(true) {
        if has_emoji_presentation(grapheme) {
            let units = grapheme.encode_utf16().collect::<Vec<_>>();
            if let Some(layout) = emoji.layout(&units, pixels) {
                runs.push(PaintRun {
                    text: units,
                    reading: None,
                    font: fallback,
                    width: layout.width,
                    line: 0,
                    emoji: Some(layout),
                });
                continue;
            }
        }
        for ch in grapheme.chars() {
            let selected = candidate_font(ch, fonts, fallback);
            if runs
                .last()
                .is_none_or(|run| run.font != selected || run.emoji.is_some())
            {
                runs.push(PaintRun {
                    text: Vec::new(),
                    reading: None,
                    font: selected,
                    width: 0,
                    line: 0,
                    emoji: None,
                });
            }
            let mut units = [0; 2];
            runs.last_mut()
                .expect("字型片段已建立")
                .text
                .extend_from_slice(ch.encode_utf16(&mut units));
        }
    }
    for run in &mut runs {
        run.text.push(0);
    }
    runs
}

// SAFETY: 分段量度期間不可刪除 DC 或選入嘅字體。
unsafe fn panel_runs(
    item: &PanelItem<'_>,
    fonts: &[CandidateFont],
    fallback: Raw,
    emoji: &mut EmojiRenderer,
    pixels: i32,
) -> Vec<PaintRun> {
    if let Some((number, text)) = item
        .label
        .split_once(' ')
        .filter(|_| !item.readings.is_empty())
    {
        let mut runs = candidate_runs(&format!("{number} "), fonts, fallback, emoji, pixels);
        for (base, reading) in text.graphemes(true).zip(item.readings) {
            if let Some(reading) = reading {
                runs.push(PaintRun {
                    text: wide(base),
                    reading: Some(PaintReading {
                        text: wide(reading),
                        width: 0,
                    }),
                    font: candidate_font(base.chars().next().expect("候選字非空"), fonts, fallback),
                    width: 0,
                    line: 0,
                    emoji: None,
                });
            } else {
                runs.extend(candidate_runs(base, fonts, fallback, emoji, pixels));
            }
        }
        runs
    } else {
        candidate_runs(&item.label, fonts, fallback, emoji, pixels)
    }
}

// SAFETY: 所有文字片段引用嘅字體喺換行量度時必須仍然有效。
unsafe fn wrap_runs(dc: Raw, runs: Vec<PaintRun>, limit: i32) -> (Vec<PaintRun>, i32, i32) {
    let mut wrapped = Vec::<PaintRun>::new();
    let (mut line, mut width, mut widest) = (0, 0, 0);
    for mut run in runs {
        if run.width <= limit || run.emoji.is_some() || run.reading.is_some() {
            if width > 0 && width + run.width > limit {
                line += 1;
                width = 0;
            }
            run.line = line;
            width += run.width;
            widest = widest.max(width);
            wrapped.push(run);
            continue;
        }
        let text = String::from_utf16_lossy(&run.text[..run.text.len() - 1]);
        if !run.font.is_null() {
            SelectObject(dc, run.font);
        }
        for grapheme in text.graphemes(true) {
            let units: Vec<_> = grapheme.encode_utf16().collect();
            let size = measure(dc, ptr::null_mut(), &units);
            if width > 0 && width + size.cx > limit {
                line += 1;
                width = 0;
            }
            if let Some(row) = wrapped.last_mut().filter(|row| {
                row.line == line
                    && row.font == run.font
                    && row.emoji.is_none()
                    && row.reading.is_none()
            }) {
                row.text.pop();
                row.text.extend(units);
                row.text.push(0);
                row.width += size.cx;
            } else {
                let mut text = units;
                text.push(0);
                wrapped.push(PaintRun {
                    text,
                    reading: None,
                    font: run.font,
                    width: size.cx,
                    line,
                    emoji: None,
                });
            }
            width += size.cx;
            widest = widest.max(width);
        }
    }
    (wrapped, widest, line + 1)
}

impl CandidateWindow {
    // SAFETY: 字型快取同繪圖目標須喺量度期間存活，字串只喺同步排版期間借用。
    pub(super) unsafe fn layout(
        &mut self,
        items: &[PanelItem<'_>],
        content: WindowContent,
        dc: Raw,
    ) -> Option<(i32, i32)> {
        let vertical = matches!(content, WindowContent::Switches);
        let compact = matches!(content, WindowContent::Mode(_));
        let old = if self.model.font.is_null() {
            ptr::null_mut()
        } else {
            SelectObject(dc, self.model.font)
        };
        // 包括排版途中 panic 嘅路徑，離開量度階段時還原字型及交還視窗 DC。
        struct LayoutDc {
            window: Raw,
            dc: Raw,
            old: Raw,
        }
        impl Drop for LayoutDc {
            fn drop(&mut self) {
                // SAFETY: 此守衛只喺取得 DC 嘅執行緒上存活，原字型由宿主持有。
                unsafe {
                    if !self.old.is_null() {
                        SelectObject(self.dc, self.old);
                    }
                    ReleaseDC(self.window, self.dc);
                }
            }
        }
        let guard = LayoutDc {
            window: self.window,
            dc,
            old,
        };
        let dpi = GetDeviceCaps(dc, LOGPIXELSY).max(1);
        self.ensure_styled_fonts(dc, dpi);
        let (_, fonts) = self.styled_fonts.as_ref().expect("字型已初始化");
        let emoji_pixels = (EMOJI_FONT_POINTS * dpi + 36) / 72;
        let scale = |n: i32| (n * dpi + 48) / 96;
        let margin = scale(12).max(1);
        let gap = scale(5).max(1);
        let padding = scale(2).max(1);
        let reading_spacing = scale(3).max(1);
        let page = if let WindowContent::Candidates(page) = content {
            let text = wide(&(page + 1).to_string());
            let size = measure(dc, self.model.page_font, &text[..text.len() - 1]);
            Some((text, size))
        } else {
            None
        };
        if self.anchor.is_none() {
            self.anchor = fallback_rect();
        }
        let work = self.anchor.and_then(monitor_work_area);
        let page_width = page.as_ref().map_or(0, |(_, size)| size.cx + scale(7));
        let trailing = margin.max(page_width);
        let reading_height = if items.iter().any(|item| !item.readings.is_empty()) {
            measure(dc, self.model.reading_font, &[u16::from(b'g')])
                .cy
                .max(scale(10))
                + padding
        } else {
            0
        };
        let switch_height = vertical.then(|| {
            fonts
                .iter()
                .map(|font| font.handle)
                .chain([self.model.font])
                .map(|font| measure(dc, font, &[u16::from(b'M')]).cy + padding * 2)
                .fold(scale(24), i32::max)
        });
        let max_width = if page.is_some() {
            work.map_or(i32::MAX, |work| (work.right - work.left).max(1))
        } else {
            i32::MAX
        };
        let mut paint_items = Vec::with_capacity(items.len());
        let mut x = margin;
        let mut y = margin;
        let mut right = margin;
        let mut bottom = margin;
        let mut row_height = 0;
        for item in items {
            let mut runs = panel_runs(
                item,
                fonts,
                self.model.font,
                self.model.emoji.get_mut(),
                emoji_pixels,
            );
            let (mut text_width, mut text_height) = (0, 0);
            for run in &mut runs {
                if let Some(emoji) = &run.emoji {
                    text_width += run.width;
                    text_height = text_height.max(emoji.height);
                    continue;
                }
                let size = measure(dc, run.font, &run.text[..run.text.len() - 1]);
                text_height = text_height.max(size.cy);
                run.width = size.cx;
                if let Some(reading) = &mut run.reading {
                    // 帶注音的漢字略加字距，長讀音依然在字格內縮窄。
                    run.width += reading_spacing;
                    reading.width = measure(
                        dc,
                        self.model.reading_font,
                        &reading.text[..reading.text.len() - 1],
                    )
                    .cx;
                }
                text_width += run.width;
            }
            let horizontal_limit = (max_width - margin - trailing - padding * 2).max(1);
            let (runs, text_width, lines) = if text_width > horizontal_limit {
                wrap_runs(dc, runs, horizontal_limit)
            } else {
                (runs, text_width, 1)
            };
            let item_width = (text_width + padding * 2).max(1);
            let body_height = (text_height + padding * 2).max(scale(24));
            let line_height = switch_height.unwrap_or(body_height) + reading_height;
            let item_height = line_height * lines;
            // 先用盡當頁的橫向空間，再把其餘候選移至下一列。
            if !vertical && x > margin && x + item_width + trailing > max_width {
                x = margin;
                y += row_height + gap;
                row_height = 0;
            }
            paint_items.push(PaintItem {
                runs,
                line_height,
                body_height,
                reading_height,
                selected: item.selected,
                rect: Rect {
                    left: x,
                    top: y,
                    right: x + item_width,
                    bottom: y + item_height,
                },
            });
            right = right.max(x + item_width);
            bottom = bottom.max(y + item_height);
            row_height = row_height.max(item_height);
            if vertical {
                y += item_height + gap;
            } else {
                x += item_width + gap;
            }
        }
        drop(guard);
        let width = if vertical {
            scale(220)
        } else {
            (right + trailing).min(max_width)
        };
        let height = switch_height.map_or(bottom + margin, |row| {
            margin * 2 + row * SWITCH_ROWS as i32 + gap * (SWITCH_ROWS as i32 - 1)
        });
        let rect = self.anchor?;
        if vertical {
            for item in &mut paint_items {
                item.rect.right = width - margin;
            }
        }
        self.model.items = paint_items;
        self.model.page = page.map(|(text, size)| {
            let right = width - scale(4).max(1);
            let bottom = height - scale(3).max(1);
            PaintPage {
                text,
                rect: Rect {
                    left: right - size.cx,
                    top: bottom - size.cy,
                    right,
                    bottom,
                },
            }
        });
        self.model.clickable_count = if compact { 0 } else { items.len() };
        self.model.width = width;
        self.model.height = height;
        self.model.padding = padding;
        self.model.border_width = scale(3).max(1);
        self.model.corner_diameter = scale(10).max(2);
        let (x, y) = if let WindowContent::Mode(avoid) = content {
            fit_toast(rect, width, height, work, avoid)?
        } else {
            let gap = if matches!(content, WindowContent::Candidates(_)) {
                scale(6).max(1)
            } else {
                0
            };
            fit_to_monitor(rect, width, height, gap, work)
        };
        Some((x, y))
    }

    // SAFETY: 同一繪圖執行緒管理字體快取，替換前須解除舊字體嘅 DC 選取。
    unsafe fn ensure_styled_fonts(&mut self, dc: Raw, dpi: i32) {
        if self
            .styled_fonts
            .as_ref()
            .is_some_and(|(key, _)| *key == dpi)
        {
            return;
        }
        let create = |points: i32, face: &[u16]| {
            // 灰階平滑，避免 ClearType 彩色子像素邊緣。
            create_font(-((points * dpi + 36) / 72), ANTIALIASED_QUALITY, face)
        };
        let open = |names: &[&str]| {
            for name in names {
                let handle = create(PANEL_FONT_POINTS, &wide(name));
                if handle.is_null() {
                    continue;
                }
                let mut font = CandidateFont {
                    handle,
                    cmap: Vec::new(),
                };
                let old = SelectObject(dc, handle);
                if old.is_null() || old as isize == -1 {
                    continue;
                }
                let mut face = [0; 64];
                let count = GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
                let actual = String::from_utf16_lossy(
                    &face[..face.iter().position(|&ch| ch == 0).unwrap_or(face.len())],
                );
                // GDI 在指定家族不存在時仍可能回傳一個替代字型。
                if count > 0 && names.iter().any(|name| actual.eq_ignore_ascii_case(name)) {
                    const CMAP: u32 = u32::from_le_bytes(*b"cmap");
                    let bytes = GetFontData(dc, CMAP, 0, ptr::null_mut(), 0);
                    if (1..=2_000_000).contains(&bytes) {
                        font.cmap.resize(bytes as usize, 0);
                        if GetFontData(dc, CMAP, 0, font.cmap.as_mut_ptr().cast(), bytes) != bytes {
                            font.cmap.clear();
                        }
                    }
                }
                SelectObject(dc, old);
                if !font.cmap.is_empty() {
                    return Some(font);
                }
            }
            None
        };
        let mut fonts = Vec::new();
        fonts.extend(
            open(&["TeXGyreTermes", "TeX Gyre Termes"]).or_else(|| open(&["Times New Roman"])),
        );
        fonts.extend(open(&["全字庫正楷體", "TW-Kai"]));
        fonts.extend(open(&["KaiTi", "楷体", "SimKai"]));
        fonts.extend(open(&["標楷體", "DFKai-SB"]));

        let latin = candidate_font('g', &fonts, self.model.font);
        let mut face = [0; 64];
        let previous = if latin.is_null() {
            ptr::null_mut()
        } else {
            SelectObject(dc, latin)
        };
        GetTextFaceW(dc, face.len() as i32, face.as_mut_ptr());
        if !previous.is_null() && previous as isize != -1 {
            SelectObject(dc, previous);
        }
        for (handle, points) in [
            (&mut self.model.page_font, 9),
            (&mut self.model.reading_font, 8),
        ] {
            if !handle.is_null() {
                DeleteObject(*handle);
            }
            *handle = create(points, &face);
        }
        self.styled_fonts = Some((dpi, fonts));
    }
}
