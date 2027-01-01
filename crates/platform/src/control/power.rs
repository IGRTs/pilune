//! Power mode, battery life, Do not disturb and Night light.
use pilune_core::t;
use crate::worker::{PollHandle, Worker};
use pilune_core::{
    data::{Power, PowerMode, PowerPlan as PlanInfo},
    msg::{ControlPage, Emit, Event, Set},
};
use std::{
    ffi::c_void,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HLOCAL, LocalFree},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
            Power::{
                ACCESS_SCHEME, GetSystemPowerStatus, PowerEnumerate, PowerGetActiveScheme,
                PowerReadFriendlyName, PowerSetActiveScheme, SYSTEM_POWER_STATUS,
            },
            Registry::*,
        },
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR, s, w},
};

pub struct PowerPlan {
    worker: Worker,
    emit: Emit,
    poll: Mutex<Option<(ControlPage, PollHandle, Arc<()>)>>,
}
impl PowerPlan {
    pub fn start(worker: &Worker, emit: Emit) -> Self {
        Self { worker: worker.clone(), emit, poll: Mutex::new(None) }
    }
    pub fn watch(&self, page: Option<ControlPage>) {
        let mut poll = self.poll.lock().unwrap();
        let Some(want) = page.filter(|p| matches!(p, ControlPage::Main | ControlPage::Power)) else {
            *poll = None;
            return;
        };
        if poll.as_ref().is_some_and(|(p, _, _)| *p == want) {
            return;
        }
        let emit = self.emit.clone();
        let token = Arc::new(());
        let active = Arc::downgrade(&token);
        let handle = self.worker.every(5, move || {
            if active.strong_count() == 0 {
                return;
            }
            let power = read();
            if active.strong_count() > 0 {
                emit(Event::Power(power));
            }
            if want == ControlPage::Power && active.strong_count() > 0 {
                let plans = read_plans();
                if active.strong_count() > 0 {
                    emit(Event::PowerPlans(plans));
                }
            }
        });
        *poll = Some((want, handle, token));
    }
    pub fn set(&self, set: Set) {
        let emit = self.emit.clone();
        let active = self.poll.lock().unwrap().as_ref().map(|(_, _, p)| Arc::downgrade(p));
        self.worker.run(move || {
            // When the card closes right after a click the command still has to run, only without reporting back.
            let mut quiet = None;
            match set {
                Set::Mode(m) => {
                    overlay(Some(m));
                }
                Set::PowerPlan(id) => {
                    let (ok, plans) = set_plan(&id);
                    if !ok || active.as_ref().is_some_and(|a| a.strong_count() > 0) {
                        emit(Event::PowerPlans(plans));
                    }
                    if !ok {
                        emit(Event::Say(t!("Không đổi được kế hoạch nguồn", "Could not change power plan").into()));
                    }
                    if active.is_some_and(|a| a.strong_count() > 0) {
                        emit(Event::Power(read()));
                    }
                    return;
                }
                Set::Quiet(_) | Set::Night(_) if !direct_toggles(crate::widgets::windows_build()) => return,
                Set::Quiet(on) => {
                    quiet = set_quiet(on).map(|()| on);
                }
                Set::Night(on) => {
                    night(Some(on));
                }
                _ => return,
            }
            if active.is_some_and(|a| a.strong_count() > 0) {
                let mut power = read();
                // Windows changes at once, but writes the record that `read` reads only some hundred milliseconds
                // later.
                power.quiet = quiet.or(power.quiet);
                emit(Event::Power(power));
            }
        });
    }
}
fn remaining(present: bool) -> Option<u32> {
    if !present { return None; }
    let mut p = SYSTEM_POWER_STATUS::default();
    // SAFETY: The buffer has the right type and is only read after Windows has filled it.
    let ok = unsafe { GetSystemPowerStatus(&mut p) }.is_ok();
    (ok && p.ACLineStatus == 0 && p.BatteryFlag & 0x88 == 0 && p.BatteryLifeTime != u32::MAX)
        .then_some(p.BatteryLifeTime / 60)
}

