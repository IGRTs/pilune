//! The user has left the mouse and the keyboard for more than 2 minutes.

use pilune_core::msg::{Emit, Event};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use crate::worker::{PollHandle, Worker};

const AWAY_MS: u32 = 120_000;
/// Checked every 30 seconds, counted in beats of 2 seconds.
const EVERY: u32 = 15;

pub(crate) fn still_ms() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `info` has the right size and is only written during the call.
    unsafe { if GetLastInputInfo(&mut info).as_bool() { GetTickCount().wrapping_sub(info.dwTime) } else { 0 } }
}

/// Send `Event::Idle` on every change. Dropping the returned value stops the watching.
#[must_use]
pub fn watch(worker: &Worker, emit: Emit) -> PollHandle {
    let mut idle = false;
    worker.every(EVERY, move || {
        let now = still_ms() >= AWAY_MS;
        if now != idle {
            idle = now;
            emit(Event::Idle(now));
        }
    })
}
