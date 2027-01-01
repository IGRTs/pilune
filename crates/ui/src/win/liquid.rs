//! What opens beside the bar runs into the bar like water: every island next to it reaches out, and the two meet in a
//! curve. The shape is the blend of the distances to both. While the frame moves, the shapes for its whole way are made
//! at once and the compositor plays them with the same springs that move the frame, so the two never come apart.
//!
//! Two panes of glass never match: each blurs only what is right behind itself. So an island of glass that is joined
//! stops painting its own, and the water goes on behind it. The window with the water has to stay under the one with the
//! islands for that, see [`Win::under`].

use super::*;
use pilune_core::config::Edge;
use windows::Graphics::{IGeometrySource2D, IGeometrySource2D_Impl};
use windows::UI::Composition::{CompositionPath, CompositionPathGeometry};
use windows::Win32::Foundation::E_NOTIMPL;
use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetTopWindow, GetWindow, WINDOWPOS};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED, D2D1_FILL_MODE_WINDING};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1Geometry};
use windows::Win32::System::WinRT::Graphics::Direct2D::{IGeometrySource2DInterop, IGeometrySource2DInterop_Impl};

/// How close two edges must be to feel each other. They join over a gap of less than half of it.
const REACH: f32 = 22.0;
/// Between two columns of an outline.
const STEP: f32 = 2.0;
/// The water goes this far under the rim of the island and of the frame, so nothing shines through between them.
const TUCK: (f32, f32) = (1.5, 6.0);
/// The frame hides the water below its edge, so that much waits there in case the frame is late.
const SLACK: f32 = 6.0;
/// The springs of the compositor start about this much later than an outline that is played, in milliseconds.
const LATE: u64 = 7;
/// No frame takes longer to come to rest, in milliseconds.
const LONGEST: u64 = 1500;
/// Thinner than this is not worth a shape.
const THIN: f32 = 0.04;
/// An island hands its body over to the water in this time, and takes it back.
const POUR_MS: u64 = 120;
/// Around an island there can be water this far along the bar and across it.
const SPILL: (f32, f32) = (REACH, 12.0);

/// Columns of the straight part of a foot that hangs down.
const FOOT: usize = 96;

/// An island of the bar that a frame can run into.
#[derive(Clone, Debug, PartialEq)]
pub struct Island {
    /// The frame it stands for.
    pub id: Key,
    pub rect: RectF,
    pub radius: f32,
    /// Its own colour on the side of the frame.
    pub color: Color,
    pub glass: bool,
    /// How far its foot hangs down along it, see [`crate::node::Swell`].
    pub foot: Vec<(f32, f32)>,
}

impl Island {
    /// `frame` as an island, or None when it has no body with round corners.
    pub fn of<A>(frame: &Frame<A>, edge: Edge) -> Option<Self> {
        let radius = frame.radius.into_iter().fold(f32::INFINITY, f32::min);
        let color = shade(&frame.fill, edge == Edge::Bottom)?;
        (radius > 1.0).then(|| Self {
            id: frame.id, rect: frame.rect, radius, color: color.alpha(color.a * frame.background_opacity),
            glass: matches!(frame.fill, Fill::Glass(_)),
            foot: frame.content.swell.as_ref().filter(|s| s.up == (edge == Edge::Bottom)).map(|s| s.foot.clone()).unwrap_or_default(),
        })
    }
}

/// The colours of a fill from top to bottom, or None when it is a picture.
fn colors(fill: &Fill) -> Option<Vec<(f32, Color)>> {
    match fill {
        Fill::Color(c) => Some(vec![(0.0, *c), (1.0, *c)]),
        Fill::Down(stops) | Fill::Fade(stops) => Some(stops.clone()),
        Fill::Glass(inner) => colors(inner),
        Fill::Pic(_) | Fill::Across(_) | Fill::Mica(..) => None,
    }
}

/// The colour of a fill at its top, or at its foot.
fn shade(fill: &Fill, top: bool) -> Option<Color> {
    match fill {
        Fill::Color(c) => Some(*c),
        Fill::Down(stops) | Fill::Fade(stops) => if top { stops.first() } else { stops.last() }.map(|s| s.1),
        Fill::Glass(inner) => shade(inner, top),
        Fill::Pic(_) | Fill::Across(_) | Fill::Mica(..) => None,
    }
    .filter(|c| c.a > 0.0)
}

/// Turned so that the island is above the frame: `u` runs along the bar and `v` from the island to the frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Body {
    u: (f32, f32),
    v: (f32, f32),
    r: f32,
}

impl Body {
    fn new(r: RectF, radius: f32, edge: Edge) -> Self {
        let (u, v) = match edge {
            Edge::Top => ((r.x, r.x + r.w), (r.y, r.y + r.h)),
            Edge::Bottom => ((r.x, r.x + r.w), (-r.y - r.h, -r.y)),
            Edge::Left => ((r.y, r.y + r.h), (r.x, r.x + r.w)),
            Edge::Right => ((r.y, r.y + r.h), (-r.x - r.w, -r.x)),
        };
        Self { u, v, r: radius.min((u.1 - u.0) * 0.5).min((v.1 - v.0) * 0.5).max(0.0) }
    }

    /// Below 0 inside.
    fn distance(&self, u: f32, v: f32) -> f32 {
        let axis = |x: f32, (a, b): (f32, f32)| (x - (a + b) * 0.5).abs() - (b - a) * 0.5 + self.r;
        let (x, y) = (axis(u, self.u), axis(v, self.v));
        x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - self.r
    }

    /// Where the edge at `u` is straight.
    fn flat(&self, u: f32) -> bool { u >= self.u.0 + self.r && u <= self.u.1 - self.r }

    /// How far the corner has cut the edge back at `u`, or None beside the body.
    fn cut(&self, u: f32) -> Option<f32> {
        if u < self.u.0 || u > self.u.1 { return None; }
        let into = (self.u.0 + self.r - u).max(u - self.u.1 + self.r).max(0.0);
        Some(self.r - (self.r * self.r - into * into).max(0.0).sqrt())
    }
}

/// An island with the foot it has right now, in pixels. The foot counts from the start of the body.
#[derive(Clone, Debug, PartialEq)]
struct Isle {
    body: Body,
    foot: Vec<(f32, f32)>,
}

