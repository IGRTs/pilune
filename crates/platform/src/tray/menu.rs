//! The right-click menu of a tray app, opened from the tray card. The card loses the keyboard, as the app has to be in
//! front to open its menu, so it has to be known
//! whether the menu is still open or the user has gone elsewhere.

use pilune_core::data::Ms;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible, WS_EX_TOPMOST,
};
use windows::core::BOOL;

/// Stop watching after this grace period. A missed popup may still be open.
const OPEN_MS: Ms = 1_500;
/// The app came to the front with a real window: wait this long to see whether it is about to open a menu.
const WINDOW_MS: Ms = 600;
/// Wait a little more after the menu has closed, as the chosen entry may open a window of the app.
const GONE_MS: Ms = 300;

/// The window in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Front {
    pub hwnd: isize,
    pub pid: u32,
    /// That app has a window floating above all others. A menu of Windows is such a window too.
    pub popup: bool,
    /// Tray apps often use a hidden window for their messages, and it stays in front after the menu has closed.
    pub visible: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    /// The user has gone elsewhere, or the app has just opened its window.
    Leave,
}

#[derive(Clone, Debug)]
pub struct MenuWatch {
    before: Vec<(u32, isize)>,
    since: Ms,
    pid: Option<u32>,
    /// When the menu was last seen open.
    seen: Option<Ms>,
}

impl MenuWatch {
    pub fn new(now: Ms) -> Self {
        let mut ctx = Popup { pid: None, before: &[], visible: Vec::new(), found: false };
        enumerate(&mut ctx);
        Self { since: now, pid: None, seen: None, before: ctx.visible }
    }

    pub fn opened(mut self, now: Ms) -> Self {
        self.since = now;
        self
    }

    fn has_new_popup(&self, pid: u32) -> bool {
        let mut ctx = Popup { pid: Some(pid), before: &self.before, visible: Vec::new(), found: false };
        enumerate(&mut ctx);
        ctx.found
    }

    pub fn step(&mut self, now: Ms, front: Option<Front>) -> Step {
        // While one window gives way to another, Windows has no window in front yet.
        let Some(front) = front else { return Step::Wait };
        let waited = now.saturating_sub(self.since);
        if *self.pid.get_or_insert(front.pid) != front.pid {
            return Step::Leave;
        }
        if front.popup {
            self.seen = Some(now);
            return Step::Wait;
        }
        if front.visible {
            return if self.seen.is_some() || waited >= WINDOW_MS { Step::Leave } else { Step::Wait };
        }
        let closed = self.seen.map_or(waited >= OPEN_MS, |at| now.saturating_sub(at) >= GONE_MS);
        if closed { Step::Leave } else { Step::Wait }
    }
}

struct Popup<'a> {
    pid: Option<u32>,
    before: &'a [(u32, isize)],
    visible: Vec<(u32, isize)>,
    found: bool,
}

unsafe extern "system" fn enum_popup(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: The pointer to `Popup` is on the stack during the synchronous `EnumWindows`.
    let ctx = unsafe { &mut *(l.0 as *mut Popup) };
    let (mut pid, mut r) = (0u32, RECT::default());
    // SAFETY: Only reads the state of the window that Windows passed in.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
        if ctx.pid.is_none_or(|wanted| pid == wanted)
            && IsWindowVisible(h).as_bool()
            && GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0
            && GetWindowRect(h, &mut r).is_ok()
            && r.right > r.left
            && r.bottom > r.top
        {
            let key = (pid, h.0 as isize);
            if ctx.pid.is_none() {
                ctx.visible.push(key);
            } else {
                ctx.found = !ctx.before.contains(&key);
            }
        }
    }
    BOOL::from(!ctx.found)
}

fn enumerate(ctx: &mut Popup<'_>) {
    // SAFETY: `ctx` lives through the synchronous call. It returns an error when stopped in the middle, so the result
    // is not looked at.
    let _ = unsafe { EnumWindows(Some(enum_popup), LPARAM((ctx as *mut Popup) as isize)) };
}

pub fn front(watch: &MenuWatch) -> Option<Front> {
    let mut pid = 0u32;
    // SAFETY: Only reads the window in front.
    let (hwnd, visible) = unsafe {
        let hwnd = GetForegroundWindow();
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (hwnd, IsWindowVisible(hwnd).as_bool())
    };
    (pid != 0).then(|| Front { hwnd: hwnd.0 as isize, pid, popup: watch.has_new_popup(pid), visible })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, SW_SHOWNOACTIVATE, ShowWindow, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    fn at(pid: u32, popup: bool, visible: bool) -> Option<Front> {
        Some(Front { hwnd: 1, pid, popup, visible })
    }

    #[test]
    fn hidden_foreground_owner_never_loses_focus_on_timeout_or_popup_disappearance() {
        // A hidden window comes to the front, the menu opens slowly, and the user looks at it for a while and presses
        // Esc.
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(0, None), Step::Wait);
        assert_eq!(w.step(100, at(7, false, false)), Step::Wait);
        assert_eq!(w.step(900, at(7, true, false)), Step::Wait);
        assert_eq!(w.step(60_000, at(7, true, false)), Step::Wait);
        assert_eq!(w.step(60_100, at(7, false, false)), Step::Wait);
        assert_eq!(w.step(60_300, at(7, false, false)), Step::Leave);

        // The app opens no menu.
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(1_499, at(7, false, false)), Step::Wait);
        assert_eq!(w.step(1_500, at(7, false, false)), Step::Leave);
    }

    #[test]
    fn the_card_leaves_when_the_user_or_the_app_moves_on() {
        // A click on another app while the menu is open.
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(100, at(7, true, false)), Step::Wait);
        assert_eq!(w.step(200, at(8, false, true)), Step::Leave);

        // "Settings" is chosen in the menu, and the app opens its window.
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(100, at(7, true, false)), Step::Wait);
        assert_eq!(w.step(200, at(7, false, true)), Step::Leave);

        // The app comes to the front with a real window and only then opens the menu.
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(100, at(7, false, true)), Step::Wait);
        assert_eq!(w.step(300, at(7, true, true)), Step::Wait);
        let mut w = MenuWatch::new(0);
        assert_eq!(w.step(600, at(7, false, true)), Step::Leave);
    }

    #[test]
    fn a_floating_window_of_the_app_counts_as_its_menu() {
        let before = MenuWatch::new(0);
        // SAFETY: A window of 2 px outside the screen on this very thread, which takes no focus and is destroyed right
        // after measuring.
        unsafe {
            let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            let h = CreateWindowExW(style, w!("STATIC"), None, WS_POPUP, -30_000, -30_000, 2, 2, None, None, None, None)
                .unwrap();
            assert!(!before.has_new_popup(std::process::id()), "chưa hiện thì chưa tính");
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            assert!(before.has_new_popup(std::process::id()));
            let watch = MenuWatch::new(0);
            assert!(!watch.has_new_popup(std::process::id()));
            DestroyWindow(h).unwrap();
        }
        assert!(!before.has_new_popup(std::process::id()));
    }
}
