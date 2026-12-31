use super::*;
use pilune_core::config::Edge;

#[test]
fn resize_anchors_the_bar_edge_and_clamps_the_opposite_corner() {
    let r = RectF { x: 100., y: 30., w: 646., h: 500. };
    let drag = Drag::begin(r, Edge::Top, (746., 530.), (800., 600.)).unwrap();
    assert_eq!(drag.size((980., 800.)), (800., 600.));
    assert_eq!(drag.size((700., 460.)), (554., 430.));
    assert!(Drag::begin(r, Edge::Top, (420., 31.), (800., 600.)).is_none());
}

pub(super) struct Config<A> {
    pub edge: Edge,
    pub limit: (f32, f32),
    pub finish: fn(u16, u16) -> A,
}

#[derive(Clone, Copy)]
pub(super) struct Drag {
    rect: RectF,
    origin: (f32, f32),
    direction: (f32, f32),
    limit: (f32, f32),
    edge: Edge,
}

impl Drag {
    pub fn begin(r: RectF, edge: Edge, at: (f32, f32), limit: (f32, f32)) -> Option<Self> {
        if !hit::rect_contains(r, at.0, at.1) && (at.0 < r.x || at.1 < r.y || at.0 > r.x+r.w || at.1 > r.y+r.h) { return None; }
        let side = |v: f32, n: f32, lo, hi| {
            if v <= 7. && edge != lo { -1. } else if v >= n - 7. && edge != hi { 1. } else { 0. }
        };
        let dx = side(at.0 - r.x, r.w, Edge::Left, Edge::Right);
        let dy = side(at.1 - r.y, r.h, Edge::Top, Edge::Bottom);
        if dx == 0. && dy == 0. { return None; }
        Some(Self { rect: r, origin: at, direction: (dx, dy), limit, edge })
    }

    pub fn size(self, at: (f32, f32)) -> (f32, f32) {
        let span = |n: f32, d: f32, centered, min: f32, max: f32| (n + d * if centered { 2. } else { 1. }).max(min).min(max);
        (span(self.rect.w, self.direction.0 * (at.0 - self.origin.0), !self.edge.vertical(), 520., self.limit.0),
         span(self.rect.h, self.direction.1 * (at.1 - self.origin.1), self.edge.vertical(), 300., self.limit.1))
    }

    pub fn preview<A>(self, f: &FrameVisual<A>, scale: f32, at: (f32, f32)) {
        let r = self.rect;
        let (w, h) = self.size(at);
        let (x, y) = match self.edge {
            Edge::Top => (0.5, 0.), Edge::Bottom => (0.5, 1.),
            Edge::Left => (0., 0.5), Edge::Right => (1., 0.5),
        };
        let _ = f.root.SetCenterPoint(Vector3 { x: (r.x + r.w * x) * scale, y: (r.y + r.h * y) * scale, z: 0. });
        let _ = f.root.SetScale(Vector3 { x: w / r.w, y: h / r.h, z: 1. });
    }
}

impl<A: Clone + PartialEq + 'static> Win<A> {
    pub fn resize_edges(&self, edge: Option<Edge>, limit: (f32, f32), finish: fn(u16, u16) -> A) {
        let mut st = self.inner.state.borrow_mut();
        if edge.is_none() { st.end_resize(); }
        st.resize = edge.map(|edge| Config { edge, limit, finish });
    }
}

impl<A> WinState<A> {
    pub(super) fn resize_at(&self, point: (f32, f32)) -> Option<Drag> {
        let cfg = self.resize.as_ref()?;
        Drag::begin(self.frames.first()?.frame.rect, cfg.edge, point, cfg.limit)
    }

    pub(super) fn end_resize(&mut self) -> Option<Drag> {
        let drag = self.resizing.take()?;
        if let Some(f) = self.frames.first() {
            let _ = f.root.SetScale(Vector3 { x: 1., y: 1., z: 1. });
            let _ = f.root.SetCenterPoint(Vector3::zero());
        }
        Some(drag)
    }
}
