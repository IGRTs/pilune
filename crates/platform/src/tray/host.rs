//! The hidden `Shell_TrayWnd` window on its own thread. It turns `HICON`/PNG into a `Pic` and reads the copies in the
//! registry.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::{Arc, Mutex, mpsc, atomic::{AtomicBool, AtomicIsize, Ordering}};
use std::time::{Duration, Instant};
use std::thread::{self, JoinHandle};

use pilune_core::data::{Bitmap, Pic, Rect, TrayClick, TrayId};
use pilune_core::msg::{Emit, Event};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_CLASS_ALREADY_EXISTS, ERROR_INVALID_WINDOW_HANDLE,
    ERROR_NOT_FOUND, ERROR_SUCCESS, FILETIME, GetLastError, HANDLE, HWND, LPARAM, LRESULT, RECT,
    STILL_ACTIVE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
    DeleteObject, EnumDisplayMonitors, GetDIBits, GetObjectW, HDC, HGDIOBJ, HMONITOR,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance,
    CoTaskMemFree,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    GetExitCodeProcess, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
    SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHCreateMemStream, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    EnumWindows, FindWindowExW, FindWindowW, GetIconInfo, GetMessageW, GetPropW, GetWindowThreadProcessId,
    HICON, HWND_BROADCAST, HWND_TOP, HWND_TOPMOST, ICONINFO, ISMEX_NOSEND, InSendMessageEx,
    IsWindow, KillTimer, MSG, MSGFLT_ALLOW, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, RemovePropW, SMTO_ABORTIFHUNG, SMTO_BLOCK, SMTO_ERRORONEXIT,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SendNotifyMessageW,
    SetCoalescableTimer, SetPropW, SetTimer, SetWindowPos, UnregisterClassW, WM_CLOSE, WM_COMMAND, WM_SETTINGCHANGE,
    WM_COPYDATA, WM_DESTROY, WM_DISPLAYCHANGE, WM_TIMER, WM_USER, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{BOOL, GUID, PCWSTR, PWSTR, w};

use super::appbar::{self, Seen, seen, seen_message};
use super::click::{
    can_kill_process, focus_pid_window, kill_process_verified, launch_fallback_path,
    process_start_time, send_live_click, should_open_fallback, windows_dir,
};
use super::missed::Missed;
use super::parse::{
    IconKey, Op, format_guid, is_ignored_exe, is_ignored_guid, pack_rect_part, parse_guid,
    parse_icon, parse_rect_query,
};
use super::store::{ClickTarget, FallbackEntry, ProcMeta, Store};

const CLASS: PCWSTR = w!("Shell_TrayWnd");
const TASKBAND: PCWSTR = w!("TaskbandHWND");
const NOTIFY_SETTINGS_PATH: PCWSTR = w!("Control Panel\\NotifyIconSettings");

const TIMER_CHECK: usize = 1;
const TIMER_EMIT: usize = 2;
const TIMER_FALLBACK: usize = 3;
const TIMER_RESUME: usize = 4;

/// The time in which tray updates that come right after each other are joined (30 ms, as the design decided).
const EMIT_COALESCE_MS: u32 = 30;
/// 3 seconds after the start, the copies in the registry are used for running apps that have not sent their icon again.
const FALLBACK_DELAY_MS: u32 = 3_000;
/// 2 seconds after the computer wakes up it checks once, and repairs exactly what it finds.
const RESUME_DELAY_MS: u32 = 2_000;
/// How many checks (1 second each) after another window was in front lost icons are still looked for.
const CONTESTED_TICKS: u32 = 120;
/// The running processes are listed every 3 checks while another window competes for the icons.
const SCAN_TICKS: u32 = 3;
/// Wait for the Windows taskbar for 1 second at most when passing on `WM_COPYDATA` or a synchronous message.
const FORWARD_TIMEOUT_MS: u32 = 1_000;

/// An entry read from `HKCU\Control Panel\NotifyIconSettings\<id>`.
#[derive(Clone, Debug)]
pub struct RegIconEntry {
    pub exe_path: String,
    pub exe_name: String,
    pub guid: Option<u128>,
    pub uid: Option<u32>,
    pub tip: String,
    pub png: Option<Vec<u8>>,
    pub promoted: bool,
    pub last_write: u64,
}

impl RegIconEntry {
    pub fn stable_key(&self) -> Option<String> {
        if let Some(g) = self.guid {
            if g == 0 || is_ignored_guid(g) {
                return None;
            }
            return Some(format_guid(g));
        }
        let uid = self.uid?;
        if self.exe_name.is_empty() || is_ignored_exe(&self.exe_name) {
            return None;
        }
        Some(format!("{}:{uid}", self.exe_name))
    }
}

/// Choose the keys that are pinned by default: every icon that Windows always shows, plus UniKey, EVKey and OpenKey.
pub fn collect_default_pins(entries: &[RegIconEntry]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for entry in entries {
        if !(entry.promoted || pilune_core::data::is_vietnamese_ime(&entry.exe_name)) {
            continue;
        }
        let Some(key) = entry.stable_key() else {
            continue;
        };
        if seen.insert(key.clone()) {
            out.push(key);
        }
    }
    out
}

pub fn default_pins() -> Vec<String> {
    collect_default_pins(&read_notify_icon_settings(false))
}

// ---- Turning pictures into BGRA with premultiplied alpha: HICON / PNG ----

struct GdiObj(HGDIOBJ);
impl Drop for GdiObj {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Only destroys a GDI object that belongs to this converting function.
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }
}

struct MemDc(HDC);
impl Drop for MemDc {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Only destroys a memory DC that `CreateCompatibleDC` made.
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
}

struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes a registry key that `RegOpenKeyExW` opened successfully.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn premul_pixel(b: u8, g: u8, r: u8, a: u8) -> [u8; 4] {
    let a16 = u16::from(a);
    [
        ((u16::from(b) * a16 + 127) / 255) as u8,
        ((u16::from(g) * a16 + 127) / 255) as u8,
        ((u16::from(r) * a16 + 127) / 255) as u8,
        a,
    ]
}

fn dib_info(w: u32, h: u32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Put a BGRA picture with premultiplied alpha into a square of `slot × slot`:
/// a picture up to that size keeps its size and is centered (never enlarged), and a larger one shrinks with the same
/// proportions.
pub fn fit_to_slot(src: &Bitmap, slot: u32) -> Bitmap {
    let slot = slot.max(1);
    if src.w == 0 || src.h == 0 || src.px.len() < (src.w * src.h * 4) as usize {
        return Bitmap { w: slot, h: slot, px: vec![0u8; (slot * slot * 4) as usize] };
    }
    if src.w == slot && src.h == slot {
        return Bitmap { w: src.w, h: src.h, px: src.px.clone() };
    }
    if src.w <= slot && src.h <= slot {
        let mut out = vec![0u8; (slot * slot * 4) as usize];
        let ox = (slot - src.w) / 2;
        let oy = (slot - src.h) / 2;
        for y in 0..src.h {
            let s_row = (y * src.w * 4) as usize;
            let d_row = (((oy + y) * slot + ox) * 4) as usize;
            let row_bytes = (src.w * 4) as usize;
            out[d_row..d_row + row_bytes].copy_from_slice(&src.px[s_row..s_row + row_bytes]);
        }
        return Bitmap { w: slot, h: slot, px: out };
    }

    let (dst_w, dst_h) = if src.w >= src.h {
        let h = ((src.h as f32 * slot as f32 / src.w as f32).round() as u32).clamp(1, slot);
        (slot, h)
    } else {
        let w = ((src.w as f32 * slot as f32 / src.h as f32).round() as u32).clamp(1, slot);
        (w, slot)
    };
    let scaled = downscale_area(src, dst_w, dst_h);
    if dst_w == slot && dst_h == slot {
        scaled
    } else {
        fit_to_slot(&scaled, slot)
    }
}

/// Shrink a BGRA picture with premultiplied alpha by the average of each area, for smooth edges without a dark rim.
fn downscale_area(src: &Bitmap, dst_w: u32, dst_h: u32) -> Bitmap {
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];
    let sx_ratio = src.w as f32 / dst_w as f32;
    let sy_ratio = src.h as f32 / dst_h as f32;
    for dy in 0..dst_h {
        let sy0 = dy as f32 * sy_ratio;
        let sy1 = (dy + 1) as f32 * sy_ratio;
        let iy0 = sy0.floor() as u32;
        let iy1 = (sy1.ceil() as u32).min(src.h);
        for dx in 0..dst_w {
            let sx0 = dx as f32 * sx_ratio;
            let sx1 = (dx + 1) as f32 * sx_ratio;
            let ix0 = sx0.floor() as u32;
            let ix1 = (sx1.ceil() as u32).min(src.w);
            let mut acc = [0.0f32; 4];
            let mut wsum = 0.0f32;
            for sy in iy0..iy1 {
                let wy = (sy1.min((sy + 1) as f32) - sy0.max(sy as f32)).max(0.0);
                for sx in ix0..ix1 {
                    let wx = (sx1.min((sx + 1) as f32) - sx0.max(sx as f32)).max(0.0);
                    let w = wx * wy;
                    let si = ((sy * src.w + sx) * 4) as usize;
                    acc[0] += f32::from(src.px[si]) * w;
                    acc[1] += f32::from(src.px[si + 1]) * w;
                    acc[2] += f32::from(src.px[si + 2]) * w;
                    acc[3] += f32::from(src.px[si + 3]) * w;
                    wsum += w;
                }
            }
            let di = ((dy * dst_w + dx) * 4) as usize;
            if wsum > 0.0 {
                let inv = 1.0 / wsum;
                let a = (acc[3] * inv).round().clamp(0.0, 255.0) as u8;
                out[di] = (acc[0] * inv).round().clamp(0.0, f32::from(a)) as u8;
                out[di + 1] = (acc[1] * inv).round().clamp(0.0, f32::from(a)) as u8;
                out[di + 2] = (acc[2] * inv).round().clamp(0.0, f32::from(a)) as u8;
                out[di + 3] = a;
            }
        }
    }
    Bitmap { w: dst_w, h: dst_h, px: out }
}

