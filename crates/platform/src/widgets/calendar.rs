//! The data for the date and time group: world clocks (with daylight saving from Windows), eye breaks and ICS
//! calendars.
//!
//! There is no permanent thread: it uses `Worker::every` and `worker::aside`.
//! Calendar addresses and the content of events are never written to a log or a file.

use pilune_core::t;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use pilune_core::config::Config;
use pilune_core::data::Unix;
use pilune_core::msg::{Emit, Event};
use pilune_core::settings;
use pilune_core::widget::ics::{self, CalendarEvent, LocalDateTime};
use pilune_core::widget::{Data, time, zones};
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::SystemInformation::{GetSystemTime, GetTickCount};
use windows::Win32::System::Time::{
    DYNAMIC_TIME_ZONE_INFORMATION, EnumDynamicTimeZoneInformation, FileTimeToSystemTime,
    SystemTimeToFileTime, SystemTimeToTzSpecificLocalTimeEx, TzSpecificLocalTimeToSystemTimeEx,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use super::{Ctx, Source};
use crate::http;
use crate::secrets;
use crate::worker::{self, PollHandle, Worker};

/// The offsets of the time zones are worked out again every 15 minutes (450 beats of 2 seconds).
const ZONES_EVERY: u32 = 450;
/// How long the mouse and the keyboard were left alone is checked every 30 seconds (15 beats of 2 seconds).
const BREAK_EVERY: u32 = 15;
const BREAK_AWAY_MS: u32 = 5 * 60 * 1_000;

/// ICS calendars are downloaded every 15 minutes, with 5 MB and 20 seconds at most for each source.
const CAL_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// When two of the 2-second beats are further apart than this, the computer has just woken up, and it is not the
/// background thread being busy.
const CAL_RESUME_GAP: Duration = Duration::from_secs(60);
const CAL_LIMIT: usize = 5 * 1024 * 1024;
const CAL_TIMEOUT: Duration = Duration::from_secs(20);
/// The seconds between the start of FILETIME (1/1/1601) and of Unix time (1/1/1970).
const EPOCH_DIFF_SECS: i64 = 11_644_473_600;
const TICKS_PER_SEC: i64 = 10_000_000;

/// The table of every dynamic time zone in Windows, read only once.
fn all_zones() -> &'static HashMap<String, DYNAMIC_TIME_ZONE_INFORMATION> {
    static MAP: OnceLock<HashMap<String, DYNAMIC_TIME_ZONE_INFORMATION>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = HashMap::new();
        let mut idx = 0u32;
        loop {
            let mut info = DYNAMIC_TIME_ZONE_INFORMATION::default();
            // SAFETY: `info` can be written, and the function fills it for each `idx`.
            let code = unsafe { EnumDynamicTimeZoneInformation(idx, &mut info) };
            if code != 0 {
                break;
            }
            let end = info.TimeZoneKeyName.iter().position(|&c| c == 0).unwrap_or(info.TimeZoneKeyName.len());
            let key = String::from_utf16_lossy(&info.TimeZoneKeyName[..end]);
            if !key.is_empty() {
                map.insert(key, info);
            }
            idx = idx.saturating_add(1);
        }
        map
    })
}

fn filetime_ticks(st: &SYSTEMTIME) -> Option<i64> {
    let mut ft = FILETIME::default();
    // SAFETY: `st` and `ft` are valid pointers that live through the call.
    unsafe { SystemTimeToFileTime(st, &mut ft).ok()? };
    Some(((u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)) as i64)
}

fn unix_to_systemtime(unix: Unix) -> Option<SYSTEMTIME> {
    let ticks = unix.checked_add(EPOCH_DIFF_SECS)?.checked_mul(TICKS_PER_SEC)?;
    if ticks < 0 {
        return None;
    }
    let u = ticks as u64;
    let ft = FILETIME { dwLowDateTime: u as u32, dwHighDateTime: (u >> 32) as u32 };
    let mut st = SYSTEMTIME::default();
    // SAFETY: `ft` and `st` are valid through the call.
    unsafe { FileTimeToSystemTime(&ft, &mut st).ok()? };
    Some(st)
}