#[test]
#[ignore = "Đo nhánh máy bàn không pin"]
fn perf_pc_no_battery() {
    use windows::Win32::System::{ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX}, Threading::GetCurrentProcess};
    let before = std::env::var_os("PILUNE_BEFORE").is_some();
    crate::worker::measure_poll("PC", 6, 100_000, || remaining(std::hint::black_box(before)));
    let mut mem = PROCESS_MEMORY_COUNTERS_EX::default();
    // SAFETY: The buffer has the right size, and only the test process is read.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut mem).cast(), size_of_val(&mem) as u32).unwrap() };
    eprintln!("Private bytes: {}", mem.PrivateUsage);
}

// The private Quiet Hours interface and Night Light record layout were
// verified on Windows 11 only. None routes clicks to native Settings.
fn direct_toggles(build: Option<u32>) -> bool {
    build.is_some_and(|n| n >= 22_000)
}

#[test]
fn windows_10_uses_native_power_toggles() {
    assert!(!direct_toggles(Some(19045)));
    assert!(!direct_toggles(None));
    assert!(direct_toggles(Some(22000)));
}

fn read() -> Power {
    let direct = direct_toggles(crate::widgets::windows_build());
    Power {
        left: remaining(crate::status::has_battery()),
        mode: overlay(None),
        quiet: if direct { quiet() } else { None },
        night: if direct { night(None) } else { None },
    }
}
fn guid(m: PowerMode) -> GUID {
    GUID::from_u128(match m {
        PowerMode::Balanced => 0,
        PowerMode::Performance => 0xded574b5_45a0_4f42_8737_46345c09c238,
        PowerMode::Saver => 0x961cc777_2547_4f9d_8174_7d86181b8a7a,
    })
}
fn mode(id: GUID) -> Option<PowerMode> {
    [PowerMode::Saver, PowerMode::Balanced, PowerMode::Performance].into_iter().find(|m| guid(*m) == id)
}
fn overlay(set: Option<PowerMode>) -> Option<PowerMode> {
    type Overlay = unsafe extern "system" fn(*mut GUID) -> u32;
    // SAFETY: Only loads a system DLL and keeps it until the functions that take a GUID have been called.
    unsafe {
        let dll = LoadLibraryExW(w!("powrprof.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let result = (|| {
            let get: Overlay = std::mem::transmute(GetProcAddress(dll, s!("PowerGetActualOverlayScheme"))?);
            let put: Overlay = std::mem::transmute(GetProcAddress(dll, s!("PowerSetActiveOverlayScheme"))?);
            let mut id = GUID::zeroed();
            if get(&mut id) != 0 {
                return None;
            }
            let current = mode(id)?;
            if let Some(m) = set
                && m != current
                && put(&mut guid(m)) == 0
            {
                return Some(m);
            }
            Some(current)
        })();
        let _ = windows::Win32::Foundation::FreeLibrary(dll);
        result
    }
}

const ROOT: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\CloudStore\\Store\\DefaultAccount\\Current");
struct Key(HKEY);
impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: Each Key owns one key that was opened successfully.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}
/// Read a record, and overwrite it when `change` returns a new one. Returns what is in the registry after that.
fn record(suffix: &str, change: impl FnOnce(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    // SAFETY: Opens an existing key, and limits the sizes of names and data to the buffers that were allocated.
    unsafe {
        let mut root = HKEY::default();
        RegOpenKeyExW(HKEY_CURRENT_USER, ROOT, None, KEY_ENUMERATE_SUB_KEYS, &mut root).ok().ok()?;
        let root = Key(root);
        let mut path = None;
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut n = name.len() as u32;
            let status = RegEnumKeyExW(root.0, i, Some(PWSTR(name.as_mut_ptr())), &mut n, None, None, None, None);
            if status == windows::Win32::Foundation::ERROR_NO_MORE_ITEMS {
                break;
            }
            status.ok().ok()?;
            let name = String::from_utf16(&name[..n as usize]).ok()?;
            if name.split_once('$').is_some_and(|(_, s)| s == suffix) {
                if path.is_some() {
                    return None;
                }
                path = Some(HSTRING::from(format!("{name}\\{suffix}")));
            }
        }
        let mut key = HKEY::default();
        RegOpenKeyExW(root.0, &path?, None, KEY_QUERY_VALUE | KEY_SET_VALUE, &mut key).ok().ok()?;
        let key = Key(key);
        let mut buf = [0u8; 256];
        let mut n = buf.len() as u32;
        RegGetValueW(key.0, None, w!("Data"), RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr().cast()), Some(&mut n))
            .ok()
            .ok()?;
        let data = buf.get(..n as usize)?;
        let Some(new) = change(data) else { return Some(data.into()) };
        RegSetValueExW(key.0, w!("Data"), None, REG_BINARY, Some(&new)).ok().ok()?;
        Some(new)
    }
}