#[cfg(test)]
pub fn hicon_to_bitmap(hicon: HICON, slot: u32) -> Option<Bitmap> {
    read_icon(hicon, slot, &mut None)
}

/// An HICON may be used again. Compare the pixels and the slot size before the alpha is multiplied and the picture
/// shrinks.
pub(super) fn read_icon(hicon: HICON, slot: u32, fingerprint: &mut Option<u64>) -> Option<Bitmap> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let previous = fingerprint.take();
    if hicon.is_invalid() {
        return None;
    }
    let mut info = ICONINFO::default();
    // SAFETY: `GetIconInfo` reads copies of the colour and mask HBITMAPs of `hicon`, and `GdiObj` makes certain that
    // both are destroyed.
    unsafe {
        GetIconInfo(hicon, &mut info).ok()?;
    }
    let _color_guard = GdiObj(info.hbmColor.into());
    let _mask_guard = GdiObj(info.hbmMask.into());

    // GetDIBits selects no bitmap into the DC, so it is used again on the very thread that owns it.
    let dc = ICON_DC.with_borrow_mut(|dc| {
        if dc.0.is_invalid() {
            // SAFETY: A DC of this thread alone, which MemDc destroys when the displays change or the thread ends.
            dc.0 = unsafe { CreateCompatibleDC(None) };
        }
        dc.0
    });
    if dc.is_invalid() {
        return None;
    }

    let raw = if !info.hbmColor.is_invalid() {
        let mut bm = BITMAP::default();
        // SAFETY: Asks for the size of the `hbmColor` that `GetIconInfo` made.
        let got = unsafe {
            GetObjectW(info.hbmColor.into(), size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut bm).cast()))
        };
        if got == 0 {
            return None;
        }
        let w = bm.bmWidth as u32;
        let h = bm.bmHeight.unsigned_abs();
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
            return None;
        }
        let mut color = vec![0u8; (w * h * 4) as usize];
        let mut bmi = dib_info(w, h);
        // SAFETY: The buffer `color` has `w * h * 4` bytes for a top-down 32bpp picture.
        let lines = unsafe {
            GetDIBits(dc, info.hbmColor, 0, h, Some(color.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS)
        };
        if lines == 0 {
            return None;
        }

        let has_alpha = color.as_chunks::<4>().0.iter().any(|p| p[3] != 0);
        if has_alpha {
            let mut hash = DefaultHasher::new();
            (slot, w, h).hash(&mut hash);
            hash.write(&color);
            *fingerprint = Some(hash.finish());
            if previous == *fingerprint {
                return None;
            }
            for p in color.as_chunks_mut::<4>().0 {
                *p = premul_pixel(p[0], p[1], p[2], p[3]);
            }
        } else if !info.hbmMask.is_invalid() {
            let mut mask = vec![0u8; (w * h * 4) as usize];
            let mut mask_bmi = dib_info(w, h);
            // SAFETY: The buffer `mask` has `w * h * 4` bytes, to read the 1bpp mask as 32bpp.
            let mlines = unsafe {
                GetDIBits(dc, info.hbmMask, 0, h, Some(mask.as_mut_ptr().cast()), &mut mask_bmi, DIB_RGB_COLORS)
            };
            if mlines != 0 {
                for (c, m) in color.as_chunks_mut::<4>().0.iter_mut().zip(mask.as_chunks::<4>().0) {
                    // A mask bit of 0 -> black (opaque), a bit of 1 -> white (transparent when the colour is 0).
                    let masked_out = m[0] != 0;
                    if masked_out && c[0] == 0 && c[1] == 0 && c[2] == 0 {
                        *c = [0, 0, 0, 0];
                    } else {
                        c[3] = 255;
                    }
                }
            } else {
                for c in color.as_chunks_mut::<4>().0 {
                    c[3] = 255;
                }
            }
        } else {
            for c in color.as_chunks_mut::<4>().0 {
                c[3] = 255;
            }
        }
        Bitmap { w, h, px: color }
    } else if !info.hbmMask.is_invalid() {
        // A one-colour icon only has an `hbmMask` of twice the height: the upper half is the AND mask, and the lower
        // half XOR.
        let mut bm = BITMAP::default();
        // SAFETY: Asks for the size of the `hbmMask` that `GetIconInfo` made.
        let got = unsafe {
            GetObjectW(info.hbmMask.into(), size_of::<BITMAP>() as i32, Some(std::ptr::from_mut(&mut bm).cast()))
        };
        if got == 0 {
            return None;
        }
        let w = bm.bmWidth as u32;
        let full_h = bm.bmHeight.unsigned_abs();
        let h = full_h / 2;
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
            return None;
        }
        let mut mask2 = vec![0u8; (w * full_h * 4) as usize];
        let mut bmi = dib_info(w, full_h);
        // SAFETY: The buffer `mask2` is large enough for both the AND and the XOR half.
        let lines = unsafe {
            GetDIBits(dc, info.hbmMask, 0, full_h, Some(mask2.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS)
        };
        if lines == 0 {
            return None;
        }
        let half = (w * h * 4) as usize;
        let (and_plane, xor_plane) = mask2.split_at(half);
        let mut px = vec![0u8; half];
        for ((dst, a), x) in px
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(and_plane.as_chunks::<4>().0)
            .zip(xor_plane.as_chunks::<4>().0)
        {
            *dst = match (a[0] != 0, x[0] != 0) {
                (false, false) => [0, 0, 0, 255],
                (false, true) | (true, true) => [255, 255, 255, 255],
                (true, false) => [0, 0, 0, 0],
            };
        }
        Bitmap { w, h, px }
    } else {
        return None;
    };

    // For old pictures the mask may change too, so both layers are always read and joined.
    if raw.w == slot && raw.h == slot { Some(raw) } else { Some(fit_to_slot(&raw, slot)) }
}

/// Decode the bytes of a PNG (from the `IconSnapshot` of Windows) with WIC to BGRA with premultiplied alpha at the size
/// `slot`.
pub(crate) fn decode_png_to_bitmap(png: &[u8], slot: u32) -> Option<Bitmap> {
    if png.is_empty() {
        return None;
    }
    // SAFETY: The tray thread has set up COM, and WIC decodes the PNG in memory to 32bppPBGRA.
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let stream = SHCreateMemStream(Some(png))?;
        let decoder =
            factory.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad).ok()?;
        let frame = decoder.GetFrame(0).ok()?;
        let converter = factory.CreateFormatConverter().ok()?;
        converter
            .Initialize(
                &frame,
                &GUID_WICPixelFormat32bppPBGRA,
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .ok()?;
        let mut w = 0u32;
        let mut h = 0u32;
        converter.GetSize(&mut w, &mut h).ok()?;
        if w == 0 || h == 0 || w > 1024 || h > 1024 {
            return None;
        }
        let stride = w * 4;
        let mut px = vec![0u8; (stride * h) as usize];
        converter.CopyPixels(std::ptr::null(), stride, &mut px).ok()?;
        Some(fit_to_slot(&Bitmap { w, h, px }, slot))
    }
}

