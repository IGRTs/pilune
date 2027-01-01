//! A line of text wider than its place slides through it once, at the pace it is sung.
//!
//! The whole line is painted once. Two sharp halves and two blurred strips at each end, one softer than the other,
//! show a part of it through masks. Towards an end the text grows dark and out of focus a little at a time. The compositor moves the text; the masks follow so that the first letters are clear
//! while the line rests at its start, and the last ones when it arrives.

use super::*;
use crate::node::Glide;
use crate::win::blur_factory;
use windows::UI::Composition::{CompositionBrush, CompositionEffectBrush};

/// How far the ends reach into the place, and at most which share of it. Short, so the words stay easy to read.
const FADE: f32 = 28.0;
const FADE_SHARE: f32 = 0.3;
/// The blur halfway to an end, and at the very end.
const BLUR: [f32; 2] = [0.9, 2.4];
/// Clear room next to the fade, so the blur has text to draw from.
const REACH: f32 = 14.0;
/// Clocks this far apart show the same place to the eye.
const DRIFT_MS: u64 = 220;
/// How long the fade takes to come in at one end, and to leave at the other.
const FADE_MS: f32 = 260.0;
/// Points of the path. Between them it is straight.
const STEPS: usize = 64;
/// Share of the way it takes to get up to speed, and to slow down.
const RAMP: f32 = 0.14;

/// The width of the whole line when it does not fit its place.
pub(super) fn full_width<A>(n: &Node<A>, l: &Laid) -> Option<f32> {
    let (Some(_), Kind::Text(s, style)) = (&n.glide, &n.kind) else { return None };
    let w = crate::text::shape(s, *style, f32::INFINITY).ok()?.width.ceil() + n.pad[0] + n.pad[2];
    (w > l.rect.w).then_some(w)
}

pub(super) fn view_px(w: f32, scale: f32) -> i32 {
    (w * scale).ceil().max(1.0) as i32
}

/// When a line that lasts `length` ms sets off, and when it arrives. It waits a little at both ends.
fn trip(length: f32) -> (f32, f32) {
    let length = length.max(1.0);
    ((length * 0.16).min(900.0), length - (length * 0.2).min(1_200.0))
}

/// How much of the fade is there at `at`: at the near end just before the line sets off, so no letter meets a hard
/// edge, and at the far end until it has arrived.
fn fades(at: f32, length: f32) -> (f32, f32) {
    let (from, to) = trip(length);
    let turn = from.min(FADE_MS);
    (smooth(from - turn, from + turn * 0.2, at), 1.0 - smooth(to - turn * 0.2, to + turn, at))
}

/// How much of the way is behind at `at`.
fn way(at: f32, length: f32) -> f32 {
    let (from, to) = trip(length);
    let t = ((at - from) / (to - from)).clamp(0.0, 1.0);
    let full = 1.0 - RAMP;
    if t < RAMP {
        t * t / (2.0 * RAMP * full)
    } else if t <= full {
        (t - RAMP * 0.5) / full
    } else {
        1.0 - (1.0 - t) * (1.0 - t) / (2.0 * RAMP * full)
    }
}

/// What moves a brush.
#[derive(Clone, Copy)]
enum Track {
    /// The text, in a piece that starts this far into the place.
    Text(f32),
    /// The mask of the near end comes in from the left.
    Near,
    /// The mask of the far end leaves to the right; its piece is this much wider than the mask.
    Far(f32),
}

impl Track {
    /// `gone` is how far the text has come; `near` and `far` how much of each fade is there.
    fn at(self, gone: f32, (near, far): (f32, f32), fade: f32) -> f32 {
        match self {
            Track::Text(from) => -gone - from - LAYER_PAD_PX as f32,
            Track::Near => -fade * (1.0 - near),
            Track::Far(from) => from - fade * far,
        }
    }
}

