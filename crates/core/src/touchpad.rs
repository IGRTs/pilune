//! Precision touchpad frames. Scan times wrap in units of 100 microseconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Contact {
    pub id: u32,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    Start(usize),
    Direction(Direction),
    Step(bool),
    Tap,
    End,
    Cancel,
}

#[derive(Default)]
pub struct Recognizer {
    fingers: usize,
    origin: [Contact; 4],
    since: u16,
    last: u16,
    elapsed: u32,
    locked: bool,
    blocked: bool,
    moved: bool,
    axis: Option<Direction>,
    steps: i32,
}

impl Recognizer {
    pub fn idle(&self) -> bool {
        self.fingers == 0 && !self.blocked
    }

    // The caller filters out palms and contacts with tip switch off.
    pub fn frame(&mut self, time: u16, contacts: &[Contact], mut emit: impl FnMut(Gesture)) {
        let n = contacts.len();
        if n < 3 && self.idle() {
            return;
        }
        if self.blocked {
            if n == 0 {
                *self = Self::default();
            }
            return;
        }
        self.elapsed = self
            .elapsed
            .saturating_add(u32::from(time.wrapping_sub(self.last)));
        self.last = time;
        if n > 4 || (self.locked && n != self.fingers) || n < 3 {
            if self.locked {
                if n > self.fingers {
                    emit(Gesture::Cancel);
                } else {
                    if self.axis.is_none() && !self.moved && self.elapsed <= 2200 {
                        emit(Gesture::Tap);
                    }
                    emit(Gesture::End);
                }
            }
            *self = Self {
                blocked: n != 0,
                ..Self::default()
            };
            return;
        }
        if self.fingers != n {
            self.origin[..n].copy_from_slice(contacts);
            self.fingers = n;
            self.since = time;
            self.elapsed = 0;
            self.moved = false;
            return;
        }
        let (mut x, mut y) = (0., 0.);
        for c in contacts {
            let Some(start) = self.origin[..n].iter().find(|p| p.id == c.id) else {
                if self.locked {
                    emit(Gesture::Cancel);
                }
                self.blocked = true;
                return;
            };
            x += c.x - start.x;
            y += c.y - start.y;
        }
        x /= n as f32;
        y /= n as f32;
        self.moved |= x.hypot(y) > 2.;
        if !self.locked {
            if time.wrapping_sub(self.since) < 400 {
                return;
            }
            self.locked = true;
            emit(Gesture::Start(n));
        }
        use Direction::*;
        if self.axis.is_none()
            && (x.abs().max(y.abs()) < 4. || x.abs().max(y.abs()) < 1.35 * x.abs().min(y.abs()))
        {
            return;
        }
        let dir = *self.axis.get_or_insert_with(|| {
            if x.abs() > y.abs() {
                if x < 0. { Left } else { Right }
            } else if y < 0. {
                Up
            } else {
                Down
            }
        });
        let distance = match dir {
            Left => -x,
            Right => x,
            Up => -y,
            Down => y,
        };
        if self.steps == 0 {
            self.steps = 1;
            emit(Gesture::Direction(dir));
        }
        if distance < 1.5 {
            emit(Gesture::Cancel);
            self.blocked = true;
        } else {
            // A dead band around each boundary prevents oscillation.
            while distance >= 4. + 8. * self.steps as f32 {
                self.steps += 1;
                emit(Gesture::Step(matches!(dir, Left | Up)));
            }
            while self.steps > 1 && distance < 2. + 8. * (self.steps - 1) as f32 {
                self.steps -= 1;
                emit(Gesture::Step(matches!(dir, Right | Down)));
            }
        }
    }
}

