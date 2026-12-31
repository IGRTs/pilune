//! Raw input is registered only for the lifetime of the message-only window.
use crate::status::RegWatch;
use pilune_core::touchpad::{Contact, Gesture, Recognizer};
use std::{
    collections::HashMap,
    sync::{Arc, atomic::AtomicBool},
    thread,
};
use windows::{
    Win32::{
        Devices::HumanInterfaceDevice::*,
        Foundation::*,
        System::Registry::*,
        UI::{Input::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, w},
};

const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\PrecisionTouchPad";
const PAGE: u16 = 13;
const PAD: u16 = 5;

pub fn windows_gestures() -> [bool; 4] {
    [
        "ThreeFingerSlideEnabled",
        "ThreeFingerTapEnabled",
        "FourFingerSlideEnabled",
        "FourFingerTapEnabled",
    ]
    .map(|name| {
        let mut value = 0u32;
        let mut len = 4;
        // SAFETY: Both strings live through the call and the output holds one DWORD.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(KEY),
                &HSTRING::from(name),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut value).cast()),
                Some(&mut len),
            )
        };
        status != ERROR_SUCCESS || value != 0
    })
}

pub fn connected() -> bool {
    let mut n = 0;
    let size = size_of::<RAWINPUTDEVICELIST>() as u32;
    // SAFETY: Query the count first, then supply that many initialized entries.
    unsafe {
        if GetRawInputDeviceList(None, &mut n, size) != 0 {
            return false;
        }
        let mut list = vec![RAWINPUTDEVICELIST::default(); n as usize];
        let used = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut n, size);
        list.into_iter().take(used as usize).any(|d| {
            if d.dwType != RIM_TYPEHID {
                return false;
            }
            let mut bytes = size_of::<RID_DEVICE_INFO>() as u32;
            let mut info = RID_DEVICE_INFO {
                cbSize: bytes,
                ..Default::default()
            };
            GetRawInputDeviceInfoW(
                Some(d.hDevice),
                RIDI_DEVICEINFO,
                Some((&raw mut info).cast()),
                &mut bytes,
            ) != u32::MAX
                && info.dwType == RIM_TYPEHID
                && info.Anonymous.hid.usUsagePage == PAGE
                && info.Anonymous.hid.usUsage == PAD
        })
    }
}

#[derive(Default)]
struct Frame {
    remaining: usize,
    time: u16,
    points: [Contact; 5],
    used: usize,
    recognizer: Recognizer,
}
impl Frame {
    fn packet(
        &mut self,
        time: u16,
        count: usize,
        slots: usize,
        mut contact: impl FnMut(usize) -> Option<Contact>,
        emit: &mut impl FnMut(Gesture),
    ) {
        if count != 0 || self.time != time {
            self.time = time;
            self.remaining = count;
            self.used = 0;
        }
        if count < 3
            && self.remaining < 3
            && self.used == 0
            && self.recognizer.idle()
            && (count > 0 || self.remaining == 0)
        {
            self.remaining = 0;
            return;
        }
        let take = self.remaining.min(slots);
        for i in 0..take {
            if self.used < 5
                && let Some(c) = contact(i)
            {
                self.points[self.used] = c;
                self.used += 1;
            }
        }
        self.remaining -= take;
        if self.remaining == 0 {
            self.recognizer.frame(time, &self.points[..self.used], emit);
            self.used = 0;
        }
    }
}

