//! Makes the mouse and key messages for a click and sends them to the window that owns the tray icon.

use pilune_core::data::{Rect, TrayClick};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows::Win32::System::Threading::{
    GetProcessId, GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::UI::Shell::{
    NIN_POPUPCLOSE, NIN_POPUPOPEN, NIN_SELECT, NINF_KEY, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId,
    IsIconic, IsWindow, IsWindowVisible, PostMessageW, SW_RESTORE, SW_SHOWNORMAL,
    SetForegroundWindow, ShowWindow, WM_CLOSE, WM_CONTEXTMENU, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_USER,
};
use windows::core::{BOOL, PCWSTR, PWSTR, w};

/// Build the list of `(wParam, lParam)` for the tray protocol version of the app (0, 3 or 4).
pub fn click_messages(
    version: u32,
    click: TrayClick,
    uid: u32,
    x: i16,
    y: i16,
) -> Vec<(usize, isize)> {
    use TrayClick::*;
    let events: &[u32] = match click {
        Left if version >= 3 => &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT],
        Left | KeySelect if version < 3 => &[WM_LBUTTONDOWN, WM_LBUTTONUP],
        Right if version >= 3 => &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU],
        Right | KeyMenu if version < 3 => &[WM_RBUTTONDOWN, WM_RBUTTONUP],
        Middle => &[WM_MBUTTONDOWN, WM_MBUTTONUP],
        Double => &[WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_LBUTTONUP],
        KeySelect => &[NIN_SELECT | NINF_KEY],
        KeyMenu => &[WM_CONTEXTMENU],
        HoverIn if version == 4 => &[NIN_POPUPOPEN],
        HoverOut if version == 4 => &[NIN_POPUPCLOSE],
        _ => &[],
    };
    events
        .iter()
        .map(|&e| {
            if version == 4 {
                (x as u16 as usize | ((y as u16 as usize) << 16), ((uid << 16) | e) as isize)
            } else {
                (uid as usize, e as isize)
            }
        })
        .collect()
}

/// The center of the icon slot in screen coordinates.
pub fn click_point(at: Rect) -> (i16, i16) {
    let cx = at.x.saturating_add(at.w / 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let cy = at.y.saturating_add(at.h / 2).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    (cx, cy)
}

/// Allow the app to come to the front right before a click is sent to a real icon, so its menu closes when the user
/// clicks elsewhere.
pub fn send_live_click(
    hwnd_raw: isize,
    callback: u32,
    version: u32,
    uid: u32,
    click: TrayClick,
    at: Rect,
) -> bool {
    if callback < WM_USER || hwnd_raw == 0 {
        return false;
    }
    let hwnd = HWND(hwnd_raw as _);
    // SAFETY: Checks that the HWND is still valid, gets the PID of its owner, allows it to come to the front, and then
    // sends the callback code unchanged.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return false;
        }
        let mut owner = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
        if owner == 0 {
            return false;
        }
        let (x, y) = click_point(at);
        let messages = click_messages(version, click, uid, x, y);
        if messages.is_empty() {
            return false;
        }
        if !matches!(click, TrayClick::HoverIn | TrayClick::HoverOut) {
            let _ = AllowSetForegroundWindow(owner);
        }
        messages
            .into_iter()
            .all(|(a, b)| PostMessageW(Some(hwnd), callback, WPARAM(a), LPARAM(b)).is_ok())
    }
}

/// The fallback app is only activated when the user really clicks, and not when the mouse moves.
pub fn should_open_fallback(click: TrayClick) -> bool {
    matches!(
        click,
        TrayClick::Left
            | TrayClick::Double
            | TrayClick::Right
            | TrayClick::KeySelect
            | TrayClick::KeyMenu
    )
}

struct FindWin {
    pid: u32,
    found: Option<HWND>,
}

