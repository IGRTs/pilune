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
    // The caller filters out palms and contacts with tip switch off.
    pub fn frame(&mut self, time: u16, contacts: &[Contact], mut emit: impl FnMut(Gesture)) {
        let n = contacts.len();
        if n < 3 && self.fingers == 0 && !self.blocked {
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
        } else if distance < 1.5 {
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

#[cfg(test)]
mod tests {
    use super::*;
    use Gesture::{Cancel, End, Start, Step, Tap};
    fn feed(r: &mut Recognizer, t: u16, n: usize, x: f32, y: f32) -> Vec<Gesture> {
        let mut out = vec![];
        let points: [Contact; 5] = std::array::from_fn(|i| Contact { id: i as _, x, y });
        r.frame(t, &points[..n], |e| out.push(e));
        out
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
