//! Keep a marker after a successful show until the HWND dies or GlazeWM takes over.
//! A late Explorer request can therefore be undone without the old process or file.
use crate::{cloak, worker::Worker};
use pilune_core::data::WindowId;
use std::time::{Duration, Instant};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{IVirtualDesktopManager, VirtualDesktopManager};
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetPropW, RemovePropW, SetPropW};
use windows::core::{BOOL, PCWSTR, w};

const TAG: PCWSTR = w!("Pilune.Workspaces.Hidden.9F8E5DF0");
static SERIAL: Mutex<()> = Mutex::new(());
static WATCH: AtomicBool = AtomicBool::new(false);
static QUEUED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);
static BLOCKED: AtomicBool = AtomicBool::new(true);

trait Shell {
    fn mark(&mut self) -> Result<(), ()>;
    fn marked(&self) -> Result<bool, ()>;
    fn released(&self) -> bool;
    fn release_marker(&mut self, handoff: bool) -> Result<(), ()>;
    fn current(&self) -> Result<bool, ()>;
    fn hidden(&self) -> Result<bool, ()>;
    fn cloak(&mut self, on: bool) -> Result<(), ()>;
}

fn restore_one(s: &mut impl Shell, wanted: bool) -> Result<(), ()> {
    restore_checked(s, wanted, crate::desks::glaze_runs())
}

fn restore_checked(s: &mut impl Shell, wanted: bool, handoff: bool) -> Result<(), ()> {
    if wanted || !s.marked()? {
        return Ok(());
    }
    // A previously verified show ends our claim once another manager takes over.
    // A later cloak may now belong to GlazeWM, including on the guard's retry.
    if handoff && s.released() {
        return s.release_marker(true);
    }
    if !s.hidden()? {
        return s.release_marker(handoff);
    }
    if !s.current()? {
        return Ok(());
    }
    // A desktop switch in this interval can show the window elsewhere. Prefer visibility.
    s.cloak(false)?;
    // Explorer can acknowledge before DWM publishes the new state.
    for _ in 0..12 {
        if !s.hidden()? {
            return s.release_marker(handoff);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if s.hidden()? { Err(()) } else { s.release_marker(handoff) }
}

fn prepare(s: &mut impl Shell) -> Result<(), ()> {
    if !s.current()? || s.hidden()? {
        return Err(());
    }
    s.mark()?;
    if !s.marked()? {
        return Err(());
    }
    Ok(())
}

fn marker(id: WindowId) -> usize {
    // SAFETY: The property is a sentinel value, never a pointer to dereference.
    unsafe { GetPropW(HWND(id as _), TAG).0 as usize }
}

pub(crate) fn marked(id: WindowId) -> bool {
    matches!(marker(id), 1 | 2)
}

struct Window(WindowId);
impl Shell for Window {
    fn mark(&mut self) -> Result<(), ()> {
        // SAFETY: A fixed, non-null sentinel. Windows drops it with this HWND.
        unsafe { SetPropW(HWND(self.0 as _), TAG, Some(HANDLE(1usize as _))) }.map_err(|_| ())
    }
    fn released(&self) -> bool {
        marker(self.0) == 2
    }
    fn release_marker(&mut self, handoff: bool) -> Result<(), ()> {
        let hwnd = HWND(self.0 as _);
        // A closed or recycled handle no longer carries our original property.
        if !marked(self.0) {
            return Ok(());
        }
        if handoff {
            // SAFETY: Only remove Pilune's property from the verified HWND.
            unsafe { RemovePropW(hwnd, TAG) }.map_err(|_| ())?;
        } else if !self.released() {
            // SAFETY: A second sentinel keeps late hides recoverable under Pilune.
            unsafe { SetPropW(hwnd, TAG, Some(HANDLE(2usize as _))) }.map_err(|_| ())?;
        }
        Ok(())
    }
    fn marked(&self) -> Result<bool, ()> {
        Ok(marked(self.0))
    }
    fn current(&self) -> Result<bool, ()> {
        // SAFETY: Called in a COM apartment, with an enumerated top-level handle.
        unsafe {
            let manager: IVirtualDesktopManager =
                CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_INPROC_SERVER)
                    .map_err(|_| ())?;
            manager
                .IsWindowOnCurrentVirtualDesktop(HWND(self.0 as _))
                .map(|v| v.as_bool())
                .map_err(|_| ())
        }
    }
    fn hidden(&self) -> Result<bool, ()> {
        cloak::hidden(self.0).ok_or(())
    }
    fn cloak(&mut self, on: bool) -> Result<(), ()> {
        cloak::set(self.0, on).map_err(|_| ())
    }
}

static WANTED: Mutex<Vec<WindowId>> = Mutex::new(Vec::new());
pub(crate) fn stopping() -> bool {
    STOP.load(Ordering::Acquire) || crate::taskbar::show_requested()
}

pub(crate) fn wanted(id: WindowId) -> bool {
    !stopping() && WANTED.lock().unwrap().contains(&id) && marked(id)
}

/// Only the workspace engine may call this, after persisting its intent.
pub(crate) fn ours() -> Vec<WindowId> {
    let mut ids = WANTED.lock().unwrap();
    ids.retain(|id| marked(*id));
    ids.clone()
}

pub(crate) fn set(id: WindowId, on: bool) -> Result<(), &'static str> {
    if on {
        if !hide(id) {
            return Err("hide refused");
        }
    } else if !show(id) {
        BLOCKED.store(true, Ordering::Release);
        return Err("show pending");
    }
    cloak::coming(id, on);
    Ok(())
}

