//! Light that crosses a frame while its content changes.
//!
//! A panel gets an arc that starts at the bar and leaves a glow along the edges. The resting pill gets a light at its
//! foot that rises through it once. Everything is a gradient moved by the compositor, and it is removed at the end.

use super::*;
use windows::UI::Composition::CompositionRadialGradientBrush;

/// Where, which colour and how strong.
type Stop = (f32, u32, f32);

const PINK: u32 = 0xf26ca7;
const ORANGE: u32 = 0xf7a15c;
const PEARL: u32 = 0xf6f0fb;
const VIOLET: u32 = 0x8f83ee;
const BLUE: u32 = 0x3f9be0;
const GOLD: u32 = 0xe9b949;
const MAGENTA: u32 = 0xc04be0;
const EMBER: u32 = 0xe0623c;

/// Soft enough to see it many times a day. A panel is a lot larger than the pill, so the same light looks stronger on it.
const PANEL_STRENGTH: f32 = 0.2;
const PILL_STRENGTH: f32 = 0.4;

const ARC_MS: f32 = 520.0;
const PANEL_MS: f32 = 1090.0;
const RISE_MS: f32 = 520.0;
const PILL_MS: f32 = 1500.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Over {
    /// With or without the glow the arc leaves along the edges.
    Panel { glow: bool },
    Pill,
}

impl Over {
    /// What a change of height calls for. Turning a page and closing stay dark.
    pub fn change(from: f32, to: f32, glow: bool) -> Option<Self> {
        let tall = |h: f32| h >= sweep::MIN_H;
        match (tall(from), tall(to)) {
            (false, true) => Some(Self::Panel { glow }),
            (false, false) => Some(Self::Pill),
            _ => None,
        }
    }
}

pub(super) struct Light {
    layer: ContainerVisual,
    until: Instant,
}

/// Rings and spots are ellipses; `stops` run from the middle to the rim.
fn radial(comp: &Compositor, stops: &[Stop], strength: f32) -> windows::core::Result<CompositionRadialGradientBrush> {
    let brush = comp.CreateRadialGradientBrush()?;
    for &(at, rgb, alpha) in stops {
        brush.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(at, to_ui_color(Color::rgb(rgb).alpha(alpha * strength)))?)?;
    }
    Ok(brush)
}

struct Stage<'a> {
    comp: &'a Compositor,
    layer: &'a ContainerVisual,
    strength: f32,
}

impl Stage<'_> {
    fn ellipse(&self, at: (f32, f32), radii: (f32, f32), stops: &[Stop]) -> windows::core::Result<SpriteVisual> {
        let spot = self.comp.CreateSpriteVisual()?;
        spot.SetSize(Vector2 { x: radii.0 * 2.0, y: radii.1 * 2.0 })?;
        spot.SetAnchorPoint(Vector2 { x: 0.5, y: 0.5 })?;
        spot.SetOffset(Vector3 { x: at.0, y: at.1, z: 0.0 })?;
        spot.SetBrush(&radial(self.comp, stops, self.strength)?)?;
        spot.SetOpacity(0.0)?;
        self.layer.Children()?.InsertAtTop(&spot)?;
        Ok(spot)
    }

    fn opacity(&self, visual: &impl windows::core::Interface, ms: f32, keys: &[(f32, f32)]) -> windows::core::Result<()> {
        visual.cast::<Visual>()?.StartAnimation(h!("Opacity"), &sweep::scalar(self.comp, ms, keys)?)
    }

    /// Fast away from its start, then easing into the far side.
    fn grow(&self, visual: &SpriteVisual, from: (f32, f32), ms: f32) -> windows::core::Result<()> {
        let anim = self.comp.CreateVector3KeyFrameAnimation()?;
        anim.SetDuration(windows::Foundation::TimeSpan { duration: (ms * 10_000.0) as i64 })?;
        let ease = self.comp.CreateCubicBezierEasingFunction(Vector2 { x: 0.25, y: 0.5 }, Vector2 { x: 0.45, y: 1.0 })?;
        anim.InsertKeyFrame(0.0, Vector3 { x: from.0, y: from.1, z: 1.0 })?;
        anim.InsertKeyFrameWithEasingFunction(1.0, Vector3 { x: 1.0, y: 1.0, z: 1.0 }, &ease)?;
        visual.StartAnimation(h!("Scale"), &anim)
    }
}

