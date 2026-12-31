use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity {
    pid: u32,
    start: u64,
    class: u32,
}
const ORIGINAL: Identity = Identity {
    pid: 7,
    start: 29,
    class: 3,
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Planned,
    Confirmed,
}
#[derive(Default)]
struct Journal {
    record: Option<(Identity, Phase)>,
}
#[derive(Default)]
struct Fake {
    gone: bool,
    reused: bool,
    new_start: bool,
    marked: bool,
    other: bool,
    unavailable: bool,
    denied: bool,
    unreadable: bool,
    hidden: bool,
    switch_on_call: bool,
    now: u64,
    due: u64,
    defer_hide: bool,
    pending: bool,
    foreign_show: bool,
    shows: usize,
    stale: std::cell::Cell<usize>,
}
impl Fake {
    fn advance(&mut self, ms: u64) {
        self.now += ms;
        if self.pending && self.now >= self.due {
            self.hidden = true;
            self.pending = false;
        }
    }
}
impl Fake {
    fn identity(&self) -> Result<Option<Identity>, ()> {
        if self.unavailable {
            return Err(());
        }
        Ok((!self.gone).then_some(Identity {
            start: ORIGINAL.start + u64::from(self.new_start),
            ..ORIGINAL
        }))
    }
}
impl Shell for Fake {
    fn mark(&mut self) -> Result<(), ()> {
        if self.denied {
            return Err(());
        }
        self.marked = true;
        Ok(())
    }
    fn marked(&self) -> Result<bool, ()> {
        if self.unreadable {
            return Err(());
        }
        Ok(self.marked && !self.reused)
    }
    fn current(&self) -> Result<bool, ()> {
        if self.unavailable {
            Err(())
        } else {
            Ok(!self.other)
        }
    }
    fn hidden(&self) -> Result<bool, ()> {
        if self.unavailable {
            Err(())
        } else {
            let left = self.stale.get();
            if self.shows > 0 && left > 0 {
                self.stale.set(left - 1);
                return Ok(true);
            }
            Ok(self.hidden || self.other)
        }
    }
    fn cloak(&mut self, on: bool) -> Result<(), ()> {
        if on && self.defer_hide {
            self.pending = true;
            return Ok(());
        }
        if !on {
            if self.switch_on_call {
                self.other = true;
            }
            self.shows += 1;
            self.foreign_show |= self.other;
            self.other = false;
        }
        self.hidden = on;
        Ok(())
    }
}
fn hide(s: &mut Fake, j: &mut Journal, kill: usize, writable: bool) -> Result<(), ()> {
    if j.record.is_some() || !writable || !s.current()? || s.hidden()? || kill == 0 {
        return Ok(());
    }
    j.record = Some((s.identity()?.ok_or(())?, Phase::Planned));
    if kill == 1 {
        return Ok(());
    }
    prepare(s)?;
    if kill == 2 {
        return Ok(());
    }
    s.cloak(true)?;
    if kill == 3 || !s.hidden()? {
        return Ok(());
    }
    j.record = Some((ORIGINAL, Phase::Confirmed));
    Ok(())
}
fn recover(s: &mut Fake, j: &mut Journal) -> Result<(), ()> {
    if !matches!(s.identity()?, Some(ORIGINAL)) || !s.marked()? {
        j.record = None;
        return Ok(());
    }
    if !s.current()? {
        return Err(());
    }
    restore_one(s, false)?;
    j.record = None;
    Ok(())
}
fn scan(s: &mut Fake) -> Result<(), ()> {
    restore_one(s, false)
}
#[test]
fn waits_for_dwm_but_gives_up_on_a_stuck_cloak() {
    for reads in [10, 100] {
        let mut window = Fake { hidden: true, marked: true, stale: reads.into(), ..Default::default() };
        assert_eq!(scan(&mut window).is_ok(), reads == 10);
        assert_eq!(window.shows, 1);
    }
}

