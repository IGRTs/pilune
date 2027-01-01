//! Sharp small text. The windows are see-through, and there Direct2D only draws letters in shades of grey, which looks
//! blurred on a screen with large pixels. Here DirectWrite draws the letters as ClearType does, with the red, green and
//! blue thirds of each pixel, and they are blended by hand. The letters stay where DirectWrite measured them.
//!
//! The same way draws soft letters: in grey, placed by quarters of a pixel and a little lighter than their cover, which
//! is what browsers built on Chromium show.

use std::ffi::c_void;
use std::sync::OnceLock;

use pilune_core::color::Color;
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT};
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES, ID2D1RenderTarget};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::WindowsAndMessaging::{
    FE_FONTSMOOTHINGCLEARTYPE, FE_FONTSMOOTHINGORIENTATIONBGR, SPI_GETFONTSMOOTHING, SPI_GETFONTSMOOTHINGORIENTATION, SPI_GETFONTSMOOTHINGTYPE,
    SystemParametersInfoW,
};
use windows::core::{BOOL, IUnknown, IUnknownImpl, Ref, Result, implement};

/// Bigger letters look sharp by themselves.
const MAX_PX: f32 = 26.0;
/// From this size on, curves look better with soft edges at the top and at the bottom too. Windows changes here as well.
const SOFT_PX: f32 = 16.5;
/// Light letters need more than their share of light to look as heavy as Direct2D draws them in grey.
const LIFT: f32 = 0.56;
/// The same for soft letters. Measured on a picture of a Chromium window.
const SOFT_LIFT: f32 = 0.7;
/// Darker letters than this usually lie on something light, where one alpha for the whole pixel would blur them.
const DIM: f32 = 0.45;

fn luminance(c: Color) -> f32 {
    (0.3 * f32::from(c.r) + 0.59 * f32::from(c.g) + 0.11 * f32::from(c.b)) / 255.0
}

thread_local! {
    /// How much a third shines for each amount of cover.
    static SHINE: [f32; 256] = std::array::from_fn(|i| (i as f32 / 255.0).powf(LIFT));
    static SOFT_SHINE: [f32; 256] = std::array::from_fn(|i| (i as f32 / 255.0).powf(SOFT_LIFT));
}

/// The colour of one pixel, multiplied by its alpha. There is only one alpha for the three thirds, so the background
/// shows as much as the most covered one lets it. That is exact on black, and close to it on anything dark.
fn blend(cover: [f32; 3], color: Color) -> [u8; 4] {
    let c = [color.r, color.g, color.b].map(f32::from);
    let a = (0..3).fold(cover.iter().sum::<f32>() / 3.0, |a, i| a.max(cover[i] * c[i] / 255.0));
    let of = |i: usize| (cover[i] * c[i] * color.a).round() as u8;
    [of(2), of(1), of(0), (a * 255.0 * color.a).round() as u8]
}

#[implement(IDWriteTextRenderer)]
struct Pen {
    rt: ID2D1RenderTarget,
    dw: IDWriteFactory3,
    color: Color,
    scale: f32,
    /// The order of the thirds, `true` for blue first. `None` draws in grey.
    thirds: Option<bool>,
    /// Where the target begins, in real pixels.
    from: (f32, f32),
}

