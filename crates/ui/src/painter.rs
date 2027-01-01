//! The Direct2D drawing layer:
//! - Draws straight onto a `CompositionDrawingSurface` through a D3D11 WARP device shared by the whole process.
//! - Draws to a [`Bitmap`] in memory through WIC for `paint`, `paint_layer` and the tool that compares sample images.

use std::time::Duration;

use pilune_core::data::Bitmap;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Foundation::Size;
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionGraphicsDevice, Compositor,
};
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext,
    ID2D1Factory1, ID2D1RenderTarget,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIDevice3};
use windows::Win32::Graphics::Imaging::{
    GUID_WICPixelFormat32bppPBGRA, IWICBitmap, IWICImagingFactory, WICBitmapCacheOnLoad,
    WICBitmapLockRead, WICRect,
};
use windows::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows::Win32::System::SystemServices::{
    HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, HEAP_OPTIMIZE_RESOURCES_INFORMATION,
};
use windows::Win32::System::WinRT::Composition::{
    ICompositionDrawingSurfaceInterop, ICompositorInterop,
};
use windows::core::Interface;

/// Dropping this many text layouts at once makes it worth giving memory back to Windows.
const MANY_SHAPES: usize = 40;
/// Or when the dropped drawing surfaces add up to this many bytes. The bar changes a number every second and drops
/// small surfaces too, so it takes long to get there.
const MUCH_FREED: usize = 4 << 20;

thread_local! {
    /// The bytes of drawing surfaces dropped since the last clean-up.
    static FREED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Records a drawing surface that was just dropped. WARP holds its memory until it is told to clean up.
pub fn note_freed(bytes: usize) {
    FREED.with(|f| f.set(f.get() + bytes));
}

const FEATURE_LEVELS: &[D3D_FEATURE_LEVEL] = &[
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_10_0,
];

pub(crate) fn create_d2d_factory() -> windows::core::Result<ID2D1Factory1> {
    // SAFETY: Creates a single-threaded ID2D1Factory1 for the current thread.
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

/// Draws with software Direct2D onto an `IWICBitmap` and returns a [`Bitmap`] in BGRA with premultiplied alpha.
pub(crate) fn render_wic(
    d2d: &ID2D1Factory1,
    wic: &IWICImagingFactory,
    w: u32,
    h: u32,
    draw: &dyn Fn(&ID2D1RenderTarget),
) -> windows::core::Result<Bitmap> {
    let w = w.max(1);
    let h = h.max(1);
    // SAFETY: Allocates a CPU WIC bitmap in 32bppPBGRA.
    let bitmap: IWICBitmap = unsafe {
        wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?
    };
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    // SAFETY: CreateWicBitmapRenderTarget draws with Direct2D purely on the CPU onto `bitmap`.
    let rt: ID2D1RenderTarget = unsafe { d2d.CreateWicBitmapRenderTarget(&bitmap, &props)? };
    // SAFETY: Starts and ends a Direct2D drawing session with standard antialiasing.
    unsafe {
        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2::identity());
        rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        if let Some(rp) = crate::text::rendering_params() {
            rt.SetTextRenderingParams(&rp);
        }
        rt.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        draw(&rt);
        rt.EndDraw(None, None)?;
    }

    let lock_rect = WICRect {
        X: 0,
        Y: 0,
        Width: w as i32,
        Height: h as i32,
    };
    // SAFETY: Locks the whole WIC image for reading; the pointer `ptr` is valid for as long as `lock` lives.
    unsafe {
        let lock = bitmap.Lock(&lock_rect, WICBitmapLockRead.0 as u32)?;
        let stride = lock.GetStride()? as usize;
        let mut buf_size = 0u32;
        let mut ptr = std::ptr::null_mut();
        lock.GetDataPointer(&mut buf_size, &mut ptr)?;
        let raw = std::slice::from_raw_parts(ptr, buf_size as usize);
        let row_bytes = (w as usize) * 4;
        let px = if stride == row_bytes {
            raw[..row_bytes * h as usize].to_vec()
        } else {
            let mut out = Vec::with_capacity(row_bytes * h as usize);
            for y in 0..h as usize {
                out.extend_from_slice(&raw[y * stride..y * stride + row_bytes]);
            }
            out
        };
        Ok(Bitmap { w, h, px })
    }
}

/// WARP and Direct2D have freed the memory but the SegmentHeap still holds it. Measured at 0.1–1.2 ms, giving back 1–4
/// MB after a large window closes.
fn release_heap() {
    let info = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: HEAP_OPTIMIZE_RESOURCES_CURRENT_VERSION, Flags: 0 };
    // SAFETY: Without a given heap it applies to every heap of the process, the structure has the right size and is
    // only read during the call.
    unsafe {
        let _ = HeapSetInformation(None, HeapOptimizeResources, Some((&raw const info).cast()), size_of_val(&info));
    }
}

/// The D3D11 WARP + Direct2D device shared by the whole process, drawing straight onto a `CompositionDrawingSurface`.
pub struct WarpPainter {
    d3d_device: ID3D11Device,
    _d2d_device: ID2D1Device,
    graphics_device: CompositionGraphicsDevice,
}