fn systemtime_to_unix(st: &SYSTEMTIME) -> Option<Unix> {
    Some(filetime_ticks(st)?.div_euclid(TICKS_PER_SEC) - EPOCH_DIFF_SECS)
}

fn utc_now_systemtime() -> SYSTEMTIME {
    // SAFETY: It needs nothing, and Windows returns the current time in UTC.
    unsafe { GetSystemTime() }
}

/// The offset of the computer's local time from UTC in minutes at the time `utc`.
pub(crate) fn local_offset_at(utc: &SYSTEMTIME) -> Option<i16> {
    let mut local = SYSTEMTIME::default();
    // SAFETY: `None` asks Windows to use the current time zone of the computer, and both pointers are valid.
    unsafe { SystemTimeToTzSpecificLocalTimeEx(None, utc, &mut local).ok()? };
    let diff = (filetime_ticks(&local)? - filetime_ticks(utc)?) / 600_000_000;
    i16::try_from(diff).ok()
}

/// Work out the offset of a Windows time zone from UTC in minutes at a given time in UTC (with daylight saving).
pub(crate) fn zone_offset_at(tz_key: &str, utc: &SYSTEMTIME) -> Option<i16> {
    let info = all_zones().get(tz_key)?;
    let mut local = SYSTEMTIME::default();
    // SAFETY: `info`, `utc` and `local` are valid pointers that live through the call.
    unsafe { SystemTimeToTzSpecificLocalTimeEx(Some(info), utc, &mut local).ok()? };
    let diff = (filetime_ticks(&local)? - filetime_ticks(utc)?) / 600_000_000;
    i16::try_from(diff).ok()
}

/// Turn a local date and time in the Windows time zone `win_tz` (`None` is the computer's own) into `Unix`, with
/// daylight saving.
pub(crate) fn tz_local_to_unix(win_tz: Option<&str>, dt: LocalDateTime) -> Option<Unix> {
    if win_tz == Some("UTC") {
        let dn = time::day_number(dt.year, dt.month, dt.day);
        return Some(
            dn * 86_400 + i64::from(dt.hour) * 3_600 + i64::from(dt.minute) * 60 + i64::from(dt.second),
        );
    }
    let st = SYSTEMTIME {
        wYear: u16::try_from(dt.year).ok()?,
        wMonth: u16::from(dt.month),
        wDay: u16::from(dt.day),
        wHour: u16::from(dt.hour),
        wMinute: u16::from(dt.minute),
        wSecond: u16::from(dt.second),
        ..Default::default()
    };
    let tz_ptr = match win_tz {
        Some(key) => Some(all_zones().get(key)? as *const DYNAMIC_TIME_ZONE_INFORMATION),
        None => None,
    };
    let mut utc = SYSTEMTIME::default();
    // SAFETY: `tz_ptr` points to a static table that lives as long as the process (or is `None`), and `st` and `utc`
    // are valid.
    unsafe { TzSpecificLocalTimeToSystemTimeEx(tz_ptr, &st, &mut utc).ok()? };
    systemtime_to_unix(&utc)
}

/// Turn `Unix` into `(day_number, hour, minute)` in the computer's local time (with daylight saving).
fn unix_to_local_host(unix: Unix) -> (i64, u8, u8) {
    if let Some(utc) = unix_to_systemtime(unix) {
        let mut local = SYSTEMTIME::default();
        // SAFETY: `None` uses the current time zone of the computer, and `utc` and `local` are valid.
        if unsafe { SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local) }.is_ok() {
            let dn = time::day_number(i32::from(local.wYear), local.wMonth as u8, local.wDay as u8);
            return (dn, local.wHour as u8, local.wMinute as u8);
        }
    }
    let day = unix.div_euclid(86_400);
    let rem = unix.rem_euclid(86_400);
    (day, (rem / 3_600) as u8, ((rem % 3_600) / 60) as u8)
}