const QUIET_OFF: PCWSTR = w!("Microsoft.QuietHoursProfile.Unrestricted");
const QUIET_ON: PCWSTR = w!("Microsoft.QuietHoursProfile.PriorityOnly");

/// "Do not disturb" at any level counts as on.
pub(crate) fn quiet() -> Option<bool> {
    read_quiet(&record("windows.data.donotdisturb.quiethourssettings", |_| None)?)
}
fn read_quiet(data: &[u8]) -> Option<bool> {
    let (_, payload) = unwrap(data)?;
    if payload.is_empty() {
        return Some(false);
    }
    let names = |what: &str| {
        let what: Vec<u8> = what.encode_utf16().flat_map(u16::to_le_bytes).collect();
        payload.windows(what.len()).any(|w| w == what)
    };
    names("Microsoft.QuietHoursProfile.").then(|| !names("Profile.Unrestricted"))
}

/// Windows does not notice a record that we write ourselves, so the very component of the Settings page does it. There
/// is no official documentation.
fn set_quiet(on: bool) -> Option<()> {
    #[repr(C)]
    struct Vtbl {
        base: IUnknown_Vtbl,
        get_profile: usize,
        put_profile: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    }
    const CLASS: GUID = GUID::from_u128(0xf53321fa_34f8_4b7f_b9a3_361877cb94cf);
    const QUIET_HOURS: GUID = GUID::from_u128(0x6bff4732_81ec_4ffb_ae67_b6c1bc29631f);
    let _com = crate::icons::ComGuard::init();
    // SAFETY: Only called when the object has this very IID. The table was checked on Windows 11 26300: the first two
    // functions after
    // IUnknown read and set the chosen level.
    unsafe {
        let object: IUnknown = CoCreateInstance(&CLASS, None, CLSCTX_ALL).ok()?;
        let mut raw = std::ptr::null_mut();
        object.query(&QUIET_HOURS, &mut raw).ok().ok()?;
        let quiet = IUnknown::from_raw(raw);
        let table = &**raw.cast::<*const Vtbl>();
        (table.put_profile)(quiet.as_raw(), if on { QUIET_ON } else { QUIET_OFF }).ok().ok()
    }
}

fn night(set: Option<bool>) -> Option<bool> {
    // There is also `bluelightreductionstateperdevice`, but Windows 11 26300 only reads and writes this one.
    let data = record("windows.data.bluelightreduction.bluelightreductionstate", |data| {
        let on = set.filter(|on| read_night(data) == Some(!on))?;
        with_night(data, on, SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs())
    })?;
    read_night(&data)
}

/// With any unknown field it gives up, so nothing is overwritten that is not understood.
fn read_night(data: &[u8]) -> Option<bool> {
    let (_, payload) = unwrap(data)?;
    if payload.is_empty() {
        return Some(false);
    }
    let body = payload.strip_prefix(BOND)?;
    let (on, mut end) = body.strip_prefix(&[0x10, 0]).map_or((false, body), |b| (true, b));
    // The first field is only there when the user turned it on, and not when the schedule did.
    for field in [[0xd0, 0x0a], [0xc6, 0x14]] {
        if let Some(mut rest) = end.strip_prefix(&field) {
            number(&mut rest)?;
            end = rest;
        }
    }
    (end == [0]).then_some(on)
}