fn scale(c: &HIDP_VALUE_CAPS) -> Option<f32> {
    let exp = ((c.UnitsExp << 28) as i32) >> 28;
    let unit = match c.Units & 15 {
        1 => 10.,
        3 => 25.4,
        _ => return None,
    };
    let factor = unit * 10f32.powi(exp) * (c.PhysicalMax as f32 - c.PhysicalMin as f32)
        / (c.LogicalMax as f32 - c.LogicalMin as f32);
    (factor.is_finite() && factor > 0.).then_some(factor)
}
struct Slot {
    link: u16,
    x: f32,
    y: f32,
}
struct Device {
    data: Vec<usize>,
    slots: Vec<Slot>,
    frame: Frame,
}
impl Device {
    fn open(h: HANDLE) -> Option<Self> {
        let mut bytes = 0;
        // SAFETY: The aligned preparsed buffer stays alive throughout capability queries and report parsing.
        unsafe {
            if GetRawInputDeviceInfoW(Some(h), RIDI_PREPARSEDDATA, None, &mut bytes) != 0
                || bytes == 0
            {
                return None;
            }
            let mut data = vec![0usize; (bytes as usize).div_ceil(size_of::<usize>())];
            if GetRawInputDeviceInfoW(
                Some(h),
                RIDI_PREPARSEDDATA,
                Some(data.as_mut_ptr().cast()),
                &mut bytes,
            ) == u32::MAX
            {
                return None;
            }
            let pp = PHIDP_PREPARSED_DATA(data.as_ptr() as isize);
            let mut caps = HIDP_CAPS::default();
            HidP_GetCaps(pp, &mut caps).ok().ok()?;
            if (caps.UsagePage, caps.Usage) != (PAGE, PAD) {
                return None;
            }
            let mut n = caps.NumberInputValueCaps;
            let mut values = vec![HIDP_VALUE_CAPS::default(); n as usize];
            HidP_GetValueCaps(HidP_Input, values.as_mut_ptr(), &mut n, pp)
                .ok()
                .ok()?;
            values.truncate(n as usize);
            let has = |c: &HIDP_VALUE_CAPS, u| {
                c.UsagePage == 1
                    && if c.IsRange != 0 {
                        (c.Anonymous.Range.UsageMin..=c.Anonymous.Range.UsageMax).contains(&u)
                    } else {
                        c.Anonymous.NotRange.Usage == u
                    }
            };
            let mut slots = vec![];
            for x in values.iter().filter(|c| has(c, 0x30)) {
                let y = values
                    .iter()
                    .find(|c| c.LinkCollection == x.LinkCollection && has(c, 0x31))?;
                slots.push(Slot {
                    link: x.LinkCollection,
                    x: scale(x)?,
                    y: scale(y)?,
                });
            }
            (!slots.is_empty()).then_some(Self {
                data,
                slots,
                frame: Frame::default(),
            })
        }
    }
    fn report(&mut self, report: &mut [u8], emit: &mut impl FnMut(Gesture)) {
        let pp = PHIDP_PREPARSED_DATA(self.data.as_ptr() as isize);
        let value = |r: &[u8], page, link, usage| {
            let mut v = 0;
            // SAFETY: pp belongs to this device and r spans a complete report.
            unsafe { HidP_GetUsageValue(HidP_Input, page, link, usage, &mut v, pp, r) }
                .ok()
                .ok()
                .map(|_| v)
        };
        let Some(count) = value(report, PAGE, None, 0x54) else {
            return;
        };
        // A zero count can be a continuation of a larger hybrid frame.
        if count < 3 && self.frame.remaining == 0 && self.frame.recognizer.idle() {
            return;
        }
        let Some(time) = value(report, PAGE, None, 0x56) else {
            return;
        };
        self.frame.packet(
            time as u16,
            count as usize,
            self.slots.len(),
            |i| {
                let slot = &self.slots[i];
                let link = Some(slot.link);
                let mut buttons = [0u16; 16];
                let mut n = buttons.len() as u32;
                // SAFETY: n is the capacity in usages and report is exclusively borrowed.
                unsafe {
                    HidP_GetUsages(
                        HidP_Input,
                        PAGE,
                        link,
                        buttons.as_mut_ptr(),
                        &mut n,
                        pp,
                        report,
                    )
                }
                .ok()
                .ok()?;
                let active = &buttons[..n as usize];
                if !active.contains(&0x42) || !active.contains(&0x47) {
                    return None;
                }
                let axis = |usage, k| {
                    let mm = value(report, 1, link, usage)? as f32 * k;
                    (0.0..=1000.).contains(&mm).then_some(mm)
                };
                Some(Contact {
                    id: value(report, PAGE, link, 0x51)?,
                    x: axis(0x30, slot.x)?,
                    y: axis(0x31, slot.y)?,
                })
            },
            emit,
        );
    }
}