fn emit_zone_offsets(names: &[String], emit: &Emit) {
    let utc = utc_now_systemtime();
    let local = local_offset_at(&utc).unwrap_or(420);
    let offset = |c: &zones::City| zone_offset_at(c.tz, &utc).unwrap_or(c.offset);
    // The list in Settings needs the time of every place, and a name in the configuration may be written slightly
    // differently.
    let known = zones::CITIES.iter().map(|c| (c.name.to_string(), offset(c)));
    let written = names.iter().filter_map(|n| Some((n.clone(), offset(zones::find(n)?))));
    let cities = known.chain(written).collect();
    emit(Event::Widget(Data::Time(time::Data::ZoneOffsets { local, cities })));
}

pub(super) fn read_zones(ctx: &Ctx) {
    let (emit, names) = (ctx.emit.clone(), ctx.config.world_clock.places.clone());
    ctx.worker.run(move || emit_zone_offsets(&names, &emit));
}

struct ZonesSource {
    worker: Worker,
    emit: Emit,
    names: Arc<Mutex<Vec<String>>>,
    _poll: PollHandle,
}

impl Source for ZonesSource {
    fn config(&mut self, config: &Config) {
        let next = config.world_clock.places.clone();
        let mut cur = self.names.lock().unwrap();
        if *cur == next {
            return;
        }
        *cur = next.clone();
        drop(cur);
        let emit = self.emit.clone();
        self.worker.run(move || emit_zone_offsets(&next, &emit));
    }
}

pub fn start_zones(ctx: &Ctx) -> Box<dyn Source> {
    let names = Arc::new(Mutex::new(ctx.config.world_clock.places.clone()));
    let n = names.clone();
    let emit = ctx.emit.clone();
    let poll = ctx.worker.every(ZONES_EVERY, move || {
        let list = n.lock().unwrap().clone();
        emit_zone_offsets(&list, &emit);
    });
    Box::new(ZonesSource { worker: ctx.worker.clone(), emit: ctx.emit.clone(), names, _poll: poll })
}

// ---- Eye breaks ----

fn still_ms() -> u32 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `info` has the right size and is only written during the call.
    unsafe { if GetLastInputInfo(&mut info).as_bool() { GetTickCount().wrapping_sub(info.dwTime) } else { 0 } }
}

struct BreaksSource {
    _poll: PollHandle,
}

impl Source for BreaksSource {}

pub fn start_breaks(ctx: &Ctx) -> Box<dyn Source> {
    let emit = ctx.emit.clone();
    let mut last_tick = Instant::now();
    let mut resting = 0;
    let poll = ctx.worker.every(BREAK_EVERY, move || {
        let now = Instant::now();
        let gap = now.saturating_duration_since(last_tick);
        last_tick = now;
        let idle = still_ms();
        // A gap of >= 5 minutes means the computer slept or was locked long enough to count as a break.
        let away_ms = if gap >= Duration::from_millis(u64::from(BREAK_AWAY_MS)) {
            gap.as_millis().min(u32::MAX as u128) as u32
        } else {
            idle
        };
        // Only reported when a break starts and when the user is back, without waking the interface during the whole
        // absence.
        let was = std::mem::replace(&mut resting, if away_ms >= BREAK_AWAY_MS { away_ms } else { 0 });
        if (was == 0) != (resting == 0) || gap >= Duration::from_millis(u64::from(BREAK_AWAY_MS)) {
            emit(Event::Widget(Data::Time(time::Data::BreakIdle(was.max(resting)))));
        }
    });
    Box::new(BreaksSource { _poll: poll })
}

// ---- Downloading ICS ----

pub(crate) enum FetchReply {
    NotModified,
    Ok { body: Vec<u8>, etag: Option<String> },
}

/// Ask for the calendar file with the `etag` of last time, so it is not downloaded again when nothing is new.
pub(crate) fn fetch_ics(url: &str, etag: Option<&str>, limit: usize, timeout: Duration) -> io::Result<FetchReply> {
    let since: Vec<(&str, &str)> = etag.map(|t| ("If-None-Match", t)).into_iter().collect();
    let reply = http::send("GET", url, &since, None, limit, timeout, http::Redirects::Follow)?;
    match reply.status {
        304 => Ok(FetchReply::NotModified),
        200..=299 => Ok(FetchReply::Ok { body: reply.body, etag: reply.etag }),
        _ => Err(io::Error::other(t!("máy chủ lịch báo lỗi", "Calendar server error"))),
    }
}

