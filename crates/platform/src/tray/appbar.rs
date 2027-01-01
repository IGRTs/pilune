//! Answers repeated questions to the taskbar directly (`SHAppBarMessage`). Some apps ask hundreds of times per second,
//! and passing each one on to Explorer costs both sides much CPU.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::UI::Shell::{
    ABM_GETAUTOHIDEBAR, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE, ABM_GETTASKBARPOS, SHLockShared, SHUnlockShared,
};

const KEEP: Duration = Duration::from_millis(250);
/// An `APPBARDATA` of 40 bytes, and then the command, the shared memory and the pid of the app that asks, with 8 bytes
/// each.
const LEN: usize = 64;
type Data = [u8; 40];

pub(super) struct Ask {
    msg: u32,
    data: Data,
    shared: HANDLE,
    pid: u32,
}

impl Ask {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != LEN {
            return None;
        }
        let int = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let shared = usize::from_le_bytes(bytes[48..56].try_into().unwrap());
        Some(Self { msg: int(40), data: bytes[..40].try_into().unwrap(), shared: HANDLE(shared as _), pid: int(56) })
    }

    fn cached(&self) -> bool {
        [ABM_GETSTATE, ABM_GETTASKBARPOS, ABM_GETAUTOHIDEBAR, ABM_GETAUTOHIDEBAREX].contains(&self.msg)
    }

    /// Run `f` on the memory that the app sent along for the result.
    fn shared<T>(&self, f: impl FnOnce(*mut Data) -> T) -> Option<T> {
        // SAFETY: The Shell of the app that asks allocated this memory and waits for our answer. It has at least one
        // `APPBARDATA`, is only used when it can be locked, and is unlocked before the answer.
        unsafe {
            let p = SHLockShared(self.shared, self.pid);
            if p.is_null() {
                return None;
            }
            let out = f(p.cast());
            let _ = SHUnlockShared(p);
            Some(out)
        }
    }
}

struct Answer {
    at: Instant,
    msg: u32,
    data: Data,
    result: isize,
    /// The data that comes back in the shared memory, which is only there for questions about the position.
    out: Option<Data>,
}

/// `SHQueryUserNotificationState` asks Explorer with this message. The test below keeps this code right.
pub(super) const ASK_BUSY: u32 = windows::Win32::UI::WindowsAndMessaging::WM_USER + 239;

/// The last answer to [`ASK_BUSY`], which is only used again for exactly the same parameters.
pub(super) struct Busy(Instant, (usize, isize), isize);

impl Busy {
    pub fn new(ask: (usize, isize), result: isize) -> Self {
        Self(Instant::now(), ask, result)
    }

    pub fn get(&self, ask: (usize, isize)) -> Option<isize> {
        (self.1 == ask && self.0.elapsed() < KEEP).then_some(self.2)
    }
}

#[derive(Default)]
pub(super) struct Cache(Vec<Answer>);

impl Cache {
    pub fn get(&self, ask: &Ask) -> Option<isize> {
        let hit = self.0.iter().find(|a| a.msg == ask.msg && a.data == ask.data && a.at.elapsed() < KEEP)?;
        if let Some(out) = hit.out {
            // SAFETY: `shared` only gives a pointer that is locked, and needs no alignment as single bytes are written.
            ask.shared(|p| unsafe { p.write_unaligned(out) })?;
        }
        Some(hit.result)
    }

