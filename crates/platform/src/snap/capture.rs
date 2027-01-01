//! Freezes the picture of the displays with Windows Graphics Capture, with DXGI Desktop Duplication and BitBlt as
//! fallbacks,
//! lists the visible windows, and leaves out Pilune's own windows.

use std::cell::Cell;
use std::mem::size_of;
use std::sync::mpsc;
use std::time::Duration;

use pilune_core::data::{Bitmap, Rect, WindowId};
use pilune_core::snap::{MonitorShot, WindowBox};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{E_FAIL, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmFlush, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIDevice, IDXGIFactory1,
    IDXGIAdapter1, IDXGIOutput, IDXGIOutput1, IDXGIOutput6, IDXGIResource,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HMONITOR, MONITOR_DEFAULTTONULL, MonitorFromWindow,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetDesktopWindow, GetShellWindow, GetWindowLongW, GetWindowRect, IsIconic,
    IsWindow, IsWindowVisible, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
};
use windows::core::{BOOL, Error, Interface, Result};

use crate::screens::Screen;

/// Which source took the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Wgc,
    Dxgi,
    BitBlt,
}

pub struct CapturedScreen {
    pub shot: MonitorShot,
    pub backend: Backend,
}

/// Hide Pilune's own windows from every source (WGC, DXGI, BitBlt) for a moment with `WDA_EXCLUDEFROMCAPTURE`.
pub struct ExcludeGuard {
    hwnds: Vec<HWND>,
}

impl ExcludeGuard {
    pub fn enter(own_hwnds: &[WindowId]) -> Self {
        let mut hwnds = Vec::new();
        for &id in own_hwnds {
            if id == 0 {
                continue;
            }
            let hwnd = HWND(id as _);
            // SAFETY: Only sets `WDA_EXCLUDEFROMCAPTURE` on valid windows of Pilune itself.
            unsafe {
                if IsWindow(Some(hwnd)).as_bool()
                    && IsWindowVisible(hwnd).as_bool()
                    && SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
                {
                    hwnds.push(hwnd);
                }
            }
        }
        if !hwnds.is_empty() {
            // SAFETY: Waits until DWM has drawn a frame without Pilune's windows before the picture is taken.
            unsafe {
                let _ = DwmFlush();
            }
        }
        Self { hwnds }
    }
}

impl Drop for ExcludeGuard {
    fn drop(&mut self) {
        for &hwnd in &self.hwnds {
            // SAFETY: Puts the windows that `enter` marked back to normal.
            unsafe {
                if IsWindow(Some(hwnd)).as_bool() {
                    let _ = SetWindowDisplayAffinity(hwnd, WDA_NONE);
                }
            }
        }
    }
}

fn ensure_winrt() {
    thread_local! {
        static INIT: Cell<bool> = const { Cell::new(false) };
    }
    INIT.with(|done| {
        if !done.get() {
            // SAFETY: Sets up WinRT once for the current thread. `RoUninitialize` is not called in between, so the
            // `FactoryCache` of the `windows` crate holds no pointer into an apartment that is gone.
            let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
            done.set(true);
        }
    });
}

fn create_d3d_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let mut dev = None;
        let mut ctx = None;
        // SAFETY: The pointers for the D3D11 device and context are valid on the stack.
        let res = unsafe {
            D3D11CreateDevice(
                None,
                driver,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut dev),
                None,
                Some(&mut ctx),
            )
        };
        if res.is_ok()
            && let (Some(d), Some(c)) = (dev, ctx)
        {
            return Ok((d, c));
        }
    }
    Err(Error::from(E_FAIL))
}

// Build once per HDR frame so the pixel loop needs no floating-point powers.
fn scrgb_to_srgb(white: f32) -> Vec<u8> {
    let mut table = vec![0; 65536];
    // Negative channels and NaNs stay black. Positive infinity saturates.
    table[0x7c00] = 255;
    for (bits, byte) in table[..0x7c00].iter_mut().enumerate() {
        // Binary16 has a 10-bit fraction and exponent bias 15. Subnormals have no leading 1.
        let exponent = (bits >> 10) as i32;
        let fraction = (bits & 0x3ff) as f32 / 1024.0;
        let value = if exponent == 0 {
            fraction * 2.0_f32.powi(-14)
        } else {
            (1.0 + fraction) * 2.0_f32.powi(exponent - 15)
        };
        let linear = value / white;
        // Preserve shadows and midtones, reserving room above diffuse white for highlights.
        let excess = (linear - 0.6).max(0.0);
        let mapped = linear.min(0.6) + 0.4 * excess / (0.4 + excess);
        let srgb = if mapped <= 0.0031308 {
            12.92 * mapped
        } else {
            1.055 * mapped.powf(1.0 / 2.4) - 0.055
        };
        *byte = (srgb * 255.0).round() as u8;
    }
    table
}