fn with_night(data: &[u8], on: bool, now: u64) -> Option<Vec<u8>> {
    read_night(data)?;
    let (last, _) = unwrap(data)?;
    let mut p = BOND.to_vec();
    if on {
        p.extend([0x10, 0]);
    }
    p.extend([0xd0, 0x0a, 2, 0xc6, 0x14]);
    push_time(&mut p, (now + UNIX_TO_1601) * 10_000_000);
    p.push(0);
    // Windows ignores a record that is not newer than its own, and its time may be ahead of the clock.
    Some(wrap(&p, now.max(last.saturating_add(2))))
}

/// The start of each block of Bond data.
const BOND: &[u8] = &[0x43, 0x42, 1, 0];
/// The seconds from the year 1601 to 1970.
const UNIX_TO_1601: u64 = 11_644_473_600;
const HEADER: &[u8] = &[0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 6];
/// The record of a feature that was never turned on.
const EMPTY: &[u8] = &[0x43, 0x42, 1, 0, 0x0a, 2, 1, 0, 0x2a, 0x2a, 0, 0, 0];

/// Get the time and the inside of a record.
fn unwrap(data: &[u8]) -> Option<(u64, &[u8])> {
    if data == EMPTY {
        return Some((0, &[]));
    }
    let mut rest = data.strip_prefix(HEADER)?;
    let time = number(&mut rest)?;
    let (len, tail) = rest.strip_prefix(&[0x2a, 0x2b, 0x0e])?.split_first()?;
    let payload = tail.strip_suffix(&[0, 0, 0])?;
    (payload.len() == usize::from(*len)).then_some((time, payload))
}

/// A number written in groups of 7 bits, the low group first.
fn number(rest: &mut &[u8]) -> Option<u64> {
    let n = rest.iter().take(10).position(|b| *b < 128)? + 1;
    let (digits, tail) = rest.split_at(n);
    *rest = tail;
    Some(digits.iter().enumerate().fold(0, |v, (i, b)| v | u64::from(b & 127) << (7 * i)))
}
fn push_time(buf: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        buf.push(n as u8 | 128);
        n >>= 7;
    }
    buf.push(n as u8);
}
fn wrap(payload: &[u8], now: u64) -> Vec<u8> {
    let mut data = HEADER.to_vec();
    push_time(&mut data, now);
    data.extend([0x2a, 0x2b, 0x0e, payload.len() as u8]);
    data.extend(payload);
    data.extend([0, 0, 0]);
    data
}

fn format_scheme_guid(g: GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7],
    )
}

fn parse_scheme_guid(s: &str) -> Option<GUID> {
    let s = s.trim();
    let s = s.strip_prefix('{').and_then(|r| r.strip_suffix('}')).unwrap_or(s);
    if !s.is_ascii() || s.len() != 36 {
        return None;
    }
    let b = s.as_bytes();
    if b[8] != b'-' || b[13] != b'-' || b[18] != b'-' || b[23] != b'-' {
        return None;
    }
    let d1 = u32::from_str_radix(s.get(0..8)?, 16).ok()?;
    let d2 = u16::from_str_radix(s.get(9..13)?, 16).ok()?;
    let d3 = u16::from_str_radix(s.get(14..18)?, 16).ok()?;
    let mut d4 = [0u8; 8];
    d4[0] = u8::from_str_radix(s.get(19..21)?, 16).ok()?;
    d4[1] = u8::from_str_radix(s.get(21..23)?, 16).ok()?;
    for (i, slot) in d4[2..].iter_mut().enumerate() {
        let start = 24 + i * 2;
        *slot = u8::from_str_radix(s.get(start..start + 2)?, 16).ok()?;
    }
    Some(GUID { data1: d1, data2: d2, data3: d3, data4: d4 })
}

fn plan_change_succeeded(set_ok: bool, target_id: &str, read_back: &[PlanInfo]) -> bool {
    set_ok && read_back.iter().any(|p| p.id == target_id && p.active)
}

