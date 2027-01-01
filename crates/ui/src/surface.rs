//! A node that shows a `CompositionSurfaceBrush` from outside (for example the video of an animated album cover), with
//! round corners, blur by a Composition effect (GPU), a dark layer, edges that fade out, and fading in when it appears.

use std::fmt;
use std::sync::Mutex;

use pilune_core::color::{BLACK, Color};
use pilune_core::data::Pic;
use windows::Foundation::Numerics::Vector2;
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::Effects::{
    IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl,
};
use windows::UI::Composition::{
    CompositionBitmapInterpolationMode, CompositionBrush, CompositionDrawingSurface,
    CompositionEffectSourceParameter, CompositionGeometricClip, CompositionRoundedRectangleGeometry,
    CompositionStretch, CompositionSurfaceBrush, Compositor, ContainerVisual, SpriteVisual,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BORDER_MODE_HARD, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    CLSID_D2D1GaussianBlur, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE,
    D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION,
    ID2D1RenderTarget,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::System::WinRT::Graphics::Direct2D::{
    GRAPHICS_EFFECT_PROPERTY_MAPPING, GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT,
    IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl,
};
use windows::core::{AgileReference, GUID, HSTRING, Interface, PCWSTR, h, implement};

use crate::layer::to_ui_color;
use crate::layout::RectF;
use crate::paint::{Ink, draw_cover_at};
use crate::painter::WarpPainter;

/// A `CompositionSurfaceBrush` surface brought into the tree of [`crate::node::Node`] from outside.
#[derive(Clone)]
pub struct Surface {
    /// The id of this surface session. Another clip gets another `id`.
    pub id: u64,
    /// The `CompositionSurfaceBrush`, whose life is up to the outside. `None` is only for still pictures made offline.
    pub brush: Option<CompositionSurfaceBrush>,
    /// Tells a tall 3:4 cover apart from the square cover of Apple.
    pub portrait: bool,
    /// The Gaussian blur (DIP), done by Composition on the GPU. `0.0` is the sharp original.
    pub blur: f32,
    /// The opacity of the surface itself (`0.0..=1.0`). Below `1.0` on a dark background it keeps the contrast of text.
    pub art_opacity: f32,
    /// The dark background under the surface, which fades out at the edges with it, for a contrast of >= 4.5:1 also on
    /// a light background.
    pub base_tint: Option<Color>,
    /// Fades out to transparent at all four edges (for the background of the Music tile).
    pub edge_fade: bool,
    pub vertical_fade: bool,
    /// How long a new layer takes to fade in (milliseconds, for example `300`). `0` uses the default of the `LayerSet`.
    pub fade_ms: u32,
    /// An optional still picture, only used by `paint()` for pictures made offline in tests.
    pub preview: Option<Pic>,
}

impl Surface {
    /// A sharp animated cover (no blur, fades in within 300 ms).
    pub fn cover(id: u64, brush: Option<CompositionSurfaceBrush>) -> Self {
        Self {
            id,
            brush,
            portrait: false,
            blur: 0.0,
            art_opacity: 1.0,
            base_tint: None,
            edge_fade: false,
            vertical_fade: false,
            fade_ms: 300,
            preview: None,
        }
    }

    /// The colored glow behind the Music tile that spreads from the square cover: a deep blur by Composition (GPU) on a
    /// dark background that keeps the contrast >= 4.5:1 even with a pure white cover, fading to 0 at the right, top and
    /// bottom edges.
    pub fn backdrop(id: u64, brush: Option<CompositionSurfaceBrush>) -> Self {
        Self {
            id,
            brush,
            portrait: false,
            blur: 28.0,
            art_opacity: 0.27,
            base_tint: Some(BLACK.alpha(0.60)),
            edge_fade: true,
            vertical_fade: false,
            fade_ms: 300,
            preview: None,
        }
    }

    pub fn with_preview(mut self, pic: Option<Pic>) -> Self {
        self.preview = pic;
        self
    }

    pub fn with_portrait(mut self, portrait: bool) -> Self {
        self.portrait = portrait;
        self
    }
}

impl PartialEq for Surface {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.portrait == other.portrait
            && self.blur.to_bits() == other.blur.to_bits()
            && self.art_opacity.to_bits() == other.art_opacity.to_bits()
            && self.base_tint == other.base_tint
            && self.vertical_fade == other.vertical_fade
            && self.edge_fade == other.edge_fade
            && self.fade_ms == other.fade_ms
            && self.brush.is_some() == other.brush.is_some()
            && self.preview == other.preview
    }
}