use crate::{
    data::MediaKey,
    desks::Tile,
    msg::{Action, Hot},
};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Binding {
    Nothing,
    Switch,
    Start,
    Search,
    Control,
    Notifications,
    Clipboard,
    Tray,
    Workspace,
    Play,
    Track,
    Volume,
    Screenshot,
    Terminal,
    TaskManager,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Bindings {
    pub enabled: bool,
    pub three_horizontal: Binding,
    pub three_up: Binding,
    pub three_down: Binding,
    pub three_tap: Binding,
    pub four_horizontal: Binding,
    pub four_up: Binding,
    pub four_down: Binding,
    pub four_tap: Binding,
}

impl Default for Bindings {
    fn default() -> Self {
        use Binding::*;
        Self {
            enabled: false,
            three_horizontal: Switch,
            three_up: Start,
            three_down: Control,
            three_tap: Nothing,
            four_horizontal: Workspace,
            four_up: Notifications,
            four_down: Clipboard,
            four_tap: Nothing,
        }
    }
}

impl Bindings {
    pub fn rows(self, four: bool) -> [(&'static str, Binding); 4] {
        if four {
            [
                ("four_horizontal", self.four_horizontal),
                ("four_up", self.four_up),
                ("four_down", self.four_down),
                ("four_tap", self.four_tap),
            ]
        } else {
            [
                ("three_horizontal", self.three_horizontal),
                ("three_up", self.three_up),
                ("three_down", self.three_down),
                ("three_tap", self.three_tap),
            ]
        }
    }
    pub fn conflict(self, four: bool, windows: [bool; 4], spaces: bool) -> Option<usize> {
        if !self.enabled {
            return None;
        }
        self.rows(four).iter().enumerate().find_map(|(i, (_, b))| {
            let tap = usize::from(i == 3);
            (b.available(spaces) != Binding::Nothing && windows[2 * usize::from(four) + tap])
                .then_some(tap)
        })
    }
}

impl Binding {
    pub fn available(self, spaces: bool) -> Self {
        if self == Self::Workspace && !spaces {
            Self::Nothing
        } else {
            self
        }
    }
    pub fn action(self, back: bool) -> Option<Action> {
        use Binding::*;
        Some(Action::Hot(match self {
            Nothing => return None,
            Switch => Hot::Switch { back },
            Start => Hot::Win,
            Search => Hot::Search,
            Control => Hot::Control,
            Notifications => Hot::Notices,
            Clipboard => Hot::Clips,
            Tray => Hot::Tray,
            Workspace => Hot::Tile(if back { Tile::Previous } else { Tile::Next }),
            Play => return Some(Action::Media(MediaKey::Toggle)),
            Track => {
                return Some(Action::Media(if back {
                    MediaKey::Prev
                } else {
                    MediaKey::Next
                }));
            }
            Volume => {
                if back {
                    Hot::VolumeDown
                } else {
                    Hot::VolumeUp
                }
            }
            Screenshot => Hot::Snap,
            Terminal => Hot::Terminal,
            TaskManager => Hot::TaskManager,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Gesture::{Cancel, End, Start, Step, Tap};
    #[test]
    fn config_and_conflicts() {
        use crate::config::{Edit, Value, edit, parse};
        let text = edit(
            "[touchpad]\nenabled = true",
            &Edit::Put(
                "touchpad".into(),
                "four_tap".into(),
                Value::Text("task_manager".into()),
            ),
        )
        .unwrap();
        let b = parse(&text).unwrap().touchpad;
        assert_eq!(b.four_tap, Binding::TaskManager);
        for mask in 0..16 {
            let win = std::array::from_fn(|i| mask & (1 << i) != 0);
            assert_eq!(b.conflict(false, win, true), win[0].then_some(0));
            assert_eq!(
                b.conflict(true, win, true),
                win[2].then_some(0).or(win[3].then_some(1))
            );
            assert_eq!(Bindings::default().conflict(true, win, true), None);
        }
        let only_spaces = Bindings {
            four_up: Binding::Nothing,
            four_down: Binding::Nothing,
            enabled: true,
            ..Default::default()
        };
        assert_eq!(only_spaces.conflict(true, [true; 4], false), None);
        assert_eq!(only_spaces.conflict(true, [true; 4], true), Some(0));
        assert_eq!(b.conflict(true, [false, true, false, true], true), Some(1));
        assert_eq!(b.conflict(false, [true; 4], true), Some(0));
        assert_eq!(Bindings::default().conflict(false, [true; 4], true), None);
        assert_eq!(b.conflict(true, [false; 4], false), None);
    }
    fn feed(r: &mut Recognizer, t: u16, n: usize, x: f32, y: f32) -> Vec<Gesture> {
        let mut out = vec![];
        let points: [Contact; 5] = std::array::from_fn(|i| Contact { id: i as _, x, y });
        r.frame(t, &points[..n], |e| out.push(e));
        out
    }
    #[test]
    fn taps_across_scan_wrap_and_late_contact() {
        for n in [3, 4] {
            for dt in [40u16, 80] {
                let mut r = Recognizer::default();
                let start = 65500u16;
                for t in (0..400).step_by(dt as usize) {
                    assert!(feed(&mut r, start.wrapping_add(t), n, 0., 0.).is_empty());
                }
                assert_eq!(feed(&mut r, start.wrapping_add(400), n, 1., 0.), [Start(n)]);
                assert_eq!(
                    feed(&mut r, start.wrapping_add(400 + dt), 0, 0., 0.),
                    [Tap, End]
                );
            }
        }
        let mut r = Recognizer::default();
        feed(&mut r, 0, 3, 0., 0.);
        assert_eq!(feed(&mut r, 400, 3, 0., 0.), [Start(3)]);
        assert_eq!(feed(&mut r, 480, 4, 0., 0.), [Cancel]);
        assert!(feed(&mut r, 960, 4, 10., 0.).is_empty());
    }

    #[test]
    fn swipes() {
        for n in [3, 4] {
            for dt in [40, 80] {
                for speed in [0.1, 1.] {
                    for (x, y, d) in [
                        (1., 0., Direction::Right),
                        (-1., 0., Direction::Left),
                        (0., 1., Direction::Down),
                        (0., -1., Direction::Up),
                    ] {
                        let mut r = Recognizer::default();
                        let mut events = vec![];
                        for i in 0..=10.max((6. / speed) as u16) {
                            events.extend(feed(
                                &mut r,
                                i * dt,
                                n,
                                x * speed * i as f32,
                                y * speed * i as f32,
                            ));
                        }
                        assert_eq!(events, [Start(n), Gesture::Direction(d)]);
                        assert_eq!(feed(&mut r, 5100, n - 1, 0., 0.), [End]);
                        assert!(feed(&mut r, 6000, 3, 10., 0.).is_empty());
                    }
                }
            }
        }
    }
    #[test]
    fn two_pads_late_fourth_jitter_diagonal_and_return() {
        let (mut a, mut b) = (Recognizer::default(), Recognizer::default());
        feed(&mut a, 65500, 3, 0., 0.);
        feed(&mut a, 100, 4, 0., 0.);
        feed(&mut b, 0, 3, 0., 0.);
        assert_eq!(feed(&mut a, 500, 4, 1., 0.), [Start(4)]);
        assert_eq!(feed(&mut b, 400, 3, 8., 8.), [Start(3)]);
        assert_eq!(feed(&mut a, 600, 0, 0., 0.), [Tap, End]);
        assert_eq!(
            feed(&mut b, 600, 3, 14., 2.),
            [Gesture::Direction(Direction::Right), Step(false)]
        );
        assert_eq!(feed(&mut b, 700, 3, 6., 0.), [Step(true)]);
        assert_eq!(feed(&mut b, 800, 3, 1., 0.), [Cancel]);
    }
}