#[test]
fn kill_matrix() {
    for kill in 0..=4 {
        for scenario in 0..=7 {
            let mut j = Journal::default();
            let mut s = Fake {
                other: scenario == 1,
                ..Fake::default()
            };
            hide(&mut s, &mut j, kill, true).unwrap();
            if scenario == 1 {
                assert!(!s.hidden && !s.marked);
            }
            match scenario {
                2 => s.other = true,
                3 => s.gone = true,
                4 => s.reused = true,
                5 => s.new_start = true,
                6 => s.unavailable = true,
                7 => {
                    s.other = true;
                    s.other = false;
                }
                _ => {}
            }
            let saved = j.record;
            let _ = recover(&mut s, &mut j);
            assert!(!s.foreign_show);
            if s.gone || s.reused || s.new_start {
                assert_eq!(s.shows, 0);
                continue;
            }
            if s.unavailable || s.other && s.marked {
                assert_eq!(saved, j.record);
                if saved.is_some() {
                    hide(&mut s, &mut j, 4, true).unwrap();
                    assert_eq!(saved, j.record);
                }
            }
            s.other = false;
            s.unavailable = false;
            recover(&mut s, &mut j).unwrap();
            assert!(!s.hidden && j.record.is_none());
        }
    }
}
#[test]
fn no_hide_without_journal_or_property() {
    let mut failed = Fake {
        unreadable: true,
        ..Fake::default()
    };
    assert!(prepare(&mut failed).is_err());
    for denied in [false, true] {
        let mut j = Journal::default();
        let mut s = Fake {
            denied,
            ..Fake::default()
        };
        let _ = hide(&mut s, &mut j, 4, denied);
        assert!(!s.hidden);
    }
}
#[test]
fn desktop_switch_is_resolved() {
    let mut j = Journal::default();
    let mut s = Fake {
        switch_on_call: true,
        ..Fake::default()
    };
    hide(&mut s, &mut j, 4, true).unwrap();
    recover(&mut s, &mut j).unwrap();
    assert!(s.foreign_show && !s.hidden && j.record.is_none());
    assert!(s.marked);
}
#[derive(Clone, Copy, Debug)]
enum Survivor {
    Worker,
    Guard,
    Restart,
}
fn late(owner: Survivor, due: u64, gap: u64, rounds: usize) -> bool {
    let mut j = Journal::default();
    let mut s = Fake {
        defer_hide: true,
        due,
        ..Fake::default()
    };
    hide(&mut s, &mut j, 3, true).unwrap();
    assert_eq!(j.record, Some((ORIGINAL, Phase::Planned)));
    if matches!(owner, Survivor::Restart) {
        j.record = None;
    }
    s.advance(0);
    let _ = recover(&mut s, &mut j);
    for _ in 0..rounds {
        s.advance(gap);
        let _ = scan(&mut s);
    }
    s.advance(due);
    // Discard the journal, then try the command and startup fallback independently.
    scan(&mut s).unwrap();
    scan(&mut s).unwrap();
    !s.hidden
}
#[test]
fn late_before_and_between_reads() {
    for owner in [Survivor::Worker, Survivor::Guard, Survivor::Restart] {
        for due in [0, 1, 999, 1_001, 2_000] {
            assert!(late(owner, due, 2_000, 1), "{owner:?} {due}");
        }
    }
}
#[test]
fn worker_event_finds_late_hide() {
    assert!(late(Survivor::Worker, 2_001, 2_000, 1));
}
#[test]
fn surviving_guard_must_not_lose_late_hide() {
    assert!(late(Survivor::Guard, 2_001, 2_000, 1));
}
#[test]
fn restart_must_not_lose_late_hide() {
    assert!(late(Survivor::Restart, 2_001, 2_000, 1));
}
#[test]
fn property_scan_finds_late_hide_after_one_minute() {
    assert!(late(Survivor::Restart, 60_001, 10_000, 6));
}

#[test]
fn visible_foreign_and_wanted_windows_are_untouched() {
    let mut s = Fake {
        marked: true,
        ..Fake::default()
    };
    scan(&mut s).unwrap();
    s.other = true;
    let _ = scan(&mut s);
    s.other = false;
    s.hidden = true;
    restore_one(&mut s, true).unwrap();
    assert_eq!(s.shows, 0);
    scan(&mut s).unwrap();
    assert_eq!(s.shows, 1);
    assert!(s.marked);
}

#[test]
fn a_new_shell_can_retry_even_after_both_guard_scans_fail() {
    let mut window = Fake {
        hidden: true,
        marked: true,
        unavailable: true,
        ..Default::default()
    };
    for _ in 0..2 {
        assert_eq!(scan(&mut window), Err(()));
        assert!(window.marked && window.hidden);
    }
    window.unavailable = false;
    window.other = true;
    scan(&mut window).unwrap();
    assert_eq!(window.shows, 0);
    window.other = false;
    scan(&mut window).unwrap();
    assert_eq!(window.shows, 1);
    assert!(!window.hidden && window.marked);
}

#[test]
fn independent_retry_does_not_wait_on_the_first_shell() {
    use std::time::Duration;
    let (tx, rx) = std::sync::mpsc::channel();
    assert_eq!(
        bounded(Duration::from_millis(20), move || rx.recv().is_ok()),
        None
    );
    assert_eq!(bounded(Duration::from_secs(2), || true), Some(true));
    let _ = tx.send(());
}