// ---- The source for ICS calendars ----

#[derive(Default)]
struct CachedFeed {
    /// The address and the day of the reading. When they differ everything is downloaded again, as repeated events are
    /// only spread around that day.
    url: String,
    day: i64,
    etag: Option<String>,
    events: Vec<CalendarEvent>,
}

#[derive(Default)]
struct CalShared {
    names: Vec<String>,
    cache: HashMap<String, CachedFeed>,
    dirty: bool,
    /// Whether any calendar failed in the last reading.
    failed: bool,
}

fn today_day_host() -> i64 {
    let utc = utc_now_systemtime();
    let mut local = SYSTEMTIME::default();
    // SAFETY: `None` uses the current time zone of the computer, and `utc` and `local` are valid.
    if unsafe { SystemTimeToTzSpecificLocalTimeEx(None, &utc, &mut local) }.is_ok() {
        time::day_number(i32::from(local.wYear), local.wMonth as u8, local.wDay as u8)
    } else {
        time::day_number(i32::from(utc.wYear), utc.wMonth as u8, utc.wDay as u8)
    }
}

fn refresh_calendars(shared: &Arc<Mutex<CalShared>>, dead: &Arc<AtomicBool>, emit: &Emit) {
    let (names, forced) = {
        let mut st = shared.lock().unwrap();
        let forced = std::mem::take(&mut st.dirty);
        let names = st.names.clone();
        st.cache.retain(|k, _| names.contains(k));
        (names, forced)
    };

    let today = today_day_host();
    let mut failed = false;
    let mut updates: Vec<(String, CachedFeed)> = Vec::new();

    for name in names {
        if dead.load(Ordering::Acquire) {
            return;
        }
        let Some(url) = secrets::get(settings::CALENDARS, &name) else {
            failed = true;
            continue;
        };
        let etag = {
            let st = shared.lock().unwrap();
            st.cache.get(&name).filter(|c| c.url == url && c.day == today).and_then(|c| c.etag.clone())
        };
        match fetch_ics(&url, etag.as_deref(), CAL_LIMIT, CAL_TIMEOUT) {
            Ok(FetchReply::NotModified) => {}
            Ok(FetchReply::Ok { body, etag }) => {
                let text = String::from_utf8_lossy(&body);
                let events = ics::parse_and_expand(&text, &name, today, &tz_local_to_unix, &unix_to_local_host);
                updates.push((name, CachedFeed { url, day: today, etag, events }));
            }
            Err(_) => {
                failed = true;
            }
        }
    }

    if dead.load(Ordering::Acquire) {
        return;
    }

    let merged: Vec<CalendarEvent> = {
        let mut st = shared.lock().unwrap();
        // When the server says that nothing is new, the interface need not be built again either.
        if !forced && updates.is_empty() && st.failed == failed {
            return;
        }
        st.failed = failed;
        for (name, feed) in updates {
            if st.names.contains(&name) {
                st.cache.insert(name, feed);
            }
        }
        let mut all: Vec<CalendarEvent> = st
            .names
            .iter()
            .filter_map(|n| st.cache.get(n))
            .flat_map(|c| c.events.iter().cloned())
            .collect();
        all.sort_by(|a, b| {
            a.start_unix
                .cmp(&b.start_unix)
                .then_with(|| b.all_day.cmp(&a.all_day))
                .then_with(|| a.title.cmp(&b.title))
        });
        all
    };

    if !dead.load(Ordering::Acquire) {
        emit(Event::Widget(Data::Time(time::Data::Calendar { events: merged, failed })));
    }
}

struct CalendarSource {
    worker: Worker,
    emit: Emit,
    active: Option<ActiveCalendar>,
}

struct ActiveCalendar {
    shared: Arc<Mutex<CalShared>>,
    dead: Arc<AtomicBool>,
    _poll: PollHandle,
}

impl Drop for ActiveCalendar {
    fn drop(&mut self) {
        self.dead.store(true, Ordering::Release);
    }
}