#[cfg(any(test, feature = "sample"))]
thread_local! {
    pub(crate) static PAINTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl WarpPainter {
    pub fn new(compositor: &Compositor, d2d_factory: &ID2D1Factory1) -> windows::core::Result<Self> {
        let mut device = None;
        // SAFETY: Creates a WARP software D3D11 device with BGRA support for Direct2D/Composition.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(FEATURE_LEVELS),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                None,
            )?;
        }
        let d3d_device = device.expect("D3D11CreateDevice thành công nhưng không trả thiết bị");
        let dxgi_device: IDXGIDevice = d3d_device.cast()?;
        // SAFETY: `dxgi_device` was created with the BGRA_SUPPORT flag, so it is valid for creating an ID2D1Device.
        let d2d_device = unsafe { d2d_factory.CreateDevice(&dxgi_device)? };
        // After a panel closes, WARP still holds about 11 MiB if D2D is left to choose
        // the size of its texture cache. The cache limit does not change the size of the drawing surfaces.
        // SAFETY: The device was just created on the drawing thread, and the parameter is in bytes.
        unsafe { d2d_device.SetMaximumTextureMemory(1 << 20) };
        let interop: ICompositorInterop = compositor.cast()?;
        // SAFETY: Attaches `d2d_device` to the `Compositor` of the current thread.
        let graphics_device = unsafe { interop.CreateGraphicsDevice(&d2d_device)? };
        Ok(Self {
            d3d_device,
            _d2d_device: d2d_device,
            graphics_device,
        })
    }

    /// Drops the text layouts not used for `age`. When a lot of text or many surfaces were just dropped, meaning a card
    /// or panel has
    /// closed, the temporary memory of DXGI/WARP is given back too. Do not also call `ID2D1Device::ClearResources`: the
    /// next drawing builds three times as much again.
    pub fn trim(&self, age: Duration) -> bool {
        let shapes = crate::text::forget_unused(age);
        if shapes < MANY_SHAPES && FREED.get() < MUCH_FREED {
            return false;
        }
        FREED.set(0);
        if let Ok(dxgi3) = self.d3d_device.cast::<IDXGIDevice3>() {
            // SAFETY: `dxgi3` comes straight from `self.d3d_device`, which is alive.
            unsafe {
                dxgi3.Trim();
            }
        }
        release_heap();
        true
    }

    /// Creates a Composition drawing surface of `(ceil(w*scale) + 2*pad_px, ceil(h*scale) + 2*pad_px)` and draws on it
    /// directly with Direct2D.
    /// Returns `(surface, phys_w, phys_h)`.
    pub fn paint_surface(
        &self,
        logical_w: f32,
        logical_h: f32,
        pad_px: i32,
        scale: f32,
        draw: &dyn Fn(&ID2D1RenderTarget),
    ) -> windows::core::Result<(CompositionDrawingSurface, i32, i32)> {
        let s = if scale > 0.0 && scale.is_finite() {
            scale
        } else {
            1.0
        };
        let cw = (logical_w * s).ceil().max(1.0) as i32;
        let ch = (logical_h * s).ceil().max(1.0) as i32;
        let pad = pad_px.max(0);
        let pw = cw + pad * 2;
        let ph = ch + pad * 2;
        let surface = self.graphics_device.CreateDrawingSurface(
            Size {
                Width: pw as f32,
                Height: ph as f32,
            },
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            DirectXAlphaMode::Premultiplied,
        )?;
        self.repaint_surface(&surface, pad, s, draw)?;
        Ok((surface, pw, ph))
    }

    /// Draws again on an existing surface without allocating its texture again.
    pub fn repaint_surface(
        &self,
        surface: &CompositionDrawingSurface,
        pad_px: i32,
        scale: f32,
        draw: &dyn Fn(&ID2D1RenderTarget),
    ) -> windows::core::Result<()> {
        let s = if scale > 0.0 && scale.is_finite() {
            scale
        } else {
            1.0
        };
        #[cfg(feature = "measure")]
        let _span = crate::measure::span("paint");
        #[cfg(any(test, feature = "sample"))]
        PAINTS.set(PAINTS.get() + 1);
        let dpi = 96.0 * s;
        let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
        let mut offset = POINT::default();
        // SAFETY: BeginDraw returns an ID2D1DeviceContext and the `offset` inside the shared Composition texture.
        let ctx: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        // SAFETY: Sets the DPI, moves the origin past the transparent padding `pad_px`, draws, and calls the matching
        // EndDraw.
        unsafe {
            ctx.SetDpi(dpi, dpi);
            ctx.SetTransform(&Matrix3x2::translation(
                (offset.x + pad_px) as f32 / s,
                (offset.y + pad_px) as f32 / s,
            ));
            ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            if let Some(rp) = crate::text::rendering_params() {
                ctx.SetTextRenderingParams(&rp);
            }
            ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            draw(&ctx);
            drop(ctx);
            interop.EndDraw()?;
        }
        Ok(())
    }
}
