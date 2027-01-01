//! Throwing an item away sideways, by dragging it or with two fingers on a touchpad. The item follows the pointer, and
//! past a third of its width, or when flicked, it flies out and its action runs. Otherwise it springs back.

use super::*;

const START_PX: f32 = 8.0;
/// Without more scrolling for this long, the fingers have left the touchpad.
const IDLE_MS: u32 = 140;
/// An item that is still there after it was thrown comes back, as its action did not remove it.
const BACK_MS: u32 = 700;

enum Phase {
    /// Pressed, and not yet known whether this is a swipe.
    Armed,
    Dragged,
    /// Two fingers on a touchpad.
    Wheel,
    Thrown,
}

pub(super) struct Swipe<A> {
    frame: Key,
    /// The layers of the item and of everything in it.
    keys: Vec<Key>,
    width: f32,
    start: (f32, f32),
    dx: f32,
    last: (f32, Instant),
    speed: f32,
    action: A,
    phase: Phase,
}

fn thrown(dx: f32, width: f32, speed: f32) -> bool {
    dx.abs() > START_PX && (dx.abs() > width * 0.32 || speed * dx.signum() > 0.55)
}

/// How much of the item is still seen when it is `dx` away.
fn seen(dx: f32, width: f32) -> f32 {
    (1.0 - dx.abs() / width.max(1.0) * 0.9).clamp(0.0, 1.0)
}

fn keys<A>(n: &Node<A>, inside: bool, item: Key, out: &mut Vec<Key>) {
    let inside = inside || n.key == Some(item);
    if inside { out.extend(n.key); }
    if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &n.kind {
        for k in kids { keys(k, inside, item, out); }
    }
}

