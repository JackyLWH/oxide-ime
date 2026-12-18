//! 候選視窗的 Unicode Emoji 分流及彩色字形繪製。
use std::sync::LazyLock;

use fancy_regex::Regex;
use windows::core::{w, Interface, BOOL, PCWSTR};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1DeviceContext7, ID2D1Factory,
    ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_SOFTWARE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteFontFace, IDWriteTextFormat,
    IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_PAINT_FEATURE_LEVEL_COLR_V1,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows_numerics::Vector2;
use windows_sys::Win32::Graphics::Gdi::{AlphaBlend, AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};

use super::super::gdi::Surface;
use super::{PaintModel, Raw};

const NOTO_FAMILY: PCWSTR = w!("Noto Color Emoji");

pub(super) fn has_emoji_presentation(grapheme: &str) -> bool {
    static EMOJI: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(?:\p{Emoji_Presentation}|\p{Emoji}\u{FE0F}|[#*0-9]\u{20E3}",
            r"|\p{Emoji_Modifier_Base}\p{Emoji_Modifier}",
            r"|\p{Extended_Pictographic}.*\u{200D}\p{Extended_Pictographic})",
        ))
        .expect("Unicode emoji 規則必須有效")
    });

    !grapheme.is_ascii()
        && !grapheme.contains('\u{fe0e}')
        && EMOJI.is_match(grapheme).unwrap_or(false)
}

pub(super) struct EmojiLayout {
    pub(super) layout: IDWriteTextLayout,
    pub(super) width: i32,
    pub(super) height: i32,
}

struct EmojiFormat {
    pixels: i32,
    factory: IDWriteFactory,
    format: IDWriteTextFormat,
}

// SAFETY: 字型面保持至 ReleaseFontTable，檢查大小及非空後只讀 COLR 頭四個位元組。
unsafe fn needs_colrv1(face: &IDWriteFontFace) -> windows::core::Result<bool> {
    let (mut data, mut size, mut context, mut exists) = (
        std::ptr::null_mut(),
        0,
        std::ptr::null_mut(),
        BOOL::default(),
    );
    face.TryGetFontTable(
        u32::from_le_bytes(*b"COLR"),
        &mut data,
        &mut size,
        &mut context,
        &mut exists,
    )?;
    if !exists.as_bool() {
        return Ok(false);
    }
    // COLR v1 可以附帶 v0 字形。只有沒有 v0 字形的版本才必須用新版繪圖介面。
    let required = size >= 4
        && !data.is_null()
        && std::slice::from_raw_parts(data.cast::<u8>(), 4) == [0, 1, 0, 0];
    face.ReleaseFontTable(context);
    Ok(required)
}

// SAFETY: 呼叫端持有同一 DirectWrite 工廠，輸出介面成功後先讀取。
unsafe fn installed_noto_collection(
    factory: &IDWriteFactory,
    supports_colrv1: bool,
) -> Option<IDWriteFontCollection> {
    let mut fonts = None;
    factory.GetSystemFontCollection(&mut fonts, false).ok()?;
    let fonts = fonts?;
    let mut index = 0;
    let mut installed = BOOL::default();
    fonts
        .FindFamilyName(NOTO_FAMILY, &mut index, &mut installed)
        .ok()?;
    if !installed.as_bool() {
        return None;
    }
    if !supports_colrv1 {
        let face = fonts
            .GetFontFamily(index)
            .ok()?
            .GetFirstMatchingFont(
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
            )
            .ok()?
            .CreateFontFace()
            .ok()?;
        if needs_colrv1(&face).ok()? {
            return None;
        }
    }
    Some(fonts)
}

impl EmojiFormat {
    // SAFETY: DirectWrite 同 Direct2D 介面由同一繪圖執行緒建立及使用，成功先讀取輸出。
    unsafe fn new(pixels: i32, supports_colrv1: bool) -> windows::core::Result<Self> {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let create_format = |family, collection: Option<&IDWriteFontCollection>| {
            factory.CreateTextFormat(
                family,
                collection,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                pixels as f32,
                w!("zh-TW"),
            )
        };
        let noto_format = installed_noto_collection(&factory, supports_colrv1)
            .and_then(|collection| create_format(NOTO_FAMILY, Some(&collection)).ok());
        let format = match noto_format {
            Some(format) => format,
            None => create_format(w!("Segoe UI Emoji"), None)?,
        };
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(Self {
            pixels,
            factory,
            format,
        })
    }
}

struct EmojiTarget {
    target: ID2D1DCRenderTarget,
    dark: ID2D1SolidColorBrush,
    light: ID2D1SolidColorBrush,
}