fn active_scheme() -> Option<GUID> {
    let mut ptr: *mut GUID = std::ptr::null_mut();
    // SAFETY: Windows allocates the `GUID` with `LocalAlloc`. Its value is read, and `LocalFree` frees it at once.
    unsafe {
        if PowerGetActiveScheme(None, &mut ptr) != ERROR_SUCCESS || ptr.is_null() {
            return None;
        }
        let g = *ptr;
        let _ = LocalFree(Some(HLOCAL(ptr.cast())));
        Some(g)
    }
}

fn friendly_name(scheme: &GUID) -> Option<String> {
    let mut bytes = 0u32;
    // SAFETY: Asks for the length of the friendly name of the power plan before the buffer is allocated.
    let status = unsafe { PowerReadFriendlyName(None, Some(scheme), None, None, None, &mut bytes) };
    if (status != ERROR_SUCCESS && status != ERROR_MORE_DATA) || !(2..=65_536).contains(&bytes) {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: Reads the UTF-16 string into `buf` with exactly `len` bytes.
    let status = unsafe {
        PowerReadFriendlyName(None, Some(scheme), None, None, Some(buf.as_mut_ptr().cast::<u8>()), &mut len)
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let units = (len as usize / 2).min(buf.len());
    let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
    let name = String::from_utf16_lossy(&buf[..end]).trim().to_string();
    (!name.is_empty()).then_some(name)
}

pub(crate) fn read_plans() -> Vec<PlanInfo> {
    let active = active_scheme();
    let mut out = Vec::new();
    for index in 0..256u32 {
        let mut scheme = GUID::zeroed();
        let mut size = size_of::<GUID>() as u32;
        // SAFETY: The buffer `scheme` has `size_of::<GUID>()` bytes for `PowerEnumerate(ACCESS_SCHEME)`.
        let status = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some((&raw mut scheme).cast::<u8>()),
                &mut size,
            )
        };
        if status == ERROR_NO_MORE_ITEMS {
            break;
        }
        if status != ERROR_SUCCESS || size as usize != size_of::<GUID>() {
            break;
        }
        let id = format_scheme_guid(scheme);
        let name = friendly_name(&scheme).unwrap_or_else(|| id.clone());
        out.push(PlanInfo { id, name, active: active == Some(scheme) });
    }
    out
}