unsafe extern "system" fn enum_pid_window(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: The pointer to `FindWin` is on the stack during the synchronous `EnumWindows`.
    let ctx = unsafe { &mut *(l.0 as *mut FindWin) };
    let mut wpid = 0u32;
    // SAFETY: Only reads the PID, whether it is shown and the owner of the window that Windows passed in.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut wpid));
        if wpid == ctx.pid
            && IsWindowVisible(h).as_bool()
            && GetWindow(h, GW_OWNER).unwrap_or_default().0.is_null()
        {
            ctx.found = Some(h);
            return BOOL(0);
        }
    }
    BOOL(1)
}

/// Bring an open window of an app with administrator rights to the front. Returns `false` when its program file has to
/// be opened again.
pub fn focus_pid_window(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let mut ctx = FindWin { pid, found: None };
    // SAFETY: Passes a valid pointer to `ctx`, which lives as long as `EnumWindows` runs.
    unsafe {
        let _ = AllowSetForegroundWindow(pid);
        let _ = EnumWindows(Some(enum_pid_window), LPARAM(std::ptr::from_mut(&mut ctx) as isize));
        if let Some(h) = ctx.found {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
            return true;
        }
    }
    false
}

/// Open an app by the program path saved in the registry (on the tray thread, so the interface is not blocked).
pub fn launch_fallback_path(path: &str) {
    if path.is_empty() {
        return;
    }
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    // SAFETY: The UTF-16 path that ends with NUL lives through the call to `ShellExecuteW`.
    unsafe {
        let _ = ShellExecuteW(None, w!("open"), PCWSTR(wide.as_ptr()), None, None, SW_SHOWNORMAL);
    }
}