pub(super) struct LiveGlide {
    view: i32,
    travel: f32,
    fade: f32,
    moving: Vec<(CompositionSurfaceBrush, Track)>,
    pieces: Vec<SpriteVisual>,
    brushes: Vec<CompositionBrush>,
    masks: Vec<CompositionDrawingSurface>,
    clock: Option<(Glide, Instant)>,
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How much light is left; `x` runs from the very end (0) to where the text is clear (1).
fn light(x: f32) -> f32 {
    smooth(0.0, 1.0, x)
}
/// Opacity of the sharp text and of the two blurred ones. Together they give the light.
fn sharp(x: f32) -> f32 {
    light(x) * smooth(0.5, 1.0, x)
}
fn soft(x: f32) -> f32 {
    light(x) * (1.0 - smooth(0.5, 1.0, x)) * smooth(0.1, 0.55, x)
}
fn softest(x: f32) -> f32 {
    light(x) * (1.0 - smooth(0.1, 0.55, x))
}

/// The surface seen at its own size, from its top left corner.
fn plain(comp: &Compositor, surface: &CompositionDrawingSurface) -> windows::core::Result<CompositionSurfaceBrush> {
    let brush = comp.CreateSurfaceBrushWithSurface(surface)?;
    brush.SetStretch(CompositionStretch::None)?;
    brush.SetHorizontalAlignmentRatio(0.0)?;
    brush.SetVerticalAlignmentRatio(0.0)?;
    Ok(brush)
}

impl LiveGlide {
    /// Shows `text` through a place `w` wide. Its own visual stays, without its brush, and carries the pieces, so
    /// the line still rolls in and out as a whole.
    pub(super) fn new(
        comp: &Compositor,
        painter: &WarpPainter,
        text: &OwnedSurface,
        w: f32,
        scale: f32,
    ) -> windows::core::Result<Self> {
        let view = view_px(w, scale);
        let (v, h) = (view as f32, text.phys_h as f32);
        let half = (v * 0.5).floor();
        let fade = (FADE * scale).min(v * FADE_SHARE).round().max(1.0);
        let strip = (fade + REACH * scale).ceil().min(v);
        let mut this = Self {
            view,
            travel: (text.phys_w - LAYER_PAD_PX * 2 - view).max(0) as f32,
            fade,
            moving: vec![],
            pieces: vec![],
            brushes: vec![],
            masks: vec![],
            clock: None,
        };
        text.visual.SetBrush(None::<&CompositionBrush>)?;
        text.visual.SetSize(Vector2 { x: v + 2.0 * LAYER_PAD_PX as f32, y: h })?;
        let blurs = [blur_factory(comp, BLUR[0] * scale)?, blur_factory(comp, BLUR[1] * scale)?];

        // Mask, where the piece starts, its width, and which blur it has.
        let near = |x: f32| (x + 0.5) / fade;
        let far_w = v - half;
        let masks: [(f32, &dyn Fn(f32) -> f32); 6] = [
            (half + fade, &|x| sharp(near(x))),
            (far_w + fade, &|x| sharp(near(far_w + fade - 1.0 - x))),
            (fade, &|x| soft(near(x))),
            (fade, &|x| soft(near(fade - 1.0 - x))),
            (fade, &|x| softest(near(x))),
            (fade, &|x| softest(near(fade - 1.0 - x))),
        ];
        let places = [
            (0.0, half, Track::Near, None),
            (half, far_w, Track::Far(0.0), None),
            (0.0, strip, Track::Near, Some(&blurs[0])),
            (v - strip, strip, Track::Far(strip), Some(&blurs[0])),
            (0.0, strip, Track::Near, Some(&blurs[1])),
            (v - strip, strip, Track::Far(strip), Some(&blurs[1])),
        ];
        for ((mask_w, alpha), (x, w, track, blur)) in masks.into_iter().zip(places) {
            let mask = crate::surface::alpha_surface(painter, mask_w as u32, h as u32, &|x, _| alpha(x as f32))?;
            let mask_brush = plain(comp, &mask)?;
            this.masks.push(mask);
            let line = plain(comp, &text.surface)?;
            let source: CompositionBrush = if let Some(blur) = blur {
                let effect: CompositionEffectBrush = blur.CreateBrush()?;
                effect.SetSourceParameter(h!("source"), &line)?;
                effect.cast()?
            } else {
                line.cast()?
            };
            let masked = comp.CreateMaskBrush()?;
            masked.SetSource(&source)?;
            masked.SetMask(&mask_brush)?;
            let piece = comp.CreateSpriteVisual()?;
            piece.SetSize(Vector2 { x: w, y: h })?;
            piece.SetOffset(Vector3 { x: x + LAYER_PAD_PX as f32, y: 0.0, z: 0.0 })?;
            piece.SetBrush(&masked)?;
            text.visual.Children()?.InsertAtTop(&piece)?;
            this.pieces.push(piece);
            this.moving.push((line, Track::Text(x)));
            this.moving.push((mask_brush, track));
            if blur.is_some() { this.brushes.push(source); }
            this.brushes.push(masked.cast()?);
        }
        Ok(this)
    }