pub struct Listener {
    window: isize,
    worker: Option<thread::JoinHandle<()>>,
    _watch: Option<RegWatch>,
}
impl Listener {
    pub fn start(
        send: impl Fn(isize, Gesture) + Send + 'static,
        changed: impl Fn() + Send + Sync + 'static,
    ) -> Option<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = thread::Builder::new()
            .name("touchpad".into())
            .spawn(move || {
                // SAFETY: The static window, registration and message queue all belong to this thread.
                unsafe {
                    let Ok(hwnd) = CreateWindowExW(
                        Default::default(),
                        w!("STATIC"),
                        None,
                        WS_POPUP,
                        0,
                        0,
                        0,
                        0,
                        Some(HWND_MESSAGE),
                        None,
                        None,
                        None,
                    ) else {
                        return;
                    };
                    let mut dev = RAWINPUTDEVICE {
                        usUsagePage: PAGE,
                        usUsage: PAD,
                        dwFlags: RIDEV_INPUTSINK | RIDEV_DEVNOTIFY,
                        hwndTarget: hwnd,
                    };
                    let size = size_of::<RAWINPUTDEVICE>() as u32;
                    if RegisterRawInputDevices(&[dev], size).is_err() {
                        let _ = DestroyWindow(hwnd);
                        return;
                    }
                    let _ = tx.send(hwnd.0 as isize);
                    let mut devices = HashMap::<isize, Option<Device>>::new();
                    let mut msg = MSG::default();
                    let mut buf = vec![0usize; 256];
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        match msg.message {
                            WM_APP => break,
                            WM_INPUT_DEVICE_CHANGE => {
                                devices.remove(&msg.lParam.0);
                                send(msg.lParam.0, Gesture::Cancel);
                            }
                            WM_INPUT => input(&mut buf, &mut devices, msg.lParam, &send),
                            _ => {}
                        }
                        DispatchMessageW(&msg);
                    }
                    dev.dwFlags = RIDEV_REMOVE;
                    dev.hwndTarget = HWND::default();
                    let _ = RegisterRawInputDevices(&[dev], size);
                    let _ = DestroyWindow(hwnd);
                }
            })
            .ok()?;
        let window = rx.recv().ok()?;
        let dead = Arc::new(AtomicBool::new(false));
        let changed = Arc::new(changed);
        let notify = changed.clone();
        let watch = RegWatch::start(HKEY_CURRENT_USER, KEY, false, dead.clone(), move || {
            notify()
        })
        .or_else(|| {
            RegWatch::start(
                HKEY_CURRENT_USER,
                r"Software\Microsoft\Windows\CurrentVersion",
                true,
                dead,
                move || changed(),
            )
        });
        Some(Self {
            window,
            worker: Some(worker),
            _watch: watch,
        })
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: This private message requests shutdown on the owning thread.
        crate::worker::post_shutdown(|| unsafe { PostMessageW(Some(HWND(self.window as _)), WM_APP, WPARAM(0), LPARAM(0)) });
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn input(
    buf: &mut Vec<usize>,
    devices: &mut HashMap<isize, Option<Device>>,
    lp: LPARAM,
    send: &impl Fn(isize, Gesture),
) {
    let header = size_of::<RAWINPUTHEADER>() as u32;
    let mut size = (buf.len() * size_of::<usize>()) as u32;
    // SAFETY: Storage is word aligned. Validate returned length before reading the header and HID payload.
    unsafe {
        let handle = HRAWINPUT(lp.0 as _);
        let mut got = GetRawInputData(
            handle,
            RID_INPUT,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            header,
        );
        if got == u32::MAX && size as usize > buf.len() * size_of::<usize>() {
            buf.resize((size as usize).div_ceil(size_of::<usize>()), 0);
            got = GetRawInputData(
                handle,
                RID_INPUT,
                Some(buf.as_mut_ptr().cast()),
                &mut size,
                header,
            );
        }
        if got == u32::MAX || got < header + 8 {
            return;
        }
        let h = buf.as_ptr().cast::<RAWINPUTHEADER>().read();
        if h.dwType != RIM_TYPEHID.0 {
            return;
        }
        let id = h.hDevice.0 as isize;
        let Some(device) = devices.entry(id).or_insert_with(|| Device::open(h.hDevice)) else {
            return;
        };
        let bytes = std::slice::from_raw_parts_mut(
            buf.as_mut_ptr().cast::<u8>().add(header as usize),
            (got - header) as usize,
        );
        let len = u32::from_le_bytes(bytes[..4].try_into().unwrap()) as usize;
        let n = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        if len == 0 || n > (bytes.len() - 8) / len {
            return;
        }
        for report in bytes[8..].chunks_exact_mut(len).take(n) {
            device.report(report, &mut |event| send(id, event));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "20-second synthetic timing run"]
    fn touchpad_cpu() {
        use std::time::{Duration, Instant};
        use windows::Win32::System::{
            Threading::{GetCurrentThread, GetThreadTimes},
            WindowsProgramming::QueryThreadCycleTime,
        };
        let read = || {
            let mut k = FILETIME::default();
            let mut u = FILETIME::default();
            let mut cycles = 0;
            // SAFETY: The pseudo-handle is current and all outputs live through both calls.
            unsafe {
                let h = GetCurrentThread();
                GetThreadTimes(
                    h,
                    &mut FILETIME::default(),
                    &mut FILETIME::default(),
                    &mut k,
                    &mut u,
                )
                .unwrap();
                QueryThreadCycleTime(h, &mut cycles).unwrap();
            }
            let ticks =
                |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
            (ticks(k) + ticks(u), cycles)
        };
        for on in [false, true] {
            let mut frame = Frame::default();
            let start = Instant::now();
            let before = read();
            for i in 0..1250u64 {
                if on {
                    std::hint::black_box(&mut frame).packet(
                        (i * 80) as u16,
                        std::hint::black_box(2),
                        2,
                        |_| panic!("unexpected contact read"),
                        &mut |_| panic!("unexpected gesture"),
                    );
                }
                thread::sleep(Duration::from_millis((i + 1) * 8).saturating_sub(start.elapsed()));
            }
            let after = read();
            println!(
                "enabled={on}, elapsed={:?}, thread_ms={}, cycles={}",
                start.elapsed(),
                (after.0 - before.0) as f64 / 10000.,
                after.1 - before.1
            );
        }
    }

    #[test]
    fn synthetic_lift_and_rearm() {
        let mut f = Frame::default();
        let mut events = vec![];
        for (time, count, tips) in [
            (0, 3, 3),
            (400, 3, 3),
            (480, 2, 1),
            (560, 1, 0),
            (640, 3, 3),
            (1040, 3, 3),
        ] {
            f.packet(
                time,
                count,
                4,
                |i| {
                    (i < tips).then_some(Contact {
                        id: i as _,
                        ..Default::default()
                    })
                },
                &mut |e| events.push(e),
            );
        }
        assert_eq!(
            events,
            [
                Gesture::Start(3),
                Gesture::Tap,
                Gesture::End,
                Gesture::Start(3)
            ]
        );
    }

    #[test]
    fn hybrid_with_palm() {
        let mut frame = Frame::default();
        let mut events = vec![];
        for t in [0, 400] {
            for i in 0..4 {
                frame.packet(
                    t,
                    if i == 0 { 4 } else { 0 },
                    1,
                    |_| {
                        (i != 1).then_some(Contact {
                            id: i,
                            ..Default::default()
                        })
                    },
                    &mut |e| events.push(e),
                );
            }
        }
        assert_eq!(events, [Gesture::Start(3)]);
        let c = HIDP_VALUE_CAPS {
            Units: 0x11,
            UnitsExp: 14,
            PhysicalMax: 1000,
            LogicalMax: 2000,
            ..Default::default()
        };
        assert!((scale(&c).unwrap() - 0.05).abs() < 0.0001);
    }
}