impl Pen {
    /// SAFETY: `run` must hold `glyphCount` items in its arrays, and the target must be in the middle of drawing.
    unsafe fn run(&self, x: f32, y: f32, mode: DWRITE_MEASURING_MODE, run: &DWRITE_GLYPH_RUN) -> Result<()> {
        let k = self.scale;
        let count = run.glyphCount as usize;
        let size = run.fontEmSize * k;
        let grey = self.thirds.is_none();
        let looks = if size < SOFT_PX && !grey { DWRITE_RENDERING_MODE1_NATURAL } else { DWRITE_RENDERING_MODE1_NATURAL_SYMMETRIC };
        // SAFETY: As the caller promises. The copies outlive the call that reads them, and `cover` is as large as the
        // bounds ask for.
        let (r, cover) = unsafe {
            // The analysis works in real pixels.
            let advances: Vec<f32> = std::slice::from_raw_parts(run.glyphAdvances, count).iter().map(|a| a * k).collect();
            let offsets: Vec<DWRITE_GLYPH_OFFSET> = if run.glyphOffsets.is_null() { vec![] } else {
                std::slice::from_raw_parts(run.glyphOffsets, count).iter()
                    .map(|o| DWRITE_GLYPH_OFFSET { advanceOffset: o.advanceOffset * k, ascenderOffset: o.ascenderOffset * k }).collect()
            };
            let mut real = std::ptr::read(run);
            real.fontEmSize = size;
            real.glyphAdvances = advances.as_ptr();
            if !offsets.is_empty() { real.glyphOffsets = offsets.as_ptr(); }
            // The face still belongs to the caller's run.
            let real = std::mem::ManuallyDrop::new(real);
            let (fit, kind, texture, parts) = if grey {
                (DWRITE_GRID_FIT_MODE_DISABLED, DWRITE_TEXT_ANTIALIAS_MODE_GRAYSCALE, DWRITE_TEXTURE_ALIASED_1x1, 1)
            } else {
                (DWRITE_GRID_FIT_MODE_DEFAULT, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE, DWRITE_TEXTURE_CLEARTYPE_3x1, 3)
            };
            let mut left = self.from.0 + x * k;
            if grey { left = (left * 4.0).round() / 4.0; }
            let drawn = self.dw.CreateGlyphRunAnalysis(&*real, None, looks, mode, fit, kind, left, (self.from.1 + y * k).round())?;
            let r = drawn.GetAlphaTextureBounds(texture)?;
            if r.right <= r.left || r.bottom <= r.top { return Ok(()); }
            let mut cover = vec![0u8; ((r.right - r.left) * (r.bottom - r.top) * parts) as usize];
            drawn.CreateAlphaTexture(texture, &r, &mut cover)?;
            (r, cover)
        };
        let px: Vec<[u8; 4]> = match self.thirds {
            None => SOFT_SHINE.with(|shine| cover.iter().map(|&c| {
                let a = shine[c as usize] * self.color.a;
                let of = |v: u8| (a * f32::from(v)).round() as u8;
                [of(self.color.b), of(self.color.g), of(self.color.r), of(255)]
            }).collect()),
            Some(blue_first) => SHINE.with(|shine| cover.as_chunks::<3>().0.iter().map(|&c| {
                if c == [0; 3] { return [0; 4]; }
                let [r, g, b] = [shine[c[0] as usize], shine[c[1] as usize], shine[c[2] as usize]];
                blend(if blue_first { [b, g, r] } else { [r, g, b] }, self.color)
            }).collect()),
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0 * k,
            dpiY: 96.0 * k,
        };
        let to = D2D_RECT_F { left: r.left as f32 / k, top: r.top as f32 / k, right: r.right as f32 / k, bottom: r.bottom as f32 / k };
        let size = D2D_SIZE_U { width: (r.right - r.left) as u32, height: (r.bottom - r.top) as u32 };
        // SAFETY: `px` holds every pixel of `size` and outlives the call, and the target gets its transform back.
        unsafe {
            let mut before = Matrix3x2::default();
            self.rt.GetTransform(&mut before);
            let bitmap = self.rt.CreateBitmap(size, Some(px.as_ptr().cast()), size.width * 4, &props)?;
            self.rt.SetTransform(&Matrix3x2::identity());
            self.rt.DrawBitmap(&bitmap, Some(&to), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            self.rt.SetTransform(&before);
        }
        Ok(())
    }
}

impl IDWritePixelSnapping_Impl for Pen_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const c_void) -> Result<BOOL> { Ok(true.into()) }
    fn GetCurrentTransform(&self, _: *const c_void, out: *mut DWRITE_MATRIX) -> Result<()> {
        // SAFETY: DirectWrite passes a place for one matrix.
        unsafe { *out = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const c_void) -> Result<f32> { Ok(self.scale) }
}

