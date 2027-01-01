//! Reads the list of displays: real coordinates, work area, scale, refresh rate and adapter.

use std::mem::size_of;
use std::sync::Once;

use pilune_core::data::{MonitorInfo, Rect};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER,
    DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS,
    QueryDisplayConfig,
};
use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, LPARAM, LUID, RECT};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, ENUM_DISPLAY_SETTINGS_FLAGS, EnumDisplayMonitors,
    EnumDisplaySettingsExW, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::{BOOL, PCWSTR};

#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub info: MonitorInfo,
    pub work: Rect,
    pub handle: isize,
    pub adapter: (u32, i32),
    pub device: String,
    pub key: String,
}

static DPI_INIT: Once = Once::new();

pub(crate) fn ensure_dpi_aware() {
    DPI_INIT.call_once(|| {
        // SAFETY: Turns on per-monitor DPI awareness V2 once for the process, and ignores it when it was set before.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
    });
}

fn rect_from_win(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
    }
}

pub(crate) fn rect_to_win(r: Rect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

/// Whole display and the part the bar leaves free, as they are now.
pub(crate) fn work_of(handle: isize) -> Option<(Rect, Rect)> {
    use windows::Win32::Graphics::Gdi::MONITORINFO;
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: `info` has the size it says. A display that is gone gives `false`.
    unsafe { GetMonitorInfoW(HMONITOR(handle as _), &mut info) }.as_bool().then(|| (rect_from_win(info.rcMonitor), rect_from_win(info.rcWork)))
}

fn rational_to_hz(numerator: u32, denominator: u32) -> u32 {
    if denominator == 0 {
        return 0;
    }
    ((u64::from(numerator) + u64::from(denominator) / 2) / u64::from(denominator)) as u32
}

fn utf16_prefix(buf: &[u16]) -> &[u16] {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    &buf[..len]
}

fn sort_screens(items: &mut [(bool, Screen)]) {
    items.sort_by_key(|(primary, s)| (!*primary, s.info.rect.x, s.info.rect.y));
}

struct DisplaySourceMeta {
    device: [u16; 32],
    key: String,
    adapter: LUID,
    hz: u32,
}

fn query_display_sources() -> Vec<DisplaySourceMeta> {
    let mut paths = Vec::new();
    for attempt in 0..4 {
        let mut path_count = 0u32;
        let mut mode_count = 0u32;
        // SAFETY: Passes valid pointers for GetDisplayConfigBufferSizes to write to.
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        if status != ERROR_SUCCESS || path_count == 0 {
            return Vec::new();
        }
        paths.resize(path_count as usize, DISPLAYCONFIG_PATH_INFO::default());
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: paths and modes have exactly the path_count and mode_count items just allocated.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                None,
            )
        };
        if status == ERROR_SUCCESS {
            paths.truncate(path_count as usize);
            break;
        }
        if status != ERROR_INSUFFICIENT_BUFFER || attempt == 3 {
            return Vec::new();
        }
    }

    let mut sources = Vec::with_capacity(paths.len());
    for path in &paths {
        let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                adapterId: path.sourceInfo.adapterId,
                id: path.sourceInfo.id,
            },
            viewGdiDeviceName: [0; 32],
        };
        // SAFETY: header stands at the start of the repr(C) struct, and size matches DISPLAYCONFIG_SOURCE_DEVICE_NAME.
        let rc = unsafe { DisplayConfigGetDeviceInfo(&mut src.header) };
        if rc == ERROR_SUCCESS.0 as i32 {
            let hz = rational_to_hz(
                path.targetInfo.refreshRate.Numerator,
                path.targetInfo.refreshRate.Denominator,
            );
            use windows::Win32::Devices::Display::{DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME};
            let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: path.targetInfo.adapterId,
                    id: path.targetInfo.id,
                },
                ..Default::default()
            };
            // SAFETY: header stands at the start of the target struct, and the size includes the buffer for the device
            // name.
            let ok = unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } == 0;
            let name = utf16_prefix(&target.monitorDevicePath);
            let key = if ok && !name.is_empty() {
                format!("m{:016x}", pilune_core::settings::code(&String::from_utf16_lossy(name)))
            } else {
                String::new()
            };
            sources.push(DisplaySourceMeta {
                key,
                device: src.viewGdiDeviceName,
                adapter: path.sourceInfo.adapterId,
                hz,
            });
        }
    }
    sources
}