impl Source for CalendarSource {
    fn config(&mut self, config: &Config) {
        let names = &config.calendar.sources;
        if names.is_empty() {
            if self.active.take().is_some() {
                clear_calendar(&self.emit);
            }
        } else if let Some(active) = &self.active {
            let mut st = active.shared.lock().unwrap();
            if st.names != *names {
                st.names.clone_from(names);
                st.dirty = true;
            }
        } else {
            self.active = Some(poll_calendar(&self.worker, self.emit.clone(), names.clone()));
        }
    }

    fn secret(&mut self, owner: &str) {
        if owner == settings::CALENDARS && let Some(active) = &self.active {
            active.shared.lock().unwrap().dirty = true;
        }
    }
}

fn clear_calendar(emit: &Emit) {
    emit(Event::Widget(Data::Time(time::Data::Calendar { events: Vec::new(), failed: false })));
}

pub fn start_calendar(ctx: &Ctx) -> Box<dyn Source> {
    let mut source = CalendarSource { worker: ctx.worker.clone(), emit: ctx.emit.clone(), active: None };
    source.config(&ctx.config);
    if source.active.is_none() {
        clear_calendar(&source.emit);
    }
    Box::new(source)
}

fn poll_calendar(worker: &Worker, emit: Emit, names: Vec<String>) -> ActiveCalendar {
    let shared = Arc::new(Mutex::new(CalShared {
        names,
        cache: HashMap::new(),
        dirty: true,
        failed: false,
    }));
    let dead = Arc::new(AtomicBool::new(false));
    let in_flight = Arc::new(AtomicBool::new(false));

    let s = shared.clone();
    let d = dead.clone();
    let mut last_tick: Option<Instant> = None;
    let mut last_fetch: Option<Instant> = None;

    let poll = worker.every(1, move || {
        if d.load(Ordering::Acquire) {
            return;
        }
        let now = Instant::now();
        let resumed = last_tick.is_some_and(|p| now.saturating_duration_since(p) >= CAL_RESUME_GAP);
        last_tick = Some(now);
        let dirty = s.lock().unwrap().dirty;
        let due = dirty || resumed || last_fetch.is_none_or(|p| now.saturating_duration_since(p) >= CAL_INTERVAL);
        if !due || in_flight.swap(true, Ordering::AcqRel) {
            return;
        }
        last_fetch = Some(now);
        let s = s.clone();
        let d = d.clone();
        let emit = emit.clone();
        let busy = in_flight.clone();
        worker::aside(move || {
            struct Reset(Arc<AtomicBool>);
            impl Drop for Reset {
                fn drop(&mut self) {
                    self.0.store(false, Ordering::Release);
                }
            }
            let _reset = Reset(busy);
            refresh_calendars(&s, &d, &emit);
        });
    });

    ActiveCalendar { shared, dead, _poll: poll }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_only_polls_while_subscribed() {
        let worker = Worker::start();
        worker.pause(true);
        let (tx, rx) = std::sync::mpsc::channel();
        let mut source = CalendarSource { worker, emit: Arc::new(move |_| tx.send(()).unwrap()), active: None };
        let mut config = Config::default();
        for _ in 0..2 {
            config.calendar.sources.push("sample".into());
            source.config(&config);
            assert!(source.active.is_some());
            config.calendar.sources.clear();
            source.config(&config);
            assert!(source.active.is_none());
            assert!(rx.try_recv().is_ok());
            source.config(&config);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn empty_calendar_needs_no_periodic_wakeups() {
        std::thread::spawn(|| {
            use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
            let name = windows::core::HSTRING::from(format!("PiluneIdleTest{}", std::process::id()));
            // SAFETY: This new thread has no windows and never switches the input desktop.
            unsafe {
                let desk = CreateDesktopW(&name, None, None, Default::default(), 0x1ff, None).unwrap();
                SetThreadDesktop(desk).unwrap();
            }
            let ctx = Ctx {
                worker: worker::Worker::start(),
                emit: Arc::new(|_| {}),
                local: Default::default(),
                config: Config::default(),
            };
            assert!(ctx.config.calendar.sources.is_empty());
            let _calendar = start_calendar(&ctx);
            let (tx, rx) = std::sync::mpsc::channel();
            ctx.worker.run(move || tx.send(()).unwrap());
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
            std::thread::sleep(Duration::from_millis(4500));
            assert_eq!(ctx.worker.timed_waits(), 0);
        }).join().unwrap();
    }
    use pilune_core::widget::zones;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn fetch_ics_sends_etag_handles_304_and_enforces_size_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for i in 0..3 {
                let Ok((mut s, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                if i == 0 {
                    let resp = "HTTP/1.1 200 OK\r\nETag: \"v1\"\r\nContent-Length: 15\r\nConnection: close\r\n\r\nBEGIN:VCALENDAR";
                    let _ = s.write_all(resp.as_bytes());
                } else if i == 1 {
                    let resp = if req.contains("If-None-Match: \"v1\"") {
                        "HTTP/1.1 304 Not Modified\r\nETag: \"v1\"\r\nConnection: close\r\n\r\n"
                    } else {
                        "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nbad"
                    };
                    let _ = s.write_all(resp.as_bytes());
                } else {
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 20\r\nConnection: close\r\n\r\n01234567890123456789";
                    let _ = s.write_all(resp.as_bytes());
                }
            }
        });
        let url = format!("http://127.0.0.1:{port}/cal.ics");
        let r1 = fetch_ics(&url, None, 1024, Duration::from_secs(3)).unwrap();
        let FetchReply::Ok { body, etag } = r1 else { panic!("phải trả 200") };
        assert_eq!(body, b"BEGIN:VCALENDAR");
        assert_eq!(etag.as_deref(), Some("\"v1\""));

        let r2 = fetch_ics(&url, etag.as_deref(), 1024, Duration::from_secs(3)).unwrap();
        assert!(matches!(r2, FetchReply::NotModified));

        let r3 = fetch_ics(&url, None, 10, Duration::from_secs(3));
        assert!(r3.is_err(), "vượt giới hạn byte phải báo lỗi");
    }

    #[test]
    fn every_city_timezone_resolves_and_handles_dst_on_windows() {
        let winter = SYSTEMTIME { wYear: 2026, wMonth: 1, wDay: 15, wHour: 12, ..Default::default() };
        let summer = SYSTEMTIME { wYear: 2026, wMonth: 7, wDay: 15, wHour: 12, ..Default::default() };

        assert_eq!(zone_offset_at("GMT Standard Time", &winter), Some(0));
        assert_eq!(zone_offset_at("GMT Standard Time", &summer), Some(60));
        assert_eq!(zone_offset_at("Pacific Standard Time", &winter), Some(-480));
        assert_eq!(zone_offset_at("Pacific Standard Time", &summer), Some(-420));
        assert_eq!(zone_offset_at("SE Asia Standard Time", &winter), Some(420));
        assert_eq!(zone_offset_at("Tokyo Standard Time", &summer), Some(540));

        // Turn a local time in the US (with daylight saving) into Unix time.
        let win_u = tz_local_to_unix(
            Some("Pacific Standard Time"),
            LocalDateTime { year: 2026, month: 1, day: 15, hour: 9, minute: 0, second: 0 },
        )
        .unwrap();
        let sum_u = tz_local_to_unix(
            Some("Pacific Standard Time"),
            LocalDateTime { year: 2026, month: 7, day: 15, hour: 9, minute: 0, second: 0 },
        )
        .unwrap();
        // 09:00 PST (UTC-8) is 17:00 UTC, and 09:00 PDT (UTC-7) is 16:00 UTC.
        assert_eq!(win_u.rem_euclid(86_400), 17 * 3_600);
        assert_eq!(sum_u.rem_euclid(86_400), 16 * 3_600);

        assert!(!zones::CITIES.is_empty());
        for city in zones::CITIES {
            assert!(
                zone_offset_at(city.tz, &winter).is_some(),
                "mã múi giờ Windows không hợp lệ cho {}: {}",
                city.name,
                city.tz
            );
        }
    }
}