/// The size of tray icons in physical pixels: 20 px times the largest DPI scale of all displays.
fn max_tray_px() -> u32 {
    unsafe extern "system" fn collect_dpi(
        mon: HMONITOR,
        _dc: HDC,
        _rc: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        // SAFETY: The pointer to a `u32` is on the stack during the call to `EnumDisplayMonitors`.
        let max_dpi = unsafe { &mut *(data.0 as *mut u32) };
        let mut dx = 96u32;
        let mut dy = 96u32;
        // SAFETY: `mon` is a valid HMONITOR that `EnumDisplayMonitors` gave.
        if unsafe { GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) }.is_ok() {
            *max_dpi = (*max_dpi).max(dx);
        }
        BOOL(1)
    }

    let mut max_dpi = 96u32;
    // SAFETY: Only goes through the list of displays and writes the largest DPI into a local variable.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect_dpi), LPARAM(std::ptr::from_mut(&mut max_dpi) as isize));
    }
    let scale = (max_dpi as f32 / 96.0).max(1.0);
    (20.0 * scale).ceil() as u32
}

// ---- Reading `NotifyIconSettings` in the registry (only for reading) and the details of processes ----

fn reg_get_string(hkey: HKEY, name: PCWSTR) -> Option<String> {
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut bytes = 0u32;
    // SAFETY: Asks for the length of a UTF-16 string in a registry key that is only read.
    let err = unsafe { RegGetValueW(hkey, None, name, flags, None, None, Some(&mut bytes)) };
    if err != ERROR_SUCCESS || bytes < 2 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: Reads the data into `buf` with exactly the size `size`.
    let err = unsafe {
        RegGetValueW(hkey, None, name, flags, None, Some(buf.as_mut_ptr().cast()), Some(&mut size))
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn reg_get_u32(hkey: HKEY, name: PCWSTR) -> Option<u32> {
    let mut val = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Reads the 4 bytes of a DWORD from a registry key that is only read.
    let err = unsafe {
        RegGetValueW(
            hkey,
            None,
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(std::ptr::from_mut(&mut val).cast()),
            Some(&mut size),
        )
    };
    (err == ERROR_SUCCESS).then_some(val)
}

fn reg_get_bytes(hkey: HKEY, name: PCWSTR) -> Option<Vec<u8>> {
    let mut bytes = 0u32;
    // SAFETY: Asks for the length of the binary data `IconSnapshot` in a registry key that is only read.
    let err = unsafe { RegGetValueW(hkey, None, name, RRF_RT_REG_BINARY, None, None, Some(&mut bytes)) };
    if err != ERROR_SUCCESS || bytes == 0 || bytes > 2 * 1024 * 1024 {
        return None;
    }
    let mut buf = vec![0u8; bytes as usize];
    let mut size = bytes;
    // SAFETY: Reads exactly `bytes` bytes into a local buffer.
    let err = unsafe {
        RegGetValueW(
            hkey,
            None,
            name,
            RRF_RT_REG_BINARY,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(size as usize);
    Some(buf)
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn exe_basename(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_ascii_lowercase()
}

/// Turn the KnownFolder prefix `{GUID}\...` of Windows into a full path on disk.
fn resolve_known_folder_path(raw: &str) -> String {
    let Some(rest_after_open) = raw.strip_prefix('{') else {
        return raw.to_string();
    };
    let Some((guid_str, tail)) = rest_after_open.split_once('}') else {
        return raw.to_string();
    };
    let Some(guid_val) = parse_guid(guid_str) else {
        return raw.to_string();
    };
    let g = GUID::from_u128(guid_val);
    // SAFETY: `SHGetKnownFolderPath` allocates a UTF-16 string, and `CoTaskMemFree` frees it at once.
    let folder = unsafe {
        let Ok(pw) = SHGetKnownFolderPath(&g, KF_FLAG_DEFAULT, None) else {
            return raw.to_string();
        };
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0.cast()));
        s
    };
    match folder {
        Some(base) => format!("{}{tail}", base.trim_end_matches('\\')),
        None => raw.to_string(),
    }
}

/// Read every entry in `HKCU\Control Panel\NotifyIconSettings`, only for reading.
fn read_notify_icon_settings(with_png: bool) -> Vec<RegIconEntry> {
    let mut root_raw = HKEY::default();
    // SAFETY: Only opens the registry key with the right `KEY_READ`, and never writes.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, NOTIFY_SETTINGS_PATH, None, KEY_READ, &mut root_raw) }
        != ERROR_SUCCESS
    {
        return Vec::new();
    }
    let root = RegKey(root_raw);
    let mut entries = Vec::new();
    let mut name_buf = [0u16; 256];
    let mut index = 0u32;
    loop {
        let mut len = name_buf.len() as u32;
        let mut ft = FILETIME::default();
        // SAFETY: Goes through the subkeys with a fixed buffer of 256 UTF-16 units.
        let err = unsafe {
            RegEnumKeyExW(
                root.0,
                index,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                Some(&mut ft),
            )
        };
        index += 1;
        if err != ERROR_SUCCESS {
            break;
        }
        let mut sub_raw = HKEY::default();
        // SAFETY: Windows wrote a NUL into `name_buf` at `len`, and the subkey is only opened for reading.
        if unsafe { RegOpenKeyExW(root.0, PCWSTR(name_buf.as_ptr()), None, KEY_READ, &mut sub_raw) }
            != ERROR_SUCCESS
        {
            continue;
        }
        let sub = RegKey(sub_raw);
        let exe_path = reg_get_string(sub.0, w!("ExecutablePath")).unwrap_or_default();
        let exe_name = exe_basename(&exe_path);
        let guid = reg_get_string(sub.0, w!("IconGuid")).and_then(|s| parse_guid(&s));
        let uid = reg_get_u32(sub.0, w!("UID"));
        let tip = reg_get_string(sub.0, w!("InitialTooltip")).unwrap_or_default();
        let promoted = reg_get_u32(sub.0, w!("IsPromoted")) == Some(1);
        let png = if with_png { reg_get_bytes(sub.0, w!("IconSnapshot")) } else { None };
        entries.push(RegIconEntry {
            exe_path,
            exe_name,
            guid,
            uid,
            tip,
            png,
            promoted,
            last_write: filetime_to_u64(ft),
        });
    }
    entries
}

fn pid_of(h: HWND) -> u32 {
    let mut id = 0u32;
    // SAFETY: Windows checks the HWND and writes the PID into a local variable.
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut id));
    }
    id
}

fn query_process_full_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: Only opens the process to read the name of its program file, and closes the handle at once.
    unsafe {
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(p);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn snapshot_exe_for_pid(target_pid: u32) -> Option<String> {
    crate::process_names::list().ok()?.into_iter()
        .find(|p| p.pid == target_pid).map(|p| p.name.to_ascii_lowercase())
}

fn proc_meta_for_hwnd(hwnd: isize, win_dir: &str) -> ProcMeta {
    let pid = pid_of(HWND(hwnd as _));
    if pid == 0 {
        return ProcMeta::default();
    }
    let full = query_process_full_path(pid);
    let exe = full
        .as_deref()
        .map(exe_basename)
        .or_else(|| snapshot_exe_for_pid(pid));
    let app = full
        .as_deref()
        .map(crate::status::resolve_exe_display_name)
        .or_else(|| exe.as_deref().map(|s| s.strip_suffix(".exe").unwrap_or(s).to_string()))
        .unwrap_or_default();
    let start = process_start_time(pid);
    let can_kill = can_kill_process(pid, std::process::id(), full.as_deref(), win_dir, start);
    ProcMeta { exe, app, pid, start, can_kill }
}

struct RunningProc {
    pid: u32,
    exe_lower: String,
    full_lower: Option<String>,
}

fn running_processes() -> Vec<RunningProc> {
    let self_pid = std::process::id();
    crate::process_names::list().unwrap_or_default().into_iter()
        .filter(|p| p.pid != 0 && p.pid != self_pid)
        .map(|p| RunningProc {
            pid: p.pid,
            exe_lower: p.name.to_ascii_lowercase(),
            full_lower: query_process_full_path(p.pid).map(|s| s.to_ascii_lowercase()),
        }).collect()
}

pub(super) fn process_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // SAFETY: Checks with the least rights whether the process is alive, and closes the handle right after reading.
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(p) => {
                let mut code = 0u32;
                let alive = GetExitCodeProcess(p, &mut code).is_ok() && code == STILL_ACTIVE.0 as u32;
                let _ = CloseHandle(p);
                alive
            }
            // Access denied means the process is still there, only protected by Windows (anti-cheat, antivirus).
            // No snapshot of the processes is taken here: each one takes more than 40 ms, and this runs every 5
            // seconds.
            Err(e) => e.code() == ERROR_ACCESS_DENIED.to_hresult(),
        }
    }
}

