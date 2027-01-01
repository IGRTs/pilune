use super::*;
use pilune_core::config::Edge;
use windows::Win32::UI::WindowsAndMessaging::{IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE};

#[test]
fn resize_anchors_the_bar_edge_and_clamps_the_opposite_corner() {
    let r = RectF { x: 100., y: 30., w: 646., h: 500. };
    let drag = Drag::begin(r, Edge::Top, (746., 530.), (800., 600.)).unwrap();
    assert_eq!(drag.size((980., 800.)), (800., 600.));
    assert_eq!(drag.size((700., 460.)), (554., 430.));
    assert_eq!(drag.reach(), RectF { x: -17., y: -10., w: 880., h: 680. });
    assert!(drag.cursor() == IDC_SIZENWSE);
    assert!(Drag::begin(r, Edge::Top, (101., 300.), (800., 600.)).unwrap().cursor() == IDC_SIZEWE);
    assert!(Drag::begin(r, Edge::Bottom, (420., 31.), (800., 600.)).unwrap().cursor() == IDC_SIZENS);
    assert!(Drag::begin(r, Edge::Top, (420., 31.), (800., 600.)).is_none());
}

pub(super) struct Config<A> {
    pub edge: Edge,
    pub limit: (f32, f32),
    /// Told the size on every move, then once more with `true` when the edge is let go. No size: put it back.
    pub sized: fn(u16, u16, bool) -> A,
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

    pub fn moved(self, at: (f32, f32)) -> bool {
        let ((w, h), r) = (self.size(at), self.rect);
        (w - r.w).abs() >= 1. || (h - r.h).abs() >= 1.
    }

    pub fn size(self, at: (f32, f32)) -> (f32, f32) {
        let span = |n: f32, d: f32, centered, min: f32, max: f32| (n + d * if centered { 2. } else { 1. }).max(min).min(max);
        (span(self.rect.w, self.direction.0 * (at.0 - self.origin.0), !self.edge.vertical(), 476., self.limit.0),
         span(self.rect.h, self.direction.1 * (at.1 - self.origin.1), self.edge.vertical(), 300., self.limit.1))
    }

    /// The largest area this drag may reach, with room for the shadow.
    pub fn reach(self) -> RectF {
        let (r, (w, h)) = (self.rect, self.limit);
        let along = |at: f32, n: f32, max: f32, start: bool, end: bool| {
            if start { at } else if end { at + n - max } else { at + (n - max) / 2. }
        };
        let x = along(r.x, r.w, w, self.edge == Edge::Left, self.edge == Edge::Right);
        let y = along(r.y, r.h, h, self.edge == Edge::Top, self.edge == Edge::Bottom);
        RectF { x: x - 40., y: y - 40., w: w + 80., h: h + 80. }
    }

    pub fn cursor(self) -> PCWSTR {
        match self.direction {
            (_, 0.) => IDC_SIZEWE,
            (0., _) => IDC_SIZENS,
            (x, y) if x == y => IDC_SIZENWSE,
            _ => IDC_SIZENESW,
        }
    }
}

impl<A: Clone + PartialEq + 'static> Win<A> {
    pub fn resize_edges(&self, edge: Option<Edge>, limit: (f32, f32), sized: fn(u16, u16, bool) -> A) {
        let mut st = self.inner.state.borrow_mut();
        if edge.is_none() { st.end_resize(); }
        st.resize = edge.map(|edge| Config { edge, limit, sized });
    }
}

impl<A> WinState<A> {
    pub(super) fn resize_at(&self, point: (f32, f32)) -> Option<Drag> {
        let cfg = self.resize.as_ref()?;
        Drag::begin(self.frames.first()?.frame.rect, cfg.edge, point, cfg.limit)
    }

    pub(super) fn end_resize(&mut self) -> Option<Drag> {
        self.resizing.take()
    }
}