impl IDWriteTextRenderer_Impl for Pen_Impl {
    fn DrawGlyphRun(&self, _: *const c_void, x: f32, y: f32, mode: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN,
        _: *const DWRITE_GLYPH_RUN_DESCRIPTION, _: Ref<IUnknown>) -> Result<()> {
        // SAFETY: DirectWrite passes a run whose arrays hold `glyphCount` items and live for the call, and `draw` is only
        // called in the middle of drawing.
        unsafe {
            let run = &*run;
            if run.isSideways.as_bool() || run.bidiLevel % 2 == 1 || run.glyphAdvances.is_null() {
                let brush = crate::paint::solid_brush(&self.rt, self.color).ok_or_else(windows::core::Error::from_thread)?;
                self.rt.DrawGlyphRun(Vector2 { x, y }, run, &brush, mode);
                return Ok(());
            }
            self.run(x, y, mode, run)
        }
    }
    fn DrawUnderline(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_UNDERLINE, _: Ref<IUnknown>) -> Result<()> { Ok(()) }
    fn DrawStrikethrough(&self, _: *const c_void, _: f32, _: f32, _: *const DWRITE_STRIKETHROUGH, _: Ref<IUnknown>) -> Result<()> { Ok(()) }
    fn DrawInlineObject(&self, _: *const c_void, x: f32, y: f32, object: Ref<IDWriteInlineObject>, sideways: BOOL, rtl: BOOL, _: Ref<IUnknown>) -> Result<()> {
        // The three dots of a cut text.
        let me: IDWriteTextRenderer = self.to_interface();
        // SAFETY: The object belongs to the layout that is being drawn.
        unsafe { object.ok()?.Draw(None, &me, x, y, sideways.as_bool(), rtl.as_bool(), None) }
    }
}

/// Letters, digits and signs that the fonts in the app draw themselves. Anything else may be an emoji or another script.
fn plain(s: &str) -> bool {
    s.chars().all(|c| matches!(c, ' '..='\u{24f}' | '\u{1e00}'..='\u{1eff}' | '\u{2010}'..='\u{2026}' | '\u{20ab}' | '\u{20ac}'))
}

/// The order of the thirds in the screen, `true` for blue first. `None` when the user turned ClearType off.
fn thirds() -> Option<bool> {
    static ORDER: OnceLock<Option<bool>> = OnceLock::new();
    *ORDER.get_or_init(|| {
        let ask = |what| {
            let mut v = 0u32;
            // SAFETY: Each of these settings is one number, and `v` outlives the call.
            unsafe { SystemParametersInfoW(what, 0, Some((&raw mut v).cast()), Default::default()) }.ok().map(|_| v)
        };
        if ask(SPI_GETFONTSMOOTHING)? == 0 || ask(SPI_GETFONTSMOOTHINGTYPE)? != FE_FONTSMOOTHINGCLEARTYPE { return None; }
        Some(ask(SPI_GETFONTSMOOTHINGORIENTATION)? == FE_FONTSMOOTHINGORIENTATIONBGR)
    })
}

/// Draw a small text sharply. Returns `false` when it is not for this, and nothing was drawn.
pub(crate) fn draw(rt: &ID2D1RenderTarget, layout: &IDWriteTextLayout, s: &str, size: f32, at: (f32, f32), color: Color) -> bool {
    match crate::text::edges() {
        crate::text::Edges::Soft => draw_in(rt, layout, s, size, at, color, None),
        crate::text::Edges::Sharp => thirds().is_some_and(|blue_first| draw_in(rt, layout, s, size, at, color, Some(blue_first))),
    }
}