pub(crate) fn hide(id: WindowId) -> bool {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    if stopping() || BLOCKED.load(Ordering::Acquire) {
        return false;
    }
    let mut w = Window(id);
    if prepare(&mut w).is_err() {
        return false;
    }
    if stopping() {
        return false;
    }
    WATCH.store(true, Ordering::Release);
    forget(id);
    WANTED.lock().unwrap().push(id);
    if w.cloak(true).is_err() {
        forget(id);
        return false;
    }
    true
}
pub(crate) fn forget(id: WindowId) {
    WANTED.lock().unwrap().retain(|x| *x != id);
}
pub(crate) fn show(id: WindowId) -> bool {
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    forget(id);
    restore_one(&mut Window(id), false).is_ok()
}

fn windows() -> Result<Vec<WindowId>, ()> {
    unsafe extern "system" fn add(hwnd: HWND, arg: LPARAM) -> BOOL {
        let id = hwnd.0 as WindowId;
        if marked(id) {
            // SAFETY: EnumWindows calls synchronously with the list below.
            unsafe {
                (*(arg.0 as *mut Vec<WindowId>)).push(id);
            }
        }
        BOOL(1)
    }
    let mut list = Vec::new();
    // SAFETY: list lives until enumeration completes.
    unsafe { EnumWindows(Some(add), LPARAM((&raw mut list) as isize)) }.map_err(|_| ())?;
    Ok(list)
}

/// Close the hide gate before scheduling recovery off the UI thread.
pub fn schedule(worker: &Worker) {
    BLOCKED.store(true, Ordering::Release);
    worker.slow(|| {
        scan();
    });
}

pub fn scan() -> bool {
    if stopping() {
        return scan_windows();
    }
    let _lock = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    scan_windows()
}

fn scan_windows() -> bool {
    scan_report().0
}

fn scan_report() -> (bool, bool) {
    let mut cloaked = false;
    let _com = crate::icons::ComGuard::init();
    let ok = windows().is_ok_and(|ids| {
        WATCH.store(!ids.is_empty(), Ordering::Release);
        let mut ok = true;
        let handoff = crate::desks::glaze_runs();
        for id in ids {
            let mut window = Window(id);
            cloaked |= window.hidden() == Ok(true);
            if restore_checked(&mut window, wanted(id), handoff).is_err() {
                ok = false;
            }
        }
        ok
    });
    cloak::disconnect();
    BLOCKED.store(!ok, Ordering::Release);
    (ok, cloaked)
}

pub(crate) fn event(worker: &Worker) {
    if WATCH.load(Ordering::Acquire) && !QUEUED.swap(true, Ordering::AcqRel) {
        worker.run(|| {
            QUEUED.store(false, Ordering::Release);
            scan();
        });
    }
}

pub(crate) fn watching() -> bool {
    WATCH.load(Ordering::Acquire)
}

pub(crate) fn release() {
    WANTED.lock().unwrap_or_else(|e| e.into_inner()).clear();
    scan();
}

pub(crate) fn emergency() {
    STOP.store(true, Ordering::Release);
    let _ = std::thread::Builder::new()
        .name("workspace-rescue".into())
        .spawn(scan_windows);
}

pub(crate) fn shutdown() {
    // Even an unresponsive COM call must not keep the orphaned taskbar worker alive.
    STOP.store(true, Ordering::Release);
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("workspace-restore".into())
        .spawn(move || {
            scan_windows();
            let _ = tx.send(());
        });
    let _ = rx.recv_timeout(std::time::Duration::from_millis(1200));
}

fn bounded<T: Send + 'static>(
    timeout: std::time::Duration,
    job: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("workspace-scan".into())
        .spawn(move || {
            let _ = tx.send(job());
        })
        .ok()?;
    rx.recv_timeout(timeout).ok()
}

/// Guard and standalone commands have no live controller in this process. A wedged
/// Explorer proxy must not prevent a fresh apartment from trying the replacement.
pub(crate) fn guard_scan() -> Option<bool> {
    bounded(std::time::Duration::from_secs(2), scan_windows)
}

pub(crate) fn recover_after_exit(engine: bool, deadline: Instant) -> bool {
    let remaining = || deadline.saturating_duration_since(Instant::now());
    let available = remaining();
    if available.is_zero() {
        return false;
    }
    let first = bounded((available / 2).min(Duration::from_secs(2)), scan_report);
    if !engine && first == Some((true, false)) {
        return true;
    }
    // Reserve time for the second apartment even if the first one hangs.
    if first.is_some() {
        std::thread::sleep(remaining().saturating_sub(Duration::from_millis(400)).min(Duration::from_secs(2)));
    }
    !remaining().is_zero() && bounded(remaining().min(Duration::from_secs(2)), scan_windows) == Some(true)
}

#[cfg(test)]
mod tests;