    pub fn put(&mut self, ask: &Ask, result: isize) {
        // A command that changes the bar may make every old answer wrong.
        if !ask.cached() {
            self.0.clear();
            return;
        }
        self.0.retain(|a| a.at.elapsed() < KEEP && (a.msg, a.data) != (ask.msg, ask.data));
        let mut out = None;
        if ask.msg == ABM_GETTASKBARPOS {
            // SAFETY: As above, only reads the 40 bytes that Explorer has just written.
            out = ask.shared(|p| unsafe { p.read_unaligned() });
            if result == 0 || out.is_none() {
                return;
            }
        }
        if self.0.len() < 16 {
            self.0.push(Answer { at: Instant::now(), msg: ask.msg, data: ask.data, result, out });
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// How many messages the tray thread got: icons, questions to the taskbar, those answered directly, other data
/// messages, messages passed on.
static COUNTS: [AtomicU32; 5] = [const { AtomicU32::new(0) }; 5];

#[derive(Clone, Copy)]
pub(super) enum Seen { Icon, Ask, Hit, Other, Forward }

pub(super) fn seen(what: Seen) {
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

static KINDS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

pub(super) fn seen_message(m: u32) {
    if let Ok(mut kinds) = KINDS.lock() {
        *kinds.entry(m).or_default() += 1;
    }
}

/// The four message ids that reach the tray window most, with their counts.
pub fn busiest() -> Vec<(u32, u32)> {
    let mut list: Vec<_> = KINDS.lock().map(|k| k.iter().map(|(m, n)| (*m, *n)).collect()).unwrap_or_default();
    list.sort_by_key(|&(_, n)| std::cmp::Reverse(n));
    list.truncate(4);
    list
}

/// There are only counts, without app names or the content of messages.
pub fn counts() -> [u32; 5] {
    COUNTS.each_ref().map(|c| c.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::sync::mpsc;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
    use windows::Win32::UI::Shell::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    // A made-up Explorer: it counts how often it is asked, and returns another position each time.
    thread_local!(static STATE: RefCell<(Cache, u32)> = RefCell::default());

    static BUSY_ASKS: Mutex<Vec<(usize, isize)>> = Mutex::new(Vec::new());

    unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == ASK_BUSY {
            BUSY_ASKS.lock().unwrap().push((w.0, l.0));
            return LRESULT(QUNS_ACCEPTS_NOTIFICATIONS.0 as isize);
        }
        if m == WM_COPYDATA {
            // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
            let c = unsafe { &*(l.0 as *const COPYDATASTRUCT) };
            assert_eq!(c.dwData, 0);
            // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
            let ask = Ask::parse(unsafe { std::slice::from_raw_parts(c.lpData.cast::<u8>(), c.cbData as usize) }).unwrap();
            assert_eq!(ask.pid, std::process::id());
            return LRESULT(STATE.with_borrow_mut(|(cache, asked)| {
                if let Some(r) = cache.get(&ask) { return r; }
                *asked += 1;
                if ask.msg == ABM_GETTASKBARPOS {
                    // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call
                    // returns.
                    ask.shared(|p| unsafe { (&mut *p)[20..24].copy_from_slice(&(100 + *asked).to_le_bytes()) }).unwrap();
                }
                let r = 10 + *asked as isize;
                cache.put(&ask, r);
                r
            }));
        }
        // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    #[test]
    fn repeats_are_answered_here_until_the_bar_changes() {
        // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
        let desk = unsafe { CreateDesktopW(w!("PiluneCheckAppBar"), None, None, Default::default(), 0x1ff, None).unwrap() };
        let raw = desk.0 as usize;
        let (tx, rx) = mpsc::channel();
        // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
        let host = std::thread::spawn(move || unsafe {
            SetThreadDesktop(windows::Win32::System::StationsAndDesktops::HDESK(raw as _)).unwrap();
            let inst = GetModuleHandleW(None).unwrap().into();
            let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("Shell_TrayWnd"), ..Default::default() };
            RegisterClassW(&wc);
            let h = CreateWindowExW(WS_EX_TOOLWINDOW, w!("Shell_TrayWnd"), None, WS_POPUP, 1, 2, 3, 4, None, None, Some(inst), None).unwrap();
            tx.send(h.0 as usize).unwrap();
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).0 > 0 { DispatchMessageW(&m); }
            STATE.with_borrow(|s| s.1)
        });
        let h = rx.recv().unwrap();
        // SAFETY: Only uses the window and the desktop of the test, and the data lives until the call returns.
        std::thread::spawn(move || unsafe {
            SetThreadDesktop(windows::Win32::System::StationsAndDesktops::HDESK(raw as _)).unwrap();
            let ask = |msg, edge| {
                let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, uEdge: edge, ..Default::default() };
                (SHAppBarMessage(msg, &mut d), d.rc.top)
            };
            assert_eq!(ask(ABM_GETSTATE, 0).0, 11);
            assert_eq!(ask(ABM_GETSTATE, 0).0, 11);
            // The position goes through shared memory, which is new for each question.
            assert_eq!(ask(ABM_GETTASKBARPOS, 0), (12, 102));
            assert_eq!(ask(ABM_GETTASKBARPOS, 0), (12, 102));
            // Another edge is another question.
            assert_eq!(ask(ABM_GETAUTOHIDEBAR, 1).0, 13);
            assert_eq!(ask(ABM_GETAUTOHIDEBAR, 2).0, 14);
            assert_eq!(ask(ABM_GETAUTOHIDEBAR, 1).0, 13);
            // A command that changes the bar always reaches Explorer and drops every old answer.
            assert_eq!(ask(ABM_SETSTATE, 0).0, 15);
            assert_eq!(ask(ABM_GETSTATE, 0).0, 16);
            std::thread::sleep(KEEP);
            assert_eq!(ask(ABM_GETSTATE, 0).0, 17);
            // Two questions have to arrive here with the same parameters before an answer can be remembered.
            let _ = (SHQueryUserNotificationState(), SHQueryUserNotificationState());
            let asks = BUSY_ASKS.lock().unwrap().clone();
            assert!(asks.len() == 2 && asks[0] == asks[1], "{asks:x?}");
            let busy = Busy::new(asks[0], 5);
            assert_eq!(busy.get(asks[1]), Some(5));
            assert_eq!(busy.get((asks[0].0 + 1, 0)), None);
            PostMessageW(Some(HWND(h as _)), WM_QUIT, WPARAM(0), LPARAM(0)).unwrap();
        }).join().unwrap();
        assert_eq!(host.join().unwrap(), 7);
    }
}