    pub(super) fn view(&self) -> i32 {
        self.view
    }

    /// Starts from where the song is, and only again when the clocks have come apart.
    pub(super) fn sync(&mut self, comp: &Compositor, next: &Glide, now: Instant) -> windows::core::Result<()> {
        if let Some((old, since)) = &self.clock {
            let gone = if old.playing { now.duration_since(*since).as_millis() as u64 } else { 0 };
            if old.playing == next.playing && old.length == next.length
                && next.position.abs_diff(old.position.saturating_add(gone)) < DRIFT_MS {
                return Ok(());
            }
        }
        let length = next.length.clamp(1, 3_600_000);
        let from = next.position.min(length);
        let left = length - from;
        let place = |at: u64| {
            let gone = way(at as f32, length as f32) * self.travel;
            // A whole pixel when it does not run: there the text has to be crisp.
            if next.playing { gone } else { gone.round() }
        };
        let linear = comp.CreateLinearEasingFunction()?;
        for (brush, track) in &self.moving {
            let value = |at: u64| track.at(place(at), fades(at as f32, length as f32), self.fade);
            if !next.playing || left == 0 {
                jump_to(comp, brush, h!("TransformMatrix._31"), value(from))?;
                continue;
            }
            let anim = comp.CreateScalarKeyFrameAnimation()?;
            anim.SetDuration(ticks_ms(left))?;
            anim.InsertKeyFrame(0.0, value(from))?;
            for i in 1..=STEPS {
                let t = i as f32 / STEPS as f32;
                anim.InsertKeyFrameWithEasingFunction(t, value(from + (left as f32 * t).round() as u64), &linear)?;
            }
            brush.StartAnimation(h!("TransformMatrix._31"), &anim)?;
        }
        self.clock = Some((*next, now));
        Ok(())
    }

