//! The five standard springs of section 4.5, with `Period = T / (2π)` for `Windows.UI.Composition`, and the exact
//! velocity, to keep the momentum when the direction changes on the way.

use std::cell::Cell;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::{Vector2, Vector3};
use windows::Foundation::{IReference, TimeSpan};
use windows::UI::Composition::{
    Compositor, SpringScalarNaturalMotionAnimation, SpringVector2NaturalMotionAnimation,
    SpringVector3NaturalMotionAnimation,
};

thread_local! {
    /// The current motion settings on the UI thread: `(smooth, period factor)`.
    static TUNE: Cell<(bool, f32)> = const { Cell::new((false, 1.0)) };
}

/// Set the kind of motion (`smooth = true` is a damping of 1.0 that never goes past its goal) and the period factor.
pub fn set_tune(smooth: bool, period_scale: f32) {
    let scale = if period_scale.is_finite() && period_scale > 0.0 {
        period_scale
    } else {
        1.0
    };
    TUNE.with(|t| t.set((smooth, scale)));
}

pub fn tune() -> (bool, f32) {
    TUNE.with(Cell::get)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spring {
    Press,
    Slide,
    Follow,
    Open,
    Close,
    /// A scrolled list. It never goes past its goal, and it is slow enough that the notches of a wheel run together.
    Scroll,
    /// A curtain that comes down: fastest at once, then slower and slower, see [`TrackedSpring2::fall`].
    Unroll,
    /// What follows the pointer. It only takes the edge off the steps the mouse comes in.
    Track,
}

impl Spring {
    pub const fn base_params(self) -> (f32, f32) {
        match self {
            Self::Press => (0.24, 0.86),
            Self::Slide => (0.34, 0.74),
            Self::Follow => (0.50, 0.84),
            Self::Open => (0.50, 0.76),
            Self::Close => (0.34, 1.0),
            Self::Scroll => (0.55, 1.0),
            Self::Unroll => (0.30, 1.0),
            Self::Track => (0.20, 1.0),
        }
    }

    pub const fn base_max_settle_ms(self) -> u64 {
        match self {
            Self::Press => 360,
            Self::Slide => 560,
            Self::Follow => 760,
            Self::Open => 820,
            Self::Close => 620,
            Self::Scroll => 740,
            Self::Unroll => 460,
            Self::Track => 320,
        }
    }

    fn params_with(self, (smooth, scale): (bool, f32)) -> (f32, f32) {
        let (period, damping) = self.base_params();
        (period * scale, if smooth { 1.0 } else { damping })
    }

    fn max_settle_ms_with(self, (_, scale): (bool, f32)) -> u64 {
        (self.base_max_settle_ms() as f32 * scale).ceil() as u64
    }

    pub fn params(self) -> (f32, f32) {
        self.params_with(tune())
    }

    /// How fast it closes in on its goal when it falls towards it: `e^(-rate * seconds)` is left.
    pub fn rate(self) -> f32 {
        std::f32::consts::TAU / self.params().0
    }

    /// Turn the period `T` (as in `motion.js`: `omega = 2*pi/T`) into the `Period` of `Windows.UI.Composition` (`Period
    /// = T / (2*pi)`).
    pub fn composition_period(self) -> TimeSpan {
        let (period_secs, _) = self.params();
        let tau_secs = f64::from(period_secs) / std::f64::consts::TAU;
        TimeSpan {
            duration: (tau_secs * 10_000_000.0).round() as i64,
        }
    }

    pub fn scalar(
        self,
        compositor: &Compositor,
        final_value: f32,
        initial_velocity: Option<f32>,
    ) -> windows::core::Result<SpringScalarNaturalMotionAnimation> {
        let (_, damping) = self.params();
        let anim = compositor.CreateSpringScalarAnimation()?;
        anim.SetPeriod(self.composition_period())?;
        anim.SetDampingRatio(damping)?;
        let target: IReference<f32> = final_value.into();
        anim.SetFinalValue(&target)?;
        if let Some(v) = initial_velocity {
            anim.SetInitialVelocity(v)?;
        }
        Ok(anim)
    }

    pub fn vector2(
        self,
        compositor: &Compositor,
        final_value: Vector2,
        initial_velocity: Option<Vector2>,
    ) -> windows::core::Result<SpringVector2NaturalMotionAnimation> {
        let (_, damping) = self.params();
        let anim = compositor.CreateSpringVector2Animation()?;
        anim.SetPeriod(self.composition_period())?;
        anim.SetDampingRatio(damping)?;
        let target: IReference<Vector2> = final_value.into();
        anim.SetFinalValue(&target)?;
        if let Some(v) = initial_velocity {
            anim.SetInitialVelocity(v)?;
        }
        Ok(anim)
    }

    pub fn vector3(
        self,
        compositor: &Compositor,
        final_value: Vector3,
        initial_velocity: Option<Vector3>,
    ) -> windows::core::Result<SpringVector3NaturalMotionAnimation> {
        let (_, damping) = self.params();
        let anim = compositor.CreateSpringVector3Animation()?;
        anim.SetPeriod(self.composition_period())?;
        anim.SetDampingRatio(damping)?;
        let target: IReference<Vector3> = final_value.into();
        anim.SetFinalValue(&target)?;
        if let Some(v) = initial_velocity {
            anim.SetInitialVelocity(v)?;
        }
        Ok(anim)
    }

    /// The exact solution `(x(t), v(t))` of a linear spring with the starting velocity `v0`.
    pub fn sample(self, x0: f32, v0: f32, target: f32, dt_secs: f32) -> (f32, f32) {
        self.sample_with(tune(), x0, v0, target, dt_secs)
    }

    fn sample_with(
        self,
        t_cfg: (bool, f32),
        x0: f32,
        v0: f32,
        target: f32,
        dt_secs: f32,
    ) -> (f32, f32) {
        if dt_secs <= 0.0 {
            return (x0, v0);
        }
        let (period, zeta) = self.params_with(t_cfg);
        let omega = std::f32::consts::TAU / period;
        let y0 = x0 - target;
        let t = dt_secs;

        if zeta >= 1.0 - 1e-4 {
            // Critically damped: y(t) = (A + B*t) * e^(-w*t)
            let a = y0;
            let b = v0 + omega * y0;
            let e = (-omega * t).exp();
            let y = (a + b * t) * e;
            let v = (b - omega * (a + b * t)) * e;
            (target + y, v)
        } else {
            // Underdamped.
            let wd = omega * (1.0 - zeta * zeta).sqrt();
            let a = y0;
            let b = (v0 + zeta * omega * y0) / wd;
            let e = (-zeta * omega * t).exp();
            let (s, c) = (wd * t).sin_cos();
            let y = e * (a * c + b * s);
            let v = e * ((-zeta * omega * a + wd * b) * c + (-zeta * omega * b - wd * a) * s);
            (target + y, v)
        }
    }

    /// About how long it takes to settle at most, to set the timer that shrinks the window and cleans up surfaces.
    pub fn max_settle_ms(self) -> u64 {
        self.max_settle_ms_with(tune())
    }
}

/// Follows one value on a spring, to know its velocity when the direction changes on the way.
#[derive(Clone, Copy, Debug)]
pub struct TrackedSpring {
    pub x0: f32,
    pub v0: f32,
    pub target: f32,
    pub spring: Spring,
    tune: (bool, f32),
    pub started: Instant,
    settled_flag: bool,
}

impl TrackedSpring {
    pub fn settled(val: f32) -> Self {
        Self {
            x0: val,
            v0: 0.0,
            target: val,
            spring: Spring::Slide,
            tune: (false, 1.0),
            started: Instant::now() - Duration::from_secs(10),
            settled_flag: true,
        }
    }

    pub fn snap(&mut self, val: f32) {
        self.x0 = val;
        self.v0 = 0.0;
        self.target = val;
        self.settled_flag = true;
    }

    /// Go to `target` from this place and speed.
    pub fn go(&mut self, spring: Spring, (x, v): (f32, f32), target: f32, now: Instant) {
        (self.x0, self.v0, self.target, self.spring) = (x, v, target, spring);
        (self.tune, self.started, self.settled_flag) = (tune(), now, false);
    }

    pub fn current(&self, now: Instant) -> (f32, f32) {
        if self.settled_flag {
            return (self.target, 0.0);
        }
        let dt = now.saturating_duration_since(self.started).as_secs_f32();
        self.spring.sample_with(self.tune, self.x0, self.v0, self.target, dt)
    }

    pub fn retarget(&mut self, spring: Spring, new_target: f32, now: Instant) -> f32 {
        let (cur_x, cur_v) = self.current(now);
        self.x0 = cur_x;
        self.v0 = cur_v;
        self.target = new_target;
        self.spring = spring;
        self.tune = tune();
        self.started = now;
        self.settled_flag = (cur_x - new_target).abs() < 1e-3 && cur_v.abs() < 1e-2;
        cur_v
    }

    /// Like [`TrackedSpring2::fall`].
    pub fn fall(&mut self, spring: Spring, target: f32, now: Instant) -> f32 {
        self.retarget(spring, target, now);
        self.v0 = (target - self.x0) * spring.rate();
        self.v0
    }

    /// Give it a nudge and let the spring pull it back to its old goal. Returns the starting velocity.
    pub fn kick(&mut self, spring: Spring, speed: f32, now: Instant) -> f32 {
        self.retarget(spring, self.target, now);
        self.v0 += speed;
        self.settled_flag = false;
        self.v0
    }

    pub fn is_settled(&self, now: Instant, pos_eps: f32, vel_eps: f32) -> bool {
        if self.settled_flag {
            return true;
        }
        let dt = now.saturating_duration_since(self.started).as_secs_f32();
        let cap = (self.spring.max_settle_ms_with(self.tune) as f32 / 1000.0 + 1.0).max(2.0);
        if dt >= cap {
            return true;
        }
        let (x, v) = self.spring.sample_with(self.tune, self.x0, self.v0, self.target, dt);
        (x - self.target).abs() <= pos_eps && v.abs() <= vel_eps
    }

    pub fn settle_deadline(&self) -> Option<Instant> {
        if self.settled_flag {
            None
        } else {
            Some(self.started + Duration::from_millis(self.spring.max_settle_ms_with(self.tune)))
        }
    }
}

/// A short trip away from where a value rests and back, in one soft line. It starts at the place and the speed the
/// value has, so trips that follow each other quickly run together without a jolt.
#[derive(Clone, Copy, Debug)]
pub struct Bob {
    from: (f32, f32),
    /// What it is drawn to first, and where it comes to rest.
    lure: f32,
    rest: f32,
    tune: (bool, f32),
    started: Instant,
}

impl Bob {
    const SPRING: Spring = Spring::Close;
    /// For how long it is drawn away.
    const LURE: f32 = 0.1;
    /// The part of the way to the lure that it gets before it turns around.
    const REACH: f32 = 0.6;

    /// From `from`, a place and a speed, about `by` away from `rest` and back.
    pub fn new(from: (f32, f32), rest: f32, by: f32, now: Instant) -> Self {
        Self { from, lure: rest + by / Self::REACH, rest, tune: tune(), started: now }
    }

    pub fn length(&self) -> Duration {
        Duration::from_secs_f32(0.5 * self.tune.1)
    }

    /// The place and the speed at `now`.
    pub fn at(&self, now: Instant) -> (f32, f32) {
        self.after(now.saturating_duration_since(self.started))
    }

    pub fn after(&self, time: Duration) -> (f32, f32) {
        if time >= self.length() {
            return (self.rest, 0.0);
        }
        let (t, turn) = (time.as_secs_f32(), Self::LURE * self.tune.1);
        let (x, v) = Self::SPRING.sample_with(self.tune, self.from.0, self.from.1, self.lure, t.min(turn));
        if t <= turn { (x, v) } else { Self::SPRING.sample_with(self.tune, x, v, self.rest, t - turn) }
    }
}

/// Follows two values on a spring (`Offset`, `Size`, `CornerRadius`).
#[derive(Clone, Copy, Debug)]
pub struct TrackedSpring2 {
    pub x0: Vector2,
    pub v0: Vector2,
    pub target: Vector2,
    pub spring: Spring,
    tune: (bool, f32),
    pub started: Instant,
    settled_flag: bool,
}

impl TrackedSpring2 {
    pub fn settled(val: Vector2) -> Self {
        Self {
            x0: val,
            v0: Vector2::zero(),
            target: val,
            spring: Spring::Open,
            tune: (false, 1.0),
            started: Instant::now() - Duration::from_secs(10),
            settled_flag: true,
        }
    }

    pub fn snap(&mut self, val: Vector2) {
        self.x0 = val;
        self.v0 = Vector2::zero();
        self.target = val;
        self.settled_flag = true;
    }

    /// Go to `target` already at the speed that only has to fade from there on. Asked again on the way, it goes on just
    /// the same, so many small steps never slow it down, and all that do this together stay together.
    pub fn fall(&mut self, spring: Spring, target: Vector2, now: Instant) -> Vector2 {
        self.retarget(spring, target, now);
        let rate = spring.rate();
        self.v0 = Vector2 { x: (target.x - self.x0.x) * rate, y: (target.y - self.x0.y) * rate };
        self.v0
    }

    pub fn current(&self, now: Instant) -> (Vector2, Vector2) {
        if self.settled_flag {
            return (self.target, Vector2::zero());
        }
        let dt = now.saturating_duration_since(self.started).as_secs_f32();
        let (x, vx) = self.spring.sample_with(self.tune, self.x0.x, self.v0.x, self.target.x, dt);
        let (y, vy) = self.spring.sample_with(self.tune, self.x0.y, self.v0.y, self.target.y, dt);
        (Vector2 { x, y }, Vector2 { x: vx, y: vy })
    }

    pub fn retarget(&mut self, spring: Spring, new_target: Vector2, now: Instant) -> Vector2 {
        let (cur_x, cur_v) = self.current(now);
        self.x0 = cur_x;
        self.v0 = cur_v;
        self.target = new_target;
        self.spring = spring;
        self.tune = tune();
        self.started = now;
        self.settled_flag = (cur_x.x - new_target.x).abs() < 1e-3
            && (cur_x.y - new_target.y).abs() < 1e-3
            && cur_v.x.abs() < 1e-2
            && cur_v.y.abs() < 1e-2;
        cur_v
    }

    pub fn is_settled(&self, now: Instant) -> bool {
        if self.settled_flag {
            return true;
        }
        let dt = now.saturating_duration_since(self.started).as_secs_f32();
        let cap = (self.spring.max_settle_ms_with(self.tune) as f32 / 1000.0 + 1.0).max(2.0);
        if dt >= cap {
            return true;
        }
        let (p, v) = self.current(now);
        (p.x - self.target.x).abs() <= 0.25
            && (p.y - self.target.y).abs() <= 0.25
            && v.x.abs() <= 2.0
            && v.y.abs() <= 2.0
    }

    pub fn settle_deadline(&self) -> Option<Instant> {
        if self.settled_flag {
            None
        } else {
            Some(self.started + Duration::from_millis(self.spring.max_settle_ms_with(self.tune)))
        }
    }
}

/// Scale envelope for offscreen sampling of the compositor's opening animation.
pub fn opening_zoom(width_ratio: f32, height_ratio: f32) -> f32 {
    width_ratio.max(height_ratio).max(0.86 + 0.14 * width_ratio.min(height_ratio))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::Ui;

    #[test]
    fn springs_match_mockup() {
        assert_eq!(Spring::Press.params(), (0.24, 0.86));
        assert_eq!(Spring::Slide.params(), (0.34, 0.74));
        assert_eq!(Spring::Follow.params(), (0.50, 0.84));
        assert_eq!(Spring::Open.params(), (0.50, 0.76));
        assert_eq!(Spring::Close.params(), (0.34, 1.0));
    }

    #[test]
    fn composition_spring_builders_set_period_and_damping() {
        let ui = Ui::new().expect("Ui::new() phải thành công");
        let comp = ui.compositor();
        let s = Spring::Open
            .scalar(comp, 755.0, None)
            .expect("Spring::Open.scalar phải thành công");
        // 0.50 / (2*pi) = 0.079577 s -> 795_775 ticks (100 ns)
        assert!((s.Period().unwrap().duration - 795_775).abs() <= 2);
        assert!((s.DampingRatio().unwrap() - 0.76).abs() < 1e-5);

        let v = Spring::Close
            .vector2(
                comp,
                Vector2 { x: 288.0, y: 34.0 },
                Some(Vector2 { x: 10.0, y: -20.0 }),
            )
            .expect("Spring::Close.vector2 phải thành công");
        // 0.34 / (2*pi) = 0.054113 s -> 541_127 ticks (100 ns)
        assert!((v.Period().unwrap().duration - 541_127).abs() <= 2);
        assert!((v.DampingRatio().unwrap() - 1.0).abs() < 1e-5);
        assert_eq!(v.InitialVelocity().unwrap(), Vector2 { x: 10.0, y: -20.0 });
    }

    #[test]
    fn analytical_spring_converges_and_keeps_initial_velocity() {
        let (x1, v1) = Spring::Open.sample(34.0, 0.0, 755.0, 0.10);
        assert!(x1 > 34.0 && v1 > 100.0);
        // Turning around keeps the starting velocity v1 > 0: it drifts on with its momentum before it comes back.
        let (x2, v2) = Spring::Close.sample(x1, v1, 34.0, 0.008);
        assert!(x2 > x1 && v2 > 0.0, "x1={x1}, x2={x2}, v1={v1}, v2={v2}");
        let (xf, vf) = Spring::Close.sample(x1, v1, 34.0, 1.5);
        assert!((xf - 34.0).abs() < 0.1 && vf.abs() < 0.5);
    }

    #[test]
    fn falling_does_not_care_how_often_it_is_asked() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let (mut once, mut often) = (TrackedSpring::settled(0.0), TrackedSpring::settled(0.0));
        once.fall(Spring::Track, 100.0, t0);
        for ms in (0..40).step_by(4) { often.fall(Spring::Track, 100.0, at(ms)); }
        let (a, b) = (once.current(at(40)).0, often.current(at(40)).0);
        assert!((a - b).abs() < 0.1, "{a} {b}");
        assert!((a - 100.0 * (1.0 - (-0.04 * Spring::Track.rate()).exp())).abs() < 0.1);
        // It never goes past its goal.
        assert!((0..300).all(|ms| often.current(at(40 + ms)).0 <= 100.01));
    }

    #[test]
    fn tracked_spring2_retarget_preserves_momentum() {
        let t0 = Instant::now();
        let mut s = TrackedSpring2::settled(Vector2 { x: 288.0, y: 34.0 });
        s.retarget(Spring::Open, Vector2 { x: 438.0, y: 486.0 }, t0);
        let t1 = t0 + Duration::from_millis(100);
        let v_mid = s.retarget(Spring::Close, Vector2 { x: 288.0, y: 34.0 }, t1);
        assert!(v_mid.y > 500.0, "vận tốc lúc đảo chiều phải dương lớn: {}", v_mid.y);
        let (p_after, _) = s.current(t1 + Duration::from_millis(8));
        assert!(p_after.y > s.x0.y, "phải tiếp tục trôi thêm theo đà");
        assert!(s.is_settled(t1 + Duration::from_secs(2)));
    }

    #[test]
    fn spring_modes_and_speeds_scale_period_damping_and_converge() {
        struct Reset;
        impl Drop for Reset {
            fn drop(&mut self) {
                set_tune(false, 1.0);
            }
        }
        let _reset = Reset;

        let all = [Spring::Press, Spring::Slide, Spring::Follow, Spring::Open, Spring::Close, Spring::Scroll, Spring::Unroll, Spring::Track];
        for smooth in [false, true] {
            for speed in [1.35_f32, 1.0, 0.72] {
                set_tune(smooth, speed);
                for sp in all {
                    let (base_p, base_d) = sp.base_params();
                    let (p, d) = sp.params();
                    assert!((p - base_p * speed).abs() < 1e-5, "{sp:?} smooth={smooth} speed={speed}");
                    let want_d = if smooth { 1.0 } else { base_d };
                    assert!((d - want_d).abs() < 1e-5, "{sp:?} smooth={smooth} speed={speed}");

                    let ms = sp.max_settle_ms();
                    let want_ms = (sp.base_max_settle_ms() as f32 * speed).ceil() as u64;
                    assert_eq!(ms, want_ms, "{sp:?} speed={speed}");

                    // Check that every kind of spring reaches its goal, and that the smooth kind never goes past it.
                    let steps = 40;
                    for i in 1..=steps {
                        let t = (ms as f32 / 1000.0) * (i as f32 / steps as f32);
                        let (x, _) = sp.sample(0.0, 0.0, 100.0, t);
                        if smooth {
                            assert!(x <= 100.0 + 1e-3, "{sp:?} êm không được nảy quá đích: x={x} tại t={t}");
                        }
                    }
                    let (xf, vf) = sp.sample(0.0, 0.0, 100.0, ms as f32 / 1000.0);
                    assert!(
                        (xf - 100.0).abs() < 0.5 && vf.abs() < 4.0,
                        "{sp:?} smooth={smooth} speed={speed} chưa lắng tại {ms}ms: x={xf}, v={vf}"
                    );
                }
            }
        }
    }

    /// A window that is opened and closed with quick clicks: the icon never leaps, never leaves its short way and comes
    /// to rest where it was.
    #[test]
    fn quick_trips_run_together_without_a_jolt() {
        set_tune(false, 1.0);
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let one = Bob::new((0.0, 0.0), 0.0, 3.0, start);
        let top = (0..500).map(|ms| one.at(at(ms)).0).fold(0.0, f32::max);
        assert!((top - 3.0).abs() < 0.1, "{top}");

        for gap in [30, 60, 90, 150, 300] {
            let (mut bob, mut last, mut speed) = (one, 0.0, 0.0);
            for ms in 0..gap * 9 + 600 {
                if ms > 0 && ms % gap == 0 && ms / gap < 9 {
                    bob = Bob::new(bob.at(at(ms)), 0.0, if ms / gap % 2 == 1 { -2.5 } else { 3.0 }, at(ms));
                }
                let (x, v) = bob.at(at(ms));
                assert!((x - last).abs() < 0.12 && (v - speed).abs() < 5.0, "{gap} ms apart, at {ms}: {last} -> {x}, {speed} -> {v}");
                assert!((-3.5..=4.0).contains(&x), "{gap} ms apart, at {ms}: {x}");
                (last, speed) = (x, v);
            }
            assert_eq!((last, speed), (0.0, 0.0));
        }
    }
}
