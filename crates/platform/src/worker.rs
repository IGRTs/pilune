//! The shared background thread. Everything that is read again and again runs on the same 2-second beat.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

pub const TICK: Duration = Duration::from_secs(2);

type Job = Box<dyn FnOnce() + Send>;

struct Poll {
    job: Weak<Mutex<dyn FnMut() + Send>>,
    bar_only: bool,
    every: u32,
    due: u64,
}

#[derive(Default)]
struct State {
    jobs: VecDeque<Job>,
    polls: Vec<Poll>,
    slow: VecDeque<Job>,
    slow_running: bool,
    paused: bool,
    bar_hidden: bool,
    refresh_bar: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    #[cfg(test)]
    waits: std::sync::atomic::AtomicU32,
}

// The thread only holds the queue. The last owner wakes it, so it ends after the jobs it has taken.
struct Owner {
    queue: Arc<Shared>,
}

impl Drop for Owner {
    fn drop(&mut self) {
        self.queue.state.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.queue.wake.notify_one();
    }
}

#[derive(Clone)]
pub struct Worker(Arc<Owner>);

/// Dropping a source frees its data at once, even while the computer is locked.
/// A round that has started still runs to its end, outside the lock of the queue.
pub struct PollHandle {
    _job: Arc<Mutex<dyn FnMut() + Send>>,
    _worker: Worker,
}

/// Run a job that may wait for very long on a thread of its own.
pub fn aside(job: impl FnOnce() + Send + 'static) {
    let spawned = thread::Builder::new().name("private".into()).spawn(move || {
        let _com = crate::icons::ComGuard::init();
        job();
    });
    drop(spawned);
}