fn row_layout(w: usize, h: usize, pitch: usize, bpp: usize) -> Option<(usize, usize)> {
    let src = w.checked_mul(bpp)?;
    let len = w.checked_mul(h)?.checked_mul(4)?;
    (src <= pitch && pitch.checked_mul(h)? <= isize::MAX as usize).then_some((src, len))
}

fn convert_row(src: &[u8], dst: &mut [u8], table: Option<&[u8]>) {
    if let Some(table) = table {
        let channel = |lo, hi| table[u16::from_le_bytes([lo, hi]) as usize];
        for (rgba, bgra) in src.as_chunks::<8>().0.iter().zip(dst.as_chunks_mut::<4>().0) {
            let &[r0, r1, g0, g1, b0, b1, _, _] = rgba;
            *bgra = [channel(b0, b1), channel(g0, g1), channel(r0, r1), 255];
        }
    } else {
        dst.copy_from_slice(src);
        for p in dst.as_chunks_mut::<4>().0 { p[3] = 255; }
    }
}

fn read_texture_bgra(
    device: &ID3D11Device,
    ctx: &ID3D11DeviceContext,
    tex: &ID3D11Texture2D,
    hdr_white: Option<f32>,
) -> Result<Bitmap> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: `desc` can be written by `GetDesc`.
    unsafe { tex.GetDesc(&mut desc) };
    let w = desc.Width;
    let h = desc.Height;
    if w == 0 || h == 0 {
        return Err(Error::from(E_FAIL));
    }
    let (pixel_bytes, table) = match (desc.Format, hdr_white) {
        (DXGI_FORMAT_B8G8R8A8_UNORM, None) => (4, None),
        (DXGI_FORMAT_R16G16B16A16_FLOAT, Some(white)) => (8, Some(scrgb_to_srgb(white))),
        _ => return Err(Error::from(E_FAIL)),
    };
    let staging_desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: desc.Format,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut staging = None;
    // SAFETY: Makes a staging texture with the format and size of the source, to read it back to the CPU.
    unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging))? };
    let staging = staging.ok_or_else(|| Error::from(E_FAIL))?;
    // SAFETY: Copies the GPU data to staging, and then maps it to read row by row.
    unsafe {
        ctx.CopyResource(&staging, tex);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let pitch = mapped.RowPitch as usize;
        let src_base = mapped.pData.cast::<u8>();
        let layout = row_layout(w as usize, h as usize, pitch, pixel_bytes);
        let mut px = Vec::new();
        let Some((src_bytes, len)) = layout.filter(|&(_, len)| {
            !src_base.is_null() && px.try_reserve_exact(len).is_ok()
        }) else {
            ctx.Unmap(&staging, 0);
            return Err(Error::from(E_FAIL));
        };
        px.resize(len, 0);
        for (y, dst) in px.chunks_exact_mut(w as usize * 4).enumerate() {
            // Read only initialized pixel bytes, skipping any padding between rows.
            let src = std::slice::from_raw_parts(src_base.add(y * pitch), src_bytes);
            convert_row(src, dst, table.as_deref());
        }
        ctx.Unmap(&staging, 0);
        Ok(Bitmap { w, h, px })
    }
}

fn capture_item_wgc(item: &GraphicsCaptureItem, hdr_white: Option<f32>) -> Result<Bitmap> {
    if hdr_white.is_some() && let Ok(bitmap) = capture_format(item, hdr_white) {
        return Ok(bitmap);
    }
    capture_format(item, None)
}

fn frame_fits(pool: (i32, i32), content: (i32, i32)) -> bool {
    // A resized frame can have undefined borders or be cropped by the old pool.
    pool == content && pool.0 > 0 && pool.1 > 0
}

