//! Hide the taskbar of Windows safely, keep space at the edge, and a guard that always gives the taskbar back.

use pilune_core::config::Edge;
use pilune_core::{t, tf};
use std::cell::{Cell, RefCell};
use std::env;
use std::ffi::{OsString, c_void};
use std::fs;
use std::io::{self, BufRead, Write};
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pilune_core::msg::{Emit, Event};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, RECT,
    WAIT_ABANDONED, WAIT_EVENT, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, MONITOR_DEFAULTTONEAREST, HDC, HMONITOR, MONITORINFO,
};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Console::{
    CTRL_BREAK_EVENT, CTRL_C_EVENT, CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT,
    SetConsoleCtrlHandler,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, EVENT_MODIFY_STATE, GetCurrentThreadId, INFINITE, OpenEventW, OpenProcess,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    QueryFullProcessImageNameW, ReleaseMutex, ResetEvent, SYNCHRONIZATION_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects, WaitForSingleObject,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, FOLDERID_LocalAppData, KF_FLAG_DEFAULT,
    SHAppBarMessage, SHGetKnownFolderPath,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_SHOW, EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_FOREGROUND,
    EnumWindows, GetClassNameW, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, HWND_BROADCAST,
    IsWindowVisible, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, PostMessageW, PostThreadMessageW, QS_ALLINPUT,
    RegisterClassW, RegisterWindowMessageW, SPI_SETWORKAREA, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE,
    SWP_HIDEWINDOW, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SendNotifyMessageW, SetWindowPos,
    ShowWindow, SystemParametersInfoW, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_APP, WM_CLOSE,
    WM_DISPLAYCHANGE, WM_DPICHANGED, WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC, WM_QUIT, WM_SETTINGCHANGE, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

use crate::screens::{self, Screen};

const BUSY_CODE: u8 = 23;
const LIMIT_CODE: u8 = 4;
const LOCK_NAME: PCWSTR = w!("Local\\Pilune.Guard.Lock");
const WORKER_NAME: PCWSTR = w!("Local\\Pilune.Guard.Worker");
const STOP_NAME: PCWSTR = w!("Local\\Pilune.Guard.Stop");
const BAR_CLASS: PCWSTR = w!("Pilune.Taskbar.Bar");
const GUARD_PID_ENV: &str = "PILUNE_GUARD_PID";
const APPBAR_MSG: u32 = WM_APP + 3;

static GUARD_STOP_HANDLE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static CREATED_MSG: Cell<u32> = const { Cell::new(0) };
    static REBUILD_PENDING: Cell<bool> = const { Cell::new(false) };
    static POS_PENDING: Cell<bool> = const { Cell::new(false) };
    static RECHECK: Cell<Option<Instant>> = const { Cell::new(None) };
    static TRAY_SHOWN: RefCell<Vec<HWND>> = const { RefCell::new(Vec::new()) };
}

// ---- Saving the state and limiting restarts ----

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TaskbarState {
    autohide: bool,
    work_areas: Vec<(RECT, RECT)>,
}

/// This copy was opened by the guard process, so the taskbar comes back even when it dies suddenly.
pub fn has_guard() -> bool {
    env::var(GUARD_PID_ENV).ok().and_then(|s| s.parse::<u32>().ok()).is_some_and(|pid| pid != 0)
}

fn save_state(path: &Path, s: &TaskbarState) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let areas: Vec<[i32; 8]> = s
        .work_areas
        .iter()
        .map(|(m, r)| [m.left, m.top, m.right, m.bottom, r.left, r.top, r.right, r.bottom])
        .collect();
    let f = fs::File::create(&tmp)?;
    serde_json::to_writer(&f, &(s.autohide, areas))?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)
}

fn load_state_strict(path: &Path) -> io::Result<TaskbarState> {
    let (autohide, areas): (bool, Vec<Vec<i32>>) = serde_json::from_reader(fs::File::open(path)?)?;
    if areas.is_empty() {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut work_areas = Vec::new();
    for area in areas {
        match *area.as_slice() {
            // Old versions have only the work area, and Explorer works it out again.
            [l, t, r, b] if l < r && t < b => {}
            [l, t, r, b, left, top, right, bottom]
                if l <= left && left < right && right <= r && t <= top && top < bottom && bottom <= b =>
            {
                work_areas.push((
                    RECT { left: l, top: t, right: r, bottom: b },
                    RECT { left, top, right, bottom },
                ));
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        }
    }
    Ok(TaskbarState { autohide, work_areas })
}

/// A broken state file goes back to the defaults (auto-hide off, and Explorer sets the work area), so the taskbar can
/// never stay lost.
fn load_state(path: &Path) -> TaskbarState {
    load_state_strict(path).unwrap_or_default()
}

#[derive(Default)]
struct Restarts(Vec<Instant>);

impl Restarts {
    fn allow(&mut self, now: Instant) -> bool {
        self.0
            .retain(|t| now.duration_since(*t) < Duration::from_secs(60));
        if self.0.len() >= 3 {
            return false;
        }
        self.0.push(now);
        true
    }
}

// ---- Geometry, finding conflicts and the plan for restoring ----

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reservation {
    pub display: isize,
    pub edge: Edge,
    pub thickness: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Band {
    edge: Edge,
    px: i32,
}

fn physical_height(height: f32, scale: f32) -> i32 {
    let scale = if scale.is_finite() && scale > 0. { scale } else { 1. };
    (height * scale).round().max(1.) as i32
}

fn shell_edge(edge: Edge) -> u32 {
    match edge {
        Edge::Top => ABE_TOP,
        Edge::Bottom => ABE_BOTTOM,
        Edge::Left => ABE_LEFT,
        Edge::Right => ABE_RIGHT,
    }
}

fn strip(mut r: RECT, band: Band) -> RECT {
    match band.edge {
        Edge::Top => r.bottom = r.top + band.px,
        Edge::Bottom => r.top = r.bottom - band.px,
        Edge::Left => r.right = r.left + band.px,
        Edge::Right => r.left = r.right - band.px,
    }
    r
}

// Normalize the selected edge to the top, including displays at negative coordinates.
fn upright(r: RECT, monitor: RECT, edge: Edge) -> RECT {
    let transpose = |r: RECT| RECT { left: r.top, top: r.left, right: r.bottom, bottom: r.right };
    match edge {
        Edge::Top => r,
        Edge::Bottom => flip(r, monitor),
        Edge::Left => transpose(r),
        Edge::Right => flip(transpose(r), transpose(monitor)),
    }
}

fn inset(r: RECT, monitor: RECT, edge: Edge) -> i32 {
    upright(r, monitor, edge).top - upright(monitor, monitor, edge).top
}

fn at_edge(r: RECT, monitor: RECT, band: Band) -> bool {
    inset(r, monitor, band.edge) == 0
}

fn occupied(m: RECT, work: RECT, foreign_auto: bool, trays: &[RECT]) -> bool {
    // Leave out the strip Explorer keeps on this screen, also when the taskbar is a few px taller than its space. A bar
    // stacked on top is still a conflict.
    foreign_auto || (work.top > m.top && !trays.iter().any(|r| {
        r.left <= work.left && r.right >= work.right && r.top == m.top && r.bottom >= work.top
    }))
}

fn matching_area(m: RECT, saved: &[(RECT, RECT)]) -> Option<RECT> {
    saved.iter().find_map(|&(monitor, work)| (monitor == m).then_some(work))
}

#[derive(Debug, PartialEq, Eq)]
enum Areas {
    Ready,
    Wait,
    Set(Vec<RECT>),
}

fn area_plan(screens: &[MONITORINFO], saved: &[(RECT, RECT)], elapsed: Duration) -> Areas {
    let mut wrong = Vec::new();
    for m in screens {
        if let Some(area) = matching_area(m.rcMonitor, saved)
            && area != m.rcWork
        {
            if elapsed < Duration::from_secs(1) {
                return Areas::Wait;
            }
            wrong.push(area);
        }
    }
    if wrong.is_empty() {
        Areas::Ready
    } else {
        Areas::Set(wrong)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Wake {
    LocalStop,
    Update,
    ParentExit,
    GlobalStop,
    ExplorerExit,
    Messages,
    Other,
}

fn classify_wake(result: WAIT_EVENT, has_guard: bool, watching_explorer: bool) -> Wake {
    let base = WAIT_OBJECT_0.0;
    let guard_count = if has_guard { 2 } else { 0 };
    let explorer_idx = base + 2 + guard_count;
    let msg_idx = explorer_idx + u32::from(watching_explorer);

    if result.0 == base {
        Wake::LocalStop
    } else if result.0 == base + 1 {
        Wake::Update
    } else if has_guard && result.0 == base + 2 {
        Wake::ParentExit
    } else if has_guard && result.0 == base + 3 {
        Wake::GlobalStop
    } else if watching_explorer && result.0 == explorer_idx {
        Wake::ExplorerExit
    } else if result.0 == msg_idx {
        Wake::Messages
    } else {
        Wake::Other
    }
}

fn exe_name_from_path(path: &str) -> Option<String> {
    let file = path.rsplit(['\\', '/']).next()?;
    let trimmed = file.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stem = if trimmed.len() > 4 && trimmed[trimmed.len() - 4..].eq_ignore_ascii_case(".exe") {
        &trimmed[..trimmed.len() - 4]
    } else {
        trimmed
    };
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_string())
    }
}

fn busy_reason(app: Option<&str>) -> String {
    match app {
        Some(name) if !name.is_empty() => tf!("{name} đang giữ chỗ taskbar", "{name} holds the taskbar space"),
        _ => t!("Một thanh khác đang giữ chỗ taskbar", "Another bar holds the taskbar space").to_string(),
    }
}

fn top_strip_score(win: RECT, monitor: RECT, work_top: i32) -> Option<i32> {
    let strip_h = work_top - monitor.top;
    if strip_h <= 0 || win.right <= win.left || win.bottom <= win.top {
        return None;
    }
    let overlap_w = win.right.min(monitor.right) - win.left.max(monitor.left);
    if overlap_w <= 0 {
        return None;
    }
    let win_h = win.bottom - win.top;
    if win.top < monitor.top - 4
        || win.top > work_top
        || win.bottom < monitor.top + 4
        || win.bottom > work_top + 16
        || win_h > strip_h + 32
    {
        return None;
    }
    let exact = if win.top == monitor.top && win.bottom == work_top {
        50_000
    } else {
        0
    };
    Some(exact + overlap_w)
}

// ---- Win32 handles that are always released ----

struct OwnedHandle(HANDLE);

impl OwnedHandle {
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: The OwnedHandle owns the handle, and it is closed only once, here.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// An event handle shared by the UI thread and the thread that hides the taskbar. It is closed only after the `join`.
struct SyncEvent(OwnedHandle);

// SAFETY: An event handle of the Windows kernel can safely be signaled (`SetEvent`) from another thread.
unsafe impl Send for SyncEvent {}
// SAFETY: An event handle of the Windows kernel can safely be signaled (`SetEvent`) from another thread.
unsafe impl Sync for SyncEvent {}

fn release_name(pid: u32) -> windows::core::HSTRING {
    windows::core::HSTRING::from(format!("Local\\Pilune.Release.{pid}"))
}

/// Let the independent taskbar thread return Explorer without terminating a stuck UI.
/// A recovered UI sees Hidden::stopped and can take over again.
pub fn release_unresponsive_bar(pid: u32) {
    // SAFETY: The event is scoped to the target process and this login session.
    if let Ok(h) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, &release_name(pid)) } {
        SyncEvent(OwnedHandle(h)).signal();
    }
}

impl SyncEvent {
    fn new(manual_reset: bool, name: PCWSTR) -> Result<Self, String> {
        // SAFETY: The caller keeps the optional name alive for this call.
        let h = unsafe { CreateEventW(None, manual_reset, false, name) }
            .map_err(|e| format!("CreateEventW: {e}"))?;
        Ok(Self(OwnedHandle(h)))
    }

    fn signal(&self) {
        // SAFETY: The event handle is valid for the whole life of the SyncEvent.
        unsafe {
            let _ = SetEvent(self.0.raw());
        }
    }

    fn addr(&self) -> usize {
        self.0.raw().0 as usize
    }
}

const SHOW_WORKSPACES: PCWSTR = w!(r"Local\Pilune.Workspaces.ShowAll");
const WORKSPACES_USED: PCWSTR = w!(r"Local\Pilune.Workspaces.Used");
static SHOW: std::sync::Mutex<Option<SyncEvent>> = std::sync::Mutex::new(None);

pub(crate) fn begin_workspaces() -> std::io::Result<()> {
    let signal = SyncEvent::new(true, SHOW_WORKSPACES).map_err(std::io::Error::other)?;
    // The guard retains this event across the child's exit.
    // SAFETY: Open our session event for signalling only.
    if let Ok(handle) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, WORKSPACES_USED) } {
        SyncEvent(OwnedHandle(handle)).signal();
    }
    *SHOW.lock().unwrap() = Some(signal);
    Ok(())
}

pub(crate) fn end_workspaces() {
    SHOW.lock().unwrap().take();
}

pub(crate) fn show_requested() -> bool {
    SHOW.lock().unwrap().as_ref().is_some_and(|signal| {
        // SAFETY: The mutex keeps the event alive during the nonblocking query.
        unsafe { WaitForSingleObject(signal.0.raw(), 0) == WAIT_OBJECT_0 }
    })
}

struct MutexGuard(OwnedHandle);