impl Light {
    /// `size` is the content in pixels, centred in `outer` while the frame still grows. `up` is a bar at the bottom.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        comp: &Compositor,
        shell: &ContainerVisual,
        outer: &ContainerVisual,
        edge: &CompositionRoundedRectangleGeometry,
        size: (f32, f32),
        scale: f32,
        up: bool,
        over: Over,
    ) -> Option<Self> {
        let layer = comp.CreateContainerVisual().ok()?;
        let built = match over {
            Over::Panel { glow } => panel(comp, &layer, outer, glow.then_some(edge), size, scale, up),
            Over::Pill => pill(comp, &layer, outer, size),
        };
        let ms = built.ok()?;
        shell.Children().ok()?.InsertAtTop(&layer).ok()?;
        Some(Self { layer, until: Instant::now() + Duration::from_millis(ms as u64 + 20) })
    }

    pub fn until(&self) -> Instant {
        self.until
    }

    pub fn close(self, shell: &ContainerVisual) {
        if let Ok(kids) = shell.Children() {
            let _ = kids.Remove(&self.layer);
        }
        if let Ok(kids) = self.layer.Children() {
            let _ = kids.RemoveAll();
        }
        let _ = self.layer.Close();
    }
}

/// A child of `layer` as big as the content and held over it.
fn held(comp: &Compositor, layer: &ContainerVisual, outer: &ContainerVisual, (w, h): (f32, f32), low: bool) -> windows::core::Result<ContainerVisual> {
    let held = comp.CreateContainerVisual()?;
    held.SetSize(Vector2 { x: w, y: h })?;
    let y = if low { "outer.Size.Y - h" } else { "0.0" };
    let expr = comp.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3((outer.Size.X - w) * 0.5, {y}, 0.0)")))?;
    expr.SetReferenceParameter(h!("outer"), outer)?;
    expr.SetScalarParameter(h!("w"), w)?;
    expr.SetScalarParameter(h!("h"), h)?;
    held.StartAnimation(h!("Offset"), &expr)?;
    layer.Children()?.InsertAtTop(&held)?;
    Ok(held)
}

fn panel(
    comp: &Compositor,
    layer: &ContainerVisual,
    outer: &ContainerVisual,
    edge: Option<&CompositionRoundedRectangleGeometry>,
    (w, h): (f32, f32),
    scale: f32,
    up: bool,
) -> windows::core::Result<f32> {
    let held = held(comp, layer, outer, (w, h), up)?;
    let stage = Stage { comp, layer: &held, strength: PANEL_STRENGTH };
    let foot = if up { h } else { 0.0 };
    // Past the far corners, so the arc leaves the panel and does not stop in it.
    let reach = (w * 0.5).hypot(h) * 1.3;
    // Two coloured rings a little apart split into warm on the left and cold on the right, with a pale one between.
    let side = w * 0.07;
    let arcs: [(f32, f32, &[Stop]); 3] = [
        (-side, 1.0, &[(0.5, VIOLET, 0.0), (0.72, VIOLET, 0.34), (0.84, PINK, 0.62), (0.92, ORANGE, 0.42), (1.0, ORANGE, 0.0)]),
        (side, 1.0, &[(0.5, BLUE, 0.0), (0.74, BLUE, 0.44), (0.86, VIOLET, 0.42), (0.93, BLUE, 0.34), (1.0, BLUE, 0.0)]),
        (0.0, 0.94, &[(0.74, PEARL, 0.0), (0.86, PEARL, 0.6), (0.92, PEARL, 0.34), (1.0, PEARL, 0.0)]),
    ];
    for (dx, part, stops) in arcs {
        let arc = stage.ellipse((w * 0.5 + dx, foot), (reach * part, reach * part), stops)?;
        stage.grow(&arc, (0.08, 0.05), ARC_MS)?;
        stage.opacity(&arc, ARC_MS, &[(0.0, 0.0), (50.0, 0.9), (ARC_MS * 0.55, 0.8), (ARC_MS, 0.0)])?;
    }
    let Some(edge) = edge else { return Ok(ARC_MS) };
    // What the light leaves behind: colour on both sides and along the rim.
    let glow = [(0.0, 0.0), (ARC_MS * 0.4, 0.0), (ARC_MS * 0.8, 1.0), (PANEL_MS, 0.0)];
    let spot = |rgb, alpha| [(0.0, rgb, alpha), (0.45, rgb, alpha * 0.4), (1.0, rgb, 0.0)];
    let far = h - foot;
    for (x, y, rgb) in [(0.0, h * 0.3, GOLD), (0.0, h * 0.75, BLUE), (w, h * 0.35, MAGENTA), (w, h * 0.8, PINK), (w * 0.5, far, VIOLET)] {
        let radii = if x == w * 0.5 { (w * 0.45, 26.0 * scale) } else { (34.0 * scale, h * 0.36) };
        stage.opacity(&stage.ellipse((x, y), radii, &spot(rgb, 0.5))?, PANEL_MS, &glow)?;
    }
    let rim = comp.CreateShapeVisual()?;
    rim.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
    let brush = comp.CreateLinearGradientBrush()?;
    brush.SetStartPoint(Vector2 { x: 0.0, y: 0.0 })?;
    brush.SetEndPoint(Vector2 { x: 1.0, y: 1.0 })?;
    for (at, rgb) in [(0.0, GOLD), (0.35, BLUE), (0.65, VIOLET), (1.0, MAGENTA)] {
        brush.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(at, to_ui_color(Color::rgb(rgb).alpha(PANEL_STRENGTH)))?)?;
    }
    let line = comp.CreateSpriteShapeWithGeometry(edge)?;
    // Half of it falls outside the frame's clip.
    line.SetStrokeThickness(3.0 * scale)?;
    line.SetStrokeBrush(&brush)?;
    rim.Shapes()?.Append(&line)?;
    rim.SetOpacity(0.0)?;
    layer.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
    layer.Children()?.InsertAtTop(&rim)?;
    stage.opacity(&rim, PANEL_MS, &glow)?;
    Ok(PANEL_MS)
}

