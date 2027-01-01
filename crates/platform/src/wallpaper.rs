//! The wallpaper of each display (`IDesktopWallpaper`), and working out the colours (`Theme`).
//!
//! Shares the hidden window on the UI thread with `status.rs` to get `WM_SETTINGCHANGE`,
//! joins wallpaper changes that come within 300 ms, and only keeps the path + the time of the change, not the original
//! picture in RAM.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use pilune_core::color::{self, Theme};
use pilune_core::data::{Bitmap, MonitorId, Pic, Rect};
use pilune_core::msg::{Emit, Event};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::Win32::UI::Shell::{DesktopWallpaper, IDesktopWallpaper};
use windows::core::{PCWSTR, PWSTR};

use crate::screens::{Screen, ensure_dpi_aware};
use crate::status::{ComGuard, WallpaperHook, register_wallpaper_hook};
use crate::wallpaper_engine::Engine;
use crate::worker::{self, PollHandle, Worker};

/// The smallest decoded size that is enough for `color::theme` (a grid of 32×18) and `blur` (a blurred background of
/// 128×256 at most).
const DECODE_MAX: (u32, u32) = (256, 256);

/// Windows tells about a new wallpaper before it has prepared a large picture, and until then it still answers with the
/// old one. So it is asked again this long after the message, each time after the one before.
const AGAIN: [Duration; 2] = [Duration::from_millis(1_200), Duration::from_secs(4)];
/// 15 beats × 2 seconds, for a change that Windows did not tell about.
const EVERY_TICKS: u32 = 15;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum WallpaperSource {
    Solid,
    File(PathBuf, Option<SystemTime>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotStamp {
    device: String,
    source: WallpaperSource,
}

#[derive(Default)]
pub(crate) struct WallpaperTracker {
    stamps: Vec<Option<SlotStamp>>,
}

impl WallpaperTracker {
    pub(crate) fn set_screens(&mut self, screens: &[Screen]) {
        self.stamps.truncate(screens.len());
        while self.stamps.len() < screens.len() {
            self.stamps.push(None);
        }
        for (slot, screen) in self.stamps.iter_mut().zip(screens) {
            if slot.as_ref().is_some_and(|st| st.device != screen.device) {
                *slot = None;
            }
        }
    }

    /// Find the displays whose `Theme` has to be worked out again, without holding the lock while pictures are decoded.
    fn changed_slots(
        &mut self,
        screens: &[Screen],
        sources: &[WallpaperSource],
    ) -> Vec<(MonitorId, SlotStamp)> {
        self.set_screens(screens);
        let mut needed = Vec::new();
        for (mon, (screen, source)) in screens.iter().zip(sources).enumerate() {
            let stamp = SlotStamp { device: screen.device.clone(), source: source.clone() };
            if self.stamps[mon].as_ref() != Some(&stamp) {
                needed.push((mon, stamp));
            }
        }
        needed
    }

    fn commit(&mut self, committed: &[(MonitorId, SlotStamp)]) {
        for (mon, stamp) in committed {
            if let Some(slot) = self.stamps.get_mut(*mon) {
                *slot = Some(stamp.clone());
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn update(
        &mut self,
        screens: &[Screen],
        sources: &[WallpaperSource],
        decode: fn(&Path, (u32, u32)) -> Option<Pic>,
        blur: fn(&Pic) -> Pic,
    ) -> Vec<(MonitorId, Theme)> {
        let needed = self.changed_slots(screens, sources);
        let themes = compute_needed(&needed, decode, blur);
        self.commit(&needed);
        themes
    }
}

fn compute_needed(
    needed: &[(MonitorId, SlotStamp)],
    decode: fn(&Path, (u32, u32)) -> Option<Pic>,
    blur: fn(&Pic) -> Pic,
) -> Vec<(MonitorId, Theme)> {
    // When several displays have the same wallpaper in one round, it is only decoded and blurred once.
    let mut computed: HashMap<WallpaperSource, Theme> = HashMap::new();
    needed
        .iter()
        .map(|(mon, stamp)| {
            let theme = computed
                .entry(stamp.source.clone())
                .or_insert_with(|| compute_theme(&stamp.source, decode, blur))
                .clone();
            (*mon, theme)
        })
        .collect()
}

/// Sharp enough for the group in the left corner and the preview in Settings.
const THUMB: u32 = 320;

fn default_theme() -> Theme {
    // A plain colour needs the group in the left corner too, so the wallpaper card can be opened.
    let plain = Pic(Arc::new(Bitmap { w: 1, h: 1, px: vec![0x20, 0x20, 0x20, 255] }));
    Theme { thumb: Some(plain), ..color::theme(&Bitmap { w: 0, h: 0, px: Vec::new() }, None) }
}

fn compute_theme(
    source: &WallpaperSource,
    decode: fn(&Path, (u32, u32)) -> Option<Pic>,
    blur: fn(&Pic) -> Pic,
) -> Theme {
    match source {
        WallpaperSource::Solid => default_theme(),
        WallpaperSource::File(path, _) => {
            let Some(small) = decode(path, DECODE_MAX) else {
                return default_theme();
            };
            let backdrop = blur(&small);
            // `small` goes away right after this line, and only the small blurred picture in `Theme` is kept.
            let (thumb, strip) = (Some(small.0.shrunk(THUMB)), color::strip(&small.0));
            Theme { thumb, strip, ..color::theme(&small.0, Some(backdrop)) }
        }
    }
}

pub(crate) fn match_monitor_wallpapers(
    screens: &[Screen],
    entries: &[(Rect, PathBuf)],
    fallback: Option<&Path>,
) -> Vec<Option<PathBuf>> {
    let fallback_path = fallback.filter(|p| !p.as_os_str().is_empty());
    screens
        .iter()
        .map(|s| {
            if let Some((_, p)) = entries.iter().find(|(r, _)| *r == s.info.rect) {
                (!p.as_os_str().is_empty()).then(|| p.clone())
            } else {
                fallback_path.map(Path::to_path_buf)
            }
        })
        .collect()
}

struct Shared {
    worker: Worker,
    decode: fn(&Path, (u32, u32)) -> Option<Pic>,
    blur: fn(&Pic) -> Pic,
    /// What Windows shows on each display right now.
    read: fn(&[Screen]) -> Vec<WallpaperSource>,
    emit: Emit,
    dead: AtomicBool,
    pending: AtomicBool,
    /// A thread is waiting to ask again. With `touched` it does so once more.
    waiting: AtomicBool,
    touched: AtomicBool,
    state: Mutex<InnerState>,
}

struct InnerState {
    screens: Vec<Screen>,
    tracker: WallpaperTracker,
}

impl Shared {
    fn schedule(self: &Arc<Self>) {
        if self.dead.load(Ordering::Acquire) {
            return;
        }
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let s = self.clone();
        self.worker.run(move || {
            s.pending.store(false, Ordering::Release);
            s.check();
        });
    }

    /// The wallpaper was changed: look now, and again once Windows had time to finish.
    fn changed(self: &Arc<Self>) {
        self.schedule();
        self.touched.store(true, Ordering::Release);
        if self.waiting.swap(true, Ordering::AcqRel) {
            return;
        }
        let s = self.clone();
        worker::aside(move || {
            while s.touched.swap(false, Ordering::AcqRel) {
                for wait in AGAIN {
                    std::thread::sleep(wait);
                    s.schedule();
                }
            }
            s.waiting.store(false, Ordering::Release);
        });
    }

    fn check(&self) {
        if self.dead.load(Ordering::Acquire) {
            return;
        }
        let screens = self.state.lock().unwrap().screens.clone();
        if screens.is_empty() {
            return;
        }
        let sources = (self.read)(&screens);
        let needed = {
            let mut st = self.state.lock().unwrap();
            // If the list of displays has just changed while COM was being read, the old round is dropped.
            if st.screens != screens {
                return;
            }
            st.tracker.changed_slots(&screens, &sources)
        };
        if needed.is_empty() || self.dead.load(Ordering::Acquire) {
            return;
        }
        // Decoding and blurring happen outside the lock, so `Wallpaper::screens()` is never blocked.
        let updates = compute_needed(&needed, self.decode, self.blur);
        {
            let mut st = self.state.lock().unwrap();
            if st.screens != screens {
                return;
            }
            st.tracker.commit(&needed);
        }
        if self.dead.load(Ordering::Acquire) {
            return;
        }
        for (mon, theme) in updates {
            (self.emit)(Event::Theme(mon, theme));
        }
    }
}

/// Watch the wallpaper of each display, and send `Event::Theme` when its path or the time of the file changes.
pub struct Wallpaper {
    shared: Arc<Shared>,
    _poll: PollHandle,
    _hook: Option<WallpaperHook>,
}

impl Wallpaper {
    pub fn start(
        worker: &Worker,
        screens: &[Screen],
        decode: fn(&Path, (u32, u32)) -> Option<Pic>,
        blur: fn(&Pic) -> Pic,
        emit: Emit,
    ) -> Self {
        let mut tracker = WallpaperTracker::default();
        tracker.set_screens(screens);
        let shared = Arc::new(Shared {
            worker: worker.clone(),
            decode,
            blur,
            read: query_wallpaper_sources,
            emit,
            dead: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            touched: AtomicBool::new(false),
            state: Mutex::new(InnerState { screens: screens.to_vec(), tracker }),
        });

        let for_hook = shared.clone();
        let hook = register_wallpaper_hook(move || {
            for_hook.changed();
        });

        // The first round runs at once.
        let for_poll = shared.clone();
        let poll = worker.on_bar(EVERY_TICKS, move || for_poll.check());
        Self { shared, _poll: poll, _hook: hook }
    }

    pub fn screens(&self, s: &[Screen]) {
        {
            let mut st = self.shared.state.lock().unwrap();
            st.screens = s.to_vec();
            st.tracker.set_screens(s);
        }
        self.shared.schedule();
    }
}

impl Drop for Wallpaper {
    fn drop(&mut self) {
        self.shared.dead.store(true, Ordering::Release);
    }
}

fn take_cotask_string(pw: PWSTR) -> String {
    if pw.0.is_null() {
        return String::new();
    }
    // SAFETY: A UTF-16 string that ends with NUL, which COM allocated with CoTaskMemAlloc and which is freed right
    // after reading.
    unsafe {
        let s = pw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(pw.0.cast()));
        s
    }
}

fn query_wallpaper_sources(screens: &[Screen]) -> Vec<WallpaperSource> {
    ensure_dpi_aware();
    let _com = ComGuard::init();
    let engine = Engine::running();

    let mut entries = Vec::new();
    let mut fallback: Option<PathBuf> = None;

    // SAFETY: Asks for IDesktopWallpaper on the worker thread, which has set up COM.
    unsafe {
        if let Ok(wp) = CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL)
        {
            if let Ok(count) = wp.GetMonitorDevicePathCount() {
                for i in 0..count {
                    let Ok(id_pw) = wp.GetMonitorDevicePathAt(i) else {
                        continue;
                    };
                    if id_pw.0.is_null() {
                        continue;
                    }
                    let id_pcw = PCWSTR(id_pw.0);
                    let device_path = id_pcw.to_string().unwrap_or_default();
                    let rect_res = wp.GetMonitorRECT(id_pcw);
                    let wall_res = wp.GetWallpaper(id_pcw);
                    CoTaskMemFree(Some(id_pw.0.cast()));

                    let Ok(r) = rect_res else {
                        if let Ok(w) = wall_res {
                            let _ = take_cotask_string(w);
                        }
                        continue;
                    };
                    let mut path_str = wall_res.map(take_cotask_string).unwrap_or_default();
                    if let Some(preview) = engine.as_ref().and_then(|e| e.preview(&device_path)) {
                        path_str = preview.to_string_lossy().into_owned();
                    }
                    let rect = Rect {
                        x: r.left,
                        y: r.top,
                        w: r.right - r.left,
                        h: r.bottom - r.top,
                    };
                    entries.push((rect, PathBuf::from(path_str)));
                }
            }
            if let Ok(global_pw) = wp.GetWallpaper(PCWSTR::null()) {
                let s = take_cotask_string(global_pw);
                if !s.is_empty() {
                    fallback = Some(PathBuf::from(s));
                }
            }
        }
    }

    match_monitor_wallpapers(screens, &entries, fallback.as_deref())
        .into_iter()
        .map(|opt| match opt {
            None => WallpaperSource::Solid,
            Some(path) => {
                let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
                WallpaperSource::File(path, mtime)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::Arc;
    use std::time::{Duration, UNIX_EPOCH};

    use pilune_core::color;
    use pilune_core::data::{Bitmap, MonitorInfo};

    use super::*;

    fn fake_screen(x: i32, device: &str) -> Screen {
        let rect = Rect { x, y: 0, w: 1920, h: 1080 };
        Screen {
            info: MonitorInfo { rect, scale: 1.0, hz: 60 },
            work: rect,
            handle: 1,
            adapter: (1, 0),
            device: device.into(),
            key: String::new(),
        }
    }

    thread_local! {
        static DECODE_CALLS: Cell<usize> = const { Cell::new(0) };
        static BLUR_CALLS: Cell<usize> = const { Cell::new(0) };
    }

    fn fake_decode(path: &Path, max: (u32, u32)) -> Option<Pic> {
        DECODE_CALLS.with(|c| c.set(c.get() + 1));
        if path.to_string_lossy().contains("broken") {
            return None;
        }
        let w = max.0.clamp(4, 16);
        let h = max.1.clamp(4, 16);
        // A saturated blue (BGRA: B=240, G=120, R=30, A=255)
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            px.extend_from_slice(&[240, 120, 30, 255]);
        }
        Some(Pic(Arc::new(Bitmap { w, h, px })))
    }

    fn fake_blur(_src: &Pic) -> Pic {
        BLUR_CALLS.with(|c| c.set(c.get() + 1));
        Pic(Arc::new(Bitmap { w: 8, h: 8, px: vec![128; 8 * 8 * 4] }))
    }

    #[test]
    fn match_wallpapers_by_monitor_rect_and_fallback() {
        let screens = vec![fake_screen(0, r"\\.\DISPLAY1"), fake_screen(1920, r"\\.\DISPLAY2")];
        let entries = vec![
            (Rect { x: 1920, y: 0, w: 1920, h: 1080 }, PathBuf::from(r"C:\walls\right.jpg")),
            (Rect { x: 0, y: 0, w: 1920, h: 1080 }, PathBuf::from("")),
        ];
        let matched = match_monitor_wallpapers(&screens, &entries, Some(Path::new(r"C:\walls\fb.jpg")));
        assert_eq!(matched, vec![None, Some(PathBuf::from(r"C:\walls\right.jpg"))]);

        // A display that is not in the returned list -> the shared picture is the fallback.
        let unmatched = match_monitor_wallpapers(&screens, &[], Some(Path::new(r"C:\walls\fb.jpg")));
        assert_eq!(
            unmatched,
            vec![
                Some(PathBuf::from(r"C:\walls\fb.jpg")),
                Some(PathBuf::from(r"C:\walls\fb.jpg")),
            ]
        );
    }

    #[test]
    fn tracker_skips_unchanged_recomputes_on_mtime_and_shares_duplicate_file() {
        DECODE_CALLS.with(|c| c.set(0));
        BLUR_CALLS.with(|c| c.set(0));

        let s0 = fake_screen(0, r"\\.\DISPLAY1");
        let s1 = fake_screen(1920, r"\\.\DISPLAY2");
        let screens = vec![s0.clone(), s1.clone()];
        let t1 = Some(UNIX_EPOCH + Duration::from_secs(100));
        let t2 = Some(UNIX_EPOCH + Duration::from_secs(200));
        let same_wall = WallpaperSource::File(PathBuf::from(r"C:\walls\a.jpg"), t1);

        let mut tracker = WallpaperTracker::default();
        tracker.set_screens(&screens);

        // Two displays with the same file -> it is decoded and blurred exactly once, and both share the same Pic.
        let out = tracker.update(&screens, &[same_wall.clone(), same_wall.clone()], fake_decode, fake_blur);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, 0);
        assert_eq!(out[1].0, 1);
        assert_eq!(out[0].1.backdrop, out[1].1.backdrop);
        assert!(out[0].1.backdrop.is_some());
        assert_ne!(out[0].1.accent, default_theme().accent);
        assert_eq!(DECODE_CALLS.with(Cell::get), 1);
        assert_eq!(BLUR_CALLS.with(Cell::get), 1);

        // The path and the time are the same -> Event::Theme is not sent again.
        let out2 = tracker.update(&screens, &[same_wall.clone(), same_wall.clone()], fake_decode, fake_blur);
        assert!(out2.is_empty());
        assert_eq!(DECODE_CALLS.with(Cell::get), 1);

        // The same path with another time (TranscodedWallpaper was overwritten) -> it has to be worked out and sent
        // again.
        let updated = WallpaperSource::File(PathBuf::from(r"C:\walls\a.jpg"), t2);
        let out3 = tracker.update(&screens, &[same_wall.clone(), updated], fake_decode, fake_blur);
        assert_eq!(out3.len(), 1);
        assert_eq!(out3[0].0, 1);
        assert_eq!(DECODE_CALLS.with(Cell::get), 2);
    }

    #[test]
    fn solid_and_unreadable_wallpapers_use_default_theme() {
        let screens = vec![fake_screen(0, r"\\.\DISPLAY1"), fake_screen(1920, r"\\.\DISPLAY2")];
        let mut tracker = WallpaperTracker::default();
        tracker.set_screens(&screens);

        let expected = color::theme(&Bitmap { w: 0, h: 0, px: Vec::new() }, None);
        let sources = vec![
            WallpaperSource::Solid,
            WallpaperSource::File(PathBuf::from(r"C:\walls\broken.jpg"), None),
        ];
        let out = tracker.update(&screens, &sources, fake_decode, fake_blur);
        assert_eq!(out.len(), 2);
        for (_, theme) in out {
            // There still is a small picture of one colour, so the wallpaper card can be opened from the bar.
            assert!(theme.thumb.is_some());
            assert_eq!(Theme { thumb: None, strip: None, ..theme }, expected);
        }
    }

    #[test]
    fn a_picture_that_windows_prepares_slowly_is_found_a_little_later() {
        use std::sync::atomic::AtomicUsize;
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let (tx, rx) = std::sync::mpsc::channel();
        let screens = vec![fake_screen(0, r"\\.\DISPLAY1")];
        let shared = Arc::new(Shared {
            worker: Worker::start(),
            decode: fake_decode,
            blur: fake_blur,
            // The first two answers are the old picture: the one at the start and the one right after the change.
            read: |_| {
                let new = ASKED.fetch_add(1, Ordering::SeqCst) >= 2;
                vec![WallpaperSource::File(PathBuf::from(if new { r"C:\walls\new.jpg" } else { r"C:\walls\old.jpg" }), None)]
            },
            emit: Arc::new(move |_| {
                let _ = tx.send(());
            }),
            dead: AtomicBool::new(false),
            pending: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            touched: AtomicBool::new(false),
            state: Mutex::new(InnerState { screens, tracker: WallpaperTracker::default() }),
        });
        let wait = Duration::from_secs(10);
        shared.schedule();
        rx.recv_timeout(wait).expect("the old picture");
        shared.changed();
        rx.recv_timeout(wait).expect("the new picture");
        shared.dead.store(true, Ordering::Release);
    }

    #[test]
    fn replugging_or_reordering_screens_emits_theme_for_changed_slot() {
        let s0 = fake_screen(0, r"\\.\DISPLAY1");
        let s1 = fake_screen(1920, r"\\.\DISPLAY2");
        let t1 = Some(UNIX_EPOCH + Duration::from_secs(10));
        let w0 = WallpaperSource::File(PathBuf::from(r"C:\walls\a.jpg"), t1);

        let mut tracker = WallpaperTracker::default();
        tracker.set_screens(&[s0.clone(), s1.clone()]);
        let _ = tracker.update(&[s0.clone(), s1.clone()], &[w0.clone(), w0.clone()], fake_decode, fake_blur);

        // The second display is unplugged and plugged in again -> it (index 1) has to send its Theme again.
        tracker.set_screens(std::slice::from_ref(&s0));
        tracker.set_screens(&[s0.clone(), s1.clone()]);
        let out = tracker.update(&[s0, s1], &[w0.clone(), w0], fake_decode, fake_blur);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 1);
    }
}