fn query_hz_fallback(device: &[u16; 32]) -> u32 {
    let mut devmode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: device ends with NUL as GetMonitorInfoW returned it, and devmode.dmSize was set correctly.
    let ok = unsafe {
        EnumDisplaySettingsExW(
            PCWSTR(device.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut devmode,
            ENUM_DISPLAY_SETTINGS_FLAGS(0),
        )
    };
    if ok.as_bool() {
        devmode.dmDisplayFrequency
    } else {
        0
    }
}

struct EnumState {
    sources: Vec<DisplaySourceMeta>,
    items: Vec<(bool, Screen)>,
}

unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    // SAFETY: lparam points to the EnumState on the stack of screens(), which lives through the synchronous call.
    let state = unsafe { &mut *(lparam.0 as *mut EnumState) };

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: monitorInfo stands at the start of MONITORINFOEXW (repr(C)), and cbSize is the size of MONITORINFOEXW.
    let ok = unsafe { GetMonitorInfoW(hmonitor, &raw mut info.monitorInfo) };
    if !ok.as_bool() {
        return BOOL(1);
    }

    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    // SAFETY: EnumDisplayMonitors gave hmonitor, and dpi_x and dpi_y can be written.
    if unsafe { GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_err()
        || dpi_x == 0
    {
        dpi_x = 96;
    }

    let dev_name = utf16_prefix(&info.szDevice);
    let (adapter, mut hz, key) = state
        .sources
        .iter()
        .find(|s| utf16_prefix(&s.device) == dev_name)
        .map(|s| (s.adapter, s.hz, s.key.clone()))
        .unwrap_or_default();
    if hz == 0 {
        hz = query_hz_fallback(&info.szDevice);
    }

    let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
    state.items.push((
        primary,
        Screen {
            info: MonitorInfo {
                rect: rect_from_win(info.monitorInfo.rcMonitor),
                scale: dpi_x as f32 / 96.0,
                hz,
            },
            work: rect_from_win(info.monitorInfo.rcWork),
            handle: hmonitor.0 as isize,
            adapter: (adapter.LowPart, adapter.HighPart),
            device: String::from_utf16_lossy(dev_name),
            key,
        },
    ));
    BOOL(1)
}

/// Get every active display: the main one first, and the rest by `x` and then `y`.
pub fn screens() -> windows::core::Result<Vec<Screen>> {
    ensure_dpi_aware();
    let mut state = EnumState {
        sources: query_display_sources(),
        items: Vec::new(),
    };
    // SAFETY: enum_monitor_proc has the signature of MONITORENUMPROC, and state lives through the synchronous call.
    let ok = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(enum_monitor_proc),
            LPARAM((&raw mut state) as isize),
        )
    };
    if !ok.as_bool() {
        return Err(windows::core::Error::from_thread());
    }
    sort_screens(&mut state.items);
    Ok(state.items.into_iter().map(|(_, s)| s).collect())
}

/// Only the handles, which is quick. They change with every new display setup.
pub(crate) fn handles() -> Option<Vec<isize>> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, all: LPARAM) -> BOOL {
        // SAFETY: Points to the list below for the length of the call.
        unsafe { &mut *(all.0 as *mut Vec<isize>) }.push(m.0 as isize);
        BOOL(1)
    }
    let mut all = vec![];
    // SAFETY: The call ends before `all` goes away.
    let ok = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM((&raw mut all) as isize)) };
    (ok.as_bool() && !all.is_empty()).then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_screen(x: i32, y: i32, name: &str) -> Screen {
        let rect = Rect {
            x,
            y,
            w: 1920,
            h: 1080,
        };
        Screen {
            info: MonitorInfo {
                rect,
                scale: 1.0,
                hz: 60,
            },
            work: rect,
            handle: 0,
            adapter: (1, 0),
            device: name.into(),
            key: String::new(),
        }
    }

    #[test]
    fn sort_places_primary_first_then_x_then_y() {
        let mut items = vec![
            (false, fake_screen(0, 1080, "bottom")),
            (false, fake_screen(-1920, 0, "left")),
            (true, fake_screen(1920, 0, "primary")),
            (false, fake_screen(0, 0, "center")),
            (false, fake_screen(-1920, -1080, "top-left")),
        ];
        sort_screens(&mut items);
        let names: Vec<&str> = items.iter().map(|(_, s)| s.device.as_str()).collect();
        assert_eq!(names, ["primary", "top-left", "left", "center", "bottom"]);
    }

    #[test]
    fn rational_hz_rounds_nearest() {
        assert_eq!(rational_to_hz(59940, 1000), 60);
        assert_eq!(rational_to_hz(179999, 1000), 180);
        assert_eq!(rational_to_hz(60000, 1001), 60);
        assert_eq!(rational_to_hz(144, 0), 0);
    }

    #[test]
    fn screens_returns_valid_displays() {
        let list = screens().expect("screens() phải thành công");
        assert!(!list.is_empty(), "phải có ít nhất một màn hình");
        for s in &list {
            assert!(s.info.rect.w > 0 && s.info.rect.h > 0);
            assert!(s.work.w > 0 && s.work.h > 0);
            assert!(s.info.scale >= 1.0);
            assert!(s.info.hz > 0);
            assert!(s.handle != 0);
            assert!(!s.device.is_empty());
        }
    }
}