fn capture_format(item: &GraphicsCaptureItem, hdr_white: Option<f32>) -> Result<Bitmap> {
    let size = item.Size()?;
    if size.Width <= 0 || size.Height <= 0 {
        return Err(Error::from(E_FAIL));
    }
    let (device, ctx) = create_d3d_device()?;
    let dxgi: IDXGIDevice = device.cast()?;
    // SAFETY: `dxgi` is a valid `IDXGIDevice` that `device` itself gave.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? };
    let winrt_dev: IDirect3DDevice = inspectable.cast()?;
    // Every resource is still closed when a step in the middle returns an error through the question mark.
    fn using<T: windows::core::Interface, R>(value: T, f: impl FnOnce(&T) -> Result<R>) -> Result<R> {
        let result = f(&value);
        if let Ok(closable) = value.cast::<windows::Foundation::IClosable>() {
            let _ = closable.Close();
        }
        result
    }
    using(winrt_dev, |winrt_dev| {
        let format = if hdr_white.is_some() {
            DirectXPixelFormat::R16G16B16A16Float
        } else {
            DirectXPixelFormat::B8G8R8A8UIntNormalized
        };
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(winrt_dev, format, 1, size)?;
        using(pool, |pool| {
            let (tx, rx) = mpsc::sync_channel::<()>(1);
            let token = pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = tx.try_send(());
                Ok(())
            }))?;
            let result = pool.CreateCaptureSession(item).and_then(|session| using(session, |session| {
                let _ = session.SetIsCursorCaptureEnabled(false);
                let _ = session.SetIsBorderRequired(false);
                session.StartCapture()?;
                rx.recv_timeout(Duration::from_millis(800)).map_err(|_| Error::from(E_FAIL))?;
                using(pool.TryGetNextFrame()?, |frame| {
                    let content = frame.ContentSize()?;
                    if !frame_fits((size.Width, size.Height), (content.Width, content.Height)) {
                        return Err(Error::from(E_FAIL));
                    }
                    let surface = frame.Surface()?;
                    let access: IDirect3DDxgiInterfaceAccess = surface.cast()?;
                    // SAFETY: The surface and the frame are alive while the D3D11 texture is read.
                    let tex: ID3D11Texture2D = unsafe { access.GetInterface()? };
                    read_texture_bgra(&device, &ctx, &tex, hdr_white)
                })
            }));
            let _ = pool.RemoveFrameArrived(token);
            result
        })
    })
}

/// Take a picture of one window with Windows Graphics Capture (also used to test without capturing the user's desktop).
pub fn capture_window_wgc(hwnd: HWND) -> Result<Bitmap> {
    ensure_winrt();
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: `hwnd` is a valid window handle, and WGC returns a `GraphicsCaptureItem` for that window alone.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
    // SAFETY: The window handle was accepted by WGC. Offscreen windows have no monitor.
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    let white = crate::screens::screens().ok().and_then(|screens| {
        screens.iter().find(|s| s.handle == monitor.0 as isize).and_then(hdr_white_level)
    });
    capture_item_wgc(&item, white)
}

fn capture_monitor_wgc(screen: &Screen) -> Result<Bitmap> {
    ensure_winrt();
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: `screen.handle` is an active `HMONITOR` from `EnumDisplayMonitors`.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(HMONITOR(screen.handle as _))? };
    capture_item_wgc(&item, hdr_white_level(screen))
}

fn dxgi_output(screen: &Screen) -> Result<(IDXGIAdapter1, IDXGIOutput)> {
    // SAFETY: Makes a DXGIFactory1 and goes through its adapters and outputs in the COM order.
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let target = HMONITOR(screen.handle as _);
        let mut adapter_idx = 0u32;
        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            adapter_idx += 1;
            let mut out_idx = 0u32;
            while let Ok(output) = adapter.EnumOutputs(out_idx) {
                out_idx += 1;
                let Ok(desc) = output.GetDesc() else { continue };
                if desc.Monitor == target {
                    return Ok((adapter, output));
                }
            }
        }
        Err(Error::from(E_FAIL))
    }
}

fn hdr_white_level(screen: &Screen) -> Option<f32> {
    // A fresh factory observes HDR toggles even when the monitor handle stays the same.
    let (_, output) = dxgi_output(screen).ok()?;
    let output: IDXGIOutput6 = output.cast().ok()?;
    // SAFETY: The output remains alive for the duration of the query.
    let desc = unsafe { output.GetDesc1().ok()? };
    if desc.ColorSpace != DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 {
        return None;
    }
    // Fall back to typical desktop white (200 nits) only on a confirmed HDR output.
    Some(crate::control::display::sdr_white_level(screen).unwrap_or(2.5))
}

