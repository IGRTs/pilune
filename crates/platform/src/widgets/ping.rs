//! The source for the latency to 1.1.1.1 with `IcmpSendEcho`, every 20 seconds, without administrator rights.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use pilune_core::msg::Event;
use pilune_core::widget::Data as WidgetData;
use pilune_core::widget::machine::Data;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::IpHelper::{
    ICMP_ECHO_REPLY, IP_SUCCESS, IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho,
};

use super::{Ctx, Source};
use crate::worker::PollHandle;

const TARGET: [u8; 4] = [1, 1, 1, 1];
const TIMEOUT_MS: u32 = 1_500;
/// 10 beats × 2 seconds = 20 seconds.
const EVERY_TICKS: u32 = 10;

struct PingSource {
    alive: Arc<AtomicBool>,
    _poll: PollHandle,
}

impl Drop for PingSource {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
    }
}

impl Source for PingSource {}

pub(super) fn start(ctx: &Ctx) -> Box<dyn Source> {
    let alive = Arc::new(AtomicBool::new(true));
    let in_flight = Arc::new(AtomicBool::new(false));
    let worker = ctx.worker.clone();
    let emit = ctx.emit.clone();
    let alive_poll = alive.clone();

    let poll = ctx.worker.on_bar(EVERY_TICKS, move || {
        if !alive_poll.load(Ordering::Acquire) || in_flight.swap(true, Ordering::AcqRel) {
            return;
        }
        let alive = alive_poll.clone();
        let busy = in_flight.clone();
        let emit = emit.clone();
        worker.slow(move || {
            struct Reset(Arc<AtomicBool>);
            impl Drop for Reset {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _reset = Reset(busy);
            if !alive.load(Ordering::Acquire) {
                return;
            }
            let rtt = ping_once(TARGET, TIMEOUT_MS);
            if alive.load(Ordering::Acquire) {
                emit(Event::Widget(WidgetData::Machine(Data::Ping(rtt))));
            }
        });
    });

    Box::new(PingSource { alive, _poll: poll })
}

struct IcmpHandle(HANDLE);

impl Drop for IcmpHandle {
    fn drop(&mut self) {
        // SAFETY: The handle came from `IcmpCreateFile` and is closed only once in `Drop`.
        unsafe {
            let _ = IcmpCloseHandle(self.0);
        }
    }
}

fn ping_once(addr: [u8; 4], timeout_ms: u32) -> Option<u32> {
    // SAFETY: `IcmpCreateFile` needs no administrator rights and returns a valid handle with `Ok`.
    let handle = IcmpHandle(unsafe { IcmpCreateFile() }.ok()?);
    let payload = [b'p'; 32];
    // Aligned to 8 bytes for `ICMP_ECHO_REPLY` + 32 bytes of data + 8 bytes for the extra error part.
    let mut reply = [0u64; 16];
    let dest = u32::from_ne_bytes(addr);
    // SAFETY: `payload` and `reply` have the lengths that are passed, and live through the synchronous call.
    let count = unsafe {
        IcmpSendEcho(
            handle.0,
            dest,
            payload.as_ptr().cast(),
            payload.len() as u16,
            None,
            reply.as_mut_ptr().cast(),
            size_of_val(&reply) as u32,
            timeout_ms,
        )
    };
    if count == 0 {
        return None;
    }
    // SAFETY: `reply` is aligned to `u64` and large enough for `ICMP_ECHO_REPLY`, and Windows has written at least one
    // record.
    let echo = unsafe { &*(reply.as_ptr().cast::<ICMP_ECHO_REPLY>()) };
    (echo.Status == IP_SUCCESS).then_some(echo.RoundTripTime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_loopback_answers_without_admin() {
        let rtt = ping_once([127, 0, 0, 1], 1_000);
        assert!(rtt.is_some(), "IcmpSendEcho tới 127.0.0.1 phải trả lời");
    }
}