/// Leave out the general background processes of Windows, so the registry history does not bring back ghost icons.
fn skip_fallback_exe(exe_lower: &str) -> bool {
    matches!(
        exe_lower,
        "explorer.exe"
            | "svchost.exe"
            | "rundll32.exe"
            | "sihost.exe"
            | "shellexperiencehost.exe"
            | "searchhost.exe"
            | "startmenuexperiencehost.exe"
            | "pilune.exe"
    )
}

fn load_running_fallbacks(store: &Store, slot_px: u32, win_dir: &str) -> Vec<FallbackEntry> {
    let procs = running_processes();
    if procs.is_empty() {
        return Vec::new();
    }
    let mut entries = read_notify_icon_settings(true);
    // When an app has several old entries, the key that Windows updated last comes first.
    entries.sort_by_key(|e| std::cmp::Reverse(e.last_write));

    let mut out = Vec::new();
    let mut seen_keys = HashSet::new();
    for entry in entries {
        if entry.exe_name.is_empty() || skip_fallback_exe(&entry.exe_name) {
            continue;
        }
        let Some(key) = entry.stable_key() else {
            continue;
        };
        if store.has_key(&key) || store.has_live_exe(&entry.exe_name) || !seen_keys.insert(key.clone()) {
            continue;
        }
        let resolved_path = resolve_known_folder_path(&entry.exe_path);
        let unresolved_guid = resolved_path.starts_with('{');
        let resolved_lower = resolved_path.to_ascii_lowercase();

        let (pid, launch_path) = if let Some(p) =
            procs.iter().find(|p| p.full_lower.as_deref() == Some(resolved_lower.as_str()))
        {
            (p.pid, resolved_path)
        } else if unresolved_guid {
            let Some(p) = procs.iter().find(|p| p.exe_lower == entry.exe_name) else {
                continue;
            };
            (p.pid, p.full_lower.clone().unwrap_or_default())
        } else if Path::new(&resolved_path).is_file()
            && let Some(p) = procs.iter().find(|p| p.exe_lower == entry.exe_name && p.full_lower.is_none())
        {
            // For a process with higher rights the full path cannot be read -> compare by the name of the exe file.
            (p.pid, resolved_path)
        } else {
            continue;
        };
        let pic = entry
            .png
            .as_deref()
            .and_then(|bytes| decode_png_to_bitmap(bytes, slot_px))
            .map(|bmp| Pic(Arc::new(bmp)));
        let tip = if entry.tip.is_empty() {
            entry.exe_name.strip_suffix(".exe").unwrap_or(&entry.exe_name).to_string()
        } else {
            entry.tip
        };
        let full_path = query_process_full_path(pid);
        let app = full_path
            .as_deref()
            .filter(|p| !p.is_empty())
            .or_else(|| (!launch_path.is_empty()).then_some(launch_path.as_str()))
            .map(crate::status::resolve_exe_display_name)
            .unwrap_or_else(|| entry.exe_name.strip_suffix(".exe").unwrap_or(&entry.exe_name).to_string());
        let start = process_start_time(pid);
        let can_kill = can_kill_process(pid, std::process::id(), full_path.as_deref(), win_dir, start);
        out.push(FallbackEntry {
            key,
            exe: entry.exe_name,
            app,
            path: launch_path,
            pid,
            start,
            can_kill,
            tip,
            pic,
            trusted: entry.promoted || runs_elevated(pid),
        });
    }
    out
}