impl fmt::Debug for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Surface")
            .field("id", &self.id)
            .field("portrait", &self.portrait)
            .field("has_brush", &self.brush.is_some())
            .field("blur", &self.blur)
            .field("art_opacity", &self.art_opacity)
            .field("base_tint", &self.base_tint)
            .field("edge_fade", &self.edge_fade)
            .field("fade_ms", &self.fade_ms)
            .finish()
    }
}

// ---- The Gaussian Blur effect of Composition (GPU), just for Surface ----

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct SurfaceBlurEffect {
    name: Mutex<HSTRING>,
    blur_amount: f32,
    source: AgileReference<IGraphicsEffectSource>,
}

impl IGraphicsEffectSource_Impl for SurfaceBlurEffect_Impl {}

impl IGraphicsEffect_Impl for SurfaceBlurEffect_Impl {
    fn Name(&self) -> windows::core::Result<HSTRING> {
        Ok(self.name.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn SetName(&self, name: &HSTRING) -> windows::core::Result<()> {
        *self.name.lock().unwrap_or_else(|e| e.into_inner()) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for SurfaceBlurEffect_Impl {
    fn GetEffectId(&self) -> windows::core::Result<GUID> {
        Ok(CLSID_D2D1GaussianBlur)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> windows::core::Result<()> {
        if name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // SAFETY: `name` is a UTF-16 text that ends with NUL, given by Composition.
        let prop = unsafe { name.to_string() }.unwrap_or_default();
        let idx = match prop.as_str() {
            "BlurAmount" => D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32,
            "Optimization" => D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32,
            "BorderMode" => D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32,
            _ => return Err(E_INVALIDARG.into()),
        };
        // SAFETY: `index` and `mapping` are valid by the COM contract.
        unsafe {
            *index = idx;
            *mapping = GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT;
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> windows::core::Result<u32> {
        Ok(3)
    }

    fn GetProperty(&self, index: u32) -> windows::core::Result<IPropertyValue> {
        match index {
            0 => PropertyValue::CreateSingle(self.blur_amount)?.cast(),
            1 => PropertyValue::CreateUInt32(D2D1_GAUSSIANBLUR_OPTIMIZATION_BALANCED.0 as u32)?.cast(),
            2 => PropertyValue::CreateUInt32(D2D1_BORDER_MODE_HARD.0 as u32)?.cast(),
            _ => Err(E_INVALIDARG.into()),
        }
    }

    fn GetSource(&self, index: u32) -> windows::core::Result<IGraphicsEffectSource> {
        if index == 0 {
            self.source.resolve()
        } else {
            Err(E_INVALIDARG.into())
        }
    }

    fn GetSourceCount(&self) -> windows::core::Result<u32> {
        Ok(1)
    }
}

/// The mask of an elliptic glow in the coordinates `(u, v) ∈ [0, 1] × [0, 1]`. It is the strongest around the middle of
/// the square cover `(0.12, 0.48)`, reaches the left edge of the panel and fades smoothly to exactly `0.0` at the
/// right, top and bottom edges (the 1st and 2nd derivatives are 0 there, so no edge is ever seen).
fn edge_mask_alpha(u: f32, v: f32, vertical:bool) -> f32 {
    if vertical {return (v.min(1.-v)*5.).clamp(0.,1.);}
    const CX: f32 = 0.12;
    const CY: f32 = 0.48;
    let dx = if u < CX {
        (CX - u) / 0.42
    } else {
        (u - CX) / (1.0 - CX)
    };
    let dy = if v < CY {
        (CY - v) / CY
    } else {
        (v - CY) / (1.0 - CY)
    };
    let r2 = dx * dx + dy * dy;
    if r2 >= 1.0 {
        return 0.0;
    }
    (1.0 - r2).powf(2.5)
}

/// A white picture whose opacity is `alpha` at each pixel, to use as a mask.
pub(crate) fn alpha_surface(painter: &WarpPainter, w: u32, h: u32, alpha: &dyn Fn(u32, u32) -> f32) -> windows::core::Result<CompositionDrawingSurface> {
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            // Premultiplied white. A mask reads the alpha channel only.
            px.extend([(alpha(x, y) * 255.0).round().clamp(0.0, 255.0) as u8; 4]);
        }
    }
    let (surface, _, _) = painter.paint_surface(w as f32, h as f32, 0, 1.0, &|rt| {
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        // SAFETY: `px` holds exactly `w * h * 4` bytes while the bitmap is made and drawn.
        unsafe {
            if let Ok(bmp) = rt.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(px.as_ptr().cast()), w * 4, &props) {
                let dst = D2D_RECT_F { left: 0.0, top: 0.0, right: w as f32, bottom: h as f32 };
                rt.DrawBitmap(&bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    })?;
    Ok(surface)
}

fn create_edge_mask_surface(
    vertical:bool,
    comp: &Compositor,
    painter: &WarpPainter,
) -> windows::core::Result<(CompositionDrawingSurface, CompositionSurfaceBrush)> {
    const W: u32 = 160;
    const H: u32 = 64;
    let surface = alpha_surface(painter, W, H, &|x, y| {
        edge_mask_alpha((x as f32 + 0.5) / W as f32, (y as f32 + 0.5) / H as f32, vertical)
    })?;
    let brush = comp.CreateSurfaceBrushWithSurface(&surface)?;
    brush.SetStretch(CompositionStretch::Fill)?;
    brush.SetBitmapInterpolationMode(CompositionBitmapInterpolationMode::Linear)?;
    Ok((surface, brush))
}

/// The tree of Composition visuals that wraps a [`Surface`] from outside in the `LayerSet`. It never calls `.Close()`
/// on the original `Surface::brush`, because the outside owns and shares it.
pub(crate) struct ExternalVisual {
    root: ContainerVisual,
    base_sprite: Option<SpriteVisual>,
    art_sprite: Option<SpriteVisual>,
    clip_geom: Option<CompositionRoundedRectangleGeometry>,
    clip: Option<CompositionGeometricClip>,
    owned_brushes: Vec<CompositionBrush>,
    mask_surface: Option<CompositionDrawingSurface>,
}

impl ExternalVisual {
    pub(crate) fn create(
        comp: &Compositor,
        painter: &WarpPainter,
        host: &ContainerVisual,
        surf: &Surface,
        size_px: (f32, f32),
        radius_dip: f32,
        scale: f32,
    ) -> windows::core::Result<Self> {
        let (pw, ph) = size_px;
        let root = comp.CreateContainerVisual()?;
        root.SetSize(Vector2 { x: pw, y: ph })?;

        let (clip_geom, clip) = if radius_dip > 0.0 {
            let rad = (radius_dip * scale).min(pw * 0.5).min(ph * 0.5).max(0.0);
            let geom = comp.CreateRoundedRectangleGeometry()?;
            geom.SetSize(Vector2 { x: pw, y: ph })?;
            geom.SetCornerRadius(Vector2 { x: rad, y: rad })?;
            let cl = comp.CreateGeometricClipWithGeometry(&geom)?;
            root.SetClip(&cl)?;
            (Some(geom), Some(cl))
        } else {
            (None, None)
        };

        let mut owned_brushes: Vec<CompositionBrush> = Vec::new();
        let (mask_surface, mask_brush) = if surf.edge_fade {
            let (ms, mb) = create_edge_mask_surface(surf.vertical_fade, comp, painter)?;
            owned_brushes.push(mb.cast()?);
            (Some(ms), Some(mb))
        } else {
            (None, None)
        };

        // 1. The dark background under the surface (with the same mask), so text always has a contrast of >= 4.5:1.
        let base_sprite = if let Some(tint) = surf.base_tint
            && tint.a > 0.0
        {
            let color_brush = comp.CreateColorBrushWithColor(to_ui_color(tint))?;
            let color_base: CompositionBrush = color_brush.cast()?;
            owned_brushes.push(color_base.clone());
            let final_brush: CompositionBrush = if let Some(mb) = &mask_brush {
                let masked = comp.CreateMaskBrush()?;
                masked.SetSource(&color_base)?;
                masked.SetMask(mb)?;
                let b: CompositionBrush = masked.cast()?;
                owned_brushes.push(b.clone());
                b
            } else {
                color_base
            };
            let sp = comp.CreateSpriteVisual()?;
            sp.SetSize(Vector2 { x: pw, y: ph })?;
            sp.SetBrush(&final_brush)?;
            root.Children()?.InsertAtTop(&sp)?;
            Some(sp)
        } else {
            None
        };

        // 2. The surface from outside (as it is, or with a Gaussian Blur on the GPU).
        let art_sprite = if let Some(ext_brush) = &surf.brush {
            let source_brush: CompositionBrush = if surf.blur > 0.01 {
                let src_param = CompositionEffectSourceParameter::Create(h!("source"))?;
                let src_iface: IGraphicsEffectSource = src_param.cast()?;
                let eff: IGraphicsEffect = SurfaceBlurEffect {
                    name: Mutex::new(HSTRING::from("PiluneSurfaceBlur")),
                    blur_amount: (surf.blur * scale).clamp(0.5, 64.0),
                    source: AgileReference::new(&src_iface)?,
                }
                .into();
                let factory = comp.CreateEffectFactory(&eff)?;
                let eff_brush = factory.CreateBrush()?;
                eff_brush.SetSourceParameter(h!("source"), ext_brush)?;
                let b: CompositionBrush = eff_brush.cast()?;
                owned_brushes.push(b.clone());
                b
            } else {
                ext_brush.cast()?
            };

            let final_brush: CompositionBrush = if let Some(mb) = &mask_brush {
                let masked = comp.CreateMaskBrush()?;
                masked.SetSource(&source_brush)?;
                masked.SetMask(mb)?;
                let b: CompositionBrush = masked.cast()?;
                owned_brushes.push(b.clone());
                b
            } else {
                source_brush
            };

            let sp = comp.CreateSpriteVisual()?;
            sp.SetSize(Vector2 { x: pw, y: ph })?;
            sp.SetOpacity(surf.art_opacity.clamp(0.0, 1.0))?;
            sp.SetBrush(&final_brush)?;
            root.Children()?.InsertAtTop(&sp)?;
            Some(sp)
        } else {
            None
        };

        host.Children()?.InsertAtTop(&root)?;
        Ok(Self {
            root,
            base_sprite,
            art_sprite,
            clip_geom,
            clip,
            owned_brushes,
            mask_surface,
        })
    }

    pub(crate) fn close(mut self, parent: &ContainerVisual) {
        if let Some(sp) = self.art_sprite.take() {
            let _ = sp.SetBrush(None::<&CompositionBrush>);
            let _ = sp.Close();
        }
        if let Some(sp) = self.base_sprite.take() {
            let _ = sp.SetBrush(None::<&CompositionBrush>);
            let _ = sp.Close();
        }
        if let Ok(kids) = self.root.Children() {
            let _ = kids.RemoveAll();
        }
        let _ = self.root.SetClip(None::<&windows::UI::Composition::CompositionClip>);
        if let Some(cl) = self.clip.take() {
            let _ = cl.Close();
        }
        if let Some(g) = self.clip_geom.take() {
            let _ = g.Close();
        }
        if let Ok(kids) = parent.Children() {
            let _ = kids.Remove(&self.root);
        }
        let _ = self.root.Close();
        for b in self.owned_brushes.drain(..).rev() {
            let _ = b.Close();
        }
        if let Some(ms) = self.mask_surface.take() {
            let _ = ms.Close();
        }
    }
}

// ---- Imitating it offline for `paint()` (only for tests and sample pictures) ----

/// The album cover as the background of the whole panel: just soft enough to hide enlarged pixels, while the picture
/// can still be recognized.
pub fn album_backdrop(src: &Pic) -> Pic {
    let mut small = src.0.shrunk(240);
    if let Some(b) = std::sync::Arc::get_mut(&mut small.0)
        && b.px.len() == b.w as usize * b.h as usize * 4
    {
        for _ in 0..2 {
            box_blur_rgba(&mut b.px, b.w as usize, b.h as usize, 2);
        }
    }
    small
}

fn box_blur_rgba(buf: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![0u8; buf.len()];
    let win = (radius * 2 + 1) as u32;
    for y in 0..h {
        let row = y * w * 4;
        let mut sum = [0u32; 4];
        for k in -(radius as isize)..=(radius as isize) {
            let x = k.clamp(0, (w - 1) as isize) as usize;
            for c in 0..4 {
                sum[c] += u32::from(buf[row + x * 4 + c]);
            }
        }
        for x in 0..w {
            for c in 0..4 {
                tmp[row + x * 4 + c] = (sum[c] / win) as u8;
            }
            let add = (x + radius + 1).min(w - 1);
            let sub = x.saturating_sub(radius);
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(buf[row + add * 4 + c]) - u32::from(buf[row + sub * 4 + c]);
            }
        }
    }
    for x in 0..w {
        let mut sum = [0u32; 4];
        for k in -(radius as isize)..=(radius as isize) {
            let y = k.clamp(0, (h - 1) as isize) as usize;
            let i = (y * w + x) * 4;
            for c in 0..4 {
                sum[c] += u32::from(tmp[i + c]);
            }
        }
        for y in 0..h {
            let i = (y * w + x) * 4;
            for c in 0..4 {
                buf[i + c] = (sum[c] / win) as u8;
            }
            let add = (y + radius + 1).min(h - 1);
            let sub = y.saturating_sub(radius);
            let ia = (add * w + x) * 4;
            let is = (sub * w + x) * 4;
            for c in 0..4 {
                sum[c] = sum[c] + u32::from(tmp[ia + c]) - u32::from(tmp[is + c]);
            }
        }
    }
}

/// Draw [`Surface::preview`] on an `ID2D1RenderTarget` for a still picture made offline (`paint()`).
pub(crate) fn paint_preview(
    _ink: &Ink,
    rt: &ID2D1RenderTarget,
    surf: &Surface,
    rect: RectF,
    scale: f32,
) {
    let Some(pic) = &surf.preview else {
        return;
    };
    if rect.w <= 0.0 || rect.h <= 0.0 || pic.0.w == 0 || pic.0.h == 0 {
        return;
    }
    if surf.blur <= 0.01 && !surf.edge_fade && surf.base_tint.is_none() && surf.art_opacity >= 0.999 {
        draw_cover_at(rt, pic, rect, scale, true);
        return;
    }

    // Make the background bitmap, small, blurred and with the same edge mask as with Composition.
    let w = (rect.w * scale).round().clamp(1.0, 512.0) as usize;
    let h = (rect.h * scale).round().clamp(1.0, 256.0) as usize;
    let sw = pic.0.w as f32;
    let sh = pic.0.h as f32;
    let fit = (w as f32 / sw).max(h as f32 / sh);
    let src_w = w as f32 / fit;
    let src_h = h as f32 / fit;
    let ox = (sw - src_w) * 0.5;
    let oy = (sh - src_h) * 0.5;

    let mut out = vec![0u8; w * h * 4];
    for y in 0..h {
        let sy = ((oy + (y as f32 + 0.5) * src_h / h as f32) as usize).min(pic.0.h as usize - 1);
        for x in 0..w {
            let sx = ((ox + (x as f32 + 0.5) * src_w / w as f32) as usize).min(pic.0.w as usize - 1);
            let si = (sy * pic.0.w as usize + sx) * 4;
            let di = (y * w + x) * 4;
            out[di..di + 4].copy_from_slice(&pic.0.px[si..si + 4]);
        }
    }

    let blur_r = ((surf.blur * scale * 0.65).round() as usize).min(24);
    for _ in 0..3 {
        box_blur_rgba(&mut out, w, h, blur_r);
    }

    let art_a = surf.art_opacity.clamp(0.0, 1.0);
    let tint = surf.base_tint;
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let m = if surf.edge_fade { edge_mask_alpha(u, v, surf.vertical_fade) } else { 1.0 };
            let i = (y * w + x) * 4;
            let (sb, sg, sr) = (f32::from(out[i]), f32::from(out[i + 1]), f32::from(out[i + 2]));

            // Layer 1: `base_tint` * `m` (premultiplied alpha).
            let (mut pb, mut pg, mut pr, mut pa) = if let Some(t) = tint {
                let ta = t.a.clamp(0.0, 1.0) * m;
                (f32::from(t.b) * ta, f32::from(t.g) * ta, f32::from(t.r) * ta, ta)
            } else {
                (0.0, 0.0, 0.0, 0.0)
            };
            // Layer 2: the blurred picture * `art_opacity` * `m` on top (Porter-Duff SrcOver).
            let aa = art_a * m;
            pb = sb * aa + pb * (1.0 - aa);
            pg = sg * aa + pg * (1.0 - aa);
            pr = sr * aa + pr * (1.0 - aa);
            pa = aa + pa * (1.0 - aa);

            out[i] = pb.round().clamp(0.0, 255.0) as u8;
            out[i + 1] = pg.round().clamp(0.0, 255.0) as u8;
            out[i + 2] = pr.round().clamp(0.0, 255.0) as u8;
            out[i + 3] = (pa * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    // SAFETY: `out` has exactly `w * h * 4` bytes during CreateBitmap and DrawBitmap.
    unsafe {
        if let Ok(bmp) = rt.CreateBitmap(
            D2D_SIZE_U { width: w as u32, height: h as u32 },
            Some(out.as_ptr().cast()),
            (w * 4) as u32,
            &props,
        ) {
            let dst = D2D_RECT_F {
                left: rect.x,
                top: rect.y,
                right: rect.x + rect.w,
                bottom: rect.y + rect.h,
            };
            rt.DrawBitmap(&bmp, Some(&dst), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
        }
    }
}

/// Work out the WCAG 2.1 contrast between text in the color `fg` (mixed onto `bg_rgb` by its alpha) and the background
/// `bg_rgb`.
pub fn wcag_contrast(fg: Color, bg_rgb: (u8, u8, u8)) -> f32 {
    let blend = |f: u8, b: u8, a: f32| (f32::from(f) * a + f32::from(b) * (1.0 - a)) / 255.0;
    let lin = |c: f32| {
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let lum = |r: f32, g: f32, b: f32| 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
    let a = fg.a.clamp(0.0, 1.0);
    let l1 = lum(blend(fg.r, bg_rgb.0, a), blend(fg.g, bg_rgb.1, a), blend(fg.b, bg_rgb.2, a));
    let l2 = lum(f32::from(bg_rgb.0) / 255.0, f32::from(bg_rgb.1) / 255.0, f32::from(bg_rgb.2) / 255.0);
    let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilune_core::color::{MUTED, WHITE};
    use pilune_core::data::Bitmap;
    use std::collections::HashMap;
    use std::sync::Arc;

    use crate::layer::LayerSet;
    use crate::layout::layout;
    use crate::node::{Key, Kind, Motion, Node, stack, surface};
    use crate::paint::{Ink, paint};
    use crate::win::Ui;

    fn solid_pic(r: u8, g: u8, b: u8) -> Pic {
        let mut px = vec![0u8; 32 * 32 * 4];
        for c in px.as_chunks_mut::<4>().0 {
            c[0] = b;
            c[1] = g;
            c[2] = r;
            c[3] = 255;
        }
        Pic(Arc::new(Bitmap { w: 32, h: 32, px }))
    }

    #[test]
    fn tall_cover_centers_the_middle_band() {
        let ink = Ink::new().unwrap();
        let mut px = [0, 0, 0, 255].repeat(32 * 96);
        px[32 * 32 * 4..64 * 32 * 4].fill(255);
        let pic = Pic(Arc::new(Bitmap { w: 32, h: 96, px }));
        let preview = Surface::cover(1, None).with_preview(Some(pic.clone()));
        let still = Node::<()>::new(Kind::Pic(album_backdrop(&pic)))
            .w(crate::node::Len::Fill(1.)).h(crate::node::Len::Fill(1.));
        for n in [surface(preview, 32., 32.), still] {
            let laid = layout(&ink, &n, 32., 32.);
            let bmp = paint(&ink, &n, &laid, 1.);
            assert!(bmp.px[(16 * 32 + 16) * 4] > 240);
        }
    }

    #[test]
    fn backdrop_keeps_contrast_above_4_5_even_on_pure_white_and_pure_black_cover() {
        let ink = Ink::new().unwrap();
        for (name, pic) in [
            ("solid_white", solid_pic(255, 255, 255)),
            ("solid_black", solid_pic(0, 0, 0)),
        ] {
            let bg_node: Node<()> = stack([
                Node::new(Kind::Space).size(438.0, 135.0).bg(Color::rgb(0x161820)),
                surface(Surface::backdrop(1, None).with_preview(Some(pic)), 438.0, 135.0),
            ])
            .size(438.0, 135.0);
            let laid = layout(&ink, &bg_node, 438.0, 135.0);
            let bmp = paint(&ink, &bg_node, &laid, 1.0);
            let mut min_white = f32::INFINITY;
            let mut min_muted = f32::INFINITY;
            for p in bmp.px.as_chunks::<4>().0 {
                let rgb = (p[2], p[1], p[0]);
                min_white = min_white.min(wcag_contrast(WHITE, rgb));
                min_muted = min_muted.min(wcag_contrast(MUTED, rgb));
            }
            assert!(min_white >= 4.5, "{name}: tương phản WHITE quá thấp: {min_white:.2}");
            assert!(min_muted >= 4.5, "{name}: tương phản MUTED quá thấp: {min_muted:.2}");
        }
    }

    #[test]
    fn layer_set_mounts_external_surface_with_blur_mask_and_preserves_caller_brush() {
        let ui = Ui::new().unwrap();
        let comp = ui.compositor();
        let (ds, _, _) = ui.painter().paint_surface(64.0, 64.0, 0, 1.0, &|_| {}).unwrap();
        let shared_brush = comp.CreateSurfaceBrushWithSurface(&ds).unwrap();

        let tree: Node<()> = stack([
            surface(Surface::backdrop(42, Some(shared_brush.clone())), 402.0, 71.0)
                .radius(17.0)
                .key(Key::of("art-bg"), Motion::Slide),
            surface(Surface::cover(42, Some(shared_brush.clone())), 65.0, 65.0)
                .radius(14.0)
                .key(Key::of("art-cover"), Motion::Slide),
        ])
        .size(402.0, 71.0);

        let laid = layout(ui.ink(), &tree, 402.0, 71.0);
        let scrolls = HashMap::new();
        let mut set = LayerSet::new(
            comp,
            ui.painter(),
            ui.ink(),
            Key::of("root"),
            &tree,
            &laid,
            1.0,
            &scrolls,
        )
        .unwrap();
        assert!(set.has_layer(Key::of("art-bg")));
        assert!(set.has_layer(Key::of("art-cover")));

        // Drop the background layer but keep `shared_brush` alive, so the square cover can go on using it.
        let only_cover: Node<()> = stack([surface(Surface::cover(42, Some(shared_brush.clone())), 65.0, 65.0)
            .radius(14.0)
            .key(Key::of("art-cover"), Motion::Slide)])
        .size(402.0, 71.0);
        let laid2 = layout(ui.ink(), &only_cover, 402.0, 71.0);
        set.sync(comp, ui.painter(), ui.ink(), &only_cover, &laid2, 1.0, &scrolls, true, false)
            .unwrap();
        assert!(!set.has_layer(Key::of("art-bg")));
        assert!(set.has_layer(Key::of("art-cover")));
        assert!(shared_brush.Stretch().is_ok(), "đóng ExternalVisual không được đóng brush gốc");

        let root_parent = comp.CreateContainerVisual().unwrap();
        set.close(&root_parent);
        assert!(shared_brush.Stretch().is_ok(), "đóng LayerSet cũng không được đóng brush gốc");
        let _ = shared_brush.Close();
        let _ = ds.Close();
    }
}
