//! The window of the floating Discord item: always on top, never focused, dragged with the left button.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use pilune_core::data::MonitorId;
use pilune_core::msg::{Action, Msg};
use pilune_ui::{Frame, Ui, Win};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXDRAG, SM_CYDRAG, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_RBUTTONDOWN, WM_RBUTTONUP,
};

use super::{Item, Queue, Role, item};

pub struct VoiceFloat {
    pub win: Win<Action>,
    spot: Rc<Spot>,
    frames: Vec<Frame<Action>>,
}

/// What the window procedure needs, apart from the shell: it may run while the shell is borrowed.
#[derive(Default)]
struct Spot {
    monitor: Cell<MonitorId>,
    /// Corner of the item. The window itself is larger by the shadow.
    at: Cell<[i32; 2]>,
    drag: Cell<Option<Drag>>,
}

#[derive(Clone, Copy)]
struct Drag {
    pointer: [i32; 2],
    at: [i32; 2],
    moving: bool,
}

pub fn pointer() -> Option<[i32; 2]> {
    let mut p = POINT::default();
    // SAFETY: Windows only writes to the local variable.
    unsafe { GetCursorPos(&mut p) }.ok().map(|()| [p.x, p.y])
}

impl VoiceFloat {
    pub fn open(ui: &Rc<Ui>, queue: &Arc<Queue>) -> windows::core::Result<Self> {
        let spot = Rc::new(Spot::default());
        let win = {
            let (queue, spot) = (queue.clone(), spot.clone());
            Win::new(ui, false, move |input| queue.push(item(input, Role::VoiceFloat, spot.monitor.get())))?
        };
        let (hwnd, queue, s) = (win.hwnd(), queue.clone(), spot.clone());
        win.raw_input(move |msg, w, l| {
            let send = |action| queue.push(Item::Msg(Msg::Do(s.monitor.get(), action)));
            match msg {
                WM_RBUTTONDOWN | WM_RBUTTONUP => true,
                WM_LBUTTONDOWN => {
                    s.drag.set(pointer().map(|pointer| Drag { pointer, at: s.at.get(), moving: false }));
                    false
                }
                WM_MOUSEMOVE => {
                    let (Some(mut drag), Some(now)) = (s.drag.get(), pointer()) else { return false };
                    if w & 1 == 0 {
                        s.drag.set(None);
                        return false;
                    }
                    let by = [now[0] - drag.pointer[0], now[1] - drag.pointer[1]];
                    if !drag.moving {
                        // SAFETY: Only reads two system settings.
                        let far = unsafe { [GetSystemMetrics(SM_CXDRAG), GetSystemMetrics(SM_CYDRAG)] };
                        if by[0].abs() < far[0] && by[1].abs() < far[1] {
                            return false;
                        }
                        // Without the capture the window drops its press, so letting go is not a click.
                        // Both calls come back here as WM_CAPTURECHANGED, before `moving` is set.
                        // SAFETY: The window belongs to this thread and is alive while it handles a message.
                        unsafe {
                            let _ = ReleaseCapture();
                            SetCapture(hwnd);
                        }
                        send(Action::Dismiss);
                        drag.moving = true;
                        s.drag.set(Some(drag));
                    }
                    send(Action::VoiceMoved { at: [drag.at[0] + by[0], drag.at[1] + by[1]], done: false });
                    true
                }
                WM_LBUTTONUP => {
                    let Some(drag) = s.drag.take().filter(|d| d.moving) else { return false };
                    // SAFETY: Gives back the capture taken when the drag began.
                    let _ = unsafe { ReleaseCapture() };
                    let now = pointer().unwrap_or(drag.pointer);
                    let at = [drag.at[0] + now[0] - drag.pointer[0], drag.at[1] + now[1] - drag.pointer[1]];
                    send(Action::VoiceMoved { at, done: true });
                    true
                }
                WM_CAPTURECHANGED if l != hwnd.0 as isize => {
                    // Something else took the mouse: back to where the drag began.
                    if let Some(drag) = s.drag.get().filter(|d| d.moving) {
                        s.drag.set(None);
                        send(Action::VoiceMoved { at: drag.at, done: true });
                    }
                    false
                }
                _ => false,
            }
        });
        Ok(Self { win, spot, frames: Vec::new() })
    }

    pub fn show(&mut self, monitor: MonitorId, at: [i32; 2], scale: f32, frame: Frame<Action>) {
        self.spot.monitor.set(monitor);
        self.spot.at.set(at);
        self.win.origin(at[0], at[1], scale);
        if self.frames.first() != Some(&frame) {
            self.frames = vec![frame];
            self.win.set(self.frames.clone());
        }
        self.win.visible(true);
    }
}