fn normalize_win_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix(r"\\?\")
        .or_else(|| trimmed.strip_prefix(r"\??\"))
        .unwrap_or(trimmed);
    stripped.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Check whether a program path is in the Windows folder (without regard to case, and only at a `\` boundary).
pub(crate) fn is_in_windows_dir(exe_path: &str, windows_dir: &str) -> bool {
    let path = normalize_win_path(exe_path);
    let win = normalize_win_path(windows_dir);
    if path.is_empty() || win.is_empty() {
        return false;
    }
    path == win
        || path
            .strip_prefix(&win)
            .is_some_and(|rest| rest.starts_with('\\'))
}

pub(crate) fn can_kill_process(
    pid: u32,
    self_pid: u32,
    exe_path: Option<&str>,
    windows_dir: &str,
    start_time: Option<u64>,
) -> bool {
    if pid == 0 || pid == self_pid || start_time.is_none() {
        return false;
    }
    let Some(path) = exe_path.map(str::trim).filter(|p| !p.is_empty()) else {
        return false;
    };
    !is_in_windows_dir(path, windows_dir)
}

/// Decide whether to call `TerminateProcess` after waiting 2 seconds.
pub(crate) fn should_force_terminate(
    exited: bool,
    actual_pid: u32,
    expected_pid: u32,
    actual_start: Option<u64>,
    expected_start: u64,
    in_windows_dir: bool,
) -> bool {
    !exited
        && expected_pid != 0
        && actual_pid == expected_pid
        && actual_start == Some(expected_start)
        && !in_windows_dir
}

pub(crate) fn windows_dir() -> String {
    let mut buf = [0u16; 260];
    // SAFETY: Reads the path of the Windows folder into a fixed local buffer.
    let len = unsafe { GetWindowsDirectoryW(Some(&mut buf)) } as usize;
    if len > 0 && len <= buf.len() {
        String::from_utf16_lossy(&buf[..len])
    } else {
        r"C:\Windows".to_string()
    }
}

fn handle_start_time(h: HANDLE) -> Option<u64> {
    let (mut c, mut e, mut k, mut u) =
        (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: `h` is a valid process handle with the right to read limited information.
    unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).ok()? };
    Some((u64::from(c.dwHighDateTime) << 32) | u64::from(c.dwLowDateTime))
}

fn handle_image_path(h: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: `h` is a valid process handle, and `buf` has `len` UTF-16 characters.
    unsafe {
        QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len)
            .ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

pub(crate) fn process_start_time(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    // SAFETY: Only opens the process to read its start time, and closes the handle at once.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let t = handle_start_time(h);
        let _ = CloseHandle(h);
        t
    }
}

struct ClosePidWins {
    pid: u32,
    wins: Vec<HWND>,
}

unsafe extern "system" fn collect_pid_windows(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: `l` points to a `ClosePidWins` that lives on the stack during `EnumWindows`.
    let ctx = unsafe { &mut *(l.0 as *mut ClosePidWins) };
    let mut wpid = 0u32;
    // SAFETY: Only reads the PID that owns the window that Windows passed in.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut wpid));
        if wpid == ctx.pid && GetWindow(h, GW_OWNER).unwrap_or_default().0.is_null() {
            ctx.wins.push(h);
        }
    }
    BOOL(1)
}

/// Send `WM_CLOSE` to the windows of the process first. If it still runs after 2 seconds, check its PID and start time
/// again and then end it.
pub(crate) fn kill_process_verified(
    pid: u32,
    expected_start: u64,
    tray_hwnd: isize,
    win_dir: &str,
) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    // SAFETY: Opens the process with the rights to read + wait, to check its identity before WM_CLOSE is sent.
    let wait_h = match unsafe {
        OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid)
    } {
        Ok(h) => h,
        Err(_) => return false,
    };
    let verified = {
        // SAFETY: `wait_h` is an open process handle.
        let actual_pid = unsafe { GetProcessId(wait_h) };
        let actual_start = handle_start_time(wait_h);
        let path = handle_image_path(wait_h);
        let in_win = path.as_deref().is_none_or(|p| is_in_windows_dir(p, win_dir));
        actual_pid == pid && actual_start == Some(expected_start) && !in_win
    };
    if !verified {
        // SAFETY: Closes a handle that was opened.
        unsafe {
            let _ = CloseHandle(wait_h);
        }
        return false;
    }

    let mut ctx = ClosePidWins { pid, wins: Vec::new() };
    // SAFETY: Gathers the windows of `pid` and then sends `WM_CLOSE` without waiting.
    unsafe {
        let _ = EnumWindows(Some(collect_pid_windows), LPARAM(std::ptr::from_mut(&mut ctx) as isize));
        if tray_hwnd != 0 {
            let th = HWND(tray_hwnd as _);
            if IsWindow(Some(th)).as_bool() {
                let mut tpid = 0u32;
                GetWindowThreadProcessId(th, Some(&mut tpid));
                if tpid == pid && !ctx.wins.contains(&th) {
                    ctx.wins.push(th);
                }
            }
        }
        for w in ctx.wins {
            let _ = PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    // Wait for 2 seconds at most, so the app can close properly by itself.
    // SAFETY: `wait_h` is alive and has the right `PROCESS_SYNCHRONIZE`.
    let exited = unsafe { WaitForSingleObject(wait_h, 2_000) } == WAIT_OBJECT_0;
    // SAFETY: Closes the waiting handle before one with the right to end the process is opened.
    unsafe {
        let _ = CloseHandle(wait_h);
    }
    if exited {
        return true;
    }

    // It still runs after 2 seconds: open the handle again, and check the PID + start time + folder again right before
    // ending it.
    // SAFETY: Opens the process for a last check, and only calls `TerminateProcess` when everything matches.
    unsafe {
        let Ok(term_h) = OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            false,
            pid,
        ) else {
            return false;
        };
        let actual_pid = GetProcessId(term_h);
        let actual_start = handle_start_time(term_h);
        let path = handle_image_path(term_h);
        let in_win = path.as_deref().is_none_or(|p| is_in_windows_dir(p, win_dir));
        let ok = if should_force_terminate(false, actual_pid, pid, actual_start, expected_start, in_win) {
            let ended = TerminateProcess(term_h, 1).is_ok();
            if ended {
                let _ = WaitForSingleObject(term_h, 1_000);
            }
            ended
        } else {
            false
        };
        let _ = CloseHandle(term_h);
        ok
    }
}