impl<A: Clone + PartialEq + 'static> WinInner<A> {
    fn swipe_at(&self, st: &WinState<A>, x: f32, y: f32, phase: Phase) -> Option<Swipe<A>> {
        let f = self.find_frame_at(st, x, y)?;
        let item = hit::holding(&f.hit, x, y, |t| t.swipe.is_some())?;
        let mut layers = Vec::new();
        keys(&f.frame.content, false, item.key?, &mut layers);
        Some(Swipe {
            frame: f.id, keys: layers, width: item.rect.w, start: (x, y), dx: 0.0, last: (x, Instant::now()), speed: 0.0,
            action: item.swipe.clone()?, phase,
        })
    }

    fn swipe_timer(&self, ms: Option<u32>) {
        // SAFETY: A timer of our own window.
        unsafe {
            match ms {
                Some(ms) => { SetTimer(Some(self.hwnd), TIMER_SWIPE, ms, None); }
                None => { let _ = KillTimer(Some(self.hwnd), TIMER_SWIPE); }
            }
        }
    }

    pub(super) fn swipe_press(&self, st: &mut WinState<A>, x: f32, y: f32) {
        self.swipe_cancel(st);
        st.swipe = self.swipe_at(st, x, y, Phase::Armed);
    }

    /// Returns whether the item follows the pointer, and nothing else should.
    pub(super) fn swipe_move(&self, st: &mut WinState<A>, x: f32, y: f32) -> bool {
        let Some(s) = &mut st.swipe else { return false };
        let (dx, dy) = (x - s.start.0, y - s.start.1);
        match s.phase {
            Phase::Armed if dx.abs().max(dy.abs()) <= START_PX => return false,
            Phase::Armed if dx.abs() <= dy.abs() => { st.swipe = None; return false; }
            Phase::Armed => {
                s.phase = Phase::Dragged;
                self.release_active_press(st);
                self.cancel_tip(st);
                st.hovered_target = None;
                if let Some(ho) = &mut st.hover_overlay { ho.hide(self.ui.compositor(), true); }
            }
            Phase::Dragged => {}
            Phase::Wheel | Phase::Thrown => return false,
        }
        let Some(s) = &mut st.swipe else { return false };
        let ms = s.last.1.elapsed().as_secs_f32() * 1000.0;
        if ms >= 1.0 {
            s.speed = (x - s.last.0) / ms;
            s.last = (x, Instant::now());
        }
        s.dx = dx;
        self.swipe_show(st);
        true
    }

    fn swipe_show(&self, st: &mut WinState<A>) {
        let scale = st.scale;
        if let Some(s) = &st.swipe && let Some(f) = st.frames.iter_mut().find(|f| f.id == s.frame) {
            f.view.slide(self.ui.compositor(), &s.keys, s.dx * scale, seen(s.dx, s.width), false);
        }
    }

    /// The button is up, or the fingers left the touchpad. Returns what to do, and whether there was a swipe at all.
    pub(super) fn swipe_release(&self, st: &mut WinState<A>, cancel: bool) -> (Option<A>, bool) {
        let Some(s) = &mut st.swipe else { return (None, false) };
        match s.phase {
            Phase::Armed => { st.swipe = None; return (None, false); }
            Phase::Thrown => return (None, false),
            Phase::Dragged | Phase::Wheel => {}
        }
        // A pointer that rested before the button came up does not flick.
        let speed = if s.last.1.elapsed().as_millis() > 90 { 0.0 } else { s.speed };
        let out = !cancel && thrown(s.dx, s.width, speed);
        let to = if out { s.width.copysign(s.dx) } else { 0.0 };
        let (scale, still) = (st.scale, self.ui.is_reduced_motion());
        if let Some(f) = st.frames.iter_mut().find(|f| f.id == s.frame) {
            f.view.slide(self.ui.compositor(), &s.keys, to * scale, if out { 0.0 } else { 1.0 }, !still);
        }
        if out {
            s.phase = Phase::Thrown;
            self.swipe_timer(Some(BACK_MS));
            return (Some(s.action.clone()), true);
        }
        st.swipe = None;
        self.swipe_timer(None);
        (None, true)
    }

    fn swipe_cancel(&self, st: &mut WinState<A>) {
        if let Some(s) = st.swipe.take() && !matches!(s.phase, Phase::Armed) {
            self.swipe_timer(None);
            if let Some(f) = st.frames.iter_mut().find(|f| f.id == s.frame) {
                f.view.slide(self.ui.compositor(), &s.keys, 0.0, 1.0, false);
            }
        }
    }

    /// Two fingers sideways. The item goes the way the fingers go.
    pub(super) fn swipe_wheel(&self, x: f32, y: f32, delta: i32) -> Vec<Input<A>> {
        let mut st = self.state.borrow_mut();
        match &mut st.swipe {
            // The rest of the push after an item flew out belongs to nobody.
            Some(s) if matches!(s.phase, Phase::Thrown) => { self.swipe_timer(Some(BACK_MS)); return vec![]; }
            Some(s) if matches!(s.phase, Phase::Wheel) => {}
            Some(_) => return vec![],
            None => {
                let Some(s) = self.swipe_at(&st, x, y, Phase::Wheel) else { return vec![] };
                self.cancel_tip(&mut st);
                st.swipe = Some(s);
            }
        }
        let far = st.swipe.as_mut().is_some_and(|s| {
            s.dx -= delta as f32 * 0.7;
            thrown(s.dx, s.width, 0.0)
        });
        if far {
            return self.swipe_release(&mut st, false).0.into_iter().map(Input::Do).collect();
        }
        self.swipe_show(&mut st);
        self.swipe_timer(Some(IDLE_MS));
        vec![]
    }

    /// Nothing came for a while: the item goes back to its place.
    pub(super) fn swipe_tick(&self) {
        self.swipe_timer(None);
        let mut st = self.state.borrow_mut();
        let Some(s) = st.swipe.take() else { return };
        let still = self.ui.is_reduced_motion();
        if let Some(f) = st.frames.iter_mut().find(|f| f.id == s.frame) {
            f.view.slide(self.ui.compositor(), &s.keys, 0.0, 1.0, !still);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::{col, row};
    use pilune_core::color::WHITE;

    fn list(ui: &Rc<Ui>) -> Win<u32> {
        let win = Win::<u32>::new(ui, false, |_| {}).unwrap();
        win.origin(0, 0, 1.0);
        let item = |id: u32| {
            let inner = row([]).size(40.0, 40.0).bg(WHITE).key(Key::at("inner", id), Motion::Slide).on(Gesture::Click, 100 + id);
            row([inner]).size(300.0, 40.0).key(Key::at("item", id), Motion::Slide).on(Gesture::Click, 200 + id).swipe(id)
        };
        let rect = RectF { x: 0.0, y: 0.0, w: 300.0, h: 80.0 };
        win.set(vec![Frame {
            id: Key::of("list"), rect, radius: [0.0; 4], fill: Fill::Color(Color::rgb(0x101010)), shadow: Shadow::None,
            background_opacity: 1.0, opacity: 1.0, from: None, into: None, content: col([item(1), item(2)]), enter: None, leave: None,
        }]);
        win.visible(true);
        win
    }

    #[test]
    fn a_far_drag_throws_the_item_and_does_not_click_it() {
        let ui = Ui::new().unwrap();
        let win = list(&ui);
        win.inner.handle_lbutton_down(20, 60);
        assert!(win.inner.handle_mouse_move(24, 60).is_empty());
        win.inner.handle_mouse_move(80, 62);
        win.inner.handle_mouse_move(160, 62);
        assert_eq!(win.inner.handle_lbutton_up(160, 62), [Input::Do(2)]);
    }

    #[test]
    fn a_short_drag_goes_back_and_a_press_still_clicks() {
        let ui = Ui::new().unwrap();
        let win = list(&ui);
        win.inner.handle_lbutton_down(100, 20);
        win.inner.handle_mouse_move(130, 20);
        std::thread::sleep(Duration::from_millis(100));
        assert!(win.inner.handle_lbutton_up(130, 20).is_empty());
        assert!(win.inner.state.borrow().swipe.is_none());
        win.inner.handle_lbutton_down(100, 20);
        assert_eq!(win.inner.handle_lbutton_up(101, 20), [Input::Do(201)]);
    }

    #[test]
    fn two_fingers_throw_one_item_only() {
        let ui = Ui::new().unwrap();
        let win = list(&ui);
        let got: Vec<_> = (0..20).flat_map(|_| win.inner.swipe_wheel(100.0, 20.0, -30)).collect();
        assert_eq!(got, [Input::Do(1)]);
        win.inner.swipe_tick();
        assert!(win.inner.state.borrow().swipe.is_none());
    }
}