impl Drop for MutexGuard {
    fn drop(&mut self) {
        // SAFETY: This thread holds the mutex and releases it before the OwnedHandle closes the handle.
        unsafe {
            let _ = ReleaseMutex(self.0.raw());
        }
    }
}

fn acquire_mutex(name: PCWSTR, timeout_ms: u32) -> Result<Option<MutexGuard>, String> {
    // SAFETY: Makes or opens a named mutex in the current user session.
    let raw =
        unsafe { CreateMutexW(None, false, name) }.map_err(|e| format!("CreateMutexW: {e}"))?;
    let handle = OwnedHandle(raw);
    // SAFETY: The handle that was just made is valid, and this waits for it for at most timeout_ms.
    let wait = unsafe { WaitForSingleObject(handle.raw(), timeout_ms) };
    match wait {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Some(MutexGuard(handle))),
        WAIT_TIMEOUT => Ok(None),
        _ => Err(t!("WaitForSingleObject thất bại", "WaitForSingleObject failed").into()),
    }
}

struct CtrlGuard;

impl CtrlGuard {
    fn install(stop: HANDLE) -> Self {
        GUARD_STOP_HANDLE.store(stop.0 as usize, Ordering::Release);
        // SAFETY: ctrl_handler is static, and only sets the stop event while GUARD_STOP_HANDLE is not 0.
        unsafe {
            let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
        }
        Self
    }
}

impl Drop for CtrlGuard {
    fn drop(&mut self) {
        // SAFETY: Removes the handler and clears the handle before the stop event is closed.
        unsafe {
            let _ = SetConsoleCtrlHandler(Some(ctrl_handler), false);
        }
        GUARD_STOP_HANDLE.store(0, Ordering::Release);
    }
}

unsafe extern "system" fn ctrl_handler(ctrl_type: u32) -> BOOL {
    match ctrl_type {
        CTRL_C_EVENT | CTRL_BREAK_EVENT | CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT
        | CTRL_SHUTDOWN_EVENT => {
            let addr = GUARD_STOP_HANDLE.load(Ordering::Acquire);
            if addr != 0 {
                // SAFETY: The handle lives until the CtrlGuard is dropped.
                unsafe {
                    let _ = SetEvent(HANDLE(addr as *mut c_void));
                }
                return BOOL(1);
            }
            BOOL(0)
        }
        _ => BOOL(0),
    }
}

// ---- Win32 helpers for the taskbar and screens ----

fn state_path() -> Result<PathBuf, String> {
    // SAFETY: Copies a UTF-16 text that ends with NUL and comes from the Shell, then frees it with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None)
            .map_err(|e| format!("SHGetKnownFolderPath: {e}"))?;
        let dir = PathBuf::from(OsString::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0.cast()));
        Ok(dir.join("Pilune").join("guard.json"))
    }
}

fn process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Asks only for the right to read the path of the exe, and always closes the handle right after.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return None;
        };
        let _guard = OwnedHandle(process);
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn window_app_name(h: HWND) -> Option<String> {
    let mut pid = 0u32;
    // SAFETY: pid is a valid local variable on the stack.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    let path = process_image_path(pid)?;
    exe_name_from_path(&path)
}

fn taskbar(h: HWND) -> bool {
    is_tray(h, false)
}

fn primary(bars: &[HWND]) -> bool {
    bars.iter().any(|&h| is_tray(h, true))
}

fn is_tray(h: HWND, primary_only: bool) -> bool {
    let mut class = [0u16; 64];
    let mut pid = 0u32;
    // SAFETY: The buffer is on the stack, and only windows of explorer.exe are accepted.
    unsafe {
        let n = GetClassNameW(h, &mut class) as usize;
        let name = String::from_utf16_lossy(&class[..n]);
        if name != "Shell_TrayWnd" && (primary_only || name != "Shell_SecondaryTrayWnd") {
            return false;
        }
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    process_image_path(pid).is_some_and(|path| {
        path.rsplit('\\')
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("explorer.exe"))
    })
}

fn primary_explorer_pid(bars: &[HWND]) -> Option<u32> {
    let h = bars.iter().copied().find(|&h| is_tray(h, true))?;
    let mut pid = 0u32;
    // SAFETY: h is a Shell_TrayWnd window that was just checked, and pid is a valid local variable.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    (pid != 0).then_some(pid)
}

fn taskbars() -> Result<Vec<HWND>, String> {
    unsafe extern "system" fn collect(h: HWND, p: LPARAM) -> BOOL {
        if taskbar(h) {
            // SAFETY: EnumWindows borrows the vector while it runs on this same thread.
            unsafe { (*(p.0 as *mut Vec<HWND>)).push(h) }
        }
        BOOL(1)
    }
    let mut bars = Vec::new();
    // SAFETY: The address of bars is valid for the whole EnumWindows call.
    unsafe { EnumWindows(Some(collect), LPARAM((&raw mut bars) as isize)) }
        .map_err(|e| format!("EnumWindows: {e}"))?;
    Ok(bars)
}

fn monitors() -> Result<Vec<MONITORINFO>, String> {
    unsafe extern "system" fn collect(h: HMONITOR, _: HDC, _: *mut RECT, p: LPARAM) -> BOOL {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: GDI gives a valid h, and p points to the living vector of monitors().
        unsafe {
            if !GetMonitorInfoW(h, &mut info).as_bool() {
                return BOOL(0);
            }
            (*(p.0 as *mut Vec<MONITORINFO>)).push(info);
        }
        BOOL(1)
    }
    let mut list: Vec<MONITORINFO> = Vec::new();
    // SAFETY: EnumDisplayMonitors runs on this same thread and keeps no pointer after it returns.
    unsafe {
        EnumDisplayMonitors(None, None, Some(collect), LPARAM((&raw mut list) as isize))
            .ok()
            .map_err(|e| format!("EnumDisplayMonitors: {e}"))?;
    }
    if list.is_empty() {
        return Err(t!("Không tìm thấy màn hình nào", "No display found").into());
    }
    list.sort_by_key(|m| (m.rcMonitor.left, m.rcMonitor.top));
    Ok(list)
}

fn shell(msg: u32, data: &mut APPBARDATA) -> usize {
    data.cbSize = size_of::<APPBARDATA>() as u32;
    // SAFETY: The APPBARDATA struct was set up with a valid cbSize.
    unsafe { SHAppBarMessage(msg, data) }
}

fn auto() -> bool {
    shell(ABM_GETSTATE, &mut APPBARDATA::default()) & ABS_AUTOHIDE as usize != 0
}

fn set_auto(on: bool) -> Result<(), String> {
    if auto() != on {
        let primary_hwnd = taskbars()?
            .into_iter()
            .find(|&h| is_tray(h, true))
            .ok_or_else(|| t!("Không tìm thấy taskbar của Windows", "Windows taskbar not found").to_string())?;
        let mut d = APPBARDATA {
            hWnd: primary_hwnd,
            lParam: LPARAM(if on { ABS_AUTOHIDE as isize } else { 0 }),
            ..Default::default()
        };
        shell(ABM_SETSTATE, &mut d);
    }
    Ok(())
}

fn visible(h: HWND) -> bool {
    // SAFETY: The window handle comes from the current enumeration.
    unsafe { IsWindowVisible(h).as_bool() }
}

fn snapshot(ms: &[MONITORINFO]) -> TaskbarState {
    TaskbarState {
        autohide: auto(),
        work_areas: ms.iter().map(|m| (m.rcMonitor, m.rcWork)).collect(),
    }
}

/// Mirrored at the middle of the screen, so the bottom edge is looked at like the top one.
fn flip(r: RECT, monitor: RECT) -> RECT {
    let sum = monitor.top + monitor.bottom;
    RECT { top: sum - r.bottom, bottom: sum - r.top, ..r }
}

fn foreign_bar(h: HWND, bars: &[HWND], own: &[HWND], is_taskbar: impl Fn(HWND) -> bool) -> Option<HWND> {
    // Explorer can have made another bar after they were listed.
    (!h.0.is_null() && !bars.contains(&h) && !own.contains(&h) && !is_taskbar(h)).then_some(h)
}

fn foreign_autohide(monitor: RECT, edge: Edge, bars: &[HWND], own: &[HWND]) -> Option<HWND> {
    let mut d = APPBARDATA {
        rc: monitor,
        uEdge: shell_edge(edge),
        ..Default::default()
    };
    let h = shell(ABM_GETAUTOHIDEBAREX, &mut d);
    foreign_bar(HWND(h as *mut c_void), bars, own, taskbar)
}

/// Identify the app occupying the selected edge of the work area.
fn find_occupying_app(
    monitor: RECT,
    work: RECT,
    edge: Edge,
    autohide_hwnd: Option<HWND>,
    own: &[HWND],
) -> Option<String> {
    if let Some(h) = autohide_hwnd
        && let Some(name) = window_app_name(h)
    {
        return Some(name);
    }
    struct Search<'a> {
        monitor: RECT,
        work_top: i32,
        edge: Edge,
        own: &'a [HWND],
        best: Option<(i32, HWND)>,
    }
    unsafe extern "system" fn inspect(h: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam points to the Search on the stack of find_occupying_app().
        let s = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        if s.own.contains(&h) || taskbar(h) {
            return BOOL(1);
        }
        let mut r = RECT::default();
        // SAFETY: Reads the rectangle of a window from a handle given by EnumWindows.
        let ok = unsafe { GetWindowRect(h, &mut r).is_ok() };
        if !ok {
            return BOOL(1);
        }
        r = upright(r, s.monitor, s.edge);
        if let Some(mut score) = top_strip_score(r, upright(s.monitor, s.monitor, s.edge), s.work_top) {
            if visible(h) {
                score += 10_000;
            }
            if s.best.is_none_or(|(best_score, _)| score > best_score) {
                s.best = Some((score, h));
            }
        }
        BOOL(1)
    }
    let mut search = Search {
        monitor,
        work_top: upright(work, monitor, edge).top.max(upright(monitor, monitor, edge).top + 1),
        edge,
        own,
        best: None,
    };
    // SAFETY: search lives for the whole EnumWindows call.
    let _ = unsafe { EnumWindows(Some(inspect), LPARAM((&raw mut search) as isize)) };
    let (_, hwnd) = search.best?;
    window_app_name(hwnd)
}

/// The right work area of this screen when the space at its edge belongs to no bar of Pilune or of another app, or
/// `None` when nothing is left over. `held` is the top and bottom edge that Pilune keeps.
fn without_leftovers(monitor: RECT, work: RECT, held: [bool; 4], occupied: impl Fn(Edge) -> bool) -> Option<RECT> {
    let mut fixed = work;
    if work.top > monitor.top && !held[0] && !occupied(Edge::Top) {
        fixed.top = monitor.top;
    }
    if work.bottom < monitor.bottom && !held[1] && !occupied(Edge::Bottom) {
        fixed.bottom = monitor.bottom;
    }
    if work.left > monitor.left && !held[2] && !occupied(Edge::Left) {
        fixed.left = monitor.left;
    }
    if work.right < monitor.right && !held[3] && !occupied(Edge::Right) {
        fixed.right = monitor.right;
    }
    (fixed != work).then_some(fixed)
}