/// Windows keeps `TaskbarCreated` from reaching apps with administrator rights, so they never send their icon again.
fn runs_elevated(pid: u32) -> bool {
    // SAFETY: Both handles are closed here and the output fits `TOKEN_ELEVATION`.
    unsafe {
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(p, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(p);
        // An ordinary Pilune may open such a process, but not its token.
        if let Err(e) = opened { return e.code() == ERROR_ACCESS_DENIED.to_hresult(); }
        let (mut info, mut len) = (TOKEN_ELEVATION::default(), 0);
        let read = GetTokenInformation(token, TokenElevation, Some((&raw mut info).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        let _ = CloseHandle(token);
        read.is_ok() && info.TokenIsElevated != 0
    }
}

// ---- The thread of the hidden `Shell_TrayWnd` window ----

struct HostState {
    emit: Emit,
    /// The Windows taskbar window, and the pid of Explorer when it was found.
    target: Option<(HWND, u32)>,
    win_dir: String,
    created_msg: u32,
    launch_msg: u32,
    resume_msg: u32,
    recheck_msg: u32,
    /// Waiting for the single check 2 seconds after the computer wakes up.
    resume_pending: bool,
    resume_baseline_target: Option<(isize, u32)>,
    resume_slipped: bool,
    slot_px: u32,
    store: Store,
    dirty: bool,
    emit_armed: bool,
    check_ticks: u32,
    /// The check that last found the window of another program in front.
    behind_at: Option<u32>,
    missed: Missed,
    paused: Arc<AtomicBool>,
    appbar: appbar::Cache,
    busy: Option<appbar::Busy>,
    targets: Arc<Mutex<HashMap<TrayId, ClickTarget>>>,
    placed: Arc<Mutex<HashMap<TrayId, Rect>>>,
    launch_queue: Arc<Mutex<VecDeque<String>>>,
}

thread_local! {
    static ICON_DC: RefCell<MemDc> = RefCell::new(MemDc(HDC::default()));
    static STATE: RefCell<Option<HostState>> = const { RefCell::new(None) };
}

fn is_explorer(h: HWND) -> bool {
    query_process_full_path(pid_of(h)).is_some_and(|p| exe_basename(&p) == "explorer.exe")
}

#[test]
#[ignore]
fn perf_poll_tray() {
    use crate::worker::measure_poll;
    use windows::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION, GetDesktopWindow};
    // SAFETY: Only borrows a shared icon and the HWND of the desktop, without registering a window or passing messages
    // on.
    let (icon, desktop) = unsafe { (LoadIconW(None, IDI_APPLICATION).unwrap(), GetDesktopWindow()) };
    measure_poll("kiểm khay", 60, 10000, || {
        let top = first_tray();
        // SAFETY: Only reads a property and checks the HWND.
        unsafe {
            let band = IsWindow(Some(HWND(GetPropW(desktop, TASKBAND).0)));
            for _ in 0..20 { let _ = std::hint::black_box(IsWindow(Some(desktop))); }
            (top, band)
        }
    });
    measure_poll("kiểm PID", 12, 5000, || process_alive(std::process::id()));
    measure_poll("icon lặp", 60, 3000, || hicon_to_bitmap(icon, 20).unwrap());
    let mut fingerprint = None;
    let mut conversions = 0;
    measure_poll("icon có băm", 60, 3000, || {
        conversions += usize::from(read_icon(icon, 20, &mut fingerprint).is_some());
    });
    eprintln!("số lần chuyển đổi kể cả làm nóng: {conversions}");
    measure_poll("dự phòng PID", 1, 30, || snapshot_exe_for_pid(std::process::id()));
}

fn first_tray() -> Option<HWND> {
    // SAFETY: A fixed class name, searched on the desktop of the current thread.
    unsafe { FindWindowW(CLASS, None).ok() }
}

fn find_explorer() -> Option<HWND> {
    let mut prev = None;
    loop {
        // SAFETY: Goes through the windows of the class `Shell_TrayWnd` on the desktop of the current thread, one after
        // another.
        let h = unsafe { FindWindowExW(None, prev, CLASS, None).ok()? };
        if is_explorer(h) {
            return Some(h);
        }
        prev = Some(h);
    }
}

fn refresh_taskband(h: HWND, target: Option<HWND>) -> Result<(), u32> {
    // SAFETY: Only borrows the value of the property `TaskbandHWND` from Explorer while it is still a valid HWND.
    unsafe {
        let band = target.map(|t| GetPropW(t, TASKBAND)).unwrap_or_default();
        if band.is_invalid() || !IsWindow(Some(HWND(band.0))).as_bool() {
            let _ = RemovePropW(h, TASKBAND);
            return Err(ERROR_INVALID_WINDOW_HANDLE.0);
        }
        SetPropW(h, TASKBAND, Some(band)).map_err(|e| e.code().0 as u32)
    }
}

fn bring_front(h: HWND) -> Result<(), String> {
    // SAFETY: Only changes the z-order of the hidden window that this thread owns, without activating it.
    unsafe {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, flags)
            .map_err(|e| format!("SetWindowPos HWND_TOPMOST lỗi: {e}"))?;
        SetWindowPos(h, Some(HWND_TOP), 0, 0, 0, 0, flags)
            .map_err(|e| format!("SetWindowPos HWND_TOP lỗi: {e}"))?;
    }
    if first_tray() != Some(h) {
        return Err("Cửa sổ khay không đứng đầu Shell_TrayWnd".into());
    }
    Ok(())
}

/// `None` when Explorer does not answer in time.
fn forward_sync(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<isize> {
    let mut result = 0usize;
    // SAFETY: The integer parameters or the `WM_COPYDATA` live through the synchronous call, which is dropped after 1
    // second.
    unsafe {
        if SendMessageTimeoutW(
            h,
            m,
            w,
            l,
            SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            FORWARD_TIMEOUT_MS,
            Some(&mut result),
        )
        .0 == 0
        {
            None
        } else {
            Some(result as isize)
        }
    }
}

fn ensure_target(h: HWND, st: &mut HostState) -> Option<HWND> {
    // While sharing the screen Discord asks the taskbar hundreds of times per second, so only the pid is compared,
    // without opening the process for its name.
    if let Some((t, pid)) = st.target
        && pid_of(t) == pid
    {
        return Some(t);
    }
    retarget(h, st)
}

/// Look for the Windows taskbar again, for example after Explorer has restarted.
fn retarget(h: HWND, st: &mut HostState) -> Option<HWND> {
    let t = find_explorer();
    st.target = t.map(|t| (t, pid_of(t)));
    st.appbar.clear();
    let _ = refresh_taskband(h, t);
    t
}

fn schedule_emit(h: HWND, st: &mut HostState) {
    st.dirty = true;
    if !st.emit_armed && !st.paused.load(Ordering::Acquire) {
        // SAFETY: Sets a one-time timer of 30 ms on a window that this thread owns, to join the messages that come
        // together.
        if unsafe { SetTimer(Some(h), TIMER_EMIT, EMIT_COALESCE_MS, None) } != 0 {
            st.emit_armed = true;
        }
    }
}

fn sync_targets(st: &HostState) {
    if let Ok(mut map) = st.targets.lock() {
        *map = st.store.click_targets();
    }
}

fn icon_reply(result: isize, first_add: bool) -> isize {
    if result == 0 && first_add { 1 } else { result }
}

fn notify_created(msg: u32) -> windows::core::Result<()> {
    use windows::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;
    // SAFETY: A registered message that carries no pointer. HWND_BROADCAST skips message-only windows.
    unsafe {
        SendNotifyMessageW(HWND_BROADCAST, msg, WPARAM(0), LPARAM(0))?;
        let mut prev = None;
        while let Ok(h) = FindWindowExW(Some(HWND_MESSAGE), prev, None, None) {
            let _ = SendNotifyMessageW(h, msg, WPARAM(0), LPARAM(0));
            prev = Some(h);
        }
    }
    Ok(())
}

/// Ask only these processes to send their tray icons again. Nobody else notices it.
fn notify_processes(msg: u32, pids: &HashSet<u32>) {
    use windows::Win32::UI::WindowsAndMessaging::HWND_MESSAGE;
    unsafe extern "system" fn each(h: HWND, data: LPARAM) -> BOOL {
        // SAFETY: The pair lives on the stack of `notify_processes` during the synchronous `EnumWindows`.
        let (msg, pids) = unsafe { &*(data.0 as *const (u32, &HashSet<u32>)) };
        if pids.contains(&pid_of(h)) {
            // SAFETY: A registered message that carries no pointer, sent without waiting.
            let _ = unsafe { SendNotifyMessageW(h, *msg, WPARAM(0), LPARAM(0)) };
        }
        BOOL(1)
    }
    let data = (msg, pids);
    // SAFETY: `data` outlives both loops, and windows that close meanwhile only end the second one early.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(std::ptr::from_ref(&data) as isize));
        let mut prev = None;
        while let Ok(h) = FindWindowExW(Some(HWND_MESSAGE), prev, None, None) {
            let _ = each(h, LPARAM(std::ptr::from_ref(&data) as isize));
            prev = Some(h);
        }
    }
}

/// Look for apps that are known to have a tray icon but sent it to the other program in front.
fn recover_missed(h: HWND) {
    let found = STATE.with_borrow_mut(|slot| {
        let st = slot.as_mut()?;
        let now = st.check_ticks;
        if now.wrapping_sub(st.behind_at?) > CONTESTED_TICKS {
            return None;
        }
        if now.is_multiple_of(SCAN_TICKS) {
            let own = std::process::id();
            let running = crate::process_names::list().ok()?;
            st.missed.scan(now, running.into_iter().filter(|p| p.pid != 0 && p.pid != own).map(|p| (p.pid, p.name.to_ascii_lowercase())));
        }
        let mut due = st.missed.due(now);
        due.retain(|(_, exe)| !skip_fallback_exe(exe) && !st.store.has_live_exe(exe));
        if due.is_empty() {
            return None;
        }
        // Windows keeps every app that ever had a tray icon here, also one that was just added for the first time.
        let with_icon: HashSet<String> = read_notify_icon_settings(false)
            .into_iter().filter(|e| e.stable_key().is_some()).map(|e| e.exe_name).collect();
        due.retain(|(_, exe)| with_icon.contains(exe));
        let pids: HashSet<u32> = due.into_iter().map(|(pid, _)| pid).collect();
        (!pids.is_empty() && st.created_msg != 0).then_some((st.created_msg, pids))
    });
    if let Some((msg, pids)) = found {
        // The answers come back within moments, and must find this window in front.
        let _ = bring_front(h);
        notify_processes(msg, &pids);
        // SAFETY: A one-time timer on a window that this very thread owns, for apps that cannot hear the request.
        unsafe { let _ = SetTimer(Some(h), TIMER_FALLBACK, FALLBACK_DELAY_MS, None); }
    }
}

fn handle_copydata(h: HWND, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: Windows keeps the `COPYDATASTRUCT` and the buffer `lpData` valid until the callback returns.
    let (dw_data, bytes) = unsafe {
        let Some(c) = (l.0 as *const COPYDATASTRUCT).as_ref() else {
            return LRESULT(0);
        };
        let slice = if !c.lpData.is_null() && c.cbData > 0 {
            std::slice::from_raw_parts(c.lpData.cast::<u8>(), (c.cbData as usize).min(4096))
        } else {
            &[]
        };
        (c.dwData, slice)
    };

    // A question about the place of an icon (`Shell_NotifyIconGetRect`): its slot on Pilune is returned directly (or
    // the arrow when the icon is hidden).
    if dw_data == 3
        && let Some(query) = parse_rect_query(bytes)
    {
        let resolved = STATE.with_borrow(|slot| {
            let st = slot.as_ref()?;
            let placed = st.placed.lock().ok()?;
            st.store.resolve_rect(&query.key, &placed)
        });
        if let Some(rect) = resolved {
            return LRESULT(pack_rect_part(rect, query.part));
        }
    }

    let ask = (dw_data == 0).then(|| appbar::Ask::parse(bytes)).flatten();
    seen(match dw_data { 0 => Seen::Ask, 1 => Seen::Icon, _ => Seen::Other });
    if let Some(ask) = &ask
        && let Some(result) = STATE.with_borrow(|slot| slot.as_ref()?.appbar.get(ask))
    {
        seen(Seen::Hit);
        return LRESULT(result);
    }

    let icon_msg = if dw_data == 1 { parse_icon(bytes) } else { None };

    // Get the target before sending it to Explorer (no RefCell borrow is held during SendMessageTimeoutW).
    let target = STATE.with_borrow_mut(|slot| slot.as_mut().and_then(|st| ensure_target(h, st)));
    let answer = target.and_then(|t| forward_sync(t, WM_COPYDATA, w, l));
    let mut result = answer.unwrap_or(0);
    if dw_data == 0 {
        STATE.with_borrow_mut(|slot| if let Some(st) = slot {
            match (&ask, answer) {
                (Some(ask), Some(result)) => st.appbar.put(ask, result),
                // An unknown command, or no answer from Explorer: it is not known whether the bar is still the same.
                _ => st.appbar.clear(),
            }
        });
    }

    if let Some(msg) = icon_msg {
        // When the Windows taskbar does not know this icon either, the change means nothing, and the app will add it
        // anew by itself.
        let unknown = msg.op == Op::Modify
            && result == 0
            && STATE.with_borrow(|slot| slot.as_ref().is_some_and(|st| !st.store.contains(&msg.key)));
        let ignored = unknown || matches!(msg.key, IconKey::Guid(g) if is_ignored_guid(g));
        if !ignored {
            let (need_bmp, slot_px, mut fingerprint) = STATE.with_borrow(|slot| {
                let Some(st) = slot.as_ref() else {
                    return (false, 20, None);
                };
                let need = msg.icon.is_some_and(|raw| raw != 0)
                    && matches!(msg.op, Op::Add | Op::Modify);
                (need, st.slot_px, st.store.fingerprint(&msg.key))
            });
            let bmp = if need_bmp {
                msg.icon.and_then(|raw| read_icon(HICON(raw as _), slot_px, &mut fingerprint))
            } else {
                None
            };
            STATE.with_borrow_mut(|slot| {
                let Some(st) = slot.as_mut() else {
                    return;
                };
                let (op, key, hwnd) = (msg.op, msg.key.clone(), msg.hwnd);
                let first = op == Op::Add && !st.store.contains(&msg.key);
                let targets_change = st.store.targets_change(&msg);
                let changed = st.store.apply_icon(msg, bmp, fingerprint, |hw| proc_meta_for_hwnd(hw, &st.win_dir));
                result = icon_reply(result, first && changed);
                if targets_change {
                    sync_targets(st);
                }
                if changed {
                    schedule_emit(h, st);
                }
                if op == Op::Modify && !st.store.contains(&key) {
                    let pid = pid_of(HWND(hwnd as _));
                    st.missed.suspect(st.check_ticks, pid, || snapshot_exe_for_pid(pid));
                }
            });
        }
    }

    LRESULT(result)
}

unsafe extern "system" fn wnd_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    seen_message(m);
    if m == WM_COMMAND || (WM_USER..=0xBFFF).contains(&m) {
        seen(Seen::Forward);
        let target = STATE.with_borrow_mut(|slot| slot.as_mut().and_then(|st| ensure_target(h, st)));
        let Some(t) = target else {
            return LRESULT(0);
        };
        // SAFETY: Queued messages go through `PostMessageW`, and synchronous ones through `SendMessageTimeoutW`.
        unsafe {
            if InSendMessageEx(None) == ISMEX_NOSEND {
                let _ = PostMessageW(Some(t), m, w, l);
                return LRESULT(0);
            }
        }
        // Games and call apps ask "is it busy" hundreds of times per second, and the answer rarely changes.
        let ask = (m == appbar::ASK_BUSY).then_some((w.0, l.0));
        if let Some(ask) = ask
            && let Some(r) = STATE.with_borrow(|slot| slot.as_ref().and_then(|st| st.busy.as_ref()?.get(ask)))
        {
            return LRESULT(r);
        }
        let result = forward_sync(t, m, w, l);
        if let (Some(ask), Some(r)) = (ask, result) {
            STATE.with_borrow_mut(|slot| if let Some(st) = slot.as_mut() { st.busy = Some(appbar::Busy::new(ask, r)) });
        }
        return LRESULT(result.unwrap_or(0));
    }

    if m == WM_COPYDATA {
        return handle_copydata(h, w, l);
    }

    let (is_created, is_launch, is_resume, is_recheck) = STATE.with_borrow(|slot| {
        slot.as_ref().map_or((false, false, false, false), |st| {
            (
                m != 0 && m == st.created_msg,
                m != 0 && m == st.launch_msg,
                m != 0 && m == st.resume_msg,
                m != 0 && m == st.recheck_msg,
            )
        })
    });

    if is_created {
        let slipped = first_tray() != Some(h);
        STATE.with_borrow_mut(|slot| {
            if let Some(st) = slot.as_mut() {
                if st.resume_pending && slipped {
                    st.resume_slipped = true;
                }
                retarget(h, st);
            }
        });
        if slipped {
            let _ = bring_front(h);
        }
        return LRESULT(0);
    }

    if is_resume {
        let slipped = first_tray() != Some(h);
        STATE.with_borrow_mut(|slot| {
            if let Some(st) = slot.as_mut() {
                if !st.resume_pending {
                    st.resume_pending = true;
                    st.resume_baseline_target = st.target.map(|(t, pid)| (t.0 as isize, pid));
                    st.resume_slipped = slipped;
                } else if slipped {
                    st.resume_slipped = true;
                }
            }
        });
        // Start the one-time 2-second timer again (which joins PBT_APMRESUMEAUTOMATIC and PBT_APMRESUMESUSPEND).
        // SAFETY: A one-time timer on a window that this very thread owns.
        unsafe {
            let _ = SetTimer(Some(h), TIMER_RESUME, RESUME_DELAY_MS, None);
        }
        return LRESULT(0);
    }

    if is_recheck {
        STATE.with_borrow_mut(|slot| {
            if let Some(st) = slot.as_mut() {
                // SAFETY: Only the thread that owns the window starts and stops its timers.
                unsafe {
                    if st.paused.load(Ordering::Acquire) {
                        let _ = KillTimer(Some(h), TIMER_CHECK);
                        return;
                    }
                    let _ = SetCoalescableTimer(Some(h), TIMER_CHECK, 1_000, None, 100);
                }
                let dropped = st.store.drop_dead(
                    |v| {
                        // SAFETY: Only checks that the window still exists.
                        unsafe { IsWindow(Some(HWND(v as _))).as_bool() }
                    },
                    process_alive,
                );
                if dropped {
                    sync_targets(st);
                }
                if dropped || st.dirty {
                    schedule_emit(h, st);
                }
            }
        });
        return LRESULT(0);
    }

    if is_launch {
        let paths: Vec<String> = STATE.with_borrow(|slot| {
            let Some(st) = slot.as_ref() else {
                return Vec::new();
            };
            st.launch_queue.lock().map(|mut q| q.drain(..).collect()).unwrap_or_default()
        });
        for path in paths {
            launch_fallback_path(&path);
        }
        return LRESULT(0);
    }

    match m {
        WM_DISPLAYCHANGE => {
            ICON_DC.set(MemDc(HDC::default()));
            let next_px = max_tray_px();
            STATE.with_borrow_mut(|slot| {
                if let Some(st) = slot.as_mut() {
                    st.slot_px = next_px;
                    st.appbar.clear();
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            STATE.with_borrow_mut(|slot| if let Some(st) = slot { st.appbar.clear(); });
            // SAFETY: Passes the parameters on to Windows unchanged.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
        WM_TIMER => {
            if w.0 == TIMER_EMIT {
                // SAFETY: Stops the one-time timer of this very window.
                unsafe {
                    let _ = KillTimer(Some(h), TIMER_EMIT);
                }
                let pending = STATE.with_borrow_mut(|slot| {
                    let st = slot.as_mut()?;
                    st.emit_armed = false;
                    if !st.dirty || st.paused.load(Ordering::Acquire) {
                        return None;
                    }
                    st.dirty = false;
                    Some((st.emit.clone(), st.store.snapshot()))
                });
                if let Some((emit, list)) = pending {
                    emit(Event::Tray(list));
                }
            } else if w.0 == TIMER_FALLBACK {
                // SAFETY: Stops the one-time timer 3 seconds after the start.
                unsafe {
                    let _ = KillTimer(Some(h), TIMER_FALLBACK);
                }
                STATE.with_borrow_mut(|slot| {
                    let Some(st) = slot.as_mut() else {
                        return;
                    };
                    let entries = load_running_fallbacks(&st.store, st.slot_px, &st.win_dir);
                    if st.store.apply_fallback(entries) {
                        sync_targets(st);
                        schedule_emit(h, st);
                    }
                });
            } else if w.0 == TIMER_RESUME {
                // SAFETY: Stops the one-time timer right after waking up, so there is no regular scan.
                unsafe {
                    let _ = KillTimer(Some(h), TIMER_RESUME);
                }
                let on_top = first_tray() == Some(h);
                // SAFETY: Checks the property `TaskbandHWND` on the very window of this thread.
                let taskband_ok = unsafe { IsWindow(Some(HWND(GetPropW(h, TASKBAND).0))).as_bool() };
                let (fix, created_msg) = STATE.with_borrow_mut(|slot| {
                    let Some(st) = slot.as_mut() else {
                        return (ResumeFix::default(), 0);
                    };
                    let saved_target = st
                        .resume_baseline_target
                        .take()
                        .or_else(|| st.target.map(|(t, pid)| (t.0 as isize, pid)));
                    let slipped = std::mem::take(&mut st.resume_slipped);
                    st.resume_pending = false;
                    let current_hwnd = find_explorer();
                    let current_target = current_hwnd.map(|t| (t.0 as isize, pid_of(t)));
                    let has_dead_icons = st.store.has_dead(
                        |v| {
                            // SAFETY: Only checks that the window still exists.
                            unsafe { IsWindow(Some(HWND(v as _))).as_bool() }
                        },
                        process_alive,
                    );
                    let fix = decide_resume_fix(ResumeProbe {
                        on_top,
                        slipped,
                        saved_target,
                        current_target,
                        taskband_ok,
                        has_dead_icons,
                    });
                    if fix.retarget {
                        st.target = current_hwnd.map(|t| (t, pid_of(t)));
                        let _ = refresh_taskband(h, current_hwnd);
                    }
                    if fix.drop_dead {
                        let dropped = st.store.drop_dead(
                            |v| {
                                // SAFETY: Only checks that the window still exists.
                                unsafe { IsWindow(Some(HWND(v as _))).as_bool() }
                            },
                            process_alive,
                        );
                        if dropped {
                            sync_targets(st);
                            schedule_emit(h, st);
                        }
                    }
                    (fix, st.created_msg)
                });
                if fix.bring_front {
                    let _ = bring_front(h);
                }
                if fix.ask_readd && created_msg != 0 {
                    // SAFETY: Asks the apps to register missed icons again, and loads the fallback once for apps with
                    // administrator rights.
                    unsafe {
                        let _ = notify_created(created_msg);
                        let _ = SetTimer(Some(h), TIMER_FALLBACK, FALLBACK_DELAY_MS, None);
                    }
                }
            } else if w.0 == TIMER_CHECK {
                let behind = first_tray() != Some(h);
                if behind {
                    let _ = bring_front(h);
                }
                STATE.with_borrow_mut(|slot| {
                    let Some(st) = slot.as_mut() else {
                        return;
                    };
                    if st.resume_pending && behind {
                        st.resume_slipped = true;
                    }
                    // SAFETY: Checks the property `TaskbandHWND` on the very window of this thread.
                    let band_ok = unsafe { IsWindow(Some(HWND(GetPropW(h, TASKBAND).0))).as_bool() };
                    if st.target.is_none() || !band_ok {
                        retarget(h, st);
                    }
                    st.check_ticks = st.check_ticks.wrapping_add(1);
                    if behind {
                        st.behind_at = Some(st.check_ticks);
                    }
                    let check_procs = st.check_ticks.is_multiple_of(5);
                    let dropped = st.store.drop_dead(
                        |v| {
                            // SAFETY: Only checks that the window still exists.
                            unsafe { IsWindow(Some(HWND(v as _))).as_bool() }
                        },
                        |pid| !check_procs || process_alive(pid),
                    );
                    if dropped {
                        sync_targets(st);
                        schedule_emit(h, st);
                    }
                });
                recover_missed(h);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            // SAFETY: Removes the property from our own window before it closes.
            unsafe {
                let _ = RemovePropW(h, TASKBAND);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: Asks the message loop of the tray thread to end.
            unsafe {
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => {
            // SAFETY: Leaves the default messages to Windows.
            unsafe { DefWindowProcW(h, m, w, l) }
        }
    }
}

// 0 is waiting for Explorer, -1 is cancelled, and anything else is the HWND of the tray.
pub struct Host {
    hwnd: Arc<AtomicIsize>,
    paused: Arc<AtomicBool>,
    launch_msg: u32,
    recheck_msg: u32,
    win_dir: String,
    targets: Arc<Mutex<HashMap<TrayId, ClickTarget>>>,
    placed: Arc<Mutex<HashMap<TrayId, Rect>>>,
    launch_queue: Arc<Mutex<VecDeque<String>>>,
    _resume: Option<crate::status::ResumeHook>,
    thread: Option<JoinHandle<()>>,
}

impl Host {
    pub fn start(emit: Emit) -> Result<Self, String> {
        let targets = Arc::new(Mutex::new(HashMap::new()));
        let placed = Arc::new(Mutex::new(HashMap::new()));
        let launch_queue = Arc::new(Mutex::new(VecDeque::new()));
        let win_dir = windows_dir();
        let (tx, rx) = mpsc::sync_channel(1);
        let hwnd = Arc::new(AtomicIsize::new(0));
        let endpoint = hwnd.clone();
        let paused = Arc::new(AtomicBool::new(false));
        let pause_flag = paused.clone();

        let t_targets = targets.clone();
        let t_placed = placed.clone();
        let t_launch = launch_queue.clone();
        let t_win_dir = win_dir.clone();

        let thread = thread::Builder::new()
            .name("tray".into())
            .spawn(move || run_thread(emit, t_win_dir, t_targets, t_placed, t_launch, (tx, endpoint, pause_flag)))
            .map_err(|e| format!("Không tạo được luồng khay: {e}"))?;

        let (launch_msg, resume_msg, recheck_msg) = rx
            .recv()
            .map_err(|_| "Luồng khay dừng trước khi khởi tạo xong".to_string())??;

        let target = hwnd.clone();
        let resume = crate::status::register_resume_hook(move || {
            let hwnd = target.load(Ordering::Acquire);
            if hwnd == 0 || hwnd == -1 { return; }
            // SAFETY: Only sends an integer message to the window of the tray thread.
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), resume_msg, WPARAM(0), LPARAM(0));
            }
        });

        Ok(Self {
            hwnd,
            paused,
            launch_msg,
            recheck_msg,
            win_dir,
            targets,
            placed,
            launch_queue,
            _resume: resume,
            thread: Some(thread),
        })
    }

    pub fn pause(&self, on: bool) {
        self.paused.store(on, Ordering::Release);
        let h = self.hwnd.load(Ordering::Acquire);
        if h != 0 && h != -1 {
            // SAFETY: Only tells the tray thread to read the flag again, without passing a pointer.
            unsafe { let _ = PostMessageW(Some(HWND(h as _)), self.recheck_msg, WPARAM(0), LPARAM(0)); }
        }
    }

    pub fn click(&self, id: TrayId, c: TrayClick, at: Rect) -> bool {
        let target = self.targets.lock().ok().and_then(|map| map.get(&id).cloned());
        match target {
            Some(ClickTarget::Live { hwnd, uid, version, callback, .. }) => {
                send_live_click(hwnd, callback, version, uid, c, at)
            }
            Some(ClickTarget::Fallback { pid, path, .. })
                if should_open_fallback(c) && !focus_pid_window(pid) =>
            {
                let Ok(mut q) = self.launch_queue.lock() else { return false };
                q.push_back(path);
                drop(q);
                // SAFETY: Sends an internal message to the window of the tray thread itself, to open an app without
                // blocking the interface.
                unsafe {
                    PostMessageW(Some(HWND(self.hwnd.load(Ordering::Acquire) as _)), self.launch_msg, WPARAM(0), LPARAM(0)).is_ok()
                }
            }
            Some(ClickTarget::Fallback { .. }) => should_open_fallback(c),
            None => false,
        }
    }

    pub fn place(&self, rects: Vec<(TrayId, Rect)>) {
        if let Ok(mut map) = self.placed.lock() {
            map.clear();
            map.extend(rects);
        }
    }

    pub fn kill(&self, id: TrayId) {
        let info = self
            .targets
            .lock()
            .ok()
            .and_then(|map| map.get(&id).and_then(ClickTarget::kill_info));
        let Some((pid, start, tray_hwnd)) = info else {
            return;
        };
        let win_dir = self.win_dir.clone();
        let host_hwnd = self.hwnd.load(Ordering::Acquire);
        let recheck_msg = self.recheck_msg;
        crate::worker::aside(move || {
            kill_process_verified(pid, start, tray_hwnd, &win_dir);
            if host_hwnd != 0 && recheck_msg != 0 {
                // SAFETY: Tells the tray thread to clean up at once the icons that were just closed.
                unsafe {
                    let _ = PostMessageW(Some(HWND(host_hwnd as _)), recheck_msg, WPARAM(0), LPARAM(0));
                }
            }
        });
    }
}

/// What is seen 2 seconds after the computer wakes up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResumeProbe {
    pub on_top: bool,
    pub slipped: bool,
    pub saved_target: Option<(isize, u32)>,
    pub current_target: Option<(isize, u32)>,
    pub taskband_ok: bool,
    pub has_dead_icons: bool,
}

/// What has to be done after waking up (only the very fault that was found is repaired).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResumeFix {
    pub bring_front: bool,
    pub retarget: bool,
    pub ask_readd: bool,
    pub drop_dead: bool,
}

pub(crate) fn decide_resume_fix(p: ResumeProbe) -> ResumeFix {
    let explorer_changed = p.current_target.is_some() && p.saved_target != p.current_target;
    let explorer_gone = p.current_target.is_none() && p.saved_target.is_some();
    let lost_z = !p.on_top || p.slipped;
    let bring_front = !p.on_top || explorer_changed;
    let retarget = explorer_changed || explorer_gone || (p.current_target.is_some() && !p.taskband_ok);
    let ask_readd = p.current_target.is_some() && (explorer_changed || lost_z);
    ResumeFix { bring_front, retarget, ask_readd, drop_dead: p.has_dead_icons }
}

impl Drop for Host {
    fn drop(&mut self) {
        let hwnd = self.hwnd.swap(-1, Ordering::AcqRel);
        if hwnd != 0 {
            // SAFETY: Sends `WM_CLOSE` to our own tray window, so the thread that owns it destroys it properly.
            crate::worker::post_shutdown(|| unsafe { PostMessageW(Some(HWND(hwnd as _)), WM_CLOSE, WPARAM(0), LPARAM(0)) });
        }
        if let Some(handle) = self.thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

type Ready = mpsc::SyncSender<Result<(u32, u32, u32), String>>;

fn wait_explorer(endpoint: &AtomicIsize, find: impl Fn() -> Option<HWND>) -> Option<HWND> {
    let end = Instant::now() + Duration::from_secs(30);
    while endpoint.load(Ordering::Acquire) == 0 && Instant::now() < end {
        if let Some(h) = find() {
            return Some(h);
        }
        thread::park_timeout(Duration::from_millis(200).min(end.saturating_duration_since(Instant::now())));
    }
    None
}

fn run_thread(
    emit: Emit,
    win_dir: String,
    targets: Arc<Mutex<HashMap<TrayId, ClickTarget>>>,
    placed: Arc<Mutex<HashMap<TrayId, Rect>>>,
    launch_queue: Arc<Mutex<VecDeque<String>>>,
    (ready, endpoint, paused): (Ready, Arc<AtomicIsize>, Arc<AtomicBool>),
) {
    let _com = crate::icons::ComGuard::init();
    // SAFETY: Only sets the DPI awareness of the tray thread, to get physical pixels, without changing the process.
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }

    let mut ready = Some(ready);
    let setup = (|| -> Result<(HWND, windows::Win32::Foundation::HINSTANCE), String> {
        // SAFETY: Registers fixed message names, and makes the class and the hidden `Shell_TrayWnd` window on its own
        // thread.
        unsafe {
            let created = RegisterWindowMessageW(w!("TaskbarCreated"));
            if created == 0 {
                return Err(format!("RegisterWindowMessageW TaskbarCreated lỗi: {}", GetLastError().0));
            }
            let launch_msg = RegisterWindowMessageW(w!("Pilune.Tray.Launch"));
            if launch_msg == 0 {
                return Err(format!("RegisterWindowMessageW Launch lỗi: {}", GetLastError().0));
            }
            let resume_msg = RegisterWindowMessageW(w!("Pilune.Tray.Resume"));
            if resume_msg == 0 {
                return Err(format!("RegisterWindowMessageW Resume lỗi: {}", GetLastError().0));
            }
            let recheck_msg = RegisterWindowMessageW(w!("Pilune.Tray.Recheck"));
            if recheck_msg == 0 {
                return Err(format!("RegisterWindowMessageW Recheck lỗi: {}", GetLastError().0));
            }
            let messages = (launch_msg, resume_msg, recheck_msg);
            let shell = find_explorer().or_else(|| {
                // The interface goes on while the tray thread waits for Explorer at sign-in.
                ready.take()?.send(Ok(messages)).ok()?;
                wait_explorer(&endpoint, find_explorer)
            }).ok_or_else(|| format!("Không tìm thấy Shell_TrayWnd của Explorer (mã {})", ERROR_NOT_FOUND.0))?;
            let instance = windows::Win32::Foundation::HINSTANCE(
                GetModuleHandleW(None)
                    .map_err(|e| format!("GetModuleHandleW lỗi: {e}"))?
                    .0,
            );
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                lpszClassName: CLASS,
                hInstance: instance,
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(format!("RegisterClassW Shell_TrayWnd lỗi: {}", GetLastError().0));
            }
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                CLASS,
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .map_err(|e| format!("CreateWindowExW Shell_TrayWnd lỗi: {e}"))?;

            let init_res = (|| -> Result<(), String> {
                refresh_taskband(h, Some(shell))
                    .map_err(|c| format!("Sao chép TaskbandHWND lỗi, mã {c}"))?;
                ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None)
                    .map_err(|e| format!("ChangeWindowMessageFilterEx WM_COPYDATA lỗi: {e}"))?;
                ChangeWindowMessageFilterEx(h, created, MSGFLT_ALLOW, None)
                    .map_err(|e| format!("ChangeWindowMessageFilterEx TaskbarCreated lỗi: {e}"))?;
                bring_front(h)?;
                if SetCoalescableTimer(Some(h), TIMER_CHECK, 1_000, None, 100) == 0 {
                    return Err(format!("SetCoalescableTimer lỗi: {}", GetLastError().0));
                }
                if SetTimer(Some(h), TIMER_FALLBACK, FALLBACK_DELAY_MS, None) == 0 {
                    return Err(format!("SetTimer fallback lỗi: {}", GetLastError().0));
                }
                Ok(())
            })();

            if let Err(err) = init_res {
                let _ = DestroyWindow(h);
                return Err(err);
            }

            STATE.with_borrow_mut(|slot| {
                *slot = Some(HostState {
                    emit,
                    target: Some((shell, pid_of(shell))),
                    win_dir,
                    created_msg: created,
                    launch_msg,
                    resume_msg,
                    recheck_msg,
                    resume_pending: false,
                    resume_baseline_target: None,
                    resume_slipped: false,
                    slot_px: max_tray_px(),
                    store: Store::default(),
                    dirty: false,
                    emit_armed: false,
                    check_ticks: 0,
                    behind_at: None,
                    missed: Missed::default(),
                    paused: paused.clone(),
                    appbar: Default::default(),
                    busy: None,
                    targets,
                    placed,
                    launch_queue,
                });
            });

            if endpoint.load(Ordering::Acquire) == 0
                && let Err(e) = notify_created(created)
            {
                STATE.with_borrow_mut(|slot| *slot = None);
                let _ = DestroyWindow(h);
                return Err(format!("SendNotifyMessageW TaskbarCreated lỗi: {e}"));
            }

            // Drop and the publishing of the HWND use the same atomic operation, so WM_CLOSE cannot be missed.
            if endpoint.compare_exchange(0, h.0 as isize, Ordering::AcqRel, Ordering::Acquire).is_err() {
                let _ = DestroyWindow(h);
                STATE.with_borrow_mut(|slot| *slot = None);
                let _ = UnregisterClassW(CLASS, Some(instance));
                return Err("Đã huỷ khởi tạo khay".into());
            }
            if let Some(tx) = ready.take() {
                let _ = tx.send(Ok(messages));
            }
            if paused.load(Ordering::Acquire) {
                let _ = KillTimer(Some(h), TIMER_CHECK);
            }
            Ok((h, instance))
        }
    })();

    let (h, instance) = match setup {
        Ok(pair) => pair,
        Err(err) => {
            if let Some(tx) = ready {
                let _ = tx.send(Err(err));
            } else if endpoint.load(Ordering::Acquire) == 0 {
                eprintln!("Không khởi tạo được khay: {err}");
            }
            return;
        }
    };

    // SAFETY: Runs the message loop for a window of this thread, and destroys the window at the end.
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            DispatchMessageW(&msg);
        }
        if IsWindow(Some(h)).as_bool() {
            let _ = DestroyWindow(h);
        }
        let _ = UnregisterClassW(CLASS, Some(instance));
    }
    STATE.with_borrow_mut(|slot| *slot = None);
}

#[cfg(test)]
mod regression {
    use super::*;
    #[test]
    fn cancelled_login_does_not_poll_explorer() {
        assert!(wait_explorer(&AtomicIsize::new(-1), || panic!()).is_none());
        let target = HWND(123usize as _);
        assert_eq!(wait_explorer(&AtomicIsize::new(0), || Some(target)), Some(target));
    }

    #[test]
    fn first_add_reply() {
        assert_eq!(icon_reply(0, true), 1);
        assert_eq!(icon_reply(0, false), 0);
        assert_eq!(icon_reply(7, true), 7);
    }

    #[test]
    fn decode_errors_leave_com_balanced() {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        std::thread::spawn(|| {
            {
                let _com = crate::icons::ComGuard::init();
                for _ in 0..3 {
                    assert!(decode_png_to_bitmap(&[1], 20).is_none());
                }
            }
            // SAFETY: The test thread has dropped its STA. MTA can only be opened when no STA is left.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
                CoUninitialize();
            }
        }).join().unwrap();
    }
}

#[cfg(test)]
mod replay;
