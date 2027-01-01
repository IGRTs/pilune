//! Another program with its own `Shell_TrayWnd` (a second taskbar replacement) takes the icons that are added while its
//! window is in front. This finds the processes whose icons may have gone there, so only those are asked to send them
//! again.

use std::collections::HashSet;

/// Seconds after a process is first seen. An app may add its icon long after it starts, so it is asked more than once.
const ASK_AFTER: [u32; 4] = [2, 8, 20, 45];

struct Young {
    pid: u32,
    exe: String,
    since: u32,
    asked: usize,
}

#[derive(Default)]
pub struct Missed {
    known: HashSet<u32>,
    young: Vec<Young>,
    suspected: HashSet<u32>,
}

impl Missed {
    /// Take the running processes at the second `now`. Everything that runs is new the first time, because nothing
    /// tells which icons were lost before.
    pub fn scan(&mut self, now: u32, running: impl Iterator<Item = (u32, String)>) {
        let before = std::mem::take(&mut self.known);
        for (pid, exe) in running {
            self.known.insert(pid);
            if !before.contains(&pid) {
                self.young.push(Young { pid, exe, since: now, asked: 0 });
            }
        }
        self.young.retain(|y| self.known.contains(&y.pid));
        self.suspected.retain(|pid| self.known.contains(pid));
    }

    /// The app reported a change of an icon that is not in the list: it is asked again even when it has run for long,
    /// but only once, because some apps change their icon every second.
    pub fn suspect(&mut self, now: u32, pid: u32, exe: impl FnOnce() -> Option<String>) {
        if self.known.contains(&pid)
            && !self.young.iter().any(|y| y.pid == pid)
            && self.suspected.insert(pid)
            && let Some(exe) = exe()
        {
            self.young.push(Young { pid, exe, since: now, asked: 0 });
        }
    }

    /// The processes to ask at the second `now`.
    pub fn due(&mut self, now: u32) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for y in &mut self.young {
            let age = now.wrapping_sub(y.since);
            if ASK_AFTER.get(y.asked).is_some_and(|&at| age >= at) {
                // Times that passed while the tray was paused are joined into one.
                y.asked = ASK_AFTER.iter().filter(|&&at| age >= at).count();
                out.push((y.pid, y.exe.clone()));
            }
        }
        self.young.retain(|y| y.asked < ASK_AFTER.len());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(list: &[(u32, &str)]) -> impl Iterator<Item = (u32, String)> {
        list.iter().map(|(pid, exe)| (*pid, exe.to_string())).collect::<Vec<_>>().into_iter()
    }

    #[test]
    fn a_new_process_is_asked_a_few_times_and_then_left_alone() {
        let mut m = Missed::default();
        m.scan(0, run(&[(1, "old.exe")]));
        for now in 0..60 { m.due(now); }
        m.scan(60, run(&[(1, "old.exe"), (2, "vpn.exe")]));
        let asked: Vec<u32> = (60..200).filter(|&now| {
            m.scan(now, run(&[(1, "old.exe"), (2, "vpn.exe")]));
            let due = m.due(now);
            assert!(due.iter().all(|(pid, exe)| (*pid, exe.as_str()) == (2, "vpn.exe")));
            !due.is_empty()
        }).collect();
        assert_eq!(asked, ASK_AFTER.map(|at| 60 + at));
    }

    #[test]
    fn a_process_that_ended_is_forgotten_and_a_pause_asks_only_once() {
        let mut m = Missed::default();
        m.scan(0, run(&[(1, "a.exe"), (2, "b.exe")]));
        m.scan(1, run(&[(2, "b.exe")]));
        assert_eq!(m.due(30), [(2, "b.exe".to_string())]);
        assert!(m.due(31).is_empty());
        assert_eq!(m.due(45).len(), 1);
        assert!(m.due(500).is_empty());
    }

    #[test]
    fn a_change_of_an_unknown_icon_asks_an_old_process_again() {
        let mut m = Missed::default();
        m.scan(0, run(&[(1, "a.exe")]));
        m.due(100);
        m.suspect(100, 1, || Some("a.exe".into()));
        m.suspect(100, 9, || Some("gone.exe".into()));
        assert!(m.due(101).is_empty());
        assert_eq!(m.due(102).len(), 1);
        m.due(300);
        m.suspect(300, 1, || Some("a.exe".into()));
        assert!(m.due(400).is_empty());
    }
}