fn set_plan(id: &str) -> (bool, Vec<PlanInfo>) {
    let Some(target) = parse_scheme_guid(id) else {
        return (false, read_plans());
    };
    // SAFETY: `target` is a valid GUID of a power plan on the stack.
    let set_ok = unsafe { PowerSetActiveScheme(None, Some(&target)) } == ERROR_SUCCESS;
    let plans = read_plans();
    let canonical = format_scheme_guid(target);
    (plan_change_succeeded(set_ok, &canonical, &plans), plans)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overlay_guid_to_mode() {
        for m in [PowerMode::Balanced, PowerMode::Performance, PowerMode::Saver] {
            assert_eq!(mode(guid(m)), Some(m));
        }
        assert_eq!(mode(GUID::from_u128(1)), None);
    }
    fn bytes(hex: &str) -> Vec<u8> {
        hex.split(' ').map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    /// Two records that Windows 11 26300 itself wrote when it was turned on and off in Settings.
    const NIGHT_ON: &str = "43 42 01 00 0a 02 01 00 2a 06 bd d9 b4 d9 06 2a 2b 0e 15 43 42 01 00 10 00 d0 0a 02 c6 14 \
                            88 c7 e2 a4 b7 f6 e4 ee 01 00 00 00 00";
    const NIGHT_OFF: &str = "43 42 01 00 0a 02 01 00 2a 06 c1 d9 b4 d9 06 2a 2b 0e 13 43 42 01 00 d0 0a 02 c6 14 \
                             ad d2 a1 b9 b7 f6 e4 ee 01 00 00 00 00";

    #[test]
    fn night_records_match_windows() {
        let (on, off) = (bytes(NIGHT_ON), bytes(NIGHT_OFF));
        assert_eq!((read_night(&on), read_night(&off)), (Some(true), Some(false)));
        // When written in that very second, only the fraction of a second in the inner time differs.
        let time = |data: &[u8]| {
            let mut rest = &data[data.len() - 13..];
            number(&mut rest).unwrap() / 10_000_000
        };
        for (from, on, to) in [(&off, true, &on), (&on, false, &off), (&EMPTY.to_vec(), true, &on)] {
            let unix = time(to) - UNIX_TO_1601;
            let got = with_night(from, on, unix).unwrap();
            assert_eq!(got.len(), to.len());
            assert_eq!(time(&got), time(to));
            let head = got.len() - 13;
            assert_eq!(got[15..head], to[15..head]);
            assert_eq!(got[got.len() - 4..], to[to.len() - 4..]);
        }
    }

    #[test]
    fn records_round_trip_and_unknown_ones_are_left_alone() {
        // Turned on by the schedule there is no "by the user" field.
        let schedule = [BOND, &[0xc6, 0x14, 0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87, 1, 0]].concat();
        for mut data in [EMPTY.to_vec(), bytes(NIGHT_OFF), wrap(&schedule, 1_700_000_000)] {
            let mut last = unwrap(&data).unwrap().0;
            for on in [true, false, true] {
                assert_eq!(read_night(&data), Some(!on));
                // Two clicks within the same second still have to move the time forward.
                data = with_night(&data, on, 1_700_000_001).unwrap();
                assert_eq!(read_night(&data), Some(on));
                let (time, _) = unwrap(&data).unwrap();
                assert!(time > last, "{time} không mới hơn {last}");
                last = time;
            }
            for i in 0..data.len() {
                assert!(with_night(&data[..i], true, 1).is_none());
            }
            data[0] = 0;
            assert!(with_night(&data, true, 1).is_none());
        }
        let odd = wrap(&[BOND, &[0x10, 0, 0xca, 0x32, 0, 0]].concat(), 1);
        assert!(with_night(&odd, true, 2).is_none());
        // A broken time must not overflow.
        assert!(with_night(&wrap(&[BOND, &[0]].concat(), u64::MAX), true, 2).is_some());
    }

    #[test]
    fn quiet_is_on_at_any_level() {
        let record = |level: &str| {
            let name = format!("Microsoft.QuietHoursProfile.{level}");
            let mut p = vec![0x43, 0x42, 1, 0, 0xc2, 10, 1, 0xd2, 20, name.len() as u8];
            p.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
            p.extend([0xca, 40, 0, 0]);
            wrap(&p, 1_700_000_000)
        };
        assert_eq!(read_quiet(&record("Unrestricted")), Some(false));
        assert_eq!(read_quiet(&record("PriorityOnly")), Some(true));
        assert_eq!(read_quiet(&record("AlarmsOnly")), Some(true));
        assert_eq!((read_quiet(EMPTY), read_quiet(&[]), read_quiet(&wrap(BOND, 1))), (Some(false), None, None));
    }

    #[test]
    fn scheme_guid_round_trips_and_verifies_switch() {
        let g = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
        let text = format_scheme_guid(g);
        assert_eq!(text, "381b4222-f694-41f0-9685-ff5bb260df2e");
        assert_eq!(parse_scheme_guid(&text), Some(g));
        assert_eq!(parse_scheme_guid(&format!("{{{}}}", text.to_uppercase())), Some(g));
        assert_eq!(parse_scheme_guid("invalid"), None);

        let plans = vec![
            PlanInfo { id: text.clone(), name: "A".into(), active: true },
            PlanInfo { id: "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into(), name: "B".into(), active: false },
        ];
        assert!(plan_change_succeeded(true, &text, &plans));
        assert!(!plan_change_succeeded(false, &text, &plans));
        assert!(!plan_change_succeeded(true, "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c", &plans));
    }

    #[test]
    fn reads_real_windows_power_plans_read_only() {
        let plans = read_plans();
        println!("power_plans_count={}", plans.len());
        assert!(!plans.is_empty(), "phải đọc được ít nhất một kế hoạch nguồn của Windows");
        assert!(plans.iter().all(|p| parse_scheme_guid(&p.id).is_some() && !p.name.is_empty()));
        assert_eq!(plans.iter().filter(|p| p.active).count(), 1, "phải có đúng một kế hoạch đang dùng");
    }
}