/// How much of the water is left between an island and a frame that overlap by only a little: none where just a corner of
/// the frame is near, as that would pull out a thin point.
fn shared(island: &Body, frame: &Body, full: f32) -> f32 {
    let over = island.u.1.min(frame.u.1 - frame.r) - island.u.0.max(frame.u.0 + frame.r);
    let t = (over / full).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How fast the sides of the frame move at shape `i`, in pixels per millisecond. The first two shapes are almost the same
/// moment, see [`LATE`], so they take it from the next one. Taken from themselves, a frame on its way would seem to stop.
fn speed(bodies: &[(u64, Body)], i: usize) -> f32 {
    let i = i.max(2).min(bodies.len() - 1);
    let Some(before) = i.checked_sub(1) else { return 0.0 };
    let ((from, was), (to, is)) = (&bodies[before], &bodies[i]);
    (is.u.0 - was.u.0).abs().max((is.u.1 - was.u.1).abs()) / (to - from).max(1) as f32
}

/// How much of the water climbs beside a frame whose sides move this many pixels in a millisecond. It cannot keep up with a fast one,
/// and what is left behind would stand off as a point. From one icon to the next it goes along.
fn beside(speed: f32) -> f32 {
    1.0 / (1.0 + 4.0 * (speed - EASY).max(0.0))
}

/// Water keeps up with a side this fast, in pixels per millisecond.
const EASY: f32 = 0.5;

/// A foot lower than this many pixels is not seen.
const SEEN: f32 = 0.02;

impl Isle {
    fn new(body: Body, foot: &[(f32, f32)], scale: f32) -> Self {
        Self { body, foot: foot.iter().map(|p| (p.0 * scale, p.1 * scale)).collect() }
    }

    /// How far the foot hangs down at `u`.
    fn depth(&self, u: f32) -> f32 {
        let u = u - self.body.u.0;
        let i = self.foot.partition_point(|p| p.0 < u);
        match (i.checked_sub(1).map(|i| self.foot[i]), self.foot.get(i)) {
            (Some(a), Some(b)) => a.1 + (b.1 - a.1) * ((u - a.0) / (b.0 - a.0).max(1e-3)).clamp(0.0, 1.0),
            (Some(a), None) => a.1,
            (None, Some(b)) => b.1,
            (None, None) => 0.0,
        }
    }

    fn most(&self) -> f32 { self.foot.iter().fold(0.0, |a, p| a.max(p.1)) }

    /// All below this is stretched when the foot hangs down, so a round end stays round.
    fn mid(&self) -> f32 { (self.body.v.0 + self.body.r).min(self.body.v.1 - 1.0) }

    /// Where a point of the resting body goes.
    fn hang(&self, u: f32, v: f32) -> f32 {
        let mid = self.mid();
        if v <= mid { v } else { mid + (v - mid) * (1.0 + self.depth(u) / (self.body.v.1 - mid)) }
    }

    /// Below 0 inside.
    fn distance(&self, u: f32, v: f32) -> f32 {
        let (depth, mid, foot) = (self.depth(u), self.mid(), self.body.v.1);
        let v = if v <= mid { v } else if v < foot + depth { mid + (v - mid) / (1.0 + depth / (foot - mid)) } else { v - depth };
        self.body.distance(u, v)
    }

    /// The whole outline, always with the same number of points.
    fn outline(&self) -> Vec<(f32, f32)> {
        let Body { u, v, r } = self.body;
        const ROUND: usize = 20;
        let turn = |i: usize| (i as f32 / ROUND as f32 * std::f32::consts::FRAC_PI_2).sin_cos();
        let mut out = Vec::with_capacity(4 * ROUND + FOOT + 8);
        out.extend((0..=ROUND).map(turn).map(|(s, c)| (u.0 + r - r * c, v.0 + r - r * s)));
        out.extend((0..=ROUND).map(turn).map(|(s, c)| (u.1 - r + r * s, v.0 + r - r * c)));
        let foot = (0..=ROUND).map(turn).map(|(s, c)| (u.1 - r + r * c, v.1 - r + r * s))
            .chain((1..FOOT).map(|i| (u.1 - r - (u.1 - u.0 - 2.0 * r) * i as f32 / FOOT as f32, v.1)))
            .chain((0..=ROUND).map(turn).map(|(s, c)| (u.0 + r - r * s, v.1 - r + r * c)));
        out.extend(foot.map(|(u, v)| (u, self.hang(u, v))));
        out
    }

    /// On the way from `was` to here. A foot that is gone is drawn in on the way.
    fn from(&self, was: &Isle, way: f32) -> Isle {
        let mix = |a: f32, b: f32| a + (b - a) * way;
        let u = (mix(was.body.u.0, self.body.u.0), mix(was.body.u.1, self.body.u.1));
        let wider = (u.1 - u.0) / (was.body.u.1 - was.body.u.0).max(1.0);
        let left = (1.0 - way).max(0.0);
        let foot = if self.foot.is_empty() {
            was.foot.iter().map(|p| (p.0 * wider, p.1 * left)).collect()
        } else if self.foot.len() == was.foot.len() {
            was.foot.iter().zip(&self.foot).map(|(a, b)| (mix(a.0, b.0), mix(a.1, b.1))).collect()
        } else {
            self.foot.clone()
        };
        Isle { body: Body { u, ..self.body }, foot }
    }
}

/// A strip of water: for every column its place along the bar and where it starts and ends across.
type Strip = Vec<(f32, f32, f32)>;

/// The water between `island` and `frame`, within `room` along the bar. One strip hangs from the island and one stands
/// on the frame, and where they meet each goes all the way. The columns depend only on the island, so that one shape
/// turns into another point by point. A strip is flat where there is no water, and everywhere when the two are apart or
/// when the frame still covers the island. `tuck` is how far it goes under the rim of either.
///
/// `side` is how much of it is left beside the frame.
fn water(island: &Isle, frame: &Body, room: (f32, f32), full: f32, tuck: (f32, f32), side: f32) -> [Strip; 2] {
    // While the frame comes out from behind the island there is little water, and none before that.
    let (isle, island) = (island, &island.body);
    let out = frame.v.0 - island.v.1;
    let reach = full * (1.0 + out * 2.0 / full).min(1.0) * shared(island, frame, full);
    let wet = reach >= 1.0 && out < full;
    let blend = |u: f32, v: f32| {
        let (a, b) = (isle.distance(u, v), frame.distance(u, v));
        let near = (reach - (a - b).abs()).max(0.0) / reach;
        a.min(b) - near * near * reach * 0.25
    };
    // From an edge outwards to where the water ends.
    let flow = |u: f32, from: f32, way: f32, most: f32| {
        let mut last = blend(u, from + way * 0.01);
        let mut out = 0.0;
        while last < 0.0 && out < most {
            let next = blend(u, from + way * (out + 0.5));
            if next >= 0.0 { return out + 0.5 * last / (last - next); }
            (out, last) = (out + 0.5, next);
        }
        out.min(most)
    };
    // The rim of a corner. Beside a body it stays where the corner ends.
    let rim = |b: &Body, u: f32| b.cut(u.clamp(b.u.0, b.u.1)).unwrap_or(b.r);
    let from = room.0.max(island.u.0 - full).floor();
    let to = room.1.min(island.u.1 + full).ceil().max(from);
    let count = ((to - from) / STEP).ceil() as usize + 1;
    let mut strips = [Strip::with_capacity(count), Strip::with_capacity(count)];
    let flat = |u: f32| isle.foot.is_empty() && island.flat(u) && frame.flat(u);
    // Under two straight edges every column is the same.
    let mut same = None;
    for i in 0..count {
        let u = (from + i as f32 * STEP).min(to);
        let (foot, top) = (isle.hang(u, island.v.1 - rim(island, u)), frame.v.0 + rim(frame, u));
        let (over, under) = (island.cut(u).is_some(), frame.cut(u).is_some());
        let gap = if over && under { top - foot } else { reach };
        let high = if !wet || gap <= 0.0 {
            (0.0, 0.0)
        } else if let Some(high) = same.filter(|_| flat(u)) {
            high
        } else {
            let most = gap.min(reach);
            let high = (if over { flow(u, foot, 1.0, most) } else { 0.0 }, if under { flow(u, top, -1.0, most) } else { 0.0 });
            if flat(u) { same = Some(high); }
            high
        };
        let high = if under { high } else { (high.0 * side, high.1) };
        // Nothing pokes out where the water runs dry, nor beside the steep part of a corner when the frame is a little off.
        let hide = |tuck: f32, high: f32| tuck * high.min(1.0);
        let level = if under { (2.0 - 2.5 * rim(frame, u) / frame.r.max(1.0)).clamp(0.0, 1.0) } else { 0.0 };
        // Where the frame lies over the foot of the island, the water stands ready behind it.
        let ready = if over && under && tuck.1 >= SLACK { SLACK * level * (1.0 + gap.min(0.0) / full).max(0.0) } else { 0.0 };
        let foot_high = if gap < ready { high.0.max(ready) } else { high.0 };
        strips[0].push((u, foot - hide(tuck.0, high.0), foot + foot_high));
        strips[1].push((u, top - high.1 * level.max(0.0), top + hide(tuck.1, high.1) * level));
    }
    strips
}

fn dry(strips: &[Strip; 2]) -> bool {
    strips.iter().flatten().all(|c| c.2 - c.1 <= THIN)
}

#[implement(IGeometrySource2D, IGeometrySource2DInterop)]
struct Outline(ID2D1Geometry);

impl IGeometrySource2D_Impl for Outline_Impl {}

impl IGeometrySource2DInterop_Impl for Outline_Impl {
    fn GetGeometry(&self) -> windows::core::Result<ID2D1Geometry> {
        Ok(self.0.clone())
    }

    fn TryGetGeometryUsingFactory(&self, _: windows::core::Ref<ID2D1Factory>) -> windows::core::Result<ID2D1Geometry> {
        Err(E_NOTIMPL.into())
    }
}

fn path(factory: &ID2D1Factory, strips: &[Strip; 2], place: impl Fn(f32, f32) -> Vector2) -> windows::core::Result<CompositionPath> {
    let ring = |s: &Strip| s.iter().map(|c| place(c.0, c.1)).chain(s.iter().rev().map(|c| place(c.0, c.2))).collect();
    figures(factory, &[ring(&strips[0]), ring(&strips[1])])
}

fn figures(factory: &ID2D1Factory, all: &[Vec<Vector2>]) -> windows::core::Result<CompositionPath> {
    // SAFETY: The sink is closed before the geometry is read, and `points` outlives the call that copies it.
    let geometry = unsafe {
        let geometry = factory.CreatePathGeometry()?;
        let sink = geometry.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        for points in all {
            sink.BeginFigure(points[0], D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLines(&points[1..]);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        geometry
    };
    let source: IGeometrySource2D = Outline(geometry.cast()?).into();
    CompositionPath::Create(&source)
}

/// One pane of glass and colour that is still to be cut. Its parts are as large as it is.
fn pane(ui: &Ui, glass: Option<&CompositionBrush>, tint: &CompositionBrush, opacity: f32) -> windows::core::Result<ContainerVisual> {
    let comp = ui.compositor();
    // One layer, so the blur and the colour are cut together. Cut one by one, the edge would be brighter.
    let visual: ContainerVisual = comp.CreateLayerVisual()?.cast()?;
    visual.SetBorderMode(CompositionBorderMode::Soft)?;
    for (brush, opacity) in glass.map(|g| (g, opacity)).into_iter().chain([(tint, 1.0)]) {
        let part = comp.CreateSpriteVisual()?;
        part.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        part.SetBrush(brush)?;
        part.SetOpacity(opacity)?;
        visual.Children()?.InsertAtTop(&part)?;
    }
    Ok(visual)
}

/// Play these shapes, each at its time in milliseconds. A single one is there at once.
fn play_paths(comp: &Compositor, on: &CompositionPathGeometry, shapes: &[(u64, CompositionPath)]) -> windows::core::Result<()> {
    let (anim, linear) = (comp.CreatePathKeyFrameAnimation()?, comp.CreateLinearEasingFunction()?);
    let whole = shapes.last().map_or(1, |s| s.0).max(1);
    anim.SetDuration(crate::layer::ticks_ms(whole))?;
    if let [(_, only)] = shapes { anim.InsertKeyFrame(0.0, only)?; }
    for (i, (at, path)) in shapes.iter().enumerate() {
        anim.InsertKeyFrameWithEasingFunction(if i + 1 == shapes.len() { 1.0 } else { *at as f32 / whole as f32 }, path, &linear)?;
    }
    on.StartAnimation(h!("Path"), &anim)
}

/// The water between one island and the frame that holds this.
struct Neck {
    isle: Isle,
    /// Where the island was before, and how much of the way it has come.
    was: Option<(Isle, TrackedSpring)>,
    room: (f32, f32),
    /// Where the visual starts on screen, and how far that is from the island.
    at: (f32, f32),
    wide: f32,
    visual: ContainerVisual,
    path: CompositionPathGeometry,
    tuck: (f32, f32),
    pool: Option<Pool>,
}

/// The body of an island, painted together with the water.
struct Pool {
    id: Key,
    rect: RectF,
    visual: ContainerVisual,
    path: CompositionPathGeometry,
    /// The shape has to be made again.
    stale: bool,
    on: bool,
    /// Until when it can be seen after it was turned off.
    until: Option<Instant>,
}

impl Pool {
    fn pour(&mut self, ui: &Ui, on: bool, now: Instant) {
        if self.on == on { return; }
        self.on = on;
        self.until = (!on).then(|| now + Duration::from_millis(POUR_MS));
        let ms = if ui.is_reduced_motion() { 1 } else { POUR_MS };
        let Ok(visual) = self.visual.cast::<Visual>() else { return };
        crate::layer::start_scalar_fade(ui.compositor(), &visual, h!("Opacity"), None, if on { 1.0 } else { 0.0 }, ms, 0);
    }
}

/// The way of a frame: when each of its springs started, and where they end.
type Way = ([Instant; 3], [Vector2; 3]);

/// What the necks of a frame were made from. Any change means making them again.
#[derive(Clone, PartialEq)]
struct Made {
    islands: Rc<Vec<Island>>,
    edge: Edge,
    color: Color,
    scale: f32,
    glass: u32,
}

impl Made {
    /// Nothing but the places of the islands along the bar and their feet are different.
    fn only_moved(&self, next: &Made) -> bool {
        let still = |m: &Island| (m.id, m.rect.y, m.rect.h, m.radius, m.color, m.glass);
        (self.edge, self.color, self.scale, self.glass) == (next.edge, next.color, next.scale, next.glass)
            && !self.edge.vertical() && self.islands.iter().map(still).eq(next.islands.iter().map(still))
    }

    /// An island in real pixels, and the room its water has along the bar.
    fn isle(&self, i: usize) -> (RectF, Isle, (f32, f32)) {
        let body = |island: &Island| {
            let px = |v: f32| (v * self.scale).round();
            let r = island.rect;
            let (x, y) = (px(r.x), px(r.y));
            let real = RectF { x, y, w: px(r.w), h: px(r.h) };
            (real, Body::new(real, island.radius * self.scale, self.edge))
        };
        let (rect, own) = body(&self.islands[i]);
        // Neighbours share the water between them, so it is never painted twice.
        let mut room = (f32::NEG_INFINITY, f32::INFINITY);
        for (_, other) in self.islands.iter().enumerate().filter(|(n, _)| *n != i).map(|(_, o)| body(o)) {
            if other.u.0 >= own.u.1 { room.1 = room.1.min(((own.u.1 + other.u.0) * 0.5).floor()); }
            if other.u.1 <= own.u.0 { room.0 = room.0.max(((own.u.0 + other.u.1) * 0.5).floor()); }
        }
        (rect, Isle::new(own, &self.islands[i].foot, self.scale), room)
    }

    /// Where an island can be seen, with its foot.
    fn seen(&self, i: usize) -> RectF {
        let (r, most) = (self.islands[i].rect, self.islands[i].foot.iter().fold(0.0_f32, |a, p| a.max(p.1)));
        RectF { y: if self.edge == Edge::Bottom { r.y - most } else { r.y }, h: r.h + most, ..r }
    }
}

#[derive(Default)]
pub(super) struct Liquid {
    made: Option<Made>,
    necks: Vec<Neck>,
    way: Option<Way>,
    /// The islands whose body is in the water when the frame rests.
    hollow: Vec<Key>,
}

impl Liquid {
    pub fn close(&mut self) {
        (self.made, self.way) = (None, None);
        for n in self.necks.drain(..) {
            for visual in n.pool.into_iter().map(|p| p.visual).chain([n.visual]) {
                if let Ok(parent) = visual.Parent()
                    && let Ok(kids) = parent.Children()
                {
                    let _ = kids.Remove(&visual);
                }
                let _ = visual.Close();
            }
        }
    }

    /// Where there is water around the islands, now or while it leaves.
    pub fn wet(&self, now: Instant) -> impl Iterator<Item = RectF> {
        let edge = self.made.as_ref().map(|m| m.edge);
        self.necks.iter().filter_map(|n| n.pool.as_ref()).filter(move |p| p.on || p.until.is_some_and(|t| now < t)).map(move |p| {
            let (x, y) = if edge.is_some_and(Edge::vertical) { (SPILL.1, SPILL.0) } else { SPILL };
            RectF { x: p.rect.x - x, y: p.rect.y - y, w: p.rect.w + 2.0 * x, h: p.rect.h + 2.0 * y }
        })
    }
}

impl Neck {
    /// The island as it will be at `at`.
    fn isle_at(&self, at: Instant) -> Isle {
        self.was.as_ref().map_or_else(|| self.isle.clone(), |(was, way)| self.isle.from(was, way.current(at).0))
    }

    /// The island is somewhere else now. It goes there as the frames of the bar do.
    fn fit(&mut self, ui: &Ui, (rect, isle, room): (RectF, Isle, (f32, f32)), seen: RectF, now: Instant) -> windows::core::Result<()> {
        self.room = room;
        if self.isle == isle { return Ok(()); }
        let was = self.isle_at(now);
        self.isle = isle;
        self.was = (!was.foot.is_empty() && !ui.is_reduced_motion()).then(|| {
            let mut way = TrackedSpring::settled(0.0);
            if self.isle.foot.is_empty() { way.retarget(Spring::Slide, 1.0, now); } else { way.fall(Spring::Track, 1.0, now); }
            (was.clone(), way)
        });
        // Large enough for both.
        let (from, to) = (rect.x.min(was.body.u.0), (rect.x + rect.w).max(was.body.u.1));
        self.at.0 = from - self.wide;
        let size = Vector2 { x: to - from + 2.0 * self.wide, y: rect.h + 2.0 * self.wide };
        for v in self.pool.iter().map(|p| &p.visual).chain([&self.visual]) {
            v.SetOffset(Vector3 { x: self.at.0, y: self.at.1, z: 0.0 })?;
            v.SetSize(size)?;
        }
        if let Some(pool) = &mut self.pool { (pool.rect, pool.stale) = (seen, true); }
        Ok(())
    }

    /// Returns whether the water reaches the frame when it rests.
    fn play(&mut self, ui: &Ui, bodies: &[(u64, Body)], made: &Made, now: Instant) -> windows::core::Result<bool> {
        let reach = REACH * made.scale;
        let last = bodies.len() - 1;
        let isles: Vec<_> = bodies.iter().enumerate().map(|(i, (ms, _))| {
            if i == last { self.isle.clone() } else { self.isle_at(now + Duration::from_millis(ms.saturating_sub(LATE))) }
        }).collect();
        let shapes: Vec<_> = bodies.iter().zip(&isles).enumerate().map(|(i, ((_, b), isle))| {
            water(isle, b, self.room, reach, self.tuck, beside(speed(bodies, i)))
        }).collect();
        let place = |u: f32, v: f32| {
            let (x, y) = match made.edge {
                Edge::Top => (u, v),
                Edge::Bottom => (u, -v),
                Edge::Left => (v, u),
                Edge::Right => (-v, u),
            };
            Vector2 { x: x - self.at.0, y: y - self.at.1 }
        };
        let (comp, factory) = (ui.compositor(), &ui.ink().d2d_base);
        if let Some(pool) = &mut self.pool && std::mem::take(&mut pool.stale) {
            let of = |isle: &Isle| figures(factory, &[isle.outline().into_iter().map(|p| place(p.0, p.1)).collect()]);
            let paths = if self.was.is_some() {
                bodies.iter().zip(&isles).map(|((ms, _), isle)| Ok((*ms, of(isle)?))).collect::<windows::core::Result<Vec<_>>>()?
            } else { vec![(1, of(&self.isle)?)] };
            play_paths(comp, &pool.path, &paths)?;
        }
        let wet = shapes.iter().any(|s| !dry(s));
        self.visual.SetIsVisible(wet)?;
        if !wet { return Ok(false); }
        let mut paths = vec![];
        for (i, (at, _)) in bodies.iter().enumerate() {
            // Nothing happens around this one.
            if i > 0 && i < last && shapes[i] == shapes[i - 1] && shapes[i] == shapes[i + 1] { continue; }
            paths.push((*at, path(factory, &shapes[i], place)?));
        }
        play_paths(comp, &self.path, &paths)?;
        Ok(shapes.last().is_some_and(|s| !dry(s)))
    }
}

impl<A: Clone + PartialEq> FrameVisual<A> {
    /// Make the necks for these islands, unless they are there already.
    pub(super) fn join(&mut self, ui: &Ui, islands: &Rc<Vec<Island>>, edge: Edge, scale: f32) {
        let color = shade(&self.frame.fill, edge != Edge::Bottom);
        let made = color.filter(|_| !islands.is_empty())
            .map(|color| Made { islands: islands.clone(), edge, color, scale, glass: ui.glass_gen() });
        if self.liquid.made == made { return; }
        if let (Some(was), Some(next)) = (&self.liquid.made, &made) && was.only_moved(next) && self.liquid.necks.len() == next.islands.len() {
            let now = Instant::now();
            for (i, n) in self.liquid.necks.iter_mut().enumerate() { let _ = n.fit(ui, next.isle(i), next.seen(i), now); }
            (self.liquid.made, self.liquid.way) = (made, None);
            return;
        }
        self.liquid.close();
        let _ = self.spread(ui, if made.is_some() { ui.glass_reach() } else { 0.0 });
        let Some(made) = made else { return };
        for i in 0..islands.len() {
            if let Ok(neck) = self.neck(ui, &made, i) { self.liquid.necks.push(neck); }
        }
        self.liquid.made = Some(made);
    }

    fn neck(&self, ui: &Ui, made: &Made, i: usize) -> windows::core::Result<Neck> {
        let (comp, scale) = (ui.compositor(), made.scale);
        let (rect, isle, room) = made.isle(i);
        let wide = (REACH * 2.0 * scale).ceil().max(ui.glass_reach());
        let at = (rect.x - wide, rect.y - wide);
        let size = Vector2 { x: rect.w + 2.0 * wide, y: rect.h + 2.0 * wide };
        let glass = self.glass_visual.is_some().then(|| ui.glass_brush()).flatten();
        let solid = |c: Color| if glass.is_some() || !matches!(self.frame.fill, Fill::Glass(_)) { c } else { c.alpha(1.0) };
        // From the colour of the island at its edge to the one of the frame at its own.
        let tint = comp.CreateLinearGradientBrush()?;
        tint.SetMappingMode(CompositionMappingMode::Absolute)?;
        let gap = 8.0 * scale;
        let (from, to) = match made.edge {
            Edge::Top => ((0.0, wide + rect.h), (0.0, wide + rect.h + gap)),
            Edge::Bottom => ((0.0, wide), (0.0, wide - gap)),
            Edge::Left => ((wide + rect.w, 0.0), (wide + rect.w + gap, 0.0)),
            Edge::Right => ((wide, 0.0), (wide - gap, 0.0)),
        };
        tint.SetStartPoint(Vector2 { x: from.0, y: from.1 })?;
        tint.SetEndPoint(Vector2 { x: to.0, y: to.1 })?;
        let island = &made.islands[i];
        for (offset, c) in [(0.0, island.color), (1.0, made.color)] {
            tint.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(offset, to_ui_color(solid(c)))?)?;
        }
        // The water and the body of the island are cut from equal panes, so there is no seam between them.
        let tint: CompositionBrush = tint.cast()?;
        let pane = || -> windows::core::Result<ContainerVisual> {
            let visual = pane(ui, glass.as_ref(), &tint, self.frame.background_opacity)?;
            visual.SetOffset(Vector3 { x: at.0, y: at.1, z: 0.0 })?;
            visual.SetSize(size)?;
            Ok(visual)
        };
        let visual = pane()?;
        visual.SetIsVisible(false)?;
        let path = comp.CreatePathGeometry()?;
        visual.SetClip(&comp.CreateGeometricClipWithGeometry(&path)?)?;
        // Over the rim of the frame, which is cut one by one.
        self.root.Children()?.InsertAbove(&visual, &self.shell_outer)?;
        let pool = if island.glass && glass.is_some() {
            let visual = pane()?;
            let path = comp.CreatePathGeometry()?;
            visual.SetClip(&comp.CreateGeometricClipWithGeometry(&path)?)?;
            // Made again for a change of the bar, it goes on where the last one was.
            let on = self.liquid.hollow.contains(&island.id);
            visual.SetOpacity(if on { 1.0 } else { 0.0 })?;
            self.root.Children()?.InsertAbove(&visual, &self.shadow_visual)?;
            Some(Pool { id: island.id, rect: made.seen(i), visual, path, stale: true, on, until: None })
        } else {
            None
        };
        // Under a see-through frame it would show.
        let hidden = self.frame.background_opacity >= 1.0 && (glass.is_some() || made.color.a >= 1.0 || matches!(self.frame.fill, Fill::Glass(_)));
        let tuck = (TUCK.0 * scale, if hidden { TUCK.1 * scale } else { 0.7 });
        Ok(Neck { isle, was: None, room, at, wide, visual, path, tuck, pool })
    }

    /// Let the glass see past the frame, like the water does. The frame still cuts it.
    fn spread(&self, ui: &Ui, by: f32) -> windows::core::Result<()> {
        let Some(glass) = &self.glass_visual else { return Ok(()) };
        let expr = ui.compositor().CreateExpressionAnimationWithExpression(h!("outer.Size + Vector2(by, by) * 2"))?;
        expr.SetReferenceParameter(h!("outer"), &self.shell_outer)?;
        expr.SetScalarParameter(h!("by"), by)?;
        glass.StartAnimation(h!("Size"), &expr)?;
        glass.SetOffset(Vector3 { x: -by, y: -by, z: 0.0 })
    }

    /// Shape the water for the way of the frame from now on. Call it whenever the frame has been sent somewhere, before
    /// the compositor gets to see that.
    pub(super) fn run(&mut self, ui: &Ui, now: Instant) {
        let stays = self.exiting_until.is_none();
        let Liquid { made: Some(made), necks, way: last, hollow } = &mut self.liquid else {
            self.liquid.hollow.clear();
            return;
        };
        let tracks = [&self.pos_track, &self.size_track, &self.rad_track];
        let way = (tracks.map(|t| t.started), tracks.map(|t| t.target));
        if *last == Some(way) { return; }
        *last = Some(way);
        let body = |[at, size, radius]: [Vector2; 3]| {
            Body::new(RectF { x: at.x, y: at.y, w: size.x, h: size.y }, radius.x, made.edge)
        };
        let mut bodies = vec![(0u64, body(tracks.map(|t| t.current(now).0)))];
        let mut ms = 0;
        let still = tracks.iter().all(|t| t.is_settled(now));
        let rests = |at: Instant| tracks.iter().all(|t| t.is_settled(at))
            && necks.iter().all(|n| n.was.as_ref().is_none_or(|w| w.1.is_settled(at, 0.004, 0.04)));
        while ms < LONGEST && !rests(now + Duration::from_millis(ms.saturating_sub(LATE))) {
            // Fast at first, and slower the closer it gets. Few shapes do while only the island follows the pointer, as
            // that starts anew with every move.
            ms += if still { if ms < 48 { 16 } else { 40 } } else if ms < 240 { 8 } else { 20 };
            bodies.push((ms, body(tracks.map(|t| t.current(now + Duration::from_millis(ms - LATE)).0))));
        }
        bodies.push((ms + 16, body(tracks.map(|t| t.target))));
        hollow.clear();
        for n in necks {
            let joined = n.play(ui, &bodies, made, now).unwrap_or(false) && stays;
            let Some(pool) = &mut n.pool else { continue };
            pool.pour(ui, joined, now);
            if joined { hollow.push(pool.id); }
        }
    }

    /// Give the body of this frame to the water of another window, or take it back. What is on it stays.
    pub(super) fn empty(&mut self, comp: &Compositor, hollow: bool, ms: u64) {
        let hollow = hollow && self.glass_visual.is_some();
        if self.hollow == hollow { return; }
        self.hollow = hollow;
        self.ground(comp, ms);
    }

    /// Show the background and the shadow as they should be.
    pub(super) fn ground(&self, comp: &Compositor, ms: u64) {
        let gone = if self.hollow { 0.0 } else { self.frame.background_opacity };
        let to = if self.bulge.is_some() { 0.0 } else { gone };
        let fade = |v: &Visual, to| crate::layer::start_scalar_fade(comp, v, h!("Opacity"), None, to, ms, 0);
        if let Ok(v) = self.bg_visual.cast() { fade(&v, to); }
        if let Some(v) = self.glass_visual.as_ref().and_then(|g| g.cast().ok()) { fade(&v, to); }
        if let Ok(v) = self.shadow_visual.cast() { fade(&v, if self.frame.shadow == Shadow::None { 0.0 } else { gone }); }
        if let Some(v) = self.bulge.as_ref().and_then(|b| b.visual.cast().ok()) { fade(&v, if self.hollow { 0.0 } else { 1.0 }); }
    }
}

/// The body of a frame whose foot hangs down. It stands in for the background, which cannot leave its rectangle.
pub(super) struct Bulge {
    visual: ContainerVisual,
    path: CompositionPathGeometry,
    made: (Fill, u32, f32, f32, f32, bool),
    isle: Isle,
    /// Where the foot was before, and how much of the way it has come.
    was: Option<(Isle, TrackedSpring)>,
    /// The foot in the frame, in its own units.
    rect: RectF,
    /// It is drawn in, and gone by then.
    pub until: Option<Instant>,
}

/// Around the body in its pane, before the scale.
const HANG: f32 = 24.0;

impl Bulge {
    pub fn close(self) {
        if let Some(kids) = self.visual.Parent().ok().and_then(|p| p.Children().ok()) { let _ = kids.Remove(&self.visual); }
        let _ = self.visual.Close();
    }

    /// The foot as it is seen at `at`.
    fn isle_at(&self, at: Instant) -> Isle {
        self.was.as_ref().map_or_else(|| self.isle.clone(), |(was, way)| self.isle.from(was, way.current(at).0))
    }

    fn show(&self, ui: &Ui, shapes: &[(u64, Isle)], scale: f32) -> windows::core::Result<()> {
        let (room, up) = (HANG * scale, self.made.5);
        let place = |(u, v): (f32, f32)| Vector2 { x: u + room, y: if up { room - v } else { room + v } };
        let paths = shapes.iter().map(|(ms, isle)| Ok((*ms, figures(&ui.ink().d2d_base, &[isle.outline().into_iter().map(place).collect()])?)))
            .collect::<windows::core::Result<Vec<_>>>()?;
        play_paths(ui.compositor(), &self.path, &paths)
    }
}

impl<A: Clone + PartialEq> FrameVisual<A> {
    /// Let the foot hang down as the frame says. Call it when the frame has its new place and size.
    pub(super) fn swell(&mut self, ui: &Ui, scale: f32, now: Instant) -> windows::core::Result<()> {
        let size = self.size_track.target;
        let edge = |up| if up { Edge::Bottom } else { Edge::Top };
        let radius = self.frame.radius.into_iter().fold(f32::INFINITY, f32::min) * scale;
        // With the pointer only at the end of the row, no foot is high enough to be seen yet.
        let Some(swell) = self.frame.content.swell.as_ref().filter(|s| s.foot.iter().any(|p| p.1 > SEEN)) else {
            // Drawn in together with the icons, which go back by the same spring.
            if ui.is_reduced_motion() { self.end_swell(); }
            let Some(b) = self.bulge.as_mut().filter(|b| b.until.is_none()) else { return Ok(()) };
            let mut way = TrackedSpring::settled(0.0);
            way.retarget(Spring::Slide, 1.0, now);
            let rest = |w: f32| Isle { body: Body::new(RectF { x: 0.0, y: 0.0, w, h: size.y }, radius, edge(b.made.5)), foot: vec![] };
            let from = b.isle_at(now);
            let mut shapes = vec![(0, from.clone())];
            let mut ms = 0;
            while ms < LONGEST && !way.is_settled(now + Duration::from_millis(ms), 0.004, 0.04) {
                ms += 10;
                let at = now + Duration::from_millis(ms.saturating_sub(LATE));
                let w = self.size_track.current(at).0.x;
                let mut isle = rest(w).from(&from, way.current(at).0);
                isle.body.u = (0.0, w);
                shapes.push((ms, isle));
            }
            shapes.push((ms + 10, rest(size.x)));
            (b.isle, b.was) = (rest(size.x), Some((from, way)));
            b.until = Some(now + Duration::from_millis(ms + 10));
            return b.show(ui, &shapes, scale);
        };
        let Some(colors) = colors(&self.frame.fill) else { return Ok(()) };
        let made = (self.frame.fill.clone(), ui.glass_gen(), scale, size.y, self.frame.background_opacity, swell.up);
        let body = Body::new(RectF { x: 0.0, y: 0.0, w: size.x, h: size.y }, radius, edge(swell.up));
        let isle = Isle::new(body, &swell.foot, scale);
        let (first, last) = swell.foot.iter().filter(|p| p.1 > SEEN).fold((f32::INFINITY, 0.0_f32), |a, p| (a.0.min(p.0), a.1.max(p.0)));
        // With the lower half, whose round ends are stretched too.
        let (most, half) = (isle.most() / scale + 1.0, self.frame.rect.h * 0.5);
        let rect = RectF { x: first - 1.0, y: if swell.up { -most } else { half }, w: (last - first + 2.0).max(0.0), h: most + half };
        // It grows out of a bar at rest, or goes on from where it is.
        let was = self.bulge.as_ref().map_or_else(
            || Isle { body: isle.body, foot: isle.foot.iter().map(|p| (p.0, 0.0)).collect() },
            |b| b.isle_at(now),
        );
        let fresh = self.bulge.as_ref().is_none_or(|b| b.made != made);
        if fresh {
            if let Some(b) = self.bulge.take() { b.close(); }
            let comp = ui.compositor();
            let glass = self.glass_visual.is_some().then(|| ui.glass_brush()).flatten();
            let see_through = glass.is_some() || !matches!(self.frame.fill, Fill::Glass(_));
            let tint = comp.CreateLinearGradientBrush()?;
            tint.SetMappingMode(CompositionMappingMode::Absolute)?;
            tint.SetStartPoint(Vector2 { x: 0.0, y: HANG * scale })?;
            tint.SetEndPoint(Vector2 { x: 0.0, y: HANG * scale + size.y })?;
            for (at, c) in colors {
                let c = if see_through { c.alpha(c.a * self.frame.background_opacity) } else { c.alpha(1.0) };
                tint.ColorStops()?.Append(&comp.CreateColorGradientStopWithOffsetAndColor(at, to_ui_color(c))?)?;
            }
            let visual = pane(ui, glass.as_ref(), &tint.cast()?, self.frame.background_opacity)?;
            let path = comp.CreatePathGeometry()?;
            visual.SetClip(&comp.CreateGeometricClipWithGeometry(&path)?)?;
            let follow = comp.CreateExpressionAnimationWithExpression(h!("outer.Offset - Vector3(room, room, 0)"))?;
            follow.SetReferenceParameter(h!("outer"), &self.shell_outer)?;
            follow.SetScalarParameter(h!("room"), HANG * scale)?;
            visual.StartAnimation(h!("Offset"), &follow)?;
            self.root.Children()?.InsertAbove(&visual, &self.shadow_visual)?;
            self.bulge = Some(Bulge { visual, path, made, isle: isle.clone(), was: None, rect, until: None });
        }
        let Some(b) = &mut self.bulge else { return Ok(()) };
        let same = !fresh && b.until.is_none() && b.isle == isle;
        (b.isle, b.rect, b.until) = (isle, rect, None);
        if !same {
            let wide = size.x.max(was.body.u.1);
            b.visual.SetSize(Vector2 { x: wide + 2.0 * HANG * scale, y: size.y + 2.0 * HANG * scale })?;
            if ui.is_reduced_motion() || was.foot.len() != b.isle.foot.len() {
                b.was = None;
                b.show(ui, &[(1, b.isle.clone())], scale)?;
            } else {
                let mut way = TrackedSpring::settled(0.0);
                way.fall(Spring::Track, 1.0, now);
                b.was = Some((was, way));
                let mut shapes: Vec<_> = [0, 8, 16, 24, 40, 64, 96].into_iter()
                    .map(|ms: u64| (ms, b.isle_at(now + Duration::from_millis(ms.saturating_sub(LATE))))).collect();
                shapes.push((140, b.isle.clone()));
                b.show(ui, &shapes, scale)?;
            }
        }
        if fresh { self.ground(ui.compositor(), 1); }
        Ok(())
    }

    /// Where the foot hangs out of the frame.
    pub(super) fn hanging(&self) -> Option<RectF> {
        let (at, b) = (self.frame.rect, self.bulge.as_ref()?);
        Some(RectF { x: at.x + b.rect.x, y: at.y + b.rect.y, ..b.rect })
    }

    /// The foot is back in: the background takes over again.
    pub(super) fn end_swell(&mut self) {
        let Some(b) = self.bulge.take() else { return };
        if let Ok(comp) = self.root.Compositor() { self.ground(&comp, 1); }
        b.close();
    }
}

impl<A: Clone + PartialEq + 'static> Win<A> {
    /// The islands that frames of this window run into, and the edge of the screen they are at. They count from the
    /// next change of frames on, and at once for the frames that are there.
    pub fn islands(&self, islands: Vec<Island>, edge: Edge) {
        let mut st = self.inner.state.borrow_mut();
        if *st.islands.0 == islands && st.islands.1 == edge { return; }
        st.islands = (Rc::new(islands), edge);
        if st.frames.is_empty() { return; }
        self.inner.join_frames(&mut st);
        self.inner.sync_region(&mut st);
    }

    /// The islands whose body is in the water of this window now. Pass them to [`Self::hollow`] of theirs.
    pub fn joined(&self) -> Vec<Key> {
        let st = self.inner.state.borrow();
        if !st.visible { return vec![]; }
        st.frames.iter().flat_map(|f| f.liquid.hollow.iter().copied()).collect()
    }

    /// These frames leave their background to the window under this one.
    pub fn hollow(&self, keys: &[Key]) {
        let mut st = self.inner.state.borrow_mut();
        if st.hollow == keys { return; }
        st.hollow = keys.to_vec();
        let ms = if self.inner.ui.is_reduced_motion() { 1 } else { POUR_MS };
        for f in &mut st.frames { f.empty(self.inner.ui.compositor(), keys.contains(&f.id), ms); }
    }

    /// Stay right under these windows from now on, also when this one is raised or gets the focus. None: on top again.
    pub fn under(&self, tops: &[HWND]) {
        let was = std::mem::replace(&mut *self.inner.under.borrow_mut(), tops.to_vec());
        let after = match lowest(tops, Some(self.inner.hwnd)) {
            Some((top, true)) => top,
            None if !was.is_empty() => HWND_TOPMOST,
            _ => return,
        };
        // SAFETY: Moves a window of this thread in the stack only.
        unsafe { let _ = SetWindowPos(self.inner.hwnd, Some(after), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE); }
    }
}

/// The one of these windows that is under the others, and whether `me` is above it.
fn lowest(tops: &[HWND], me: Option<HWND>) -> Option<(HWND, bool)> {
    let (mut found, mut left, mut above) = (None, tops.len(), false);
    // SAFETY: Only reads the order of windows, and stops at the last one.
    let mut at = unsafe { GetTopWindow(None) }.ok();
    while let Some(h) = at.filter(|h| left > 0 && !h.is_invalid()) {
        above |= Some(h) == me;
        if tops.contains(&h) {
            left -= 1;
            found = Some((h, above));
        }
        // SAFETY: As above.
        at = unsafe { GetWindow(h, GW_HWNDNEXT) }.ok();
    }
    found
}

impl<A: Clone + PartialEq + 'static> WinInner<A> {
    /// For WM_WINDOWPOSCHANGING, so nothing can bring the water over the islands.
    pub(super) fn keep_under(&self, lparam: LPARAM) {
        let under = self.under.borrow();
        if under.is_empty() { return; }
        // SAFETY: Windows passes a WINDOWPOS that it reads again after the message.
        let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
        if !pos.flags.contains(SWP_NOZORDER) && let Some((top, _)) = lowest(&under, None) { pos.hwndInsertAfter = top; }
    }

    pub(super) fn join_frames(&self, st: &mut WinState<A>) {
        let (islands, edge) = st.islands.clone();
        for f in &mut st.frames { f.join(&self.ui, &islands, edge, st.scale); }
        self.run_liquid(st);
        let now = Instant::now();
        let wet = st.frames.iter().flat_map(|f| f.liquid.wet(now).chain(f.hanging())).reduce(rect_union);
        if let Some(wet) = wet { self.expand_hwnd_to_include(st, wet); }
    }

    fn run_liquid(&self, st: &mut WinState<A>) {
        let now = Instant::now();
        for f in st.frames.iter_mut().chain(&mut st.exiting_frames) { f.run(&self.ui, now); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::HWND_TOP;

    fn body(x: f32, y: f32, w: f32, h: f32, r: f32) -> Body {
        Body::new(RectF { x, y, w, h }, r, Edge::Top)
    }

    /// Height of the water in column `u`.
    fn depth(strips: &[Strip; 2], u: f32) -> f32 {
        strips.iter().flatten().filter(|c| c.0 == u).map(|c| c.2 - c.1).fold(0.0, f32::max)
    }

    /// Without the parts under the rims.
    fn water(island: &Body, frame: &Body, room: (f32, f32), reach: f32) -> [Strip; 2] {
        super::water(&Isle { body: *island, foot: vec![] }, frame, room, reach, (0.0, 0.0), 1.0)
    }

    const ALL: (f32, f32) = (f32::NEG_INFINITY, f32::INFINITY);

    #[test]
    fn an_island_over_a_panel_joins_it_and_the_water_narrows_at_its_ends() {
        let shapes = water(&body(100.0, 4.0, 120.0, 30.0, 15.0), &body(0.0, 42.0, 400.0, 300.0, 24.0), ALL, REACH);
        assert_eq!(depth(&shapes, 160.0), 8.0, "the whole gap is filled under the flat part");
        let beside = depth(&shapes, 94.0);
        assert!(beside > 0.0 && beside < 4.0, "the panel rises a little beside it: {beside}");
        assert_eq!(depth(&shapes, 60.0), 0.0, "and is flat further away");
        assert!(shapes.iter().flatten().all(|c| c.1 >= 4.0 && c.2 <= 42.0 + 24.0));
    }

    #[test]
    fn water_breaks_when_the_panel_goes_and_waits_while_it_covers_the_island() {
        let island = body(100.0, 4.0, 120.0, 30.0, 15.0);
        let at = |y| water(&island, &body(0.0, y, 400.0, 300.0, 24.0), ALL, REACH);
        assert_eq!(depth(&at(44.0), 160.0), 10.0);
        let stretched = depth(&at(47.0), 160.0);
        assert!(stretched > 0.0 && stretched < 6.5, "two drops that no longer touch: {stretched}");
        assert!(dry(&at(70.0)));
        assert!(dry(&at(4.0)));
    }

    #[test]
    fn no_points_beside_a_corner_or_a_moving_side() {
        let card = body(100.0, 42.0, 220.0, 200.0, 24.0);
        // Next to the card, under its corner only, and over its middle.
        for (x, want) in [(330.0, 0.0), (300.0, 0.0), (150.0, 1.0)] {
            assert_eq!(shared(&body(x, 4.0, 120.0, 30.0, 15.0), &card, REACH), want, "{x}");
        }
        let wide = Isle { body: body(0.0, 4.0, 420.0, 30.0, 15.0), foot: vec![] };
        let at = |side| super::water(&wide, &card, ALL, REACH, (0.0, 0.0), side);
        assert!(beside(0.0) == 1.0 && beside(EASY) == 1.0 && beside(2.0) < 0.2);
        // Caught on its way, it is as fast at the first shape as at the next ones.
        let way: Vec<_> = [(0, 100.0), (8, 102.0), (16, 118.0), (24, 134.0), (40, 134.0)].map(|(ms, x)| (ms, body(x, 42.0, 220.0, 200.0, 24.0))).into();
        assert_eq!([0, 1, 2, 3, 4].map(|i| speed(&way, i)), [2.0, 2.0, 2.0, 2.0, 0.0]);
        assert_eq!(speed(&way[..1], 0), 0.0);
        // Only what is beside the card goes down, the bridge to it stays whole.
        assert!(depth(&at(beside(2.0)), 98.0) < 0.2 * depth(&at(1.0), 98.0) + 0.01);
        assert_eq!(depth(&at(0.0), 200.0), 8.0);
    }

    #[test]
    fn a_foot_that_hangs_down_is_part_of_the_island() {
        let rest = Isle { body: body(100.0, 4.0, 150.0, 30.0, 15.0), foot: vec![] };
        let bell = |x: f32| 8.0 * (0.5 + 0.5 * (std::f32::consts::PI * ((x - 75.0) / 60.0).clamp(-1.0, 1.0)).cos());
        let isle = Isle { foot: (0..=50).map(|i| i as f32 * 3.0).map(|x| (x, bell(x))).collect(), ..rest.clone() };
        let foot = |isle: &Isle| isle.outline().iter().fold(0.0_f32, |a, p| a.max(p.1));
        assert_eq!((foot(&rest), foot(&isle)), (34.0, 42.0));
        assert_eq!(rest.outline().len(), isle.outline().len(), "one shape turns into the other point by point");
        // The rim is where the distance is 0, and the ends stay as round as they were.
        assert!(isle.outline().iter().all(|p| isle.distance(p.0, p.1).abs() < 0.05));
        assert_eq!(rest.outline()[0], isle.outline()[0]);
        // Halfway back it hangs half as deep.
        assert!((foot(&rest.from(&isle, 0.5)) - 38.0).abs() < 0.01);
        assert_eq!(rest.from(&isle, 1.0).outline(), rest.outline());
        // A card too far below the island is in reach of the foot.
        let card = body(60.0, 50.0, 230.0, 100.0, 24.0);
        let wet = |isle: &Isle| super::water(isle, &card, ALL, REACH, (0.0, 0.0), 1.0);
        assert!(depth(&wet(&rest), 176.0) < 16.0 && (depth(&wet(&isle), 176.0) - 8.0).abs() < 0.1);
    }

    #[test]
    fn a_window_with_water_stays_under_the_bar_even_when_it_is_raised() {
        let ui = Ui::new().unwrap();
        let [bar, pill, pop] = std::array::from_fn(|_| Win::<()>::new(&ui, false, |_| {}).unwrap());
        let tops = [bar.hwnd(), pill.hwnd()];
        assert!(lowest(&tops, Some(pop.hwnd())).unwrap().1, "the newest window starts on top");
        pop.under(&tops);
        assert!(!lowest(&tops, Some(pop.hwnd())).unwrap().1);
        for after in [HWND_TOP, HWND_TOPMOST] {
            // SAFETY: Raises a window of this test.
            unsafe { SetWindowPos(pop.hwnd(), Some(after), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE).unwrap(); }
            assert!(!lowest(&tops, Some(pop.hwnd())).unwrap().1, "{after:?}");
        }
        pop.under(&[]);
        assert!(lowest(&tops, Some(pop.hwnd())).unwrap().1);
    }

    #[test]
    fn a_narrow_card_has_room_for_the_whole_body_of_wide_islands() {
        let ui = Ui::new().unwrap();
        if ui.glass_brush().is_none() { return; }
        let r = |x, y, w, h| RectF { x, y, w, h };
        let glass = Fill::Glass(Box::new(Fill::Color(pilune_core::color::BLACK.alpha(0.6))));
        let islands: Vec<_> = [r(20.0, 4.0, 300.0, 30.0), r(326.0, 4.0, 400.0, 30.0)].into_iter().enumerate()
            .map(|(i, rect)| Island { id: Key::at("island", i), rect, radius: 15.0, color: pilune_core::color::BLACK, glass: true, foot: vec![] }).collect();
        let pop = Win::<()>::new(&ui, false, |_| {}).unwrap();
        pop.origin(0, 0, 1.0);
        pop.islands(islands.clone(), Edge::Top);
        let card = r(220.0, 42.0, 220.0, 200.0);
        pop.set(vec![Frame {
            id: Key::of("card"), rect: card, radius: [24.0; 4], fill: glass, shadow: Shadow::None, background_opacity: 1.0, opacity: 1.0,
            from: None, into: None, content: Node::new(Kind::Space).size(card.w, card.h), enter: None, leave: None,
        }]);
        let mut st = pop.inner.state.borrow_mut();
        assert_eq!(st.frames[0].liquid.hollow, islands.iter().map(|i| i.id).collect::<Vec<_>>());
        // What a timer does once everything rests.
        pop.inner.sync_hwnd_bounds(&mut st, true);
        let area = st.area;
        for i in islands.iter().map(|i| i.rect) {
            assert!(area.left as f32 <= i.x && area.right as f32 >= i.x + i.w && area.top as f32 <= i.y, "{i:?} is cut by {area:?}");
        }
    }

    #[test]
    fn a_shape_turns_into_the_next_one_point_by_point() {
        let island = body(100.0, 4.0, 121.0, 30.0, 15.0);
        // From the island itself, narrower than it, wider, and far away.
        let shapes: Vec<_> = [(120.0, 20.0, 80.0), (90.0, 36.0, 200.0), (0.0, 42.0, 400.0), (300.0, 200.0, 50.0)].iter()
            .map(|&(x, y, w)| water(&island, &body(x, y, w, 300.0, 24.0), ALL, REACH)).collect();
        for s in &shapes {
            let columns = |s: &[Strip; 2]| s.iter().map(|s| s.iter().map(|c| c.0).collect::<Vec<_>>()).collect::<Vec<_>>();
            assert_eq!(columns(s), columns(&shapes[0]));
            assert!(s.iter().flatten().all(|c| c.1.is_finite() && c.2 >= c.1), "{s:?}");
        }
    }

    #[test]
    fn it_goes_under_both_rims_only_where_there_is_water() {
        let (island, panel) = (body(100.0, 4.0, 120.0, 30.0, 15.0), body(0.0, 42.0, 400.0, 300.0, 24.0));
        let strips = super::water(&Isle { body: island, foot: vec![] }, &panel, ALL, REACH, TUCK, 1.0);
        let at = |s: &Strip, u: f32| *s.iter().find(|c| c.0 == u).unwrap();
        assert_eq!(at(&strips[0], 160.0), (160.0, 34.0 - TUCK.0, 42.0));
        assert_eq!(at(&strips[1], 160.0), (160.0, 34.0, 42.0 + TUCK.1));
        let far = body(0.0, 90.0, 400.0, 300.0, 24.0);
        assert!(dry(&super::water(&Isle { body: island, foot: vec![] }, &far, ALL, REACH, TUCK, 1.0)));
    }

    #[test]
    fn neighbours_split_the_water_between_them() {
        let panel = body(0.0, 42.0, 600.0, 300.0, 24.0);
        let left = water(&body(100.0, 4.0, 120.0, 30.0, 15.0), &panel, (f32::NEG_INFINITY, 223.0), REACH);
        assert!(left.iter().flatten().all(|c| c.0 <= 223.0));
        assert!(!dry(&left));
    }

    #[test]
    fn every_edge_of_the_screen_gives_the_same_shape() {
        let r = |x, y, w, h| RectF { x, y, w, h };
        let top = water(&Body::new(r(100.0, 4.0, 120.0, 30.0), 15.0, Edge::Top), &Body::new(r(0.0, 42.0, 400.0, 300.0), 24.0, Edge::Top), ALL, REACH);
        let turned = [
            (Edge::Bottom, r(100.0, -34.0, 120.0, 30.0), r(0.0, -342.0, 400.0, 300.0)),
            (Edge::Left, r(4.0, 100.0, 30.0, 120.0), r(42.0, 0.0, 300.0, 400.0)),
            (Edge::Right, r(-34.0, 100.0, 30.0, 120.0), r(-342.0, 0.0, 300.0, 400.0)),
        ];
        for (edge, island, panel) in turned {
            assert_eq!(water(&Body::new(island, 15.0, edge), &Body::new(panel, 24.0, edge), ALL, REACH), top, "{edge:?}");
        }
    }
}