    pub(super) fn close(self, parent: &SpriteVisual) {
        for piece in self.pieces {
            if let Ok(kids) = parent.Children() { let _ = kids.Remove(&piece); }
            let _ = piece.SetBrush(None::<&CompositionBrush>);
            let _ = piece.Close();
        }
        for brush in self.brushes.into_iter().rev() { let _ = brush.Close(); }
        for (brush, _) in self.moving { let _ = brush.Close(); }
        for mask in self.masks { let _ = mask.Close(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_waits_then_goes_the_whole_way_and_waits_again() {
        for length in [900.0, 3_000.0, 12_000.0] {
            assert_eq!((way(0.0, length), way(length * 0.05, length)), (0.0, 0.0));
            assert_eq!((way(length * 0.95, length), way(length, length)), (1.0, 1.0));
            let path: Vec<_> = (0..=100).map(|i| way(length * i as f32 / 100.0, length)).collect();
            assert!(path.is_sorted() && path.windows(2).all(|w| w[1] - w[0] < 0.03), "{path:?}");
        }
    }

    #[test]
    fn both_ends_are_clear_when_the_line_rests_there() {
        let fade = 28.0;
        for length in [900.0, 3_000.0, 12_000.0] {
            let (from, to) = trip(length);
            assert_eq!((fades(0.0, length), fades(length, length)), ((0.0, 1.0), (1.0, 0.0)));
            // The near fade is all but there when the line sets off, the far one until it arrives.
            assert!(fades(from, length).0 > 0.9 && fades(to, length).1 > 0.9);
        }
        assert_eq!(Track::Near.at(0.0, (0.0, 1.0), fade), -fade, "out of the way at the start");
        assert_eq!(Track::Far(0.0).at(0.0, (0.0, 1.0), fade), -fade);
        assert_eq!((Track::Near.at(9.0, (1.0, 0.0), fade), Track::Far(0.0).at(9.0, (1.0, 0.0), fade)), (0.0, 0.0));
    }

    #[test]
    fn towards_an_end_the_text_darkens_and_blurs_a_little_at_a_time() {
        let at = |i: usize| i as f32 / 72.0;
        let all: Vec<_> = (0..=72).map(|i| sharp(at(i)) + soft(at(i)) + softest(at(i))).collect();
        assert_eq!((all[0], sharp(1.0), soft(1.0), softest(1.0)), (0.0, 1.0, 0.0, 0.0));
        assert!(all.is_sorted() && all.windows(2).all(|w| w[1] - w[0] < 0.03), "{all:?}");
        for f in [sharp, soft, softest] {
            assert!((0..72).all(|i| (f(at(i + 1)) - f(at(i))).abs() < 0.06), "no layer comes or goes at once");
        }
    }

    #[test]
    fn a_long_line_is_painted_once_and_follows_the_song() {
        let ui = crate::win::Ui::new().unwrap();
        let (comp, painter, ink) = (ui.compositor(), ui.painter(), ui.ink());
        let scrolls = HashMap::new();
        let make = |s: &str, position, playing| {
            let mut n = crate::node::text::<()>(s, 14.0, 600).size(120.0, 34.0).key(Key(7), Motion::Roll);
            n.glide = Some(Box::new(Glide { position, length: 4_000, playing }));
            n
        };
        let long = "A sung line that is just a bit too long for a small pill";
        let n = make(long, 0, true);
        let l = crate::layout::layout(ink, &n, 120.0, 34.0);
        let mut set = LayerSet::new(comp, painter, ink, Key(1), &n, &l, 1.0, &scrolls).unwrap();
        let live = |set: &LayerSet| {
            let LayerBody::Surface { current: Some(s), .. } = &set.layers[&Key(7)].body else { panic!() };
            (s.phys_w, s.glide.as_ref().map(|g| (g.view, g.pieces.len(), g.clock.unwrap().0)))
        };
        let (w, glide) = live(&set);
        assert!(w > 300 && glide.is_some_and(|g| g.0 == 120 && g.1 == 6), "{w} {glide:?}");
        crate::painter::PAINTS.set(0);
        for (position, playing) in [(10, true), (2_000, true), (2_000, false)] {
            set.sync(comp, painter, ink, &make(long, position, playing), &l, 1.0, &scrolls, false, false).unwrap();
        }
        assert_eq!(crate::painter::PAINTS.get(), 0, "the compositor moves it, nothing is painted again");
        assert_eq!(live(&set).1.unwrap().2, Glide { position: 2_000, length: 4_000, playing: false });
        set.sync(comp, painter, ink, &make("Short", 0, true), &l, 1.0, &scrolls, false, false).unwrap();
        assert!(live(&set).1.is_none());
        set.close(&comp.CreateContainerVisual().unwrap());
    }
}
