//! Minimizes windows and brings them to the front after a click, on a thread of its own.
//!
//! Each window only has one command at a time that waits for its app. After many quick clicks only the last wish is
//! kept: a slow app is not clogged
//! by dozens of commands, and no restore command comes late, when the window is maximized already, and turns it into a
//! normal one.
//! It waits until the window is no longer minimized before asking for the front.

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use pilune_core::data::WindowId;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_MOUSE, SendInput};
use windows::Win32::UI::WindowsAndMessaging::*;

/// After a command, for this long the app has to be asked whether it is done before the next one is sent.
const RECENT: Duration = Duration::from_millis(1_500);
/// However slow an app is, one wish only waits for this long.
const PATIENCE: Duration = Duration::from_millis(1_500);
/// Each question to an app waits for this long at most, so a click on another app does not have to wait.
const ASK_MS: u32 = 40;
const STEP: Duration = Duration::from_millis(8);
/// When Windows refuses to restore (an app with administrator rights) or the app does nothing for this long, it changes
/// to the way of Alt+Tab.
const REFUSED: Duration = Duration::from_millis(600);

struct Wish {
    window: WindowId,
    show: bool,
    since: Instant,
    /// When the restore command for this very wish was sent.
    sent: Option<Instant>,
}

#[derive(Default)]
struct Queue {
    pending: Vec<Wish>,
    running: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

/// The user wants this window in front (`show`) or minimized. Does not wait for the app.
pub fn ask(window: WindowId, show: bool) {
    static WISHES: OnceLock<Shared> = OnceLock::new();
    let shared = WISHES.get_or_init(Shared::default);
    let mut queue = shared.0.lock().unwrap_or_else(|e| e.into_inner());
    put(&mut queue.pending, window, show);
    if queue.running {
        shared.1.notify_one();
    } else {
        let own = shared.clone();
        queue.running = thread::Builder::new().name("raise-window".into()).spawn(move || run(&own, bring)).is_ok();
    }
}

fn put(all: &mut Vec<Wish>, window: WindowId, show: bool) {
    all.retain(|w| w.window != window);
    all.push(Wish { window, show, since: Instant::now(), sent: None });
}

fn run(shared: &Shared, bring: fn(HWND)) {
    let mut told: HashMap<WindowId, Instant> = HashMap::new();
    loop {
        let mut wish = {
            let all = shared.0.lock().unwrap_or_else(|e| e.into_inner());
            // After RECENT there is no command left to compare. The flag is cleared right under
            // the lock of the queue, so a click at the same moment always has a thread to handle it.
            let (mut all, _) = shared.1.wait_timeout_while(all, RECENT, |q| q.pending.is_empty())
                .unwrap_or_else(|e| e.into_inner());
            if all.pending.is_empty() {
                all.running = false;
                return;
            }
            all.pending.remove(0)
        };
        told.retain(|_, at| at.elapsed() < RECENT);
        if !step(&mut wish, &mut told, bring) {
            let mut all = shared.0.lock().unwrap_or_else(|e| e.into_inner());
            // There is a new click for this window, so the old wish is dropped.
            if all.pending.iter().all(|w| w.window != wish.window) {
                all.pending.push(wish);
            }
        }
    }
}

fn minimize(started: bool, fallback: impl FnOnce() -> bool) -> bool {
    started || fallback()
}

/// Take one step for this wish, where no step waits longer than `ASK_MS`. `true` means it is done or given up.
fn step(wish: &mut Wish, told: &mut HashMap<WindowId, Instant>, bring: fn(HWND)) -> bool {
    let hwnd = HWND(wish.window as *mut c_void);
    // SAFETY: Only reads the state and sends commands to the window without waiting, which Windows ignores when it is
    // closed.
    unsafe {
        if hwnd.0.is_null() || !IsWindow(Some(hwnd)).as_bool() {
            return true;
        }
        if told.contains_key(&wish.window) && wish.since.elapsed() < PATIENCE && !idle(hwnd) {
            return false;
        }
        let small = IsIconic(hwnd).as_bool();
        if !wish.show {
            if !small && minimize(ShowWindowAsync(hwnd, SW_MINIMIZE).as_bool(), || {
                PostMessageW(Some(hwnd), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0)).is_ok()
            }) {
                // Only wait for a command that Windows has accepted. UIPI may refuse both ways.
                told.insert(wish.window, Instant::now());
            }
            return true;
        }
        if small {
            let refused = match wish.sent {
                None => {
                    wish.sent = Some(Instant::now());
                    told.insert(wish.window, Instant::now());
                    !ShowWindowAsync(hwnd, SW_RESTORE).as_bool()
                }
                Some(at) => at.elapsed() > REFUSED,
            };
            if refused {
                SwitchToThisWindow(hwnd, true);
                return true;
            }
            thread::sleep(STEP);
            return false;
        }
        told.insert(wish.window, Instant::now());
        bring(hwnd);
    }
    true
}