impl EmojiTarget {
    // SAFETY: DirectWrite 同 Direct2D 介面由同一繪圖執行緒建立及使用，成功先讀取輸出。
    unsafe fn new() -> windows::core::Result<Self> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        })?;
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let dark = target.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                a: 1.0,
                ..Default::default()
            },
            None,
        )?;
        let light = target.CreateSolidColorBrush(
            &D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            },
            None,
        )?;
        Ok(Self {
            target,
            dark,
            light,
        })
    }

    fn supports_colrv1(&self) -> bool {
        self.target
            .cast::<ID2D1DeviceContext7>()
            .is_ok_and(|context| {
                // SAFETY: 查詢已建立嘅繪圖內容，介面引用保持至返回。
                unsafe { context.GetPaintFeatureLevel() }.0 >= DWRITE_PAINT_FEATURE_LEVEL_COLR_V1.0
            })
    }

    // SAFETY: 繪圖目標、色刷及文字佈局屬同一繪圖執行緒，目標 DC 保持至 EndDraw。
    unsafe fn draw(&self, surface: &Surface, model: &PaintModel) -> windows::core::Result<()> {
        self.target.BindDC(
            HDC(surface.dc),
            &RECT {
                left: 0,
                top: 0,
                right: model.width,
                bottom: model.height,
            },
        )?;
        self.target.BeginDraw();
        self.target.Clear(None);
        for item in &model.items {
            let brush = if item.selected {
                &self.light
            } else {
                &self.dark
            };
            let mut x = item.rect.left + model.padding;
            let mut line = 0;
            for run in &item.runs {
                if line != run.line {
                    line = run.line;
                    x = item.rect.left + model.padding;
                }
                if let Some(emoji) = &run.emoji {
                    let y = item.rect.top
                        + line * item.line_height
                        + item.reading_height
                        + (item.line_height - item.reading_height - emoji.height) / 2;
                    self.target.DrawTextLayout(
                        Vector2 {
                            X: x as f32,
                            Y: y as f32,
                        },
                        &emoji.layout,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT | D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                x += run.width;
            }
        }
        self.target.EndDraw(None, None)
    }
}

#[derive(Default)]
pub(super) struct EmojiRenderer {
    format: Option<EmojiFormat>,
    target: Option<EmojiTarget>,
}

pub(crate) fn supports_colrv1() -> bool {
    // SAFETY: Direct2D 目標喺建立字型資源嘅同一繪圖執行緒使用。
    unsafe { EmojiTarget::new() }.is_ok_and(|target| target.supports_colrv1())
}

impl EmojiRenderer {
    // SAFETY: 字型快取同繪圖目標須喺量度期間存活，字串只喺同步排版期間借用。
    pub(super) unsafe fn layout(&mut self, text: &[u16], pixels: i32) -> Option<EmojiLayout> {
        if self
            .format
            .as_ref()
            .is_none_or(|format| format.pixels != pixels)
        {
            if self.target.is_none() {
                self.target = EmojiTarget::new().ok();
            }
            let supports_colrv1 = self
                .target
                .as_ref()
                .is_some_and(EmojiTarget::supports_colrv1);
            self.format = EmojiFormat::new(pixels, supports_colrv1).ok();
        }
        let format = self.format.as_ref()?;
        let layout = format
            .factory
            .CreateTextLayout(text, &format.format, 0.0, 0.0)
            .ok()?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics).ok()?;
        let width = metrics.widthIncludingTrailingWhitespace.ceil() as i32;
        let height = metrics.height.ceil() as i32;
        if width <= 0 || height <= 0 {
            return None;
        }
        layout.SetMaxWidth(width as f32).ok()?;
        layout.SetMaxHeight(height as f32).ok()?;
        Some(EmojiLayout {
            layout,
            width,
            height,
        })
    }
}

// SAFETY: 繪圖目標同字型佈局須屬於本執行緒，借用嘅 DC 保持到 EndDraw。
pub(super) unsafe fn paint_emoji(dc: Raw, model: &PaintModel) -> bool {
    if !model
        .items
        .iter()
        .any(|item| item.runs.iter().any(|run| run.emoji.is_some()))
    {
        return false;
    }
    let Some(surface) = Surface::new(model.width, model.height) else {
        return false;
    };
    let Ok(mut renderer) = model.emoji.try_borrow_mut() else {
        return false;
    };
    if renderer.target.is_none() {
        renderer.target = EmojiTarget::new().ok();
    }
    let Some(target) = renderer.target.as_ref() else {
        return false;
    };
    if target.draw(&surface, model).is_err() {
        renderer.target = None;
        return false;
    }
    // GDI 及分層視窗共用預乘 alpha 的彩色字形圖層。
    AlphaBlend(
        dc,
        0,
        0,
        model.width,
        model.height,
        surface.dc,
        0,
        0,
        model.width,
        model.height,
        BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        },
    ) != 0
}