fn pill(comp: &Compositor, layer: &ContainerVisual, outer: &ContainerVisual, (w, h): (f32, f32)) -> windows::core::Result<f32> {
    let held = held(comp, layer, outer, (w, h), true)?;
    let stage = Stage { comp, layer: &held, strength: PILL_STRENGTH };
    let mid = w * 0.5;
    // The light resting at the foot, warm on the left and cold on the right.
    let rest = [(0.0, 0.0), (120.0, 0.9), (PILL_MS * 0.5, 0.8), (PILL_MS, 0.0)];
    let half = mid.min(h * 5.0);
    for (x, rx, ry, rgb, alpha) in [
        (mid - half * 0.55, half * 0.6, h * 0.42, EMBER, 0.75),
        (mid + half * 0.55, half * 0.6, h * 0.42, BLUE, 0.75),
        (mid, half * 0.5, h * 0.24, PEARL, 1.0),
    ] {
        let spot = stage.ellipse((x, h), (rx, ry), &[(0.0, rgb, alpha), (0.5, rgb, alpha * 0.55), (1.0, rgb, 0.0)])?;
        stage.opacity(&spot, PILL_MS, &rest)?;
    }
    // One wave goes up through the text while it changes.
    for (dx, stops) in [
        (-half * 0.12, [(0.35, EMBER, 0.0), (0.66, PINK, 0.5), (0.84, ORANGE, 0.42), (1.0, ORANGE, 0.0)]),
        (half * 0.12, [(0.35, VIOLET, 0.0), (0.66, VIOLET, 0.45), (0.84, BLUE, 0.5), (1.0, BLUE, 0.0)]),
    ] {
        let arc = stage.ellipse((mid + dx, h), (w * 0.8, h * 2.3), &stops)?;
        stage.grow(&arc, (0.4, 0.05), RISE_MS)?;
        stage.opacity(&arc, RISE_MS, &[(0.0, 0.0), (60.0, 0.95), (RISE_MS * 0.55, 0.75), (RISE_MS, 0.0)])?;
    }
    Ok(PILL_MS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_marks_opening_and_a_new_pill_but_not_pages_or_closing() {
        for glow in [true, false] {
            assert_eq!(Over::change(30.0, 480.0, glow), Some(Over::Panel { glow }));
            assert_eq!(Over::change(30.0, 34.0, glow), Some(Over::Pill));
            assert_eq!(Over::change(480.0, 520.0, glow), None);
            assert_eq!(Over::change(480.0, 30.0, glow), None);
        }
    }
}