fn draw_in(rt: &ID2D1RenderTarget, layout: &IDWriteTextLayout, s: &str, size: f32, (x, y): (f32, f32), color: Color, thirds: Option<bool>) -> bool {
    let (mut dpi, mut same, mut base) = (96.0, 96.0, Matrix3x2::default());
    // SAFETY: The outputs live for the calls.
    unsafe {
        rt.GetDpi(&mut dpi, &mut same);
        rt.GetTransform(&mut base);
    }
    let scale = dpi / 96.0;
    // Only when a pixel of the text is a pixel of the picture.
    let straight = base.m11 == 1.0 && base.m22 == 1.0 && base.m12 == 0.0 && base.m21 == 0.0;
    if size * scale > MAX_PX || luminance(color) < DIM || !straight || !plain(s) { return false; }
    let Ok(dw) = crate::text::factory() else { return false };
    let pen: IDWriteTextRenderer = Pen { rt: rt.clone(), dw, color, scale, thirds, from: (base.m31 * scale, base.m32 * scale) }.into();
    // SAFETY: The layout and the pen live for the call, on this thread.
    unsafe { layout.Draw(None, &pen, x, y) }.is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::TextStyle;
    use pilune_core::color::WHITE;
    use pilune_core::data::Bitmap;
    use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
    use windows::Win32::Graphics::Direct2D::{D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE};
    use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
    use windows::core::Interface;

    const BACK: [f32; 3] = [8.0, 9.0, 12.0];

    fn picture(w: u32, h: u32, draw: &dyn Fn(&ID2D1RenderTarget)) -> Bitmap {
        // SAFETY: COM for this thread only.
        let wic: IWICImagingFactory = unsafe {
            _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap()
        };
        crate::painter::render_wic(&crate::painter::create_d2d_factory().unwrap(), &wic, w, h, draw).unwrap()
    }

    /// The light each third gives over the background.
    fn light(b: &Bitmap) -> Vec<f32> {
        b.px.as_chunks::<4>().0.iter().flat_map(|p| {
            let through = 1.0 - f32::from(p[3]) / 255.0;
            (0..3).map(move |i| f32::from(p[2 - i]) + BACK[i] * through - BACK[i])
        }).collect()
    }

    #[test]
    fn letters_look_as_windows_draws_them_and_as_heavy_as_in_grey() {
        let dw = crate::text::factory().unwrap();
        // SAFETY: Plain numbers in range.
        let params: IDWriteRenderingParams = unsafe {
            dw.CreateCustomRenderingParams(1.8, 1.0, 1.0, 1.0, DWRITE_PIXEL_GEOMETRY_RGB, DWRITE_RENDERING_MODE1_NATURAL, DWRITE_GRID_FIT_MODE_DEFAULT)
                .unwrap().cast().unwrap()
        };
        for scale in [1.0_f32, 1.25] {
            let make = |how: u8| light(&picture((300.0 * scale) as u32, (46.0 * scale) as u32, &|rt| {
                // SAFETY: In the middle of drawing.
                unsafe {
                    rt.SetDpi(96.0 * scale, 96.0 * scale);
                    if how == 1 {
                        rt.Clear(Some(&D2D1_COLOR_F { r: BACK[0] / 255.0, g: BACK[1] / 255.0, b: BACK[2] / 255.0, a: 1.0 }));
                        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
                        rt.SetTextRenderingParams(&params);
                    }
                }
                for (s, size, weight, at, color) in [("Thu, Dec 31", 13.0, 500, (8.0, 4.0), WHITE.alpha(0.6)), ("17:09", 13.0, 600, (88.0, 4.0), WHITE),
                    ("Configurações · Marcar como lida", 12.0, 500, (8.4, 25.0), WHITE)] {
                    let t = crate::text::shape(s, TextStyle::exact(size, weight), 280.0).unwrap();
                    if how == 2 { assert!(draw_in(rt, &t.layout, s, size, at, color, Some(false))); continue; }
                    let brush = crate::paint::solid_brush(rt, color).unwrap();
                    // SAFETY: In the middle of drawing.
                    unsafe { rt.DrawTextLayout(Vector2 { x: at.0, y: at.1 }, &t.layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE) };
                }
            }));
            let (grey, windows, ours) = (make(0), make(1), make(2));
            let sum = |v: &[f32]| v.iter().map(|v| v.abs()).sum::<f32>();
            let apart: f32 = ours.iter().zip(&windows).map(|(a, b)| (a - b).abs()).sum();
            assert!(apart < sum(&windows) * 0.05, "x{scale}: {apart} of {}", sum(&windows));
            assert!((sum(&ours) / sum(&grey) - 1.0).abs() < 0.08, "x{scale}: {} instead of {}", sum(&ours), sum(&grey));
        }
    }

    #[test]
    fn soft_letters_have_no_colour_and_follow_the_chosen_face() {
        use crate::text::{Edges, Face, measure, set_letters};
        let style = TextStyle::exact(13.0, 600);
        let width = |s| measure(s, style, f32::INFINITY).unwrap();
        let before = width("Thu, Dec 31");
        set_letters(Face::Geist, Edges::Soft);
        let b = picture(120, 24, &|rt| {
            let t = crate::text::shape("Thu, Dec 31", style, 120.0).unwrap();
            assert!(draw(rt, &t.layout, "Thu, Dec 31", 13.0, (4.0, 3.0), WHITE));
        });
        let pixels = b.px.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| p[3] > 200) && pixels.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
        // Another width, in lines as high as before. Numbers alone do not move when a digit changes.
        let geist = width("Thu, Dec 31");
        assert!((geist.0 - before.0).abs() > 0.5 && (geist.1 - before.1).abs() < 0.01, "{before:?} {geist:?}");
        assert_eq!(width("11:11").0, width("18:47").0);
        set_letters(Face::Figtree, Edges::Sharp);
        assert_eq!(width("Thu, Dec 31"), before);
    }

    /// Every choice of letters in one picture, one pixel for each pixel of the screen. Set PILUNE_OUT to a folder.
    #[test]
    #[ignore = "a picture to look at"]
    fn letters_side_by_side() {
        use crate::text::{Edges, Face, set_letters, shape};
        const CELL: (f32, f32) = (250.0, 84.0);
        let dir = std::env::var("PILUNE_OUT").unwrap();
        let b = picture(CELL.0 as u32 * 3 + 20, CELL.1 as u32 * 4 + 10, &|rt| {
            let say = |s: &str, size, weight, at: (f32, f32), color| {
                let t = shape(s, TextStyle::exact(size, weight), 400.0).unwrap();
                assert!(draw(rt, &t.layout, s, size, at, color));
                t.width
            };
            // SAFETY: In the middle of drawing.
            unsafe { rt.Clear(Some(&D2D1_COLOR_F { r: 0.07, g: 0.075, b: 0.09, a: 1.0 })) };
            let kinds = [(Face::Geist, Edges::Soft, "Geist OpenType"), (Face::Geist, Edges::Sharp, "Geist ClearType"),
                (Face::Figtree, Edges::Soft, "Figtree OpenType"), (Face::Figtree, Edges::Sharp, "Figtree ClearType")];
            for (row, (face, edges, name)) in kinds.into_iter().enumerate() {
                for (col, (shift, how)) in [(0, "500"), (100, "600"), (200, "700")].into_iter().enumerate() {
                    let (x, y) = (15.0 + CELL.0 * col as f32, 10.0 + CELL.1 * row as f32);
                    set_letters(Face::Geist, Edges::Soft);
                    say(&format!("{}. {name} {how}", row * 3 + col + 1), 12.0, 500, (x, y), WHITE.alpha(0.7));
                    set_letters(face, edges);
                    let pill = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y + 20.0, right: x + 232.0, bottom: y + 50.0 }, radiusX: 15.0, radiusY: 15.0 };
                    // SAFETY: In the middle of drawing.
                    unsafe { rt.FillRoundedRectangle(&pill, &crate::paint::solid_brush(rt, Color::rgb(0)).unwrap()) };
                    let weight = 500 + shift;
                    let mut at = x + 14.0;
                    at += say("Thu, Dec 31", 13.0, weight, (at, y + 27.0), WHITE.alpha(0.55)) + 7.0;
                    at += say("18:47", 13.0, weight, (at, y + 27.0), WHITE) + 14.0;
                    say("13%  43%", 13.0, weight, (at, y + 27.0), WHITE);
                    say("Configurações · Marcar como lida", 12.0, weight - 100, (x + 2.0, y + 55.0), WHITE.alpha(0.85));
                }
            }
            set_letters(Face::Figtree, Edges::Sharp);
        });
        crate::save_png(&b, &std::path::Path::new(&dir).join("letters.png")).unwrap();
    }

    #[test]
    fn a_colour_never_outshines_its_alpha() {
        for color in [WHITE, WHITE.alpha(0.6), Color::rgb(0x5865f2), Color::rgb(0xffc83d)] {
            for cover in [[1.0, 0.0, 0.0], [0.2, 0.9, 0.4], [1.0; 3], [0.0; 3]] {
                let [b, g, r, a] = blend(cover, color);
                assert!(b <= a && g <= a && r <= a, "{color:?} {cover:?}");
            }
        }
    }

    #[test]
    fn dark_letters_and_other_scripts_are_left_to_direct2d() {
        picture(60, 30, &|rt| {
            let t = crate::text::shape("17:09", TextStyle::exact(13.0, 600), 60.0).unwrap();
            assert!(!draw_in(rt, &t.layout, "17:09", 13.0, (0.0, 0.0), Color::rgb(0x111111), Some(false)));
            assert!(!draw_in(rt, &t.layout, "17:09", 40.0, (0.0, 0.0), WHITE, Some(false)));
        });
        assert!(plain("Thu, Dec 31 08:33 · 29° Ação ế"));
        assert!(!plain("☀ 29°") && !plain("你好") && !plain("😀"));
    }
}
