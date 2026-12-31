//! Window hiding follows GlazeWM (GPL-3.0), rewritten for Pilune.
//! Hides windows of other apps without touching their state: they keep running, keep their place and are just not drawn.
//!
//! Windows has no documented call for this on other apps' windows. The shell does it for virtual desktops, and this asks the
//! shell the same way GlazeWM does. When it stops working, [`set`] fails and nothing is hidden.

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;

use pilune_core::data::WindowId;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_CLOAKED_SHELL, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IServiceProvider,
};
use windows::core::{GUID, HRESULT, IUnknown, Interface, Result};

const IMMERSIVE_SHELL: GUID = GUID::from_u128(0xc2f03a33_21f5_47fa_b4bb_156362a2f239);

/// Undocumented. The unused methods only keep the order.
#[windows_core::interface("1841c6d7-4f9d-42c0-af41-8747538f10e5")]
unsafe trait IApplicationViewCollection: IUnknown {
    unsafe fn m1(&self);
    unsafe fn m2(&self);
    unsafe fn m3(&self);
    unsafe fn view_for_hwnd(&self, window: isize, view: *mut Option<IApplicationView>) -> HRESULT;
}

/// Undocumented. The unused methods only keep the order.
#[windows_core::interface("372e1d3b-38d3-42e4-a15b-8ab2b178f513")]
unsafe trait IApplicationView: IUnknown {
    unsafe fn m1(&self);
    unsafe fn m2(&self);
    unsafe fn m3(&self);
    unsafe fn m4(&self);
    unsafe fn m5(&self);
    unsafe fn m6(&self);
    unsafe fn m7(&self);
    unsafe fn m8(&self);
    unsafe fn m9(&self);
    unsafe fn set_cloak(&self, kind: u32, flag: i32) -> HRESULT;
}

/// The COM objects stop working when Explorer restarts, so they are made again after a failure.
struct Shell {
    views: Option<IApplicationViewCollection>,
    com: bool,
}

impl Shell {
    fn connect() -> Result<IApplicationViewCollection> {
        // SAFETY: COM was started on this thread by `SHELL`, and the interface comes from the shell itself.
        unsafe {
            let shell: IServiceProvider = CoCreateInstance(&IMMERSIVE_SHELL, None, CLSCTX_ALL)?;
            shell.QueryService(&IApplicationViewCollection::IID)
        }
    }

    fn set(&mut self, id: WindowId, on: bool) -> Result<()> {
        let views = match &self.views {
            Some(views) => views,
            None => self.views.insert(Self::connect()?),
        };
        let mut view = None;
        // SAFETY: `view` can be written to. The shell checks the window handle. 1 is the kind virtual desktops use.
        unsafe {
            views.view_for_hwnd(id, &raw mut view).ok()?;
            let view = view.ok_or_else(windows::core::Error::empty)?;
            if !crate::recovery::marked(id) { return Err(windows::core::Error::empty()); }
            view.set_cloak(1, if on { 2 } else { 0 }).ok()
        }
    }
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Every thread that called [`set`] calls this before it ends. Left to the end of the thread, Windows would run it under the
/// lock for loading DLLs, where COM can wait forever and the process never goes away.
pub(crate) fn disconnect() {
    let Some(shell) = SHELL.take() else { return };
    // The objects first, they need COM.
    drop(shell.views);
    if shell.com {
        // SAFETY: Pairs with the successful `CoInitializeEx` in `set`, on the same thread.
        unsafe { CoUninitialize() };
    }
}

/// Hide or show one top-level window. The caller keeps COM's message queue running or returns soon.
pub(crate) fn set(id: WindowId, on: bool) -> Result<()> {
    SHELL.with_borrow_mut(|s| {
        let s = s.get_or_insert_with(|| Shell {
            views: None,
            // SAFETY: Starts COM for this thread. A thread that already has it in another mode keeps that mode.
            com: unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok(),
        });
        s.set(id, on).or_else(|_| {
            s.views = None;
            s.set(id, on)
        })
    })
}

/// The shell hides this window, for Pilune or for a virtual desktop. Still true for a moment after Pilune shows it.
pub(crate) fn hidden(id: WindowId) -> Option<bool> {
    let mut cloak = 0u32;
    // SAFETY: The attribute is one `u32`. A closed window gives an error.
    let read = unsafe {
        DwmGetWindowAttribute(HWND(id as *mut c_void), DWMWA_CLOAKED, (&raw mut cloak).cast(), size_of::<u32>() as u32)
    };
    read.is_ok().then_some(cloak & DWM_CLOAKED_SHELL != 0)
}