/// Whether the app has done everything in its queue. An app that hangs, or that cannot be asked, counts as done, so
/// nobody waits for nothing.
fn idle(hwnd: HWND) -> bool {
    let asked = Instant::now();
    // SAFETY: `WM_NULL` does nothing, has a time limit, and is given up at once when the app hangs.
    let answered = unsafe { SendMessageTimeoutW(hwnd, WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG, ASK_MS, None) };
    answered.0 != 0 || asked.elapsed() < Duration::from_millis(u64::from(ASK_MS) / 2)
}

/// Bring a visible window to the front. An open dialog of the app comes up instead of the blocked main window.
fn bring(hwnd: HWND) {
    // SAFETY: Only works on an HWND that is still valid, through documented user32 functions.
    unsafe {
        let disabled = (GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_DISABLED.0) != 0;
        let popup = GetLastActivePopup(hwnd);
        let target = if disabled && !popup.0.is_null() && IsWindowVisible(popup).as_bool() { popup } else { hwnd };
        if GetForegroundWindow() == target {
            return;
        }
        // An empty mouse message makes Pilune the last one to send input. Without it, as soon as the user moves the
        // mouse to another app,
        // Windows takes back the right to bring windows to the front.
        let nudge = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        SendInput(&[nudge], size_of::<INPUT>() as i32);
        if !SetForegroundWindow(target).as_bool() && !IsIconic(target).as_bool() {
            SwitchToThisWindow(target, true);
            crate::apps::stop_flash(target);
        }
    }
}