impl Worker {
    #[cfg(test)]
    pub(crate) fn timed_waits(&self) -> u32 {
        self.0.queue.waits.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn start() -> Self {
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        thread::Builder::new().name("wallpaper".into()).spawn(move || run(&s)).expect("không tạo được luồng nền");
        Self(Arc::new(Owner { queue: shared }))
    }

    /// Put a short job into the queue of the background thread.
    pub fn run(&self, job: impl FnOnce() + Send + 'static) {
        self.0.queue.state.lock().unwrap().jobs.push_back(Box::new(job));
        self.0.queue.wake.notify_one();
    }

    /// Queue a long job, for example running an outside tool. Long jobs run one after another on a thread of their own,
    /// which ends by itself when there is nothing left.
    pub fn slow(&self, job: impl FnOnce() + Send + 'static) {
        let mut st = self.0.queue.state.lock().unwrap();
        st.slow.push_back(Box::new(job));
        if !std::mem::replace(&mut st.slow_running, true) {
            let s = self.0.queue.clone();
            thread::Builder::new().name("slow".into()).spawn(move || run_slow(&s)).expect("không tạo được luồng chậm");
        }
    }

    /// Run `job` at once the first time, and then again after every `every` beats of 2 seconds.
    #[must_use]
    pub fn every(&self, every: u32, job: impl FnMut() + Send + 'static) -> PollHandle {
        self.register(every, false, job)
    }

    /// Readings are only taken while the bar can be seen. Jobs like downloads and calendar reminders
    /// still run during a game, except while the computer is locked or the screen is off.
    #[must_use]
    pub(crate) fn on_bar(&self, every: u32, job: impl FnMut() + Send + 'static) -> PollHandle {
        self.register(every, true, job)
    }

    fn register(&self, every: u32, bar_only: bool, job: impl FnMut() + Send + 'static) -> PollHandle {
        let h: Arc<Mutex<dyn FnMut() + Send>> = Arc::new(Mutex::new(job));
        self.0.queue.state.lock().unwrap().polls.push(Poll {
            job: Arc::downgrade(&h),
            bar_only,
            every: every.max(1),
            due: 0,
        });
        self.0.queue.wake.notify_one();
        PollHandle { _job: h, _worker: self.clone() }
    }

    /// While the computer is locked or the screen is off every repeated job stops. The jobs in the queue still run.
    pub fn pause(&self, on: bool) {
        self.0.queue.state.lock().unwrap().paused = on;
        self.0.queue.wake.notify_one();
    }

    pub fn hide_bar(&self, hidden: bool) {
        let mut st = self.0.queue.state.lock().unwrap();
        if st.bar_hidden != hidden {
            st.bar_hidden = hidden;
            st.refresh_bar = !hidden;
            self.0.queue.wake.notify_one();
        }
    }
}

fn run(s: &Shared) {
    // Every source shares the same times. It waits straight until the next beat that has work.
    let start = Instant::now();
    loop {
        let mut st = s.state.lock().unwrap();
        loop {
            st.polls.retain(|p| p.job.strong_count() > 0);
            if !st.jobs.is_empty() {
                break;
            }
            if st.closed { return; }
            // A new repeated job runs at once, without waiting for the beat.
            if st.refresh_bar {
                for p in &mut st.polls {
                    if p.bar_only { p.due = 0; }
                }
                st.refresh_bar = false;
            }
            if !st.paused && let Some(due) = st.polls.iter()
                .filter(|p| !p.bar_only || !st.bar_hidden)
                .map(|p| p.due).min()
            {
                let next = Duration::from_secs(due * TICK.as_secs());
                let now = start.elapsed();
                if now >= next {
                    break;
                }
                #[cfg(test)]
                s.waits.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                st = s.wake.wait_timeout(st, next - now).unwrap().0;
            } else {
                st = s.wake.wait(st).unwrap();
            }
        }
        if let Some(j) = st.jobs.pop_front() {
            drop(st);
            j();
            continue;
        }
        let tick = start.elapsed().as_secs() / TICK.as_secs();
        // Taken out of the lock, so a repeated job can call the `Worker` again.
        let bar_hidden = st.bar_hidden;
        let mut polls = std::mem::take(&mut st.polls);
        drop(st);
        for p in &mut polls {
            if bar_hidden && p.bar_only { continue; }
            if p.due <= tick && let Some(job) = p.job.upgrade() {
                (job.lock().unwrap())();
                p.due = tick + u64::from(p.every);
            }
        }
        let mut st = s.state.lock().unwrap();
        polls.append(&mut st.polls);
        st.polls = polls;
    }
}

fn run_slow(s: &Shared) {
    loop {
        let job = {
            let mut st = s.state.lock().unwrap();
            match st.slow.pop_front() {
                Some(j) => j,
                None => {
                    st.slow_running = false;
                    return;
                }
            }
        };
        job();
    }
}

#[cfg(test)]
pub(crate) fn measure_poll<T>(name: &str, per_min: u64, n: u64, mut job: impl FnMut() -> T) {
    use windows::Win32::{Foundation::FILETIME, System::{Threading::{GetCurrentThread, GetThreadTimes}, WindowsProgramming::QueryThreadCycleTime}};
    let read = || {
        let mut k = FILETIME::default();
        let mut u = FILETIME::default();
        let mut cycles = 0;
        // SAFETY: Only measures the current test thread, and every output lives through the call.
        unsafe {
            let h = GetCurrentThread();
            GetThreadTimes(h, &mut FILETIME::default(), &mut FILETIME::default(), &mut k, &mut u).unwrap();
            QueryThreadCycleTime(h, &mut cycles).unwrap();
        }
        let ticks = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
        (ticks(k) + ticks(u), cycles)
    };
    std::hint::black_box(job());
    let (t, c) = read();
    let start = Instant::now();
    for _ in 0..n {
        std::hint::black_box(job());
    }
    let elapsed = start.elapsed();
    let (end, cycles) = read();
    let ns = (end - t) * 100 / n;
    eprintln!("{name}: {n} lượt / {elapsed:?}, {ns} ns CPU x {per_min} = {} ns/min, {} cycles/call", ns * per_min, (cycles - c) / n);
}

#[test]
#[ignore]
fn perf_poll_idle() {
    measure_poll("idle", 2, 100000, crate::idle::still_ms);
}

/// A full queue can drop the only exit message before we join its owner.
/// Retry only while the queue is full, never for a thread that has gone away.
pub(crate) fn post_shutdown(mut post: impl FnMut() -> windows::core::Result<()>) {
    use windows::Win32::Foundation::ERROR_NOT_ENOUGH_QUOTA;

    while let Err(e) = post() {
        if e.code() != ERROR_NOT_ENOUGH_QUOTA.to_hresult() {
            break;
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
#[ignore = "Đo chi phí xếp việc như hạn mức, không gọi dịch vụ"]
fn perf_startup_slow() {
    let worker = Worker::start();
    let (tx, rx) = std::sync::mpsc::channel();
    let start = Instant::now();
    worker.slow(move || tx.send(()).unwrap());
    eprintln!("Xếp việc chậm {:?}", start.elapsed());
    rx.recv().unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;

    #[test]
    fn full_queue_does_not_lose_shutdown() {
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::*,
        };

        thread::spawn(|| {
            // SAFETY: Only this windowless thread's own queue receives the test messages.
            unsafe {
                let id = GetCurrentThreadId();
                let mut msg = MSG::default();
                let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                while PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0)).is_ok() {}
                post_shutdown(|| {
                    let result = PostThreadMessageW(id, WM_QUIT, WPARAM(0), LPARAM(0));
                    if result.is_err() {
                        assert!(PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool());
                    }
                    result
                });
                assert!(PeekMessageW(&mut msg, None, WM_QUIT, WM_QUIT, PM_REMOVE).as_bool());
                assert_eq!(msg.message, WM_QUIT);
            }
        }).join().unwrap();
    }

    #[test]
    fn drop_releases_paused_source_and_stops_after_queued_jobs() {
        let w = Worker::start();
        let queue = Arc::downgrade(&w.0.queue);
        w.pause(true);
        let pic = Arc::new(());
        let weak = Arc::downgrade(&pic);
        let h = w.every(1, move || { std::hint::black_box(&pic); });
        drop(h);
        assert!(weak.upgrade().is_none());
        let (tx, rx) = mpsc::channel();
        w.run(move || tx.send(()).unwrap());
        drop(w);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while queue.strong_count() > 0 {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    #[ignore = "Đo số lần chờ khi toàn bộ thanh bị che trong 20 giây"]
    fn hidden_bar_waits() {
        let w = Worker::start();
        w.hide_bar(true);
        let (sample, received) = mpsc::channel();
        let _bar = w.on_bar(1, move || sample.send(()).unwrap());
        let (tx, rx) = mpsc::channel();
        let _other = w.every(5, move || tx.send(()).unwrap());
        let start = Instant::now();
        for _ in 0..3 {
            rx.recv_timeout(Duration::from_secs(14)).unwrap();
        }
        let waits = w.0.queue.waits.load(Ordering::Relaxed);
        eprintln!("3 lượt, {:?}, {waits} lần chờ", start.elapsed());
        assert!((2..=4).contains(&waits));
        assert!(received.try_recv().is_err());
        let reveal = Instant::now();
        w.hide_bar(false);
        received.recv_timeout(Duration::from_millis(500)).unwrap();
        eprintln!("Hiện lại sau {:?}", reveal.elapsed());
    }

    #[test]
    fn hidden_bar_sleeps_until_revealed_without_blocking_background_work() {
        let w = Worker::start();
        w.hide_bar(true);
        let (tx, rx) = mpsc::channel();
        let other = tx.clone();
        let _bar = w.on_bar(30, move || tx.send("bar").unwrap());
        let _background = w.every(30, move || other.send("other").unwrap());
        assert_eq!(rx.recv_timeout(TICK).unwrap(), "other");
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        w.hide_bar(false);
        assert_eq!(rx.recv_timeout(TICK).unwrap(), "bar");
        w.pause(true);
        w.hide_bar(true);
        w.hide_bar(false);
        assert!(rx.recv_timeout(Duration::from_millis(80)).is_err());
        w.pause(false);
        assert_eq!(rx.recv_timeout(TICK).unwrap(), "bar");
    }

    #[test]
    fn runs_jobs_in_order() {
        let w = Worker::start();
        let (tx, rx) = mpsc::channel();
        for i in 0..5 {
            let tx = tx.clone();
            w.run(move || tx.send(i).unwrap());
        }
        let got: Vec<i32> = (0..5).map(|_| rx.recv_timeout(Duration::from_secs(1)).unwrap()).collect();
        assert_eq!(got, [0, 1, 2, 3, 4]);
    }

    #[test]
    fn poll_runs_at_once_then_stops_when_dropped() {
        let w = Worker::start();
        let n = Arc::new(AtomicU32::new(0));
        let m = n.clone();
        let h = w.every(1, move || {
            m.fetch_add(1, Ordering::SeqCst);
        });
        thread::sleep(Duration::from_millis(200));
        assert_eq!(n.load(Ordering::SeqCst), 1);
        drop(h);
        thread::sleep(TICK + Duration::from_millis(300));
        assert_eq!(n.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn slow_job_does_not_block_quick_job() {
        let w = Worker::start();
        let (tx, rx) = mpsc::channel();
        w.slow(|| thread::sleep(Duration::from_millis(600)));
        w.run(move || tx.send(()).unwrap());
        rx.recv_timeout(Duration::from_millis(300)).unwrap();
    }
}