/// Whether a bar is shown in the strip between the edge of the screen and `work`. A bar left by an old copy of Pilune
/// is closed right away.
fn strip_in_use(monitor: RECT, work: RECT, edge: Edge, own: &[HWND]) -> bool {
    if foreign_autohide(monitor, edge, &[], own).is_some() { return true; }
    struct Search<'a> {
        monitor: RECT,
        work_top: i32,
        edge: Edge,
        own: &'a [HWND],
        used: bool,
    }
    unsafe extern "system" fn inspect(h: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: lparam points to the Search on the stack of strip_in_use().
        let s = unsafe { &mut *(lparam.0 as *mut Search<'_>) };
        let mut r = RECT::default();
        // SAFETY: Only reads the frame of a window from a handle given by EnumWindows.
        if s.own.contains(&h) || unsafe { GetWindowRect(h, &mut r) }.is_err() {
            return BOOL(1);
        }
        r = upright(r, s.monitor, s.edge);
        if top_strip_score(r, upright(s.monitor, s.monitor, s.edge), s.work_top).is_none() {
            return BOOL(1);
        }
        let mut class = [0u16; 64];
        let (mut pid, mut cloaked) = (0u32, 0u32);
        // SAFETY: Every buffer is on the stack with exactly the size that is given.
        let len = unsafe {
            GetWindowThreadProcessId(h, Some(&mut pid));
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
            GetClassNameW(h, &mut class) as usize
        };
        // SAFETY: The class name is a static text that ends with NUL.
        if class[..len] == *unsafe { BAR_CLASS.as_wide() } {
            // SAFETY: Only sends a close message without waiting for an answer.
            let _ = unsafe { PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        } else if taskbar(h) || visible(h) && cloaked == 0 && pid != std::process::id() {
            s.used = true;
        }
        BOOL(1)
    }
    let work_top = upright(work, monitor, edge).top;
    let mut search = Search { monitor, work_top, edge, own, used: false };
    // SAFETY: search lives for the whole EnumWindows call.
    let _ = unsafe { EnumWindows(Some(inspect), LPARAM((&raw mut search) as isize)) };
    search.used
}

/// The work areas that have to be set again because they still keep space for a bar that is gone.
fn leftovers(ms: &[MONITORINFO], bars: &[Bar]) -> Vec<RECT> {
    let own = own_hwnds(bars);
    ms.iter()
        .filter_map(|m| {
            let held = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right].map(|edge| bars.iter().any(|b| b.monitor == m.rcMonitor && b.edge() == edge));
            without_leftovers(m.rcMonitor, m.rcWork, held, |edge| strip_in_use(m.rcMonitor, m.rcWork, edge, &own))
        })
        .collect()
}

/// A copy that was cut off can leave an empty space at the top edge. It is cleaned before the work area is copied, or
/// every restore of the taskbar would bring that space back too. The taskbar of Windows is at the bottom edge.
fn monitors_without_old_strips() -> Result<Vec<MONITORINFO>, String> {
    let ms = monitors()?;
    let old: Vec<RECT> = ms
        .iter()
        .filter_map(|m| {
            without_leftovers(m.rcMonitor, m.rcWork, [false, true, false, false], |edge| strip_in_use(m.rcMonitor, m.rcWork, edge, &[]))
        })
        .collect();
    if old.is_empty() {
        return Ok(ms);
    }
    for area in old {
        set_work_area(area)?;
    }
    thread::sleep(Duration::from_millis(100));
    monitors()
}

fn set_work_area(mut area: RECT) -> Result<(), String> {
    // SAFETY: area is on the stack and lives for the whole SPI_SETWORKAREA call.
    unsafe {
        SystemParametersInfoW(
            SPI_SETWORKAREA,
            0,
            Some((&raw mut area).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .map_err(|e| format!("SPI_SETWORKAREA: {e}"))
}

fn detect_conflict(ms: &[MONITORINFO], bars: &[HWND], targets: &[(RECT, Band)]) -> Option<String> {
    let trays: Vec<_> = bars.iter().filter_map(|&h| {
        let mut r = RECT::default();
        // SAFETY: Only reads the frame of a taskbar that was checked, and skips a window that just closed.
        unsafe { GetWindowRect(h, &mut r) }.ok().map(|_| r)
    }).collect();
    for &(monitor, band) in targets {
        let Some(m) = ms.iter().find(|m| m.rcMonitor == monitor) else { continue };
        let edge = band.edge;
        let auto_hwnd = foreign_autohide(monitor, edge, bars, &[]);
        let normalize = |r| upright(r, monitor, edge);
        let trays: Vec<_> = trays.iter().copied().map(normalize).collect();
        let busy = occupied(normalize(monitor), normalize(m.rcWork), auto_hwnd.is_some(), &trays);
        if busy {
            let app = find_occupying_app(monitor, m.rcWork, edge, auto_hwnd, &[]);
            return Some(busy_reason(app.as_deref()));
        }
    }
    None
}

// ---- Restoring the taskbar: keep exactly the order that was proven in Round 0 ----

#[derive(Default)]
struct Recovery {
    shown: Option<Instant>,
    auto_ready: Option<Instant>,
    spi_calls: usize,
    changed: bool,
}

fn restore_with_stats(path: &Path, report: bool) -> Result<(), String> {
    if !path.try_exists().map_err(|e| format!("try_exists: {e}"))? {
        if report {
            let _ = writeln!(io::stdout(), "pending=0");
        }
        return Ok(());
    }
    let original = load_state(path);
    let start = Instant::now();
    let end = start + Duration::from_secs(3);
    let mut stats = Recovery::default();
    let result = loop {
        match restore_once(&original, &mut stats) {
            Ok(()) => break Ok(()),
            Err(e) => {
                let pause = Duration::from_millis(30);
                if end.saturating_duration_since(Instant::now()) <= pause {
                    break Err(e);
                }
                thread::sleep(pause);
                if Instant::now() >= end {
                    break Err(e);
                }
            }
        }
    };
    if stats.changed {
        // SAFETY: The app sends its own WM_SETTINGCHANGE with wParam=0, lParam=0 (no pointer in an asynchronous call).
        let sent =
            unsafe { SendNotifyMessageW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(0)) };
        if sent.is_err() {
            let _ = writeln!(io::stderr(), "notify_ok=0");
        }
    }
    if report {
        let now = Instant::now();
        let shown = stats.shown.unwrap_or(now);
        let auto_ready = stats.auto_ready.unwrap_or(now);
        let _ = writeln!(
            io::stdout(),
            "pending=1 show_ms={} autohide_ms={} work_area_ms={} spi_calls={} total_ms={}",
            (shown - start).as_millis(),
            (auto_ready - shown).as_millis(),
            (now - auto_ready).as_millis(),
            stats.spi_calls,
            (now - start).as_millis()
        );
    }
    result?;
    fs::remove_file(path).map_err(|e| format!("remove_file: {e}"))?;
    Ok(())
}

fn restore_once(original: &TaskbarState, stats: &mut Recovery) -> Result<(), String> {
    let bars = taskbars()?;
    if !primary(&bars) {
        return Err("explorer".into());
    }
    for h in bars {
        if taskbar(h) && !visible(h) {
            // SAFETY: The window was just confirmed to be of Explorer, and it is only shown again without taking the
            // focus.
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
    }
    stats.shown.get_or_insert_with(Instant::now);
    set_auto(original.autohide)?;
    if auto() != original.autohide {
        return Err("autohide".into());
    }
    let elapsed = stats.auto_ready.get_or_insert_with(Instant::now).elapsed();
    match area_plan(&monitors()?, &original.work_areas, elapsed) {
        Areas::Wait => return Err("layout".into()),
        Areas::Ready => {}
        Areas::Set(areas) => {
            for area in areas {
                stats.spi_calls += 1;
                set_work_area(area)?;
                stats.changed = true;
            }
        }
    }
    let bars = taskbars()?;
    if !primary(&bars)
        || !bars.iter().copied().all(visible)
        || auto() != original.autohide
        || area_plan(&monitors()?, &original.work_areas, Duration::ZERO) != Areas::Ready
    {
        return Err("restore".into());
    }
    Ok(())
}

// ---- The hook that watches Explorer, and the AppBar that keeps space at the edge ----

fn take_recheck(due: &Cell<Option<Instant>>, now: Instant) -> bool {
    due.get().is_some_and(|at| at <= now) && due.take().is_some()
}

unsafe extern "system" fn bar_wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // A thread-local flag instead of PostThreadMessageW, so no message is lost and several windows that get
    // TaskbarCreated count as one.
    let created = CREATED_MSG.get();
    if created != 0 && msg == created {
        REBUILD_PENDING.set(true);
    } else if msg == WM_SETTINGCHANGE && w.0 == SPI_SETWORKAREA.0 as usize {
        POS_PENDING.set(true);
    } else if matches!(msg, WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE)
        || (msg == WM_POWERBROADCAST && w.0 == PBT_APMRESUMEAUTOMATIC as usize)
    {
        RECHECK.set(Some(Instant::now() + LEFTOVER_WAIT));
    }
    // SAFETY: Passes the parameters on to DefWindowProcW as they are.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

fn hide_verified(h: HWND) {
    if !visible(h) { return; }
    // SAFETY: The caller just checked who owns the window. Hiding it does not activate the next window.
    unsafe {
        let flags = SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER;
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, flags);
        if visible(h) {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

fn covered(handle: isize, screens: &[Screen]) -> bool {
    handle != 0 && screens.iter().any(|s| s.handle == handle)
}

fn on_covered_display(h: HWND, screens: &[Screen]) -> bool {
    // SAFETY: Explorer can slide an auto-hidden tray just outside its monitor.
    let monitor = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
    covered(monitor.0 as isize, screens)
}

/// Displays without a Pilune bar lose the Windows taskbar too: turning the bar off there means an empty edge.
fn hide_all_taskbars() {
    if let Ok(bars) = taskbars() {
        for h in bars {
            if taskbar(h) { hide_verified(h); }
        }
    }
}

unsafe extern "system" fn on_window_shown(
    _: HWINEVENTHOOK,
    _: u32,
    h: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Hiding it right in the callback would make Explorer handle a hide message just after it showed it.
    if object == 0 && child == 0 && taskbar(h) && visible(h) {
        TRAY_SHOWN.with_borrow_mut(|list| {
            if !list.contains(&h) { list.push(h); }
        });
    }
}

/// Each screen is hidden at once the first time. Only when a bar that was just hidden shows itself again are the
/// repeated messages merged, for at most 32 ms since it was last hidden. There is no timer while idle.
struct TrayHide {
    hwnd: HWND,
    next: Instant,
    pending: bool,
}

fn hide_shown(recent: &mut Vec<TrayHide>, shown: &[HWND], now: Instant, hide: impl Fn(HWND)) -> Option<Instant> {
    recent.retain(|bar| bar.pending || bar.next > now);
    for &hwnd in shown {
        if let Some(bar) = recent.iter_mut().find(|bar| bar.hwnd == hwnd) {
            bar.pending = true;
        } else {
            recent.push(TrayHide { hwnd, next: now, pending: true });
        }
    }
    for bar in recent.iter_mut().filter(|bar| bar.pending && bar.next <= now) {
        hide(bar.hwnd);
        bar.pending = false;
        bar.next = now + Duration::from_millis(32);
    }
    recent.iter().filter(|bar| bar.pending).map(|bar| bar.next).min()
}

fn pump_messages() -> bool {
    let mut msg = MSG::default();
    // SAFETY: Only reads and dispatches messages of the queue of this thread.
    unsafe {
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                return false;
            }
            DispatchMessageW(&msg);
        }
    }
    true
}

struct ExplorerHook {
    hooks: [HWINEVENTHOOK; 3],
    pid: u32,
    process: Option<OwnedHandle>,
}

impl Drop for ExplorerHook {
    fn drop(&mut self) {
        // SAFETY: The thread that set the hook removes it itself before the taskbar is given back.
        for &hook in &self.hooks {
            if !hook.0.is_null() {
                // SAFETY: This thread owns every installed hook.
                unsafe { let _ = UnhookWinEvent(hook); }
            }
        }
    }
}

fn watch_explorer() -> Result<ExplorerHook, String> {
    let bars = taskbars()?;
    let pid = primary_explorer_pid(&bars)
        .ok_or_else(|| t!("Không tìm thấy taskbar của Windows", "Windows taskbar not found").to_string())?;
    install_hook(pid)
}

fn install_hook(pid: u32) -> Result<ExplorerHook, String> {
    // SAFETY: A static callback that runs on the thread that registered it, and only hides taskbar windows that were
    // checked.
    let listen = |event| unsafe {
        SetWinEventHook(
            event,
            event,
            None,
            Some(on_window_shown),
            pid,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
        )
    };
    let hook = listen(EVENT_OBJECT_SHOW);
    if hook.0.is_null() {
        return Err(t!("SetWinEventHook thất bại", "SetWinEventHook failed").into());
    }
    let mut watcher = ExplorerHook { hooks: [hook, Default::default(), Default::default()], pid, process: None };
    if pid != 0 {
        // Win+T/B and fullscreen exit can focus or uncloak an already-created tray.
        watcher.hooks[1] = listen(EVENT_SYSTEM_FOREGROUND);
        watcher.hooks[2] = listen(EVENT_OBJECT_UNCLOAKED);
        // SAFETY: Only asks for the right to wait for the end of the Explorer process. The OwnedHandle closes itself
        // when the hook is removed.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }
            .map_err(|e| format!("OpenProcess: {e}"))?;
        watcher.process = Some(OwnedHandle(raw));
    }
    Ok(watcher)
}

enum BarErr {
    Occupied,
    Failed(String),
}

/// The newest list of screens and height of the bar, for the thread that hides the taskbar to pick up.
type Pending = Arc<Mutex<Option<(Vec<Screen>, Vec<Reservation>)>>>;

/// A bar that keeps space and is registered with Explorer. It lives only in the helper process, see [`Keeper`].
struct Held {
    data: APPBARDATA,
    monitor: RECT,
    band: Band,
}

impl Drop for Held {
    fn drop(&mut self) {
        shell(ABM_REMOVE, &mut self.data);
        // SAFETY: The AppBar window belongs to this same thread.
        unsafe {
            let _ = DestroyWindow(self.data.hWnd);
        }
    }
}

impl Held {
    fn new(monitor: RECT, band: Band) -> Result<Self, BarErr> {
        let data = APPBARDATA { hWnd: hidden_window(strip(monitor, band))?, uCallbackMessage: APPBAR_MSG, ..Default::default() };
        let mut bar = Self { data, monitor, band };
        if shell(ABM_NEW, &mut bar.data) == 0 {
            return Err(BarErr::Failed(t!("ABM_NEW thất bại", "ABM_NEW failed").into()));
        }
        bar.place(monitor, band)?;
        Ok(bar)
    }

    /// Register again after Explorer opened again: call ABM_NEW directly, and ABM_REMOVE only when it is refused
    /// because it is already registered.
    fn register_again(&mut self) -> Result<(), BarErr> {
        if shell(ABM_NEW, &mut self.data) == 0 {
            self.data.rc = RECT::default();
            shell(ABM_REMOVE, &mut self.data);
            if shell(ABM_NEW, &mut self.data) == 0 {
                return Err(BarErr::Failed(t!("ABM_NEW thất bại", "ABM_NEW failed").into()));
            }
        }
        Ok(())
    }

    /// Put it at this edge with this height. It is changed in place and not removed and registered again, because in
    /// between Explorer would give the whole screen back as work area, and every maximized window would spread under
    /// the bar.
    fn place(&mut self, monitor: RECT, band: Band) -> Result<(), BarErr> {
        let left_edge = self.monitor != monitor || self.band.edge != band.edge;
        (self.monitor, self.band) = (monitor, band);
        self.data.uEdge = shell_edge(band.edge);
        let placed = self.ask_for(monitor, band);
        if left_edge && placed.is_err() {
            // While the new edge is not accepted, Explorer still keeps the space at the old edge, where there is no bar
            // any more.
            self.register_again()?;
        }
        placed
    }

    fn ask_for(&mut self, monitor: RECT, band: Band) -> Result<(), BarErr> {
        let mut d = APPBARDATA { rc: strip(monitor, band), ..self.data };
        shell(ABM_QUERYPOS, &mut d);
        if !at_edge(d.rc, monitor, band) {
            return Err(BarErr::Occupied);
        }
        d.rc = strip(d.rc, band);
        if shell(ABM_SETPOS, &mut d) == 0 || !at_edge(d.rc, monitor, band) {
            return Err(BarErr::Occupied);
        }
        self.data.rc = d.rc;
        let r = d.rc;
        // SAFETY: The window belongs to this thread, and its coordinates were confirmed by the Shell.
        unsafe {
            SetWindowPos(d.hWnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_NOZORDER)
                .map_err(|e| BarErr::Failed(format!("SetWindowPos: {e}")))
        }
    }
}

/// A hidden top-level window of the calling thread, so it also gets the broadcast messages of Windows.
fn hidden_window(r: RECT) -> Result<HWND, BarErr> {
    // SAFETY: The Pilune.Taskbar.Bar class is registered on this thread.
    unsafe {
        let inst = GetModuleHandleW(None).map_err(|e| BarErr::Failed(e.to_string()))?;
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, BAR_CLASS, None, WS_POPUP, r.left, r.top, w, h, None, None, Some(inst.into()), None)
            .map_err(|e| BarErr::Failed(format!("CreateWindowExW: {e}")))
    }
}

/// The argument that makes `pilune.exe` run as the process that keeps the space.
pub const KEEP_ARG: &str = "--hold-space";

// Used by both ends of the pipe, so one never sends something the other reads differently.
const SET: &str = "set";
const AGAIN: &str = "again";
const CLEAR: &str = "clear";

fn clear_line(id: u32) -> String {
    format!("{CLEAR} {id}")
}

/// The helper process that keeps the space: every line on stdin is one job, answered with one line on stdout. When the
/// other end closes the pipe, it gives up all space and ends.
///
/// - [`SET`] `<id> <left> <top> <right> <bottom> <height>`: this bar is here, and is made when it does not exist.
/// - [`AGAIN`] `<…>`: like [`SET`], but registers again because Explorer just opened again.
/// - [`CLEAR`] `<id>`: remove the bar.
pub fn keep_places() {
    screens::ensure_dpi_aware();
    if ensure_bar_class().is_err() {
        return;
    }
    // SAFETY: Only reads the id of this same thread.
    let me = unsafe { GetCurrentThreadId() };
    // The message queue has to exist before the reading thread sends its wake-up message.
    let _ = pump_messages();
    let (tx, rx) = mpsc::channel::<String>();
    let wake = move || {
        // SAFETY: Only sends a message code to wake the loop below. When that thread has ended, Windows returns an
        // error, which is fine.
        let _ = unsafe { PostThreadMessageW(me, WM_APP, WPARAM(0), LPARAM(0)) };
    };
    let read = move || {
        for line in io::stdin().lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                return;
            }
            wake();
        }
        drop(tx);
        wake();
    };
    if thread::Builder::new().name("read-todos".into()).spawn(read).is_err() {
        return;
    }
    let mut held: Vec<(u32, Held)> = vec![];
    loop {
        // SAFETY: Waits for no handle, and only sleeps until this thread has a message.
        unsafe { MsgWaitForMultipleObjectsEx(None, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if !pump_messages() {
            return;
        }
        loop {
            match rx.try_recv() {
                Ok(line) => {
                    let reply = match keep(&line, &mut held) {
                        Ok(h) => format!("ok {}", h.0 as isize),
                        Err(BarErr::Occupied) => "chiem".into(),
                        Err(BarErr::Failed(e)) => format!("hong {}", e.replace(['\r', '\n'], " ")),
                    };
                    let mut out = io::stdout();
                    if writeln!(out, "{reply}").and_then(|()| out.flush()).is_err() {
                        return;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
    }
}

fn keep(line: &str, held: &mut Vec<(u32, Held)>) -> Result<HWND, BarErr> {
    let mut words = line.split(' ');
    let what = words.next().unwrap_or_default();
    let n: Vec<i32> = words.map_while(|w| w.parse().ok()).collect();
    let at = |id: i32, held: &[(u32, Held)]| held.iter().position(|h| h.0 == id as u32);
    match (what, n.as_slice()) {
        (CLEAR, &[id]) => {
            held.retain(|h| h.0 != id as u32);
            Ok(HWND::default())
        }
        (SET | AGAIN, &[id, left, top, right, bottom, side, px]) if px > 0 => {
            let Some(edge) = [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right].into_iter().find(|&e| shell_edge(e) as i32 == side) else {
                return Err(BarErr::Failed("invalid edge".into()));
            };
            let band = Band { edge, px };
            let monitor = RECT { left, top, right, bottom };
            let i = match at(id, held) {
                Some(i) => {
                    if what == AGAIN {
                        held[i].1.register_again()?;
                    }
                    held[i].1.place(monitor, band)?;
                    i
                }
                None => {
                    held.push((id as u32, Held::new(monitor, band)?));
                    held.len() - 1
                }
            };
            Ok(held[i].1.data.hWnd)
        }
        _ => Err(BarErr::Failed("việc lạ".into())),
    }
}

/// The end of the pipe on the side of Pilune, for the process that keeps the space.
///
/// Measured on Windows 11 26300: when the process that hides the taskbar registers the bar itself, Explorer accepts it
/// at once, but changes the work area almost a second later, sometimes never, and sometimes it writes the old values
/// back. When another process registers it, it is done within about 10 ms every time, and maximized windows follow in
/// exactly one step.
#[derive(Default)]
struct Keeper {
    child: Option<(Child, ChildStdin, mpsc::Receiver<String>)>,
    next_id: u32,
}

/// When Explorer hangs longer than this, the helper process counts as broken, and a new one is opened the next time.
const KEEP_TIMEOUT: Duration = Duration::from_secs(5);

impl Keeper {
    fn start(&mut self) -> io::Result<()> {
        let mut child = Command::new(env::current_exe()?)
            .arg(KEEP_ARG)
            .env_remove(GUARD_PID_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(tell), Some(hear)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (tx, rx) = mpsc::channel();
        let read = move || io::BufReader::new(hear).lines().map_while(Result::ok).all(|line| tx.send(line).is_ok());
        thread::Builder::new().name("reserve".into()).spawn(read)?;
        self.child = Some((child, tell, rx));
        Ok(())
    }

    fn ask(&mut self, line: &str) -> Result<HWND, BarErr> {
        if self.child.is_none() {
            self.start().map_err(|e| BarErr::Failed(tf!("tiến trình giữ chỗ: {e}", "Bar helper: {e}")))?;
        }
        let Some((child, tell, hear)) = &mut self.child else { return Err(BarErr::Failed(t!("tiến trình giữ chỗ", "Bar helper").into())) };
        let start = Instant::now();
        let mut reply = None;
        if writeln!(tell, "{line}").and_then(|()| tell.flush()).is_ok() {
            // Explorer sends messages to a window of this thread while it works, so messages have to be handled during
            // the wait.
            while reply.is_none() && start.elapsed() < KEEP_TIMEOUT {
                match hear.recv_timeout(Duration::from_millis(2)) {
                    Ok(r) => reply = Some(r),
                    Err(mpsc::RecvTimeoutError::Timeout) => _ = pump_messages(),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        }
        let Some(reply) = reply else {
            let _ = child.kill();
            let _ = child.wait();
            self.child = None;
            return Err(BarErr::Failed(t!("tiến trình giữ chỗ không trả lời", "Bar helper unresponsive").into()));
        };
        match reply.split_once(' ') {
            Some(("ok", h)) => Ok(HWND(h.trim().parse::<isize>().unwrap_or(0) as _)),
            Some((_, why)) => Err(BarErr::Failed(why.into())),
            None => Err(BarErr::Occupied),
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        if let Some((mut child, tell, _)) = self.child.take() {
            // When the pipe closes, it gives up its space and ends by itself.
            drop(tell);
            let start = Instant::now();
            while matches!(child.try_wait(), Ok(None)) {
                if start.elapsed() > Duration::from_secs(1) {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
                let _ = pump_messages();
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

/// A strip kept at one edge of a screen, held by the helper process.
struct Bar {
    keeper: Rc<RefCell<Keeper>>,
    id: u32,
    hwnd: HWND,
    monitor: RECT,
    band: Band,
}

impl Drop for Bar {
    fn drop(&mut self) {
        let _ = self.keeper.borrow_mut().ask(&clear_line(self.id));
    }
}

impl Bar {
    fn new(keeper: &Rc<RefCell<Keeper>>, monitor: RECT, band: Band) -> Result<Self, BarErr> {
        let id = {
            let mut k = keeper.borrow_mut();
            k.next_id += 1;
            k.next_id
        };
        let mut bar = Self { keeper: keeper.clone(), id, hwnd: HWND::default(), monitor, band };
        bar.position()?;
        Ok(bar)
    }

    /// Another bar keeps more space at the same edge.
    fn pushed(&self, work: RECT) -> bool {
        inset(work, self.monitor, self.edge()) > self.band.px
    }

    /// This work area already leaves the right space for the bar.
    fn reserved(&self, work: RECT) -> bool {
        inset(work, self.monitor, self.edge()) == self.band.px
    }

    fn edge(&self) -> Edge {
        self.band.edge
    }

    fn hwnd(&self) -> HWND {
        self.hwnd
    }

    fn tell(&mut self, what: &str) -> Result<(), BarErr> {
        let RECT { left, top, right, bottom } = self.monitor;
        let line = format!("{what} {} {left} {top} {right} {bottom} {} {}", self.id, shell_edge(self.edge()), self.band.px);
        self.hwnd = self.keeper.borrow_mut().ask(&line)?;
        Ok(())
    }

    fn ensure_registered(&mut self) -> Result<(), BarErr> {
        self.tell(AGAIN)
    }

    fn resize(&mut self, band: Band) -> Result<(), BarErr> {
        self.band = band;
        self.position()
    }

    fn position(&mut self) -> Result<(), BarErr> {
        self.tell(SET)
    }
}

fn ensure_bar_class() -> Result<(), String> {
    // SAFETY: Registers the TaskbarCreated message, and an AppBar window class with a static procedure.
    unsafe {
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if created == 0 {
            return Err(t!("RegisterWindowMessageW thất bại", "RegisterWindowMessageW failed").into());
        }
        CREATED_MSG.set(created);
        let inst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class = WNDCLASSW {
            hInstance: inst.into(),
            lpfnWndProc: Some(bar_wndproc),
            lpszClassName: BAR_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return Err(t!("RegisterClassW thất bại", "RegisterClassW failed").into());
        }
    }
    Ok(())
}

/// Convert only reservations for currently covered displays, at their own DPI.
fn targets_from_screens(screens: &[Screen], reservations: &[Reservation]) -> Result<Vec<(RECT, Band)>, String> {
    if screens.is_empty() {
        return Err(t!("Chưa có màn hình cho Pilune", "No display is ready for Pilune").into());
    }
    Ok(screens.iter().flat_map(|s| reservations.iter().filter(move |h| h.display == s.handle).map(move |h| {
        (screens::rect_to_win(s.info.rect), Band { edge: h.edge, px: physical_height(h.thickness, s.info.scale) })
    })).collect())
}

fn emit_busy(emit: &Emit, reported: &mut Option<String>, reason: String) {
    if reported.is_none() {
        *reported = Some(reason.clone());
        emit(Event::TaskbarBusy(reason));
    }
}

/// Identify the app occupying this edge.
fn reason_for_monitor(monitor: RECT, band: Band, own: &[HWND]) -> String {
    let edge = band.edge;
    let tb = taskbars().unwrap_or_default();
    let ms = monitors().unwrap_or_default();
    let work = ms.iter().find(|m| m.rcMonitor == monitor).map_or(
        RECT { top: monitor.top + 48, bottom: monitor.bottom - 48, left: monitor.left + 48, right: monitor.right - 48 },
        |m| m.rcWork,
    );
    let auto_hwnd = foreign_autohide(monitor, edge, &tb, own);
    let app = find_occupying_app(monitor, work, edge, auto_hwnd, own);
    busy_reason(app.as_deref())
}

fn own_hwnds(bars: &[Bar]) -> Vec<HWND> {
    bars.iter().map(Bar::hwnd).collect()
}

fn bars_all_reserved(bars: &[Bar], ms: &[MONITORINFO]) -> bool {
    bars.iter().all(|bar| {
        ms.iter()
            .find(|m| m.rcMonitor == bar.monitor)
            .is_some_and(|m| bar.reserved(m.rcWork))
    })
}

fn reregister_missing_bars(
    bars: &mut [Bar],
    ms: &[MONITORINFO],
    force_all: bool,
    emit: &Emit,
    busy_reported: &mut Option<String>,
) -> bool {
    let mut all_ok = true;
    for i in 0..bars.len() {
        let already = !force_all
            && ms
                .iter()
                .find(|m| m.rcMonitor == bars[i].monitor)
                .is_some_and(|m| bars[i].reserved(m.rcWork));
        if already {
            continue;
        }
        match bars[i].ensure_registered() {
            Ok(()) => {}
            Err(BarErr::Occupied) => {
                all_ok = false;
                let own = own_hwnds(bars);
                let reason = reason_for_monitor(bars[i].monitor, bars[i].band, &own);
                emit_busy(emit, busy_reported, reason);
            }
            Err(BarErr::Failed(_)) => {
                all_ok = false;
            }
        }
        hide_all_taskbars();
        let _ = pump_messages();
    }
    all_ok
}

/// Bring the bars to exactly this list of screens and height. Returns the reason when a screen has no space kept yet.
fn apply_screen_update(
    keeper: &Rc<RefCell<Keeper>>,
    bars: &mut Vec<Bar>,
    screens: &[Screen],
    reservations: &[Reservation],
) -> Result<(), Option<String>> {
    let targets = targets_from_screens(screens, reservations).map_err(|_| None)?;
    let work = |rect: RECT| monitors().ok().and_then(|ms| ms.iter().find(|m| m.rcMonitor == rect).map(|m| m.rcWork));
    let mut spare = std::mem::take(bars);
    // A bar at the right edge stays. One too many on the same screen goes to the edge that still needs one, and only
    // then are bars removed or made.
    let mut take = |want: &dyn Fn(&Bar) -> bool| spare.iter().position(want).map(|i| spare.swap_remove(i));
    let mut pairs: Vec<((RECT, Band), Option<Bar>)> =
        targets.iter().map(|&(r, h)| ((r, h), take(&|b| b.monitor == r && b.edge() == h.edge))).collect();
    for ((r, _), bar) in pairs.iter_mut().filter(|p| p.1.is_none()) {
        *bar = take(&|b| b.monitor == *r);
    }
    drop(spare);
    let mut result = Ok(());
    for ((rect, band), bar) in pairs {
        if bar.as_ref().is_none_or(|b| b.edge() != band.edge)
            && let (Ok(ms), Ok(tb)) = (monitors(), taskbars())
            && let Some(reason) = detect_conflict(&ms, &tb, &[(rect, band)])
        {
            result = Err(Some(reason));
            continue;
        }
        let done = match bar {
            Some(b) if b.band == band && work(rect).is_some_and(|w| b.reserved(w)) => {
                bars.push(b);
                continue;
            }
            Some(mut b) => {
                b.resize(band).map(|()| bars.push(b))
            }
            None => Bar::new(keeper, rect, band).map(|b| bars.push(b)),
        };
        match done {
            Ok(()) => {}
            Err(BarErr::Occupied) => result = Err(Some(reason_for_monitor(rect, band, &own_hwnds(bars)))),
            Err(BarErr::Failed(_)) => result = result.and(Err(None)),
        }
        hide_all_taskbars();
        let _ = pump_messages();
    }
    hide_all_taskbars();
    result
}

/// The screens and height that need space, and how often it can still be tried while Explorer does not accept it.
struct Wanted {
    screens: Vec<Screen>,
    reservations: Vec<Reservation>,
    tries: u8,
}

const RETRY_MS: u32 = 250;
const RETRIES: u8 = 12;

fn retry_warning(tries: u8, result: Result<(), Option<String>>) -> Option<String> {
    (tries == 0).then(|| result.err().flatten().unwrap_or_else(|| t!("Không giữ được chỗ cho thanh", "Cannot reserve bar space").into()))
}

impl Wanted {
    fn missing(&self, held: usize) -> bool {
        held < self.reservations.iter().filter(|h| self.screens.iter().any(|s| s.handle == h.display)).count()
    }

    fn apply(&mut self, keeper: &Rc<RefCell<Keeper>>, bars: &mut Vec<Bar>, emit: &Emit, busy_reported: &mut Option<String>) {
        let result = apply_screen_update(keeper, bars, &self.screens, &self.reservations);
        // Explorer can accept it and still not change the work area, so that area is looked at again instead of only
        // trusting the returned result.
        let settled = result.is_ok() && monitors().is_ok_and(|ms| bars_all_reserved(bars, &ms));
        if settled {
            self.tries = 0;
            *busy_reported = None;
            return;
        }
        // A confirmed conflict waits for a shell notification. Only transient placement errors retry.
        self.tries = if matches!(result, Err(Some(_))) { 0 } else { self.tries.saturating_sub(1) };
        if let Some(reason) = retry_warning(self.tries, result) {
            emit_busy(emit, busy_reported, reason);
        }
    }
}

/// Explorer changes one edge at a time and can be late, so space that is left over has to stay for a while before it is
/// cleaned.
const LEFTOVER_WAIT: Duration = Duration::from_millis(1_500);

/// The empty space left by a bar that is gone, and how often it was cleaned since the last change of place.
#[derive(Default)]
struct Leftover {
    since: Option<Instant>,
    cleaned: u8,
}

impl Leftover {
    /// Whether it is time to clean. After a few times without success it stops, so it does not fight with another app.
    fn clean_now(&mut self, found: bool, now: Instant) -> bool {
        if !found || self.cleaned >= 3 {
            self.since = None;
            return false;
        }
        let ready = now.duration_since(*self.since.get_or_insert(now)) >= LEFTOVER_WAIT - Duration::from_millis(100);
        self.cleaned += u8::from(ready);
        ready
    }
}

enum ExitMode {
    LocalDrop,
    ParentExited,
    GlobalStopped,
}

fn open_guard_handles() -> Result<Option<(OwnedHandle, OwnedHandle)>, String> {
    let Ok(raw_pid) = env::var(GUARD_PID_ENV) else {
        return Ok(None);
    };
    let pid: u32 = raw_pid
        .parse()
        .map_err(|_| t!("PID tiến trình canh chừng không hợp lệ", "Invalid guard PID").to_string())?;
    if pid == 0 {
        return Ok(None);
    }
    // SAFETY: Opens a handle to wait for the parent process, and the stop event of the session made by the guard.
    unsafe {
        let parent = OwnedHandle(
            OpenProcess(PROCESS_SYNCHRONIZE, false, pid)
                .map_err(|e| format!("OpenProcess(guard): {e}"))?,
        );
        let stop = OwnedHandle(
            OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, STOP_NAME)
                .map_err(|e| format!("OpenEventW(stop): {e}"))?,
        );
        if WaitForSingleObject(parent.raw(), 0) != WAIT_TIMEOUT
            || WaitForSingleObject(stop.raw(), 0) != WAIT_TIMEOUT
        {
            return Err(t!("Phiên canh chừng đã dừng", "Guard stopped").into());
        }
        Ok(Some((parent, stop)))
    }
}

fn run_hidden_thread(
    initial_screens: Vec<Screen>,
    reservations: Vec<Reservation>,
    emit: Emit,
    local_stop_addr: usize,
    update_addr: usize,
    pending: Pending,
    ready_tx: mpsc::SyncSender<Result<(), String>>,
) {
    REBUILD_PENDING.set(false);
    POS_PENDING.set(false);
    TRAY_SHOWN.with_borrow_mut(Vec::clear);

    let worker_guard = match acquire_mutex(WORKER_NAME, 3000) {
        Ok(Some(g)) => g,
        Ok(None) => {
            let _ = ready_tx.send(Err(t!("Đang có phiên ẩn taskbar khác chạy", "Another taskbar guard is running").into()));
            return;
        }
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };

    let guard_handles = match open_guard_handles() {
        Ok(h) => h,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };

    let path = match state_path() {
        Ok(p) => p,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };

    // When a state file is left from the last crash, restore first and only then write the new state.
    if let Err(e) = restore_with_stats(&path, false) {
        let _ = ready_tx.send(Err(e));
        return;
    }

    let ms = match monitors_without_old_strips() {
        Ok(m) => m,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };
    let tb = match taskbars() {
        Ok(b) => b,
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    };
    if !primary(&tb) {
        let _ = ready_tx.send(Err(t!("Không tìm thấy taskbar của Windows", "Windows taskbar not found").into()));
        return;
    }
    if !initial_screens.iter().any(|s| s.handle != 0 && ms.iter().any(|m| m.rcMonitor == screens::rect_to_win(s.info.rect))) {
        let _ = ready_tx.send(Err(t!("Chưa có màn hình cho Pilune", "No display is ready for Pilune").into()));
        return;
    }

    if let Some(parent) = path.parent()
        && let Err(e) = fs::create_dir_all(parent)
    {
        let _ = ready_tx.send(Err(format!("create_dir_all: {e}")));
        return;
    }
    if let Err(e) = save_state(&path, &snapshot(&ms)) {
        let _ = ready_tx.send(Err(format!("save_state: {e}")));
        return;
    }

    // The order without flicker at the start: set the hook -> hide the taskbar -> turn on auto-hide -> hide it and pump
    // messages -> register the AppBar of each screen.
    let keeper = Rc::new(RefCell::new(Keeper::default()));
    let setup = (|| -> Result<(ExplorerHook, HWND), String> {
        ensure_bar_class()?;
        let hook = watch_explorer()?;
        let ear = hidden_window(RECT::default()).map_err(|_| t!("Không tạo được cửa sổ nghe Explorer", "Cannot create Explorer listener").to_string())?;
        Ok((hook, ear))
    })();

    let (mut hook, ear) = match setup {
        Ok(pair) => pair,
        Err(e) => {
            let _ = restore_with_stats(&path, false);
            let _ = ready_tx.send(Err(e));
            return;
        }
    };
    let mut wanted = Wanted { screens: initial_screens, reservations, tries: RETRIES };
    let mut bars = Vec::new();
    let mut busy_reported = None;
    hide_all_taskbars();
    let _ = set_auto(true);
    hide_all_taskbars();
    let _ = pump_messages();

    let expected_taskbars = tb.len().max(1);
    let mut last_rebuilt_pid = Some(hook.pid);
    let mut awaiting_explorer = false;
    let mut hide_at = None;
    let mut recent = Vec::new();
    let mut early_attempted = false;
    let mut leftover = Leftover::default();
    RECHECK.set(Some(Instant::now() + LEFTOVER_WAIT));

    let visible_tray = taskbars().is_ok_and(|bars| bars.into_iter().any(|h| on_covered_display(h, &wanted.screens) && visible(h)));
    if visible_tray || ready_tx.send(Ok(())).is_err() {
        drop(hook);
        drop(bars);
        let _ = restore_with_stats(&path, false);
        if visible_tray {
            let _ = ready_tx.send(Err(t!("Chưa ẩn được taskbar Windows", "Windows taskbar is still visible").into()));
        }
        drop(worker_guard);
        return;
    }

    // Let the UI show its bar before talking to a potentially slow AppBar keeper.
    wanted.apply(&keeper, &mut bars, &emit, &mut busy_reported);
    let local_stop = HANDLE(local_stop_addr as *mut c_void);
    let update_event = HANDLE(update_addr as *mut c_void);
    let has_guard = guard_handles.is_some();
    let mut wait_handles = Vec::with_capacity(5);

    let exit_mode = loop {
        wait_handles.clear();
        wait_handles.push(local_stop);
        wait_handles.push(update_event);
        if let Some((ref parent, ref gstop)) = guard_handles {
            wait_handles.push(parent.raw());
            wait_handles.push(gstop.raw());
        }
        let watching_explorer = hook.process.is_some();
        if let Some(ref proc_h) = hook.process {
            wait_handles.push(proc_h.raw());
        }

        let retrying = wanted.tries > 0;
        let mut limit = if retrying { RETRY_MS } else { INFINITE };
        // Registering the AppBar pumps messages too, so the last show event can have come before the wait loop.
        if TRAY_SHOWN.with_borrow(|list| !list.is_empty()) { limit = 0; }
        for at in [RECHECK.get(), hide_at].into_iter().flatten() {
            limit = limit.min(at.saturating_duration_since(Instant::now()).as_millis().max(1) as u32);
        }
        // Hiding one tray waits for Explorer, and a show event of the other tray can arrive meanwhile. It is then no
        // longer new input, so without INPUTAVAILABLE this wait would sleep on it and leave that tray visible.
        // SAFETY: Every handle in wait_handles is open and lives for the whole wait.
        let wait =
            unsafe { MsgWaitForMultipleObjectsEx(Some(&wait_handles), limit, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        if wait == WAIT_FAILED {
            break ExitMode::LocalDrop;
        }
        match classify_wake(wait, has_guard, watching_explorer) {
            _ if wait == WAIT_TIMEOUT => {
                if retrying && limit == RETRY_MS {
                    wanted.apply(&keeper, &mut bars, &emit, &mut busy_reported);
                }
            }
            Wake::LocalStop | Wake::Other => break ExitMode::LocalDrop,
            Wake::ParentExit => break ExitMode::ParentExited,
            Wake::GlobalStop => break ExitMode::GlobalStopped,
            Wake::Update => {
                let next = pending.lock().ok().and_then(|mut g| g.take());
                if let Some((screens, reservations)) = next {
                    leftover = Leftover::default();
                    RECHECK.set(Some(Instant::now() + LEFTOVER_WAIT));
                    wanted = Wanted { screens, reservations, tries: RETRIES };
                    wanted.apply(&keeper, &mut bars, &emit, &mut busy_reported);
                }
            }
            Wake::ExplorerExit => {
                // Explorer just ended: listen to every PID for now, to hide the new taskbar right before TaskbarCreated
                // comes.
                hook.process = None; // Never wait again on a signalled process handle.
                if let Ok(global_hook) = install_hook(0) {
                    hook = global_hook;
                }
                awaiting_explorer = true;
                early_attempted = false;
                hide_all_taskbars();
            }
            Wake::Messages => {}
        }

        if !pump_messages() {
            break ExitMode::LocalDrop;
        }

        let shown = TRAY_SHOWN.take();
        if awaiting_explorer && !shown.is_empty() {
            recent.clear();
            hide_at = None;
            hide_all_taskbars();
        } else if !shown.is_empty() || hide_at.is_some() {
            hide_at = hide_shown(&mut recent, &shown, Instant::now(), |h| {
                // The HWND can have been closed and used again during the wait.
                if taskbar(h) { hide_verified(h); }
            });
        }
        // When all taskbars of the new Explorer are there and hidden, try to keep the space early, before
        // TaskbarCreated.
        if !shown.is_empty()
            && awaiting_explorer
            && !early_attempted
            && let Ok(cur_tb) = taskbars()
            && primary(&cur_tb)
            && cur_tb.len() >= expected_taskbars
        {
            early_attempted = true;
            if let Ok(new_hook) = watch_explorer() {
                let new_pid = new_hook.pid;
                hook = new_hook;
                let _ = set_auto(true);
                hide_all_taskbars();
                if let Ok(cur_ms) = monitors()
                    && reregister_missing_bars(&mut bars, &cur_ms, true, &emit, &mut busy_reported)
                {
                    last_rebuilt_pid = Some(new_pid);
                }
            }
        }

        if REBUILD_PENDING.replace(false)
            && let Ok(cur_tb) = taskbars()
            && let Some(cur_pid) = primary_explorer_pid(&cur_tb)
        {
            if hook.pid != cur_pid
                && let Ok(new_hook) = watch_explorer()
            {
                hook = new_hook;
            }
            hide_all_taskbars();
            let _ = set_auto(true);
            hide_all_taskbars();

            if let Ok(cur_ms) = monitors() {
                let already_ready =
                    last_rebuilt_pid == Some(cur_pid) && bars_all_reserved(&bars, &cur_ms);
                if !already_ready {
                    let force = last_rebuilt_pid != Some(cur_pid);
                    if reregister_missing_bars(&mut bars, &cur_ms, force, &emit, &mut busy_reported)
                    {
                        last_rebuilt_pid = Some(cur_pid);
                    }
                }
            }
            POS_PENDING.set(true);
            awaiting_explorer = false;
            early_attempted = true;
        }

        // Looked at even when the queue always has messages. Uses the same check of the work area as SPI_SETWORKAREA.
        if RECHECK.with(|due| take_recheck(due, Instant::now())) {
            let _ = set_auto(true);
            hide_all_taskbars();
            POS_PENDING.set(true);
        }

        // In the middle of a change of place: Explorer changes one edge at a time, and the second one can be over half
        // a second late. Deciding now would take the part that is not changed yet for another app, so the retry looks
        // after it and this waits until it is done.
        let moving = wanted.tries > 0;
        if !moving
            && hide_at.is_none()
            && RECHECK.get().is_none()
            && POS_PENDING.replace(false)
            && hook.process.is_some()
            && let (Ok(cur_ms), Ok(cur_tb)) = (monitors(), taskbars())
        {
            hide_all_taskbars();
            if wanted.missing(bars.len()) {
                wanted.apply(&keeper, &mut bars, &emit, &mut busy_reported);
                continue;
            }
            let own = own_hwnds(&bars);
            let mut any_conflict = false;
            for bar in &mut bars {
                let Some(m) = cur_ms.iter().find(|m| m.rcMonitor == bar.monitor) else {
                    continue;
                };
                let edge = bar.edge();
                let auto_hwnd = foreign_autohide(m.rcMonitor, edge, &cur_tb, &own);
                if auto_hwnd.is_some() || bar.pushed(m.rcWork) {
                    any_conflict = true;
                    let app = find_occupying_app(m.rcMonitor, m.rcWork, edge, auto_hwnd, &own);
                    emit_busy(&emit, &mut busy_reported, busy_reason(app.as_deref()));
                } else if !bar.reserved(m.rcWork) {
                    match bar.position() {
                        Ok(()) => {}
                        Err(BarErr::Occupied) => {
                            any_conflict = true;
                            let reason = reason_for_monitor(bar.monitor, bar.band, &own);
                            emit_busy(&emit, &mut busy_reported, reason);
                        }
                        Err(BarErr::Failed(_)) => {}
                    }
                }
            }
            if !any_conflict {
                busy_reported = None;
            }
            let areas = leftovers(&cur_ms, &bars);
            if leftover.clean_now(!areas.is_empty(), Instant::now()) {
                for area in areas {
                    let _ = set_work_area(area);
                }
            }
            if leftover.since.is_some() {
                RECHECK.set(Some(Instant::now() + LEFTOVER_WAIT));
            }
        }
    };

    // The hook and the AppBar are always removed before the taskbar is restored.
    drop(hook);
    drop(bars);
    drop(keeper);
    // SAFETY: The listening window belongs to this same thread.
    unsafe {
        let _ = DestroyWindow(ear);
    }

    match exit_mode {
        ExitMode::LocalDrop => {
            let _ = restore_with_stats(&path, false);
            drop(worker_guard);
        }
        ExitMode::ParentExited => {
            let orphan = guard_handles.as_ref().is_some_and(|(_, gstop)| {
                // SAFETY: The handle of the stop event is valid until the end of this function.
                unsafe { WaitForSingleObject(gstop.raw(), 0) == WAIT_TIMEOUT }
            });
            if orphan {
                let _ = restore_with_stats(&path, false);
            }
            crate::desks::leave(std::time::Duration::from_millis(800));
            crate::recovery::shutdown();
            drop(worker_guard);
            std::process::exit(0);
        }
        ExitMode::GlobalStopped => {
            crate::desks::leave(std::time::Duration::from_millis(800));
            crate::recovery::shutdown();
            drop(worker_guard);
            std::process::exit(0);
        }
    }
}

// ---- Public interface ----

/// Keeps the taskbar hidden and the space on the screens. `Drop` gives the taskbar back.
pub struct Hidden {
    stop: SyncEvent,
    update_event: SyncEvent,
    pending: Pending,
    thread: Option<JoinHandle<()>>,
}

impl Hidden {
    /// Each display can reserve at most one band per edge.
    pub fn start(screens: &[Screen], reservations: &[Reservation], emit: Emit) -> Result<Self, String> {
        screens::ensure_dpi_aware();
        let name = release_name(std::process::id());
        let stop = SyncEvent::new(true, PCWSTR(name.as_ptr()))?;
        let update_event = SyncEvent::new(false, PCWSTR::null())?;
        let pending = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::sync_channel(1);

        let (initial, reservations) = (screens.to_vec(), reservations.to_vec());
        let stop_addr = stop.addr();
        let update_addr = update_event.addr();
        let pending_clone = Arc::clone(&pending);

        let handle = thread::Builder::new()
            .name("taskbar".into())
            .spawn(move || {
                run_hidden_thread(
                    initial,
                    reservations,
                    emit,
                    stop_addr,
                    update_addr,
                    pending_clone,
                    tx,
                );
            })
            .map_err(|e| tf!("Không tạo được luồng ẩn taskbar: {e}", "Cannot start taskbar thread: {e}"))?;

        match rx.recv() {
            Ok(Ok(())) => Ok(Self {
                stop,
                update_event,
                pending,
                thread: Some(handle),
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => {
                let _ = handle.join();
                Err(t!("Luồng ẩn taskbar thoát bất ngờ", "Taskbar thread stopped unexpectedly").into())
            }
        }
    }

    pub fn stopped(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn update(&mut self, screens: &[Screen], reservations: &[Reservation]) {
        if let Ok(mut slot) = self.pending.lock() {
            *slot = Some((screens.to_vec(), reservations.to_vec()));
        }
        self.update_event.signal();
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        self.stop.signal();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// At sign-in Pilune can start before Explorer. Wait until there is a desktop and a taskbar, and go on anyway when it
/// takes too long.
fn wait_explorer(ready: impl Fn() -> bool, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    while !ready() {
        if Instant::now() >= end {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    true
}

fn explorer_ready() -> bool {
    // SAFETY: It has no parameters, and only reads the desktop window of this session.
    !unsafe { GetShellWindow() }.is_invalid() && taskbars().is_ok_and(|bars| primary(&bars))
}

fn guard_inner(bar_args: &[&str]) -> Result<u8, String> {
    screens::ensure_dpi_aware();
    let Some(_session_lock) = acquire_mutex(LOCK_NAME, 3000)? else {
        // Another guard is already running, so end quietly.
        return Ok(0);
    };
    wait_explorer(explorer_ready, Duration::from_secs(30));
    if crate::update::install_waiting() {
        return Ok(0);
    }
    let path = state_path()?;
    // Never race an outgoing worker. A failed recovery leaves the file for the child's retry.
    if let Some(_worker) = acquire_mutex(WORKER_NAME, 3000)? {
        let _ = restore_with_stats(&path, false);
        report_recovery(crate::recovery::guard_scan() == Some(true));
    }

    // SAFETY: Makes a manual stop event shared in the session, and makes sure it is not set at first.
    let stop = OwnedHandle(unsafe {
        let h = CreateEventW(None, true, false, STOP_NAME)
            .map_err(|e| format!("CreateEventW(stop): {e}"))?;
        let _ = ResetEvent(h);
        h
    });
    let _ctrl = CtrlGuard::install(stop.raw());

    let exe = env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let mut restarts = Restarts::default();

    loop {
        let used = SyncEvent::new(true, WORKSPACES_USED).ok();
        let mut child = Command::new(&exe)
            .args(bar_args)
            .env(GUARD_PID_ENV, std::process::id().to_string())
            .spawn()
            .map_err(|e| format!("spawn: {e}"))?;
        let child_handle = HANDLE(child.as_raw_handle());

        // SAFETY: child keeps its handle alive during every wait, and stop lives until the end of this function.
        let (wait, stopped, deadline) = unsafe {
            let w = WaitForMultipleObjects(&[child_handle, stop.raw()], false, INFINITE);
            let deadline = Instant::now() + Duration::from_millis(3500);
            if w != WAIT_OBJECT_0 {
                let _ = SetEvent(stop.raw());
                if WaitForSingleObject(child_handle, 1500) != WAIT_OBJECT_0 {
                    let _ = child.kill();
                }
            }
            let s = w != WAIT_OBJECT_0 || WaitForSingleObject(stop.raw(), 0) == WAIT_OBJECT_0;
            (w, s, deadline)
        };
        let status = child.wait().map_err(|e| format!("wait: {e}"))?;
        let restored = restore_with_stats(&path, false);
        // Before a restart, which would leave an already transparent window alone.
        crate::osd::restore();
        let engine = used.is_some_and(|event| {
            // SAFETY: The event is owned until the nonblocking wait completes.
            unsafe { WaitForSingleObject(event.0.raw(), 0) == WAIT_OBJECT_0 }
        });
        let budget = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
        report_recovery(acquire_mutex(WORKER_NAME, budget).ok().flatten().is_some_and(|_owner| {
            crate::recovery::recover_after_exit(engine, deadline)
        }));
        crate::drawer::restore_drawer_windows();
        if wait == WAIT_FAILED {
            return Err(t!("WaitForMultipleObjects thất bại", "WaitForMultipleObjects failed").into());
        }


        if stopped {
            crate::banners::restore();
            restored?;
            return Ok(0);
        }
        match status.code().unwrap_or(-1) {
            0 => return restored.map(|()| 0),
            code if code == i32::from(BUSY_CODE) => return restored.map(|()| BUSY_CODE),
            _ => {
                let _ = writeln!(io::stdout(), "restored={}", u8::from(restored.is_ok()));
                let _ = io::stdout().flush();
                if !restarts.allow(Instant::now()) {
                    crate::banners::restore();
                    restored?;
                    return Ok(LIMIT_CODE);
                }
            }
        }
    }
}

/// Open this same exe with `bar_args`, watch it, and always give the taskbar back when the child process ends.
pub fn guard(bar_args: &[&str]) -> ExitCode {
    match guard_inner(bar_args) {
        Ok(code) => ExitCode::from(code),
        Err(_) => {
            let _ = writeln!(io::stderr(), "ok=0");
            ExitCode::from(1)
        }
    }
}

fn restore_inner() -> Result<(), String> {
    screens::ensure_dpi_aware();
    // SAFETY: When a guard session is running, signal it to stop before waiting for the lock.
    unsafe {
        if let Ok(stop) = OpenEventW(EVENT_MODIFY_STATE, false, STOP_NAME) {
            let _guard = OwnedHandle(stop);
            let _ = SetEvent(stop);
        }
    }
    let Some(_session_lock) = acquire_mutex(LOCK_NAME, 4000)? else {
        return Err("busy".into());
    };
    let Some(_worker_lock) = acquire_mutex(WORKER_NAME, 4000)? else {
        return Err("worker".into());
    };
    let restored = restore_with_stats(&state_path()?, true);
    // The guard already fenced late requests. Keep installer retries short.
    report_recovery(crate::recovery::recover_after_exit(false, Instant::now() + Duration::from_millis(650)));
    restored
}

fn report_recovery(recovered: bool) {
    if !recovered {
        crate::files::append_log(&crate::files::Files::local_dir(), "workspaces", "recovery pending");
        let _ = writeln!(io::stderr(), "workspace recovery pending");
    }
}

pub fn show_hidden_windows() -> ExitCode {
    // Signal the live controller first. It checks this event even before the final COM call.
    // The caller has its own COM apartment and never waits for the controller lock.
    // SAFETY: Open only our session event, closing the handle on return.
    if let Ok(handle) = unsafe { OpenEventW(EVENT_MODIFY_STATE, false, SHOW_WORKSPACES) } {
        let signal = SyncEvent(OwnedHandle(handle));
        signal.signal();
        return if crate::recovery::recover_after_exit(true, Instant::now() + Duration::from_secs(6)) { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    match acquire_mutex(WORKER_NAME, 0) {
        Ok(Some(_owner)) if crate::recovery::recover_after_exit(false, Instant::now() + Duration::from_secs(6)) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

/// Always give back the taskbar, its auto-hide state and the work area from the saved file.
pub fn restore() -> ExitCode {
    match restore_inner() {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            let _ = writeln!(io::stderr(), "ok=0");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relaunch_can_release_only_the_stalled_process_taskbar() {
        let pid = std::process::id();
        let name = release_name(pid);
        let stop = SyncEvent::new(true, PCWSTR(name.as_ptr())).unwrap();
        let update = SyncEvent::new(false, PCWSTR::null()).unwrap();
        release_unresponsive_bar(pid);
        // SAFETY: Both synthetic events are owned by this test.
        unsafe {
            assert_eq!(WaitForSingleObject(stop.0.raw(), 0), WAIT_OBJECT_0);
            assert_eq!(WaitForSingleObject(update.0.raw(), 0), WAIT_TIMEOUT);
        }
    }

    fn horizontal(h: i32) -> Band {
        Band { edge: if h < 0 { Edge::Bottom } else { Edge::Top }, px: h.abs() }
    }

    fn display(handle: isize) -> Screen {
        let work = pilune_core::data::Rect { x: 0, y: 0, w: 1920, h: 1080 };
        Screen {
            info: pilune_core::data::MonitorInfo { rect: work, scale: 1., hz: 60 },
            work, handle, adapter: (1, 0), device: String::new(), key: String::new(),
        }
    }

    #[test]
    fn side_reservations_follow_display_scale_and_release_only_unused_edges() {
        for (scale, px) in [(1., 52), (1.25, 65), (1.5, 78)] {
            let mut second = display(2);
            second.info.rect.x = -1920;
            second.info.scale = scale;
            let screens = [display(1), second];
            let requested = [
                Reservation { display: 1, edge: Edge::Left, thickness: 40. },
                Reservation { display: 2, edge: Edge::Right, thickness: 52. },
            ];
            assert_eq!(targets_from_screens(&screens[..1], &requested).unwrap().len(), 1);
            let targets = targets_from_screens(&screens, &requested).unwrap();
            assert_eq!(targets.len(), 2);
            for ((m, band), width) in targets.into_iter().zip([40, px]) {
                let r = strip(m, band);
                assert_eq!(r.right - r.left, width);
                assert!(at_edge(r, m, band));
                let work = if band.edge == Edge::Left { RECT { left: r.right, ..m } } else { RECT { right: r.left, ..m } };
                let up = |r| upright(r, m, band.edge);
                assert_eq!(inset(work, m, band.edge), width);
                assert!(occupied(up(m), up(work), false, &[]));
                assert!(occupied(up(m), up(m), true, &[]));
                assert!(!occupied(up(m), up(work), false, &[up(r)]));
                assert_eq!(without_leftovers(m, work, [false; 4], |e| e == band.edge), None);
                assert_eq!(without_leftovers(m, work, [false; 4], |_| false), Some(m));
            }
        }
    }

    #[test]
    fn display_coverage_does_not_depend_on_reservations() {
        let screens = [display(1)];
        assert!(targets_from_screens(&[], &[]).is_err());
        assert!(targets_from_screens(&screens, &[]).unwrap().is_empty());
        assert!(covered(1, &screens));
        assert!(!covered(2, &screens));
        assert!(!covered(0, &screens));
        assert!(!covered(1, &[]));
        assert!(covered(2, &[display(1), display(2)]));
    }

    #[test]
    fn missing_reservations_survive_exhaustion_until_the_next_shell_event() {
        let mut wanted = Wanted { screens: vec![display(1), display(2)], reservations: vec![Reservation { display: 1, edge: Edge::Top, thickness: 32. }; 4], tries: 0 };
        assert!(wanted.missing(0));
        assert!(wanted.missing(3));
        assert!(!wanted.missing(4));
        wanted.reservations.clear();
        assert!(!wanted.missing(0));
    }

    #[test]
    fn warn_once_for_competing_edges() {
        let (tx, rx) = mpsc::channel();
        let emit: Emit = Arc::new(move |e| { tx.send(e).unwrap(); });
        let mut reported = None;
        for app in ["Dock", "Other", "Dock"] {
            emit_busy(&emit, &mut reported, busy_reason(Some(app)));
        }
        assert_eq!(rx.try_iter().count(), 1);
    }

    /// When a bar the keeper process does not understand is dropped, that part of the screen would stay empty for good.
    #[test]
    fn dropping_a_bar_sends_a_command_the_keeper_understands() {
        let keep_line = |line: &str| keep(line, &mut vec![]).is_ok();
        assert!(!keep_line("unknown 7"));
        assert!(keep_line(&clear_line(7)));
    }

    #[test]
    fn starting_before_explorer_waits_for_it() {
        let asked = Cell::new(0);
        assert!(wait_explorer(|| asked.replace(asked.get() + 1) == 3, Duration::from_secs(5)));
        assert_eq!(asked.get(), 4);
        assert!(!wait_explorer(|| false, Duration::from_millis(60)), "không có Explorer thì vẫn phải chạy tiếp");
    }

    #[test]
    fn first_show_is_hidden_immediately_per_monitor_and_only_repeats_wait() {
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
        // SAFETY: Does not switch the input desktop. Only makes, hides and shows the two windows of the test.
        unsafe {
            let desk = CreateDesktopW(w!("PiluneThuAnThanh"), None, None, Default::default(), 0x1ff, None).unwrap();
            SetThreadDesktop(desk).unwrap();
            let make = || CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), None, WS_POPUP,
                0, 0, 160, 32, None, None, None, None,
            ).unwrap();
            let pair = [make(), make()];
            let start = Instant::now();
            let mut recent = Vec::new();
            let at = |ms| start + Duration::from_millis(ms);
            let calls = Cell::new(0);
            let hide = |h| {
                calls.set(calls.get() + 1);
                hide_verified(h);
            };
            for (ms, h) in pair.into_iter().enumerate() {
                let _ = ShowWindow(h, SW_SHOWNA);
                assert!(visible(h));
                assert_eq!(hide_shown(&mut recent, &[h], at(ms as u64), hide), None);
                assert!(!visible(h));
            }
            assert_eq!(calls.get(), 2);
            for ms in [2, 4, 8, 13, 17, 24, 29, 31] {
                for h in pair { let _ = ShowWindow(h, SW_SHOWNA); }
                assert_eq!(hide_shown(&mut recent, &pair, at(ms), hide), Some(at(32)));
            }
            assert_eq!(calls.get(), 2);
            assert_eq!(hide_shown(&mut recent, &[], at(32), hide), Some(at(33)));
            assert_eq!(hide_shown(&mut recent, &[], at(33), hide), None);
            assert_eq!(calls.get(), 4);
            for h in pair {
                assert!(!visible(h));
                let _ = ShowWindow(h, SW_SHOWNA);
                assert_eq!(hide_shown(&mut recent, &[h], at(500), hide), None);
                assert!(!visible(h));
                let _ = ShowWindow(h, SW_SHOWNA);
                assert!(visible(h));
                DestroyWindow(h).unwrap();
            }
            assert_eq!(calls.get(), 6);
            assert_eq!(hide_shown(&mut recent, &[], at(600), hide), None);
            assert_eq!(calls.get(), 6);
        }
    }

    const MAIN: RECT = RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1080,
    };
    const WORK: RECT = RECT {
        bottom: 1032,
        ..MAIN
    };
    const LEFT: RECT = RECT {
        left: -1280,
        top: -200,
        right: 0,
        bottom: 824,
    };

    fn screen(bounds: RECT, work: RECT) -> MONITORINFO {
        MONITORINFO {
            rcMonitor: bounds,
            rcWork: work,
            ..Default::default()
        }
    }

    #[test]
    fn wake_check_once() {
        let now = Instant::now();
        let due = Cell::new(Some(now + Duration::from_millis(1500)));
        assert!(!take_recheck(&due, now + Duration::from_millis(1499)));
        assert!(take_recheck(&due, now + Duration::from_millis(1500)));
        assert!(!take_recheck(&due, now + Duration::from_secs(2)));
    }

    #[test]
    fn legacy_state_keeps_autohide() {
        let path = std::env::temp_dir().join(format!("pilune-guard-{}-legacy.json", std::process::id()));
        fs::write(&path, "[true,[[0,0,1920,1040]]]").unwrap();
        let state = load_state_strict(&path).unwrap();
        assert!(state.autohide && state.work_areas.is_empty());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn retry_exhaustion_reports_unsettled_and_failed() {
        assert!(retry_warning(1, Err(None)).is_none());
        assert!(retry_warning(0, Err(None)).is_some());
        assert!(retry_warning(0, Ok(())).is_some());
        assert_eq!(retry_warning(0, Err(Some("bận".into()))).as_deref(), Some("bận"));
    }

    #[test]
    fn state_round_trip() {
        let path =
            std::env::temp_dir().join(format!("pilune-guard-{}-round.json", std::process::id()));
        let s = TaskbarState {
            autohide: true,
            work_areas: vec![(LEFT, LEFT), (MAIN, WORK)],
        };
        save_state(&path, &s).unwrap();
        assert_eq!(load_state(&path), s);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn corrupt_state_returns_default() {
        let base = std::env::temp_dir();
        for (tag, bytes) in [
            ("truncated", &b"[true,[["[..]),
            ("garbage", &b"khong phai json"[..]),
            ("bad-rect", &b"[true,[[100,0,50,100]]]"[..]),
            ("empty-areas", &b"[true,[]]"[..]),
        ] {
            let path = base.join(format!("pilune-guard-{}-{tag}.json", std::process::id()));
            fs::write(&path, bytes).unwrap();
            assert_eq!(load_state(&path), TaskbarState::default(), "case {tag}");
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn restarts_sliding_window() {
        let t = Instant::now();
        let mut r = Restarts::default();
        for i in [0, 10, 20] {
            assert!(r.allow(t + Duration::from_secs(i)));
        }
        assert!(!r.allow(t + Duration::from_secs(59)));
        assert!(r.allow(t + Duration::from_secs(60)));
        assert!(!r.allow(t + Duration::from_secs(61)));
    }

    #[test]
    fn explorer_can_finish_without_spi() {
        let screens = [screen(MAIN, MAIN), screen(LEFT, LEFT)];
        assert_eq!(
            area_plan(&screens, &[(MAIN, WORK), (LEFT, LEFT)], Duration::from_millis(999)),
            Areas::Wait
        );
        let ready = [screen(MAIN, WORK), screen(LEFT, LEFT)];
        assert_eq!(
            area_plan(&ready, &[(MAIN, WORK), (LEFT, LEFT)], Duration::from_millis(800)),
            Areas::Ready
        );
        assert_eq!(
            area_plan(&ready, &[(MAIN, WORK), (LEFT, LEFT)], Duration::from_secs(1)),
            Areas::Ready
        );
    }

    #[test]
    fn fallback_only_changes_still_wrong_matching_monitors() {
        let screens = [screen(LEFT, LEFT), screen(MAIN, MAIN)];
        assert_eq!(
            area_plan(&screens, &[(MAIN, WORK), (LEFT, LEFT)], Duration::from_secs(1)),
            Areas::Set(vec![WORK])
        );
        assert_eq!(
            area_plan(&screens, &[(LEFT, LEFT)], Duration::from_secs(1)),
            Areas::Ready
        );
    }

    #[test]
    fn wake_indices_track_guard_and_explorer_handles() {
        // Without a guard: [local_stop=0, update=1, explorer?=2]
        assert_eq!(classify_wake(WAIT_OBJECT_0, false, false), Wake::LocalStop);
        assert_eq!(classify_wake(WAIT_EVENT(1), false, false), Wake::Update);
        assert_eq!(classify_wake(WAIT_EVENT(2), false, false), Wake::Messages);
        assert_eq!(
            classify_wake(WAIT_EVENT(2), false, true),
            Wake::ExplorerExit
        );
        assert_eq!(classify_wake(WAIT_EVENT(3), false, true), Wake::Messages);

        // Có guard: [local_stop=0, update=1, parent=2, global_stop=3, explorer?=4]
        assert_eq!(classify_wake(WAIT_EVENT(2), true, true), Wake::ParentExit);
        assert_eq!(classify_wake(WAIT_EVENT(3), true, true), Wake::GlobalStop);
        assert_eq!(classify_wake(WAIT_EVENT(4), true, true), Wake::ExplorerExit);
        assert_eq!(classify_wake(WAIT_EVENT(5), true, true), Wake::Messages);
        assert_eq!(classify_wake(WAIT_EVENT(4), true, false), Wake::Messages);
        assert_eq!(classify_wake(WAIT_TIMEOUT, true, true), Wake::Other);
    }

    #[test]
    fn unplug_secondary_keeps_primary_area() {
        assert_eq!(matching_area(MAIN, &[(LEFT, LEFT), (MAIN, WORK)]), Some(WORK));
        assert_eq!(matching_area(MAIN, &[(LEFT, LEFT)]), None);
    }

    #[test]
    fn resolution_change_skips_old_area() {
        for m in [
            RECT { bottom: 1200, ..MAIN },
            RECT {
                right: 2560,
                ..MAIN
            },
            RECT {
                bottom: 900,
                ..MAIN
            },
            RECT { top: -10, ..MAIN },
            RECT { left: -10, ..MAIN },
        ] {
            assert_eq!(matching_area(m, &[(MAIN, WORK)]), None);
        }
    }

    #[test]
    fn negative_coordinates() {
        let saved = RECT {
            bottom: 776,
            ..LEFT
        };
        assert_eq!(matching_area(LEFT, &[(MAIN, WORK), (LEFT, saved)]), Some(saved));
    }

    #[test]
    fn explorer_top_is_not_a_foreign_reservation() {
        let main = RECT { left: 0, top: 0, right: 3840, bottom: 2160 };
        let left = RECT { left: -1920, top: -400, right: 0, bottom: 680 };
        let right = RECT { left: 3840, top: 0, right: 5760, bottom: 1080 };
        let trays = [strip(main, horizontal(60)), strip(left, horizontal(48)), strip(right, horizontal(-48))];
        for (i, m) in [main, left, right].into_iter().enumerate() {
            let work = if i == 2 { RECT { bottom: trays[i].top, ..m } } else { RECT { top: trays[i].bottom, ..m } };
            assert!(!occupied(m, work, false, &trays[..=i]));
            assert!(!occupied(m, RECT { top: (work.top - 2).max(m.top), ..work }, false, &trays));
            assert!(occupied(m, work, true, &trays));
            assert!(occupied(m, RECT { top: work.top + 32, ..work }, false, &trays));
        }
        assert!(occupied(left, RECT { top: left.top + 48, ..left }, false, &trays[..1]));
    }

    #[test]
    fn late_secondary_is_not_a_foreign_autohide_bar() {
        let [main, left, right, own, dock] = [1usize, 2, 3, 4, 5].map(|n| HWND(n as *mut c_void));
        let foreign = |h| foreign_bar(h, &[main, left], &[own], |candidate| candidate == right);
        for h in [main, left, right, own, HWND::default()] {
            assert_eq!(foreign(h), None);
        }
        assert_eq!(foreign(dock), Some(dock));
    }

    #[test]
    #[ignore = "changes live Explorer taskbars; requires Pilune stopped and two Windows taskbars"]
    fn live_hide_every_display_even_with_one_bar_and_restore() {
        let screens = screens::screens().unwrap();
        assert_eq!(screens.len(), 2);
        assert_eq!(taskbars().unwrap().len(), 2);
        let before = auto();
        let mut hidden = Hidden::start(&screens[..1], &[], Arc::new(|_| {})).unwrap();
        for selected in [&screens[..1], &screens[1..]] {
            hidden.update(selected, &[]);
            assert!(wait_explorer(|| {
                let bars = taskbars().unwrap();
                bars.len() == 2 && bars.iter().all(|&h| !visible(h))
            }, Duration::from_secs(3)));
        }
        drop(hidden);
        assert_eq!(auto(), before);
        assert!(taskbars().unwrap().into_iter().all(visible));
    }

    #[test]
    #[ignore = "shows real Explorer trays; run only on an isolated desktop with Pilune stopped"]
    fn live_rehide_repeated_shows_and_check_the_two_pixel_edge() {
        use windows::Win32::{Foundation::POINT, UI::WindowsAndMessaging::WindowFromPoint};
        let screens = screens::screens().unwrap();
        let _hidden = Hidden::start(&screens, &[], Arc::new(|_| {})).unwrap();
        for _ in 0..3 {
            for h in taskbars().unwrap() {
                if taskbar(h) {
                    // SAFETY: Explicit live test using a verified Explorer tray.
                    unsafe { let _ = ShowWindow(h, SW_SHOWNA); }
                }
            }
            assert!(wait_explorer(|| {
                let bars = taskbars().unwrap();
                primary(&bars) && bars.into_iter().all(|h| !visible(h))
            }, Duration::from_secs(2)));
            for s in &screens {
                let r = screens::rect_to_win(s.info.rect);
                for y in [r.top, r.top + 1, r.bottom - 2, r.bottom - 1] {
                    let point = POINT { x: (r.left + r.right) / 2, y };
                    // SAFETY: Hit testing does not move the pointer or activate a window.
                    assert!(!taskbar(unsafe { WindowFromPoint(point) }));
                }
            }
        }
    }

    #[test]
    #[ignore = "requires Windows taskbars at the top on all displays and Pilune stopped"]
    fn hide_and_restore_real_top_taskbars() {
        screens::ensure_dpi_aware();
        let before = monitors().unwrap();
        assert!(before.len() >= 2 && before.iter().all(|m| m.rcWork.top > m.rcMonitor.top));
        assert!(!auto() && taskbars().unwrap().len() == before.len());
        let targets: Vec<_> = before.iter().map(|m| (m.rcMonitor, horizontal(32))).collect();
        assert_eq!(detect_conflict(&before, &taskbars().unwrap(), &targets), None);
        // The keeper process does not run in the test build, to measure only the part Explorer gives back.
        let hidden = Hidden::start(&screens::screens().unwrap(), &[], Arc::new(|_| {})).unwrap();
        assert!(wait_explorer(|| {
            let bars = taskbars().unwrap();
            bars.len() == before.len() && bars.into_iter().all(|h| !visible(h))
                && monitors().unwrap().iter().all(|m| m.rcWork.top == m.rcMonitor.top)
        }, Duration::from_secs(3)));
        drop(hidden);
        assert!(!auto() && taskbars().unwrap().into_iter().all(visible));
        let after = monitors().unwrap();
        assert!(before.iter().all(|m| after.iter().any(|a| a.rcMonitor == m.rcMonitor && a.rcWork == m.rcWork)));
    }

    #[test]
    fn bottom_conflict_ignores_only_the_explorer_strip() {
        let tray = flip(strip(LEFT, horizontal(-48)), LEFT);
        let work = |gap| flip(RECT { bottom: LEFT.bottom - gap, ..LEFT }, LEFT);
        assert!(!occupied(LEFT, work(48), false, &[tray]));
        assert!(occupied(LEFT, work(80), false, &[tray]));
        assert!(occupied(LEFT, work(0), true, &[]));
    }

    #[test]
    fn bottom_taskbar_leaves_room() {
        assert_eq!(matching_area(MAIN, &[(MAIN, WORK)]), Some(WORK));
    }

    #[test]
    fn top_edge_on_negative_monitor() {
        let m = RECT {
            left: -1920,
            top: -400,
            right: 0,
            bottom: 680,
        };
        let mut work = m;
        assert!(!occupied(m, work, false, &[]));
        work.top += 48;
        assert!(occupied(m, work, false, &[]));
        assert!(occupied(m, m, true, &[]));
        assert_eq!(strip(m, horizontal(48)).bottom, -352);
    }

    #[test]
    fn space_nobody_uses_is_given_back() {
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let stuck = RECT { top: 60, bottom: 1032, ..screen };
        let fix = |held: [bool; 2], used: [bool; 2]| without_leftovers(screen, stuck, [held[0], held[1], false, false], |edge| used[usize::from(edge == Edge::Bottom)]);
        assert_eq!(fix([false, true], [false, false]), Some(RECT { top: 0, ..stuck }), "thanh đã xuống dưới");
        assert_eq!(fix([true, false], [false, false]), Some(RECT { bottom: 1080, ..stuck }), "thanh đã lên trên");
        assert_eq!(fix([false, true], [true, false]), None, "thanh của app khác đang ở đó");
        assert_eq!(fix([true, true], [false, false]), None);
        assert_eq!(without_leftovers(screen, screen, [false; 4], |_| false), None);
    }

    #[test]
    fn leftover_space_is_cleaned_after_a_wait_and_only_a_few_times() {
        let start = Instant::now();
        let at = |n: u32| start + LEFTOVER_WAIT * n;
        let mut l = Leftover::default();
        assert!(!l.clean_now(true, at(0)));
        assert!(!l.clean_now(false, at(1)) && l.since.is_none(), "Explorer tự trả thì thôi");
        assert!(!l.clean_now(true, at(2)));
        assert_eq!((3..10).filter(|n| l.clean_now(true, at(*n))).count(), 3);
        assert!(l.since.is_none(), "hết lượt thì không hẹn giờ nữa");
    }

    /// The second screen still keeps a few pixels, although no bar is there.
    #[test]
    #[ignore = "đổi vùng làm việc thật của màn hình phụ"]
    fn stuck_space_is_given_back_on_a_real_screen() {
        screens::ensure_dpi_aware();
        let work = || monitors().unwrap().into_iter().find(|m| m.rcMonitor.left != 0).expect("cần màn hình phụ");
        let screen = work().rcMonitor;
        assert_eq!(work().rcWork, screen);
        set_work_area(strip(screen, horizontal(4 + screen.top - screen.bottom))).unwrap();
        assert_eq!(work().rcWork.top, screen.top + 4);
        for area in leftovers(&[work()], &[]) {
            set_work_area(area).unwrap();
        }
        thread::sleep(Duration::from_millis(1_000));
        assert_eq!(work().rcWork, screen);
    }

    /// When the new edge is taken, the old edge still has to be given back.
    #[test]
    #[ignore = "đổi vùng làm việc thật của màn hình phụ"]
    fn a_bar_that_cannot_move_still_frees_its_old_edge() {
        screens::ensure_dpi_aware();
        ensure_bar_class().unwrap();
        let work = || monitors().unwrap().into_iter().find(|m| m.rcMonitor.left != 0).expect("cần màn hình phụ");
        let screen = work().rcMonitor;
        let settle = || {
            let end = Instant::now() + Duration::from_millis(1_200);
            while Instant::now() < end {
                let _ = pump_messages();
                thread::sleep(Duration::from_millis(5));
            }
        };
        let other = Held::new(screen, horizontal(-4)).ok().expect("chừa được mép dưới");
        let mut bar = Held::new(screen, horizontal(4)).ok().expect("chừa được mép trên");
        settle();
        println!("trước {:?}", work().rcWork);
        let moved = bar.place(screen, horizontal(-4));
        settle();
        println!("sau, bị chiếm: {} {:?}", matches!(moved, Err(BarErr::Occupied)), work().rcWork);
        let top = work().rcWork.top;
        drop((bar, other));
        settle();
        assert_eq!((top, work().rcWork), (screen.top, screen));
    }

    /// Keep a strip of a few pixels on the second screen, then change its size and its edge in place. A maximized
    /// window there moves along.
    #[test]
    #[ignore = "đổi vùng làm việc thật của màn hình phụ"]
    fn a_bar_changes_height_and_edge_in_place() {
        screens::ensure_dpi_aware();
        ensure_bar_class().unwrap();
        let screen = monitors().unwrap().into_iter().find(|m| m.rcMonitor.left != 0).expect("cần màn hình phụ").rcMonitor;
        let mut bar = Held::new(screen, horizontal(4)).ok().expect("chừa được chỗ");
        let reserved = |h: i32, w: RECT| if h < 0 { w.bottom == strip(screen, horizontal(h)).top } else { w.top == strip(screen, horizontal(h)).bottom };
        let work = || monitors().unwrap().into_iter().find(|m| m.rcMonitor == screen).unwrap().rcWork;
        let mut report = vec![];
        for height in [4, 6, 4, -4, -6, 4] {
            let start = Instant::now();
            let asked = bar.place(screen, horizontal(height));
            let asked = match asked {
                Ok(()) => "nhận".to_string(),
                Err(BarErr::Occupied) => "bị chiếm".into(),
                Err(BarErr::Failed(e)) => e,
            };
            while !reserved(height, work()) && start.elapsed() < Duration::from_millis(1_500) {
                let _ = pump_messages();
                thread::sleep(Duration::from_millis(5));
            }
            report.push((height, asked, reserved(height, work()), start.elapsed().as_millis(), work().top, work().bottom));
        }
        for r in &report {
            println!("{r:?}");
        }
        assert!(report.iter().all(|r| r.2 && r.3 < 1_000), "{report:?}");
    }

    #[test]
    fn physical_height_scales_by_dpi() {
        assert_eq!(physical_height(48.0, 1.0), 48);
        assert_eq!(physical_height(48.0, 1.25), 60);
        assert_eq!(physical_height(48.0, 1.5), 72);
        assert_eq!(physical_height(48.0, 0.0), 48);
        assert_eq!(physical_height(0., 1.5), 1);
        let screen = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        assert_eq!((strip(screen, horizontal(48)).top, strip(screen, horizontal(48)).bottom), (0, 48));
        assert_eq!((strip(screen, horizontal(-48)).top, strip(screen, horizontal(-48)).bottom), (1032, 1080));
        assert!(at_edge(strip(screen, horizontal(-48)), screen, horizontal(-48)) && !at_edge(strip(screen, horizontal(48)), screen, horizontal(-48)));
    }

    #[test]
    fn busy_reason_extracts_exe_stem() {
        assert_eq!(
            exe_name_from_path(r"C:\Program Files\RustyFiles\RustyFiles.exe").as_deref(),
            Some("RustyFiles")
        );
        assert_eq!(
            busy_reason(exe_name_from_path(r"C:\Tools\RustyFiles.EXE").as_deref()),
            "RustyFiles đang giữ chỗ taskbar"
        );
        assert_eq!(busy_reason(None), "Một thanh khác đang giữ chỗ taskbar");
    }

    #[test]
    fn top_strip_matches_dock_and_ignores_fullscreen_windows() {
        let dock = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 48,
        };
        let full = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        let bottom = RECT {
            left: 0,
            top: 1032,
            right: 1920,
            bottom: 1080,
        };
        assert!(top_strip_score(dock, MAIN, 48).is_some());
        assert!(top_strip_score(full, MAIN, 48).is_none());
        assert!(top_strip_score(bottom, MAIN, 48).is_none());
        assert!(top_strip_score(flip(bottom, MAIN), MAIN, 48).is_some(), "thanh ở dưới thì xét mép dưới");
    }
}