/// Give the keyboard to the desktop, so typing does not go to a window that is no longer on screen.
pub fn desktop() {
    // SAFETY: The shell's own window, or an empty handle that Windows refuses.
    unsafe {
        let nudge = INPUT { r#type: INPUT_MOUSE, ..Default::default() };
        SendInput(&[nudge], size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(GetShellWindow());
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn minimize_fallback_only_on_refusal() {
        assert!(minimize(true, || panic!()));
        assert!(minimize(false, || true));
        assert!(!minimize(false, || false));
    }

    use super::*;
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use windows::Win32::Foundation::{GENERIC_ALL, LRESULT};
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, DESKTOP_CONTROL_FLAGS, HDESK, SetThreadDesktop};
    use windows::core::{PCWSTR, w};

    static RESIZED: AtomicU32 = AtomicU32::new(0);
    thread_local! { static SLOW: Cell<u64> = const { Cell::new(0) }; }

    unsafe extern "system" fn slow_proc(h: HWND, m: u32, wp: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_SIZE {
            RESIZED.fetch_add(1, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(SLOW.get()));
        }
        // SAFETY: Windows handles the other messages.
        unsafe { DefWindowProcW(h, m, wp, l) }
    }

    #[derive(Clone, Copy)]
    struct Desk(HDESK);
    // SAFETY: The desktop handle can be used on any thread of the process.
    unsafe impl Send for Desk {}

    fn state(w: WindowId) -> (bool, bool) {
        let h = HWND(w as *mut c_void);
        // SAFETY: Only reads the state of the test window.
        unsafe { (IsIconic(h).as_bool(), IsZoomed(h).as_bool()) }
    }

    /// The maximized window of a slow app, on a desktop of its own, so nobody sees it and it takes the keyboard from
    /// nobody.
    #[test]
    fn a_burst_of_clicks_ends_where_the_user_wants_and_stays_maximized() {
        // SAFETY: The test's own desktop, which goes away when the process ends.
        let desk = Desk(unsafe {
            CreateDesktopW(w!("PiluneThuCuaSo"), PCWSTR::null(), None, DESKTOP_CONTROL_FLAGS(0), GENERIC_ALL.0, None).unwrap()
        });
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let desk = desk;
            SLOW.set(70);
            // SAFETY: The new thread has no window yet, so it can change its desktop, and the window and the message
            // loop belong to this thread.
            unsafe {
                SetThreadDesktop(desk.0).unwrap();
                let class = WNDCLASSW { lpfnWndProc: Some(slow_proc), lpszClassName: w!("Pilune.Slow"), ..Default::default() };
                RegisterClassW(&class);
                let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_MAXIMIZE;
                let h = CreateWindowExW(WINDOW_EX_STYLE(0), class.lpszClassName, w!(""), style, 0, 0, 300, 200, None, None, None, None).unwrap();
                let _ = ShowWindow(h, SW_SHOWMAXIMIZED);
                tx.send(h.0 as WindowId).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    DispatchMessageW(&msg);
                }
            }
        });
        let window = rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(state(window), (false, true));

        let shared = Shared::default();
        let own = shared.clone();
        thread::spawn(move || {
            let desk = desk;
            // SAFETY: As above, the thread has no window yet.
            unsafe { SetThreadDesktop(desk.0).unwrap() };
            run(&own, |_| {});
        });
        let put = |shared: &Shared, window, show| {
            put(&mut shared.0.lock().unwrap().pending, window, show);
            shared.1.notify_one();
        };
        let settle = |want: (bool, bool)| {
            let end = Instant::now() + Duration::from_secs(10);
            while state(window) != want && Instant::now() < end {
                thread::sleep(Duration::from_millis(10));
            }
            // No command may come late and change a state that is right already.
            thread::sleep(Duration::from_millis(400));
            assert_eq!(state(window), want);
        };
        for clicks in [15, 16, 21] {
            RESIZED.store(0, Ordering::Relaxed);
            let from = state(window).0;
            for i in 0..clicks {
                put(&shared, window, if i % 2 == 0 { from } else { !from });
                // Quick clicks while the window still handles the first minimize or restore.
                if i == 0 {
                    let end = Instant::now() + Duration::from_secs(10);
                    while RESIZED.load(Ordering::Relaxed) == 0 {
                        assert!(Instant::now() < end, "chưa nhận WM_SIZE");
                        thread::sleep(Duration::from_millis(1));
                    }
                }
            }
            let small = if clicks % 2 == 1 { !from } else { from };
            settle((small, !small));
            assert!(RESIZED.load(Ordering::Relaxed) < clicks, "app chậm không phải làm hết từng cú bấm");
        }
        // When the last click shows the window, it has to be maximized as before.
        put(&shared, window, true);
        settle((false, true));
    }
}

#[test]
fn idle_thread_releases_queue() {
    let shared = Shared::default();
    shared.0.lock().unwrap().running = true;
    let own = shared.clone();
    let t = thread::spawn(move || run(&own, |_| {}));
    let end = Instant::now() + RECENT + Duration::from_secs(4);
    while !t.is_finished() {
        assert!(Instant::now() < end);
        thread::sleep(Duration::from_millis(20));
    }
    t.join().unwrap();
    assert!(!shared.0.lock().unwrap().running);
}