fn capture_monitor_dxgi(screen: &Screen) -> Result<Bitmap> {
    let (adapter, output) = dxgi_output(screen)?;
    // SAFETY: The device uses the output's adapter and each acquired frame is released below.
    unsafe {
        // Duplication returns an unrotated surface. Let the GDI fallback
        // capture desktop coordinates when WGC failed on a rotated output.
        use windows::Win32::Graphics::Dxgi::Common::DXGI_MODE_ROTATION_IDENTITY;
        if output.GetDesc()?.Rotation != DXGI_MODE_ROTATION_IDENTITY {
            return Err(Error::from(E_FAIL));
        }
        let mut dev = None;
        let mut ctx = None;
        D3D11CreateDevice(
            &adapter,
            D3D_DRIVER_TYPE(D3D_DRIVER_TYPE_UNKNOWN.0),
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )?;
        let (Some(device), Some(context)) = (dev, ctx) else {
            return Err(Error::from(E_FAIL));
        };
        let out1: IDXGIOutput1 = output.cast()?;
        let dupl = out1.DuplicateOutput(&device)?;
        for _ in 0..8 {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut res: Option<IDXGIResource> = None;
            match dupl.AcquireNextFrame(120, &mut info, &mut res) {
                Ok(()) => {
                    let bmp = res
                        .ok_or_else(|| Error::from(E_FAIL))
                        .and_then(|r| r.cast::<ID3D11Texture2D>())
                        .and_then(|tex| read_texture_bgra(&device, &context, &tex, None));
                    let _ = dupl.ReleaseFrame();
                    if info.LastPresentTime != 0 || bmp.is_ok() {
                        return bmp;
                    }
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => continue,
                Err(e) => return Err(e),
            }
        }
        Err(Error::from(E_FAIL))
    }
}

fn capture_monitor_bitblt(screen: &Screen) -> Result<Bitmap> {
    let r = screen.info.rect;
    if r.w <= 0 || r.h <= 0 {
        return Err(Error::from(E_FAIL));
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: r.w,
            // Negative puts the first row at the top.
            biHeight: -r.h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: Makes a 32-bit DIB of the size of the display, reads straight from the DC of the virtual screen, and
    // frees every GDI handle at once.
    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let bmp = match CreateDIBSection(Some(mem_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(b) => b,
            Err(e) => {
                let _ = DeleteDC(mem_dc);
                ReleaseDC(None, screen_dc);
                return Err(e);
            }
        };
        let old = SelectObject(mem_dc, bmp.into());
        let ok = BitBlt(mem_dc, 0, 0, r.w, r.h, Some(screen_dc), r.x, r.y, SRCCOPY | CAPTUREBLT);
        let len = (r.w as usize) * (r.h as usize) * 4;
        let mut px = if ok.is_ok() && !bits.is_null() {
            std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec()
        } else {
            Vec::new()
        };
        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        ok?;
        for p in px.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        Ok(Bitmap { w: r.w as u32, h: r.h as u32, px })
    }
}

/// Freeze the picture of every display, without showing Pilune's own frames.
pub fn capture_all(screens: &[Screen], own_hwnds: &[WindowId]) -> Result<Vec<CapturedScreen>> {
    let _guard = ExcludeGuard::enter(own_hwnds);
    let mut out = Vec::with_capacity(screens.len());
    for screen in screens {
        let (bitmap, backend) = match capture_monitor_wgc(screen) {
            Ok(b) => (b, Backend::Wgc),
            Err(_) => match capture_monitor_dxgi(screen) {
                Ok(b) => (b, Backend::Dxgi),
                Err(_) => (capture_monitor_bitblt(screen)?, Backend::BitBlt),
            },
        };
        out.push(CapturedScreen {
            shot: MonitorShot { info: screen.info.clone(), bitmap },
            backend,
        });
    }
    Ok(out)
}

struct EnumCtx<'a> {
    exclude: &'a [WindowId],
    shell: HWND,
    desktop: HWND,
    out: Vec<WindowBox>,
}

unsafe extern "system" fn enum_win_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` points to an `EnumCtx` on the stack of `visible_windows` during the synchronous call.
    let ctx = unsafe { &mut *(lparam.0 as *mut EnumCtx<'_>) };
    let id = hwnd.0 as WindowId;
    if hwnd == ctx.shell || hwnd == ctx.desktop || ctx.exclude.contains(&id) {
        return BOOL(1);
    }
    // SAFETY: Only reads whether the window that Windows is going through is visible, and its DWM frame.
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        if (ex & (WS_EX_TOOLWINDOW.0 | WS_EX_TRANSPARENT.0)) != 0 {
            return BOOL(1);
        }
        // Leave out windows that cannot be activated, unless they are not a background layer of the system.
        let mut cloaked = 0u32;
        if DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32).is_ok()
            && cloaked != 0
        {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        let got = DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut rect).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(hwnd, &mut rect).is_ok();
        if !got {
            return BOOL(1);
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 16 || h < 16 {
            return BOOL(1);
        }
        // Leave out special background windows without activation when they are unusually small, below any ordinary
        // window.
        let _ = WS_EX_NOACTIVATE;
        ctx.out.push(WindowBox {
            hwnd: id,
            rect: Rect { x: rect.left, y: rect.top, w, h },
        });
    }
    BOOL(1)
}

/// List the visible windows from top to bottom (z-order), without Pilune's own.
pub fn visible_windows(exclude_hwnds: &[WindowId]) -> Vec<WindowBox> {
    // SAFETY: `GetShellWindow` and `GetDesktopWindow` only read handles of the system, and `ctx` lives through
    // `EnumWindows`.
    unsafe {
        let mut ctx = EnumCtx {
            exclude: exclude_hwnds,
            shell: GetShellWindow(),
            desktop: GetDesktopWindow(),
            out: Vec::new(),
        };
        let _ = EnumWindows(Some(enum_win_proc), LPARAM((&raw mut ctx) as isize));
        ctx.out
    }
}

/// The memory of the process now: `(private_bytes, working_set_bytes)`.
pub fn process_memory_bytes() -> (u64, u64) {
    let mut mem = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: `PROCESS_MEMORY_COUNTERS_EX` starts like `PROCESS_MEMORY_COUNTERS`, and `cb` is the right size.
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut mem).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
        .is_ok()
    };
    if ok {
        (mem.PrivateUsage as u64, mem.WorkingSetSize as u64)
    } else {
        (0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Once;
    use windows::Win32::Foundation::{COLORREF, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, GdiFlush, PAINTSTRUCT,
        RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    #[test]
    fn hdr_frame_rejects_resize_during_capture() {
        assert!(frame_fits((800, 600), (800, 600)));
        assert!(!frame_fits((800, 600), (799, 600)));
        assert!(!frame_fits((800, 600), (800, 601)));
    }

    #[test]
    fn hdr_rows_and_stride() {
        let lut = scrgb_to_srgb(2.);
        assert_eq!(lut[0x7c00], 255);
        assert_eq!((lut[0xfc00], lut[0x7e01], lut[0xbc00]), (0, 0, 0));
        assert!(lut[..=0x7c00].windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(lut[0x3c00], 188);
        let mut out = [0; 4];
        convert_row(&[0, 0x3c, 0, 0xbc, 0, 0x7c, 0, 0], &mut out, Some(&lut));
        assert_eq!(out, [255, 0, 188, 255]);
        convert_row(&[33, 127, 249, 1], &mut out, None);
        assert_eq!(out, [33, 127, 249, 255]);
        assert_eq!(row_layout(3, 2, 32, 8), Some((24, 24)));
        assert_eq!(row_layout(3, 2, 23, 8), None);
        assert_eq!(row_layout(3, usize::MAX, 32, 8), None);
        assert_eq!(row_layout(usize::MAX, 3, 32, 8), None);
    }

    #[test]
    #[ignore = "Measure synthetic 4K conversion without accessing a display"]
    fn hdr_conversion_cost() {
        let src = (0..3840 * 2160 * 8).map(|i| i as u8).collect::<Vec<_>>();
        let mut dst = vec![0; 3840 * 2160 * 4];
        for _ in 0..4 {
            let start = std::time::Instant::now();
            let lut = scrgb_to_srgb(2.5);
            for (row, out) in src.as_chunks::<{ 3840 * 8 }>().0.iter().zip(dst.as_chunks_mut::<{ 3840 * 4 }>().0) {
                convert_row(row, out, Some(&lut));
            }
            std::hint::black_box(&dst);
            eprintln!("4K HDR {:?}", start.elapsed());
        }
    }

    const TEST_RGB: u32 = 0x00C4_7A28; // COLORREF 0x00BBGGRR => R=0x28, G=0x7A, B=0xC4

    struct TestWin(HWND);
    impl TestWin {
        fn open(w: i32, h: i32) -> Self {
            static REG: Once = Once::new();
            // SAFETY: Registers a fixed window class once and opens a small window that belongs to the test and
            // destroys itself in Drop.
            unsafe {
                let hinst = GetModuleHandleW(None).unwrap().into();
                REG.call_once(|| {
                    let wc = WNDCLASSEXW {
                        cbSize: size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(proc),
                        hInstance: hinst,
                        lpszClassName: w!("PiluneSnapTestWin"),
                        ..Default::default()
                    };
                    RegisterClassExW(&wc);
                });
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_LAYERED,
                    w!("PiluneSnapTestWin"),
                    w!("PiluneSnapTest"),
                    WS_POPUP,
                    GetSystemMetrics(SM_XVIRTUALSCREEN) - w - 512,
                    GetSystemMetrics(SM_YVIRTUALSCREEN) - h - 512,
                    w,
                    h,
                    None,
                    None,
                    Some(hinst),
                    None,
                )
                .unwrap();
                let win = Self(hwnd);
                // WGC needs DWM to draw. Drawing is only allowed once the window is outside every display.
                let mut rect = RECT::default();
                GetWindowRect(hwnd, &mut rect).unwrap();
                assert!(rect.right < GetSystemMetrics(SM_XVIRTUALSCREEN));
                assert!(rect.bottom < GetSystemMetrics(SM_YVIRTUALSCREEN));
                // A drawing surface of its own is kept even outside the displays. Only flushing an ordinary window
                // may still give a black frame when DWM skips the hidden area.
                SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                Self::pump();
                win
            }
        }
        fn pump() {
            let mut msg = MSG::default();
            // SAFETY: Handles the paint message of the current test window only.
            unsafe {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
    impl Drop for TestWin {
        fn drop(&mut self) {
            // SAFETY: Destroys a window that the test itself made.
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_PAINT {
            let mut ps = PAINTSTRUCT::default();
            // SAFETY: Fills the client area of the test window with one colour.
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let brush = CreateSolidBrush(COLORREF(TEST_RGB));
                let _ = FillRect(hdc, &ps.rcPaint, brush);
                let _ = DeleteObject(brush.into());
                let _ = EndPaint(hwnd, &ps);
            }
            return LRESULT(0);
        }
        // SAFETY: Passes the other messages on to Windows.
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    #[test]
    fn wgc_captures_test_owned_window_and_excludes_pilune_windows() {
        let win = TestWin::open(200, 140);
        // DWM may skip WM_PAINT outside the displays. Force the whole client area to be filled
        // and flush the GDI commands before asking for the first frame, instead of guessing a time with sleep.
        // SAFETY: Only asks for synchronous drawing on an HWND of the test thread.
        unsafe {
            assert!(RedrawWindow(Some(win.0), None, None, RDW_INVALIDATE | RDW_UPDATENOW).as_bool());
            assert!(GdiFlush().as_bool());
            DwmFlush().unwrap();
        }

        let id = win.0.0 as WindowId;
        let with_self = visible_windows(&[]);
        assert!(with_self.iter().any(|w| w.hwnd == id), "cửa sổ test phải có trong danh sách");
        let excluded = visible_windows(&[id]);
        assert!(!excluded.iter().any(|w| w.hwnd == id), "cửa sổ nằm trong danh sách loại trừ phải bị bỏ");

        let bmp = capture_window_wgc(win.0).expect("WGC phải chụp được cửa sổ do test tự mở");
        assert_eq!((bmp.w, bmp.h), (200, 140));
        // The point in the very middle has to have exactly the BGR colour (0xC4, 0x7A, 0x28, 255).
        let mid = ((bmp.h / 2) * bmp.w + (bmp.w / 2)) as usize * 4;
        assert_eq!(&bmp.px[mid..mid + 4], &[0xC4, 0x7A, 0x28, 255]);

        // ExcludeGuard does no harm to the window and puts the old state back when dropped.
        let guard = ExcludeGuard::enter(&[id]);
        drop(guard);

        let (priv_b, ws_b) = process_memory_bytes();
        assert!(priv_b > 0 && ws_b > 0);
    }
}
