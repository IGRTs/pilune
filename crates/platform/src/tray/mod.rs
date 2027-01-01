//! The real system tray of Windows, on its own thread.

mod appbar;
mod click;
pub(crate) mod host;
mod menu;
mod missed;
mod parse;
mod store;

use pilune_core::data::{Rect, TrayClick, TrayId};
use pilune_core::msg::Emit;

pub use appbar::{busiest, counts};
pub use menu::{MenuWatch, Step, front};

/// The id kept for the arrow that opens the hidden tray, when [`Tray::place`] is called.
pub const ARROW: TrayId = 0;

/// The source of the system tray, which runs on its own thread.
pub struct Tray(host::Host);

impl Tray {
    pub fn start(emit: Emit) -> Result<Self, String> {
        host::Host::start(emit).map(Self)
    }

    /// It still passes the messages on to Explorer and keeps the latest picture while hidden.
    pub fn pause(&self, on: bool) {
        self.0.pause(on);
    }

    pub fn click(&self, id: TrayId, c: TrayClick, at: Rect) -> bool {
        self.0.click(id, c, at)
    }

    pub fn place(&self, rects: Vec<(TrayId, Rect)>) {
        self.0.place(rects);
    }

    pub fn kill(&self, id: TrayId) {
        self.0.kill(id);
    }
}

/// The keys of the icons that Windows always shows, plus UniKey, EVKey and OpenKey when they are there.
pub fn default_pins() -> Vec<String> {
    host::default_pins()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;

    use pilune_core::data::{Bitmap, Pic, Rect, TrayClick};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, HBITMAP,
    };
    use windows::Win32::UI::Shell::{NIN_POPUPCLOSE, NIN_POPUPOPEN, NIN_SELECT, NINF_KEY};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateIconIndirect, DestroyIcon, HICON, ICONINFO, WM_CONTEXTMENU, WM_LBUTTONDBLCLK,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    use super::ARROW;
    use super::click::{can_kill_process, click_messages, is_in_windows_dir, should_force_terminate};
    use super::host::{
        RegIconEntry, ResumeFix, ResumeProbe, collect_default_pins, decide_resume_fix,
        decode_png_to_bitmap, fit_to_slot, hicon_to_bitmap,
    };
    use super::parse::{
        GUID_NETWORK, GUID_POWER, GUID_VOLUME, IconKey, IconMsg, Op, RectPart, format_guid,
        pack_rect_part, parse_guid, parse_icon, parse_rect_query,
    };
    use super::store::{FallbackEntry, ProcMeta, Store};

    fn meta(exe: &str) -> ProcMeta {
        let app = exe.strip_suffix(".exe").unwrap_or(exe).to_string();
        ProcMeta { exe: Some(exe.to_ascii_lowercase()), app, pid: 1234, start: Some(99), can_kill: true }
    }

    fn sample() -> Vec<u8> {
        let mut b = vec![0u8; 964];
        for (i, n) in [0x34753423u32, 0, 956, 55, 42, 7, 0x8009, 99].into_iter().enumerate() {
            b[i * 4..i * 4 + 4].copy_from_slice(&n.to_le_bytes());
        }
        for (i, c) in "UniKey".encode_utf16().enumerate() {
            b[32 + i * 2..32 + i * 2 + 2].copy_from_slice(&c.to_le_bytes());
        }
        b
    }

    fn rect_payload(part: u32, hwnd: u32, uid: u32, guid: u128) -> Vec<u8> {
        let mut b = vec![0u8; 40];
        b[0..4].copy_from_slice(&0x34753423u32.to_le_bytes());
        b[4..8].copy_from_slice(&part.to_le_bytes());
        b[8..12].copy_from_slice(&32u32.to_le_bytes());
        b[16..20].copy_from_slice(&hwnd.to_le_bytes());
        b[20..24].copy_from_slice(&uid.to_le_bytes());
        let g = windows::core::GUID::from_u128(guid);
        b[24..28].copy_from_slice(&g.data1.to_le_bytes());
        b[28..30].copy_from_slice(&g.data2.to_le_bytes());
        b[30..32].copy_from_slice(&g.data3.to_le_bytes());
        b[32..40].copy_from_slice(&g.data4);
        b
    }

    fn solid_bmp(w: u32, h: u32, px: [u8; 4]) -> Bitmap {
        let mut buf = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            buf.extend_from_slice(&px);
        }
        Bitmap { w, h, px: buf }
    }

    fn make_test_hicon(w: u32, h: u32, color_bgra: &[u8], mask_bits: &[u8]) -> HICON {
        // SAFETY: Makes temporary HBITMAPs in RAM to build a test HICON, and destroys both at once.
        unsafe {
            let bmi = BITMAPINFO {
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
            };
            let mut ptr = std::ptr::null_mut();
            let hcolor: HBITMAP = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0)
                .expect("CreateDIBSection thất bại");
            std::ptr::copy_nonoverlapping(color_bgra.as_ptr(), ptr.cast::<u8>(), color_bgra.len());
            let hmask: HBITMAP = CreateBitmap(w as i32, h as i32, 1, 1, Some(mask_bits.as_ptr().cast()));
            assert!(!hmask.is_invalid());
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: hmask,
                hbmColor: hcolor,
            };
            let icon = CreateIconIndirect(&info).expect("CreateIconIndirect thất bại");
            let _ = DeleteObject(hcolor.into());
            let _ = DeleteObject(hmask.into());
            icon
        }
    }

    // ---- The old tests from round 0 ----

    #[test]
    fn add() {
        let b = sample();
        let m = parse_icon(&b).unwrap();
        assert_eq!((m.uid, m.callback, m.tip.as_deref()), (42, Some(0x8009), Some("UniKey")));
    }

    #[test]
    fn lengths() {
        let mut short = sample();
        short[8..12].copy_from_slice(&16u32.to_le_bytes());
        short[20] = 0;
        assert!(parse_icon(&short).is_none());
        let mut b = sample();
        for n in 0..b.len() {
            assert!(parse_icon(&b[..n]).is_none());
        }
        b[32..288].fill(65);
        assert_eq!(parse_icon(&b).unwrap().tip.unwrap().chars().count(), 128);
        b[0] ^= 1;
        assert!(parse_icon(&b).is_none());
    }

    #[test]
    fn fields() {
        let mut b = sample();
        b[20] = 40;
        b[288] = 1;
        b[292] = 1;
        b[944..948].copy_from_slice(&0x11223344u32.to_le_bytes());
        b[4] = 4;
        b[808] = 4;
        let m = parse_icon(&b).unwrap();
        assert!(m.key == IconKey::Guid(0x11223344000000000000000000000000));
        assert_eq!(m.hidden, Some(true));
        assert_eq!(m.version, Some(4));
        assert_eq!(m.tip, None);
        b[8..12].fill(255);
        assert!(parse_icon(&b).is_none());
    }

    #[test]
    fn guid_modify_preserves_callback_target() {
        let mut s = Store::default();
        let icon = || IconMsg { key: IconKey::Guid(7), ..parse_icon(&sample()).unwrap() };
        let exe = |_: isize| meta("app.exe");
        s.apply(icon(), None, exe);
        s.apply(IconMsg { op: Op::Modify, hwnd: 0, uid: 0, callback: None, ..icon() }, None, exe);
        assert!(!s.drop_dead(|h| h == 55, |_| true));
        assert_eq!(s.get_live(1), Some((55, 42, Some(0x8009))));
        s.apply(IconMsg { op: Op::Modify, hwnd: 66, uid: 0, ..icon() }, None, exe);
        assert_eq!(s.get_live(1), Some((66, 42, Some(0x8009))));
    }

    #[test]
    fn guid_icon_with_zero_id_keeps_zero_after_window_replacement() {
        let mut store = Store::default();
        let icon = IconMsg { key: IconKey::Guid(7), uid: 0, ..parse_icon(&sample()).unwrap() };
        store.apply(icon.clone(), None, |_| meta("app.exe"));
        store.apply(IconMsg { op: Op::Modify, hwnd: 66, callback: None, ..icon }, None, |_| meta("app.exe"));
        assert_eq!(store.get_live(1), Some((66, 0, Some(0x8009))));
    }

    #[test]
    fn perf_targets() {
        let mut store = Store::default();
        let mut m = parse_icon(&sample()).unwrap();
        m.op = Op::Add;
        store.apply(m.clone(), None, |_| meta("test.exe"));
        m.op = Op::Modify;
        let mut rebuilds = 0;
        for i in 0..60 {
            m.tip = Some(i.to_string());
            if i == 30 {
                m.callback = Some(9999);
            }
            rebuilds += usize::from(store.targets_change(&m));
            store.apply(m.clone(), None, |_| meta("test.exe"));
        }
        assert_eq!(rebuilds, 1);
        m.hidden = Some(true);
        assert!(store.targets_change(&m));
    }

    #[test]
    fn lifecycle() {
        let mut s = Store::default();
        let msg = |op| IconMsg { op, ..parse_icon(&sample()).unwrap() };
        let exe = |_: isize| meta("unikeynt.exe");
        assert!(!s.apply(IconMsg { callback: None, ..msg(Op::Modify) }, None, exe));
        assert!(s.apply(msg(Op::Add), None, exe));
        s.apply(msg(Op::Add), None, exe);
        assert_eq!(s.len(), 1);
        assert!(s.apply(msg(Op::Delete), None, exe));
        assert_eq!(s.len(), 0);
        s.apply(IconMsg { hidden: Some(true), ..msg(Op::Add) }, None, exe);
        assert_eq!(s.len(), 0);
        assert!(s.apply(IconMsg { hidden: Some(false), ..msg(Op::Modify) }, None, exe));
        assert!(s.drop_dead(|h| h != 55, |_| true));
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn right_click_reaches_private_desktop_icon_owner() {
        use windows::Win32::System::StationsAndDesktops::{CloseDesktop, CreateDesktopW, HDESK, SetThreadDesktop};
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, WS_POPUP};
        use windows::core::w;
        use super::store::ClickTarget;

        // SAFETY: Only the fresh thread uses this desktop. It exits before the handle is closed.
        let desk = unsafe { CreateDesktopW(w!("PiluneTrayCallbackTest"), None, None, Default::default(), 0x1ff, None).unwrap() };
        let raw = desk.0 as usize;
        // SAFETY: The hidden owner and its queue belong to this thread. No shell registration.
        let result = std::thread::spawn(move || unsafe {
            SetThreadDesktop(HDESK(raw as _)).unwrap();
            let owner = CreateWindowExW(Default::default(), w!("STATIC"), None, WS_POPUP, 0, 0, 1, 1, None, None, None, None).unwrap();
            for v in [0u32, 3, 4] {
                let mut store = Store::default();
                let mut data = sample();
                data[12..16].copy_from_slice(&(owner.0 as u32).to_le_bytes());
                if v == 4 {
                    data[20] |= 0x20; // NIF_GUID
                    data[944] = 1;
                }
                store.apply(parse_icon(&data).unwrap(), None, |_| meta("owner.exe"));
                if v != 0 {
                    data[4] = 4; // NIM_SETVERSION
                    data[808..812].copy_from_slice(&v.to_le_bytes());
                    let change = parse_icon(&data).unwrap();
                    assert!(store.targets_change(&change));
                    store.apply(change, None, |_| meta("owner.exe"));
                }
                let Some(ClickTarget::Live { hwnd, callback, version, uid, .. }) = store.click_targets().into_values().next() else { panic!() };
                let at = Rect { x: -12, y: -7, w: 20, h: 20 };
                assert!(super::click::send_live_click(hwnd, callback, version, uid, TrayClick::Right, at));
                let mut msg = MSG::default();
                let mut got = Vec::new();
                while PeekMessageW(&mut msg, Some(owner), 0x8009, 0x8009, PM_REMOVE).as_bool() {
                    got.push((msg.wParam.0, msg.lParam.0));
                }
                let mut events = vec![WM_RBUTTONDOWN, WM_RBUTTONUP];
                if v >= 3 { events.push(WM_CONTEXTMENU); }
                let expected: Vec<_> = events.into_iter().map(|e| {
                    if v == 4 { (0x3fffe, ((42 << 16) | e) as isize) } else { (42, e as isize) }
                }).collect();
                assert_eq!(got, expected);
            }
            DestroyWindow(owner).unwrap();
        }).join();
        // SAFETY: The worker has exited.
        unsafe { CloseDesktop(desk).unwrap() };
        result.unwrap();
    }

    #[test]
    fn clicks() {
        use TrayClick::*;
        let check = |v, c, events: &[u32]| {
            assert_eq!(
                click_messages(v, c, 42, -2, 3),
                events
                    .iter()
                    .map(|&e| if v == 4 { (0x3fffe, (42 << 16) | e as isize) } else { (42, e as isize) })
                    .collect::<Vec<_>>()
            );
        };
        check(0, Left, &[WM_LBUTTONDOWN, WM_LBUTTONUP]);
        check(0, Right, &[WM_RBUTTONDOWN, WM_RBUTTONUP]);
        check(3, Right, &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]);
        check(4, Right, &[WM_RBUTTONDOWN, WM_RBUTTONUP, WM_CONTEXTMENU]);
        check(4, Left, &[WM_LBUTTONDOWN, WM_LBUTTONUP, NIN_SELECT]);
        check(4, Middle, &[WM_MBUTTONDOWN, WM_MBUTTONUP]);
        check(4, Double, &[WM_LBUTTONDOWN, WM_LBUTTONUP, WM_LBUTTONDBLCLK, WM_LBUTTONUP]);
        check(4, KeySelect, &[NIN_SELECT | NINF_KEY]);
        check(4, KeyMenu, &[WM_CONTEXTMENU]);
        check(4, HoverIn, &[NIN_POPUPOPEN]);
        check(4, HoverOut, &[NIN_POPUPCLOSE]);
    }

    // ---- The new tests of round 1 ----

    #[test]
    fn key_persists_when_hwnd_changes() {
        let mut s = Store::default();
        let exe = |_: isize| meta("UniKeyNT.exe");
        let m1 = IconMsg {
            key: IconKey::Window { hwnd: 100, uid: 1 },
            hwnd: 100,
            uid: 1,
            ..parse_icon(&sample()).unwrap()
        };
        assert!(s.apply(m1, None, exe));
        let key1 = s.snapshot()[0].key.clone();
        assert_eq!(key1, "unikeynt.exe:1");

        // The old window closes and a new one opens with the same exe and uid -> the key has to stay the same.
        s.apply(
            IconMsg {
                op: Op::Delete,
                key: IconKey::Window { hwnd: 100, uid: 1 },
                hwnd: 100,
                uid: 1,
                ..parse_icon(&sample()).unwrap()
            },
            None,
            exe,
        );
        s.apply(
            IconMsg {
                op: Op::Add,
                key: IconKey::Window { hwnd: 200, uid: 1 },
                hwnd: 200,
                uid: 1,
                ..parse_icon(&sample()).unwrap()
            },
            None,
            exe,
        );
        assert_eq!(s.snapshot()[0].key, key1);
    }

    #[test]
    fn same_exe_different_uid_have_distinct_keys() {
        let mut s = Store::default();
        let exe = |_: isize| meta("Monitor.exe");
        for uid in [1u32, 2] {
            let m = IconMsg {
                key: IconKey::Window { hwnd: 55, uid },
                hwnd: 55,
                uid,
                ..parse_icon(&sample()).unwrap()
            };
            assert!(s.apply(m, None, exe));
        }
        let snap = s.snapshot();
        assert_eq!(snap.len(), 2);
        assert_ne!(snap[0].key, snap[1].key);
        assert_eq!(snap[0].key, "monitor.exe:1");
        assert_eq!(snap[1].key, "monitor.exe:2");
    }

    #[test]
    fn windows_system_icons_are_ignored() {
        let mut s = Store::default();
        let exe = |_: isize| meta("explorer.exe");
        for g in [GUID_VOLUME, GUID_NETWORK, GUID_POWER] {
            let m = IconMsg { key: IconKey::Guid(g), ..parse_icon(&sample()).unwrap() };
            assert!(!s.apply(m, None, exe));
        }
        assert!(s.is_empty());

        // Safely Remove Hardware of Windows (another GUID) has to stay too.
        let hotplug = 0x7820ae78_23e3_4229_82c1_e41cb67d5b9c;
        let m = IconMsg { key: IconKey::Guid(hotplug), ..parse_icon(&sample()).unwrap() };
        assert!(s.apply(m, None, exe));
        assert_eq!(s.len(), 1);
        assert_eq!(s.snapshot()[0].key, format_guid(hotplug));
    }

    #[test]
    fn rect_query_returns_placed_or_arrow() {
        let mut s = Store::default();
        let exe = |_: isize| meta("app.exe");
        let visible_key = IconKey::Window { hwnd: 55, uid: 1 };
        let hidden_key = IconKey::Guid(0x11223344_5566_7788_99aa_bbccddeeff00);
        s.apply(IconMsg { key: visible_key.clone(), hwnd: 55, uid: 1, ..parse_icon(&sample()).unwrap() }, None, exe);
        s.apply(IconMsg { key: hidden_key.clone(), hwnd: 56, uid: 2, ..parse_icon(&sample()).unwrap() }, None, exe);

        let snap = s.snapshot();
        let vis_id = snap[0].id;
        let vis_rect = Rect { x: 1800, y: 10, w: 28, h: 34 };
        let arrow_rect = Rect { x: 1760, y: 10, w: 28, h: 34 };
        let mut placed = HashMap::new();
        placed.insert(vis_id, vis_rect);
        placed.insert(ARROW, arrow_rect);

        let q1 = parse_rect_query(&rect_payload(2, 55, 1, 0)).unwrap();
        assert_eq!(q1.part, RectPart::Size);
        assert_eq!(q1.key, visible_key);
        assert_eq!(s.resolve_rect(&q1.key, &placed), Some(vis_rect));

        let q2 = parse_rect_query(&rect_payload(1, 0, 0, 0x11223344_5566_7788_99aa_bbccddeeff00)).unwrap();
        assert_eq!(q2.part, RectPart::Pos);
        assert_eq!(q2.key, hidden_key);
        // An icon in the hidden part (not in `placed`) -> the slot of the arrow is returned.
        assert_eq!(s.resolve_rect(&q2.key, &placed), Some(arrow_rect));

        // An unknown icon -> None is returned.
        assert_eq!(s.resolve_rect(&IconKey::Window { hwnd: 999, uid: 9 }, &placed), None);

        // Check packing negative coordinates (a second display to the left of the main one).
        let neg = Rect { x: -120, y: 10, w: 28, h: 34 };
        let pos_packed = pack_rect_part(neg, RectPart::Pos);
        let size_packed = pack_rect_part(neg, RectPart::Size);
        assert_eq!(pos_packed as i16 as i32, -120);
        assert_eq!((pos_packed >> 16) as i16 as i32, 10);
        assert_eq!(size_packed as i16 as i32, 28);
        assert_eq!((size_packed >> 16) as i16 as i32, 34);
    }

    #[test]
    fn same_bitmap_reuses_pic() {
        let mut s = Store::default();
        let exe = |_: isize| meta("clock.exe");
        let bmp1 = solid_bmp(20, 20, [10, 20, 30, 255]);
        assert!(s.apply(parse_icon(&sample()).unwrap(), Some(bmp1), exe));
        let pic1 = s.snapshot()[0].icon.clone().unwrap();

        // The app sends the same picture again -> the Pic stays (the same Arc), and no change is reported.
        let bmp_same = solid_bmp(20, 20, [10, 20, 30, 255]);
        let changed = s.apply(IconMsg { op: Op::Modify, ..parse_icon(&sample()).unwrap() }, Some(bmp_same), exe);
        assert!(!changed);
        let pic2 = s.snapshot()[0].icon.clone().unwrap();
        assert_eq!(pic1, pic2);

        // The app really changes its picture -> a new Pic is made, and the change is reported.
        let bmp_diff = solid_bmp(20, 20, [40, 50, 60, 255]);
        let changed = s.apply(IconMsg { op: Op::Modify, ..parse_icon(&sample()).unwrap() }, Some(bmp_diff), exe);
        assert!(changed);
        let pic3 = s.snapshot()[0].icon.clone().unwrap();
        assert_ne!(pic1, pic3);
    }

    #[test]
    fn ime_repeats_skip_scaling_but_switches_and_dpi_refresh_immediately() {
        let make = |c| make_test_hicon(32, 32, &solid_bmp(32, 32, c).px, &[0; 128]);
        let v = make([0, 0, 255, 255]);
        let e = make([255, 0, 0, 255]);
        let mut store = Store::default();
        let mut msg = parse_icon(&sample()).unwrap();
        let mut updates = Vec::new();
        for (icon, size) in [(v, 20), (v, 20), (e, 20), (v, 20), (v, 24)] {
            let mut hash = store.fingerprint(&msg.key);
            let bmp = super::host::read_icon(icon, size, &mut hash);
            let converted = bmp.is_some();
            let changed = store.apply_icon(msg.clone(), bmp, hash, |_| meta("UniKey.exe"));
            updates.push((converted, changed));
            msg.op = Op::Modify;
        }
        // SAFETY: Only destroys the two icons that the test made.
        unsafe { DestroyIcon(v).unwrap(); DestroyIcon(e).unwrap(); }
        assert_eq!(updates, [(true, true), (false, false), (true, true), (true, true), (true, true)]);
        msg.icon = Some(0);
        assert!(store.apply(msg.clone(), None, |_| unreachable!()));
        assert_eq!(store.fingerprint(&msg.key), None);
    }

    #[test]
    fn hicon_legacy_mask_and_small_icon_centering() {
        // An old 16×16 icon (the alpha channel is 0 everywhere), with the upper half opaque (mask=0) and the lower half
        // transparent (mask=1).
        let mut color = vec![0u8; 16 * 16 * 4];
        for y in 0..8 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                color[i..i + 4].copy_from_slice(&[200, 100, 50, 0]);
            }
        }
        // 1bpp mask: 16 px = 2 bytes per row. Rows 0..8 = 0x00 (opaque), rows 8..16 = 0xFF (transparent).
        let mut mask = vec![0u8; 16 * 2];
        for b in &mut mask[16..32] {
            *b = 0xFF;
        }
        let hicon = make_test_hicon(16, 16, &color, &mask);
        let bmp = hicon_to_bitmap(hicon, 20).expect("đổi HICON kiểu cũ phải thành công");
        // SAFETY: Destroys the test HICON that this function made.
        unsafe {
            let _ = DestroyIcon(hicon);
        }
        assert_eq!((bmp.w, bmp.h), (20, 20));
        // The outer 2 px, from centering 16×16 in 20×20, have to be transparent (it is not enlarged).
        assert_eq!(&bmp.px[0..4], &[0, 0, 0, 0]);
        // Pixel (2, 2) is the upper left corner of the 16×16 picture -> it has to be opaque with alpha = 255.
        let p_opaque = ((2 * 20 + 2) * 4) as usize;
        assert_eq!(&bmp.px[p_opaque..p_opaque + 4], &[200, 100, 50, 255]);
        // Pixel (2, 10) is in the lower half (mask = 1) -> it has to be transparent.
        let p_trans = ((10 * 20 + 2) * 4) as usize;
        assert_eq!(&bmp.px[p_trans..p_trans + 4], &[0, 0, 0, 0]);

        // A half-transparent 32×32 ARGB icon (alpha = 128) that shrinks to 20×20 has to have premultiplied alpha.
        let mut argb = vec![0u8; 32 * 32 * 4];
        for chunk in argb.as_chunks_mut::<4>().0 {
            *chunk = [200, 100, 50, 128];
        }
        let mask32 = vec![0u8; 32 * 4];
        let hicon32 = make_test_hicon(32, 32, &argb, &mask32);
        let bmp32 = hicon_to_bitmap(hicon32, 20).expect("đổi HICON 32×32 phải thành công");
        // SAFETY: Destroys the test HICON.
        unsafe {
            let _ = DestroyIcon(hicon32);
        }
        assert_eq!((bmp32.w, bmp32.h), (20, 20));
        let mid = ((10 * 20 + 10) * 4) as usize;
        let [b, g, r, a] = [bmp32.px[mid], bmp32.px[mid + 1], bmp32.px[mid + 2], bmp32.px[mid + 3]];
        assert_eq!(a, 128);
        assert!((99..=101).contains(&b));
        assert!((49..=51).contains(&g));
        assert!((24..=26).contains(&r));

        // fit_to_slot keeps the size of a 12×12 picture in a slot of 20×20.
        let small = solid_bmp(12, 12, [10, 20, 30, 255]);
        let fitted = fit_to_slot(&small, 20);
        assert_eq!((fitted.w, fitted.h), (20, 20));
        assert_eq!(&fitted.px[0..4], &[0, 0, 0, 0]);
        let c = ((4 * 20 + 4) * 4) as usize;
        assert_eq!(&fitted.px[c..c + 4], &[10, 20, 30, 255]);
    }

    #[test]
    fn update_for_an_icon_missed_at_startup_is_not_lost() {
        let mut s = Store::default();
        let exe = |_: isize| meta("AdminApp.exe");
        s.apply_fallback(vec![FallbackEntry {
            key: "adminapp.exe:1".into(),
            exe: "adminapp.exe".into(),
            app: "AdminApp".into(),
            path: r"C:\Apps\adminapp.exe".into(),
            pid: 4242,
            start: Some(50),
            can_kill: true,
            tip: "RAM 60%".into(),
            pic: None,
            trusted: false,
        }]);
        let modify = |callback| IconMsg {
            op: Op::Modify,
            key: IconKey::Window { hwnd: 77, uid: 1 },
            hwnd: 77,
            uid: 1,
            callback,
            tip: Some("RAM 62%".into()),
            ..parse_icon(&sample()).unwrap()
        };
        assert!(s.snapshot().is_empty(), "registry history alone is not an icon");
        let hidden = |value| IconMsg { hidden: Some(value), icon: None, ..modify(None) };
        s.apply(hidden(true), None, exe);
        s.apply(modify(None), Some(solid_bmp(20, 20, [0, 0, 7, 255])), exe);
        assert!(s.snapshot().is_empty());
        assert!(s.apply(hidden(false), None, exe));
        assert_eq!(s.snapshot().len(), 1);
        // Only a new picture and name: the saved copy changes with them, and it is still one icon.
        assert!(s.apply(modify(None), Some(solid_bmp(20, 20, [9, 8, 7, 255])), exe));
        let snap = s.snapshot();
        assert_eq!((snap.len(), snap[0].tip.as_str(), snap[0].icon.is_some()), (1, "RAM 62%", true));
        assert!(matches!(s.click_targets()[&snap[0].id], super::store::ClickTarget::Fallback { .. }));
        // With the way to report clicks too: it becomes a real icon with the same id.
        assert!(s.apply(modify(Some(1025)), Some(solid_bmp(20, 20, [9, 8, 7, 255])), exe));
        assert_eq!(s.snapshot()[0].id, snap[0].id);
        assert!(matches!(s.click_targets()[&snap[0].id], super::store::ClickTarget::Live { .. }));
    }

    #[test]
    fn trusted_saved_icon_shows_until_the_app_hides_it() {
        let mut s = Store::default();
        s.apply_fallback(vec![FallbackEntry {
            key: "adminapp.exe:1".into(),
            exe: "adminapp.exe".into(),
            app: "AdminApp".into(),
            path: r"C:\Apps\adminapp.exe".into(),
            pid: 4242,
            start: Some(50),
            can_kill: true,
            tip: "AdminApp".into(),
            pic: None,
            trusted: true,
        }]);
        assert_eq!(s.snapshot().len(), 1);
        let hide = IconMsg {
            op: Op::Modify, callback: None, hidden: Some(true), icon: None, tip: None,
            key: IconKey::Window { hwnd: 77, uid: 1 }, ..parse_icon(&sample()).unwrap()
        };
        assert!(s.apply(hide, None, |_| meta("AdminApp.exe")));
        assert!(s.snapshot().is_empty());
    }

    #[test]
    fn fallback_replaced_by_live_icon_and_dropped_when_process_exits() {
        let mut s = Store::default();
        let pic = Pic(Arc::new(solid_bmp(20, 20, [1, 2, 3, 255])));
        assert!(s.apply_fallback(vec![
            FallbackEntry {
                key: "adminapp.exe:1".into(),
                exe: "adminapp.exe".into(),
                app: "Admin App".into(),
                path: r"C:\Apps\adminapp.exe".into(),
                pid: 4242,
                start: Some(50),
                can_kill: true,
                tip: "Admin App".into(),
                pic: Some(pic.clone()),
                trusted: false,
            },
            FallbackEntry {
                key: "other.exe:1".into(),
                exe: "other.exe".into(),
                app: "Other".into(),
                path: r"C:\Apps\other.exe".into(),
                pid: 9999,
                start: Some(60),
                can_kill: true,
                tip: "Other".into(),
                pic: None,
                trusted: false,
            },
        ]));
        assert!(s.is_empty());
        for name in ["AdminApp.exe", "Other.exe"] {
            let update = IconMsg {
                op: Op::Modify, callback: None, hidden: Some(false), icon: None, tip: None,
                key: IconKey::Window { hwnd: 77, uid: 1 }, ..parse_icon(&sample()).unwrap()
            };
            assert!(s.apply(update, None, |_| meta(name)));
        }
        assert_eq!(s.len(), 2);
        assert_eq!(s.snapshot()[0].tip, "Admin App");

        // When the app sends its real icon, it takes the place of the saved copy, without a duplicate.
        let exe = |_: isize| meta("AdminApp.exe");
        let live = IconMsg {
            op: Op::Add,
            key: IconKey::Window { hwnd: 77, uid: 1 },
            hwnd: 77,
            uid: 1,
            tip: Some("Admin Live".into()),
            ..parse_icon(&sample()).unwrap()
        };
        assert!(s.apply(live, Some(solid_bmp(20, 20, [9, 8, 7, 255])), exe));
        assert_eq!(s.len(), 2);
        let snap = s.snapshot();
        assert_eq!(snap.iter().filter(|i| i.key == "adminapp.exe:1").count(), 1);
        assert_eq!(snap.iter().find(|i| i.key == "adminapp.exe:1").unwrap().tip, "Admin Live");

        // When the process of the fallback ends, that icon disappears.
        assert!(s.drop_dead(|_| true, |pid| pid != 9999));
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn a_protected_process_counts_as_alive_without_a_snapshot() {
        // Windows does not let ordinary apps open its process 4, and an odd number is never a process id.
        let start = std::time::Instant::now();
        for _ in 0..20 {
            assert!(super::host::process_alive(4) && super::host::process_alive(std::process::id()));
            assert!(!super::host::process_alive(0) && !super::host::process_alive(0x7fff_fffd));
        }
        assert!(start.elapsed() < std::time::Duration::from_millis(100));
    }

    #[test]
    fn default_pins_includes_promoted_and_vietnamese_imes_only() {
        let entries = vec![
            RegIconEntry {
                exe_path: r"C:\Windows\explorer.exe".into(),
                exe_name: "explorer.exe".into(),
                guid: Some(GUID_NETWORK),
                uid: None,
                tip: String::new(),
                png: None,
                promoted: true,
                last_write: 10,
            },
            RegIconEntry {
                exe_path: r"C:\Apps\Discord.exe".into(),
                exe_name: "discord.exe".into(),
                guid: None,
                uid: Some(5),
                tip: "Discord".into(),
                png: None,
                promoted: true,
                last_write: 20,
            },
            RegIconEntry {
                exe_path: r"C:\Tools\UniKeyNT.exe".into(),
                exe_name: "unikeynt.exe".into(),
                guid: None,
                uid: Some(1),
                tip: "UniKey".into(),
                png: None,
                promoted: false,
                last_write: 30,
            },
            RegIconEntry {
                exe_path: r"C:\Tools\EVKey64.exe".into(),
                exe_name: "evkey64.exe".into(),
                guid: None,
                uid: Some(2),
                tip: "EVKey".into(),
                png: None,
                promoted: false,
                last_write: 40,
            },
            RegIconEntry {
                exe_path: r"C:\Tools\OpenKey64.exe".into(),
                exe_name: "openkey64.exe".into(),
                guid: Some(0x11223344_5566_7788_99aa_bbccddeeff00),
                uid: None,
                tip: "OpenKey".into(),
                png: None,
                promoted: false,
                last_write: 50,
            },
            RegIconEntry {
                exe_path: r"C:\Apps\Hidden.exe".into(),
                exe_name: "hidden.exe".into(),
                guid: None,
                uid: Some(3),
                tip: "Hidden".into(),
                png: None,
                promoted: false,
                last_write: 60,
            },
        ];
        let pins = collect_default_pins(&entries);
        assert_eq!(
            pins,
            vec![
                "discord.exe:5",
                "unikeynt.exe:1",
                "evkey64.exe:2",
                "11223344-5566-7788-99aa-bbccddeeff00",
            ]
        );
        assert_eq!(parse_guid("{11223344-5566-7788-99AA-BBCCDDEEFF00}"), Some(0x11223344_5566_7788_99aa_bbccddeeff00));
    }

    #[test]
    fn monochrome_hicon_and_png_snapshot_decode() {
        // A one-colour 16×16 icon (hbmColor = null, hbmMask 32 high: the upper half AND, the lower half XOR).
        let mut mask = [0u8; 32 * 2];
        // Rows 0..8: AND = 0 (opaque), XOR = 0xFF (white) -> opaque white.
        // Rows 8..16: AND = 0xFF (transparent), XOR = 0 -> transparent.
        for b in &mut mask[16..32] {
            *b = 0xFF;
        }
        for b in &mut mask[32..48] {
            *b = 0xFF;
        }
        // SAFETY: Makes a temporary one-colour HICON to check how the alpha is built, and destroys both the mask and
        // the icon at once.
        let mono = unsafe {
            let hmask = CreateBitmap(16, 32, 1, 1, Some(mask.as_ptr().cast()));
            assert!(!hmask.is_invalid());
            let info = ICONINFO {
                fIcon: true.into(),
                xHotspot: 0,
                yHotspot: 0,
                hbmMask: hmask,
                hbmColor: HBITMAP::default(),
            };
            let icon = CreateIconIndirect(&info).expect("CreateIconIndirect đơn sắc thất bại");
            let _ = DeleteObject(hmask.into());
            icon
        };
        let bmp = hicon_to_bitmap(mono, 20).expect("đổi HICON đơn sắc phải thành công");
        // SAFETY: Destroys the test HICON.
        unsafe {
            let _ = DestroyIcon(mono);
        }
        assert_eq!((bmp.w, bmp.h), (20, 20));
        let top = ((2 * 20 + 2) * 4) as usize;
        assert_eq!(&bmp.px[top..top + 4], &[255, 255, 255, 255]);
        let bot = ((10 * 20 + 2) * 4) as usize;
        assert_eq!(&bmp.px[bot..bot + 4], &[0, 0, 0, 0]);

        // An opaque red PNG of 1×1 (RGBA 255, 0, 0, 255) decoded through WIC and centered in a slot of 20×20.
        const PNG_1X1_RED: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0, 0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99,
            0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let _com = crate::icons::ComGuard::init();
        let decoded = decode_png_to_bitmap(PNG_1X1_RED, 20).expect("WIC phải giải mã được PNG 1×1");
        assert_eq!((decoded.w, decoded.h), (20, 20));
        assert_eq!(&decoded.px[0..4], &[0, 0, 0, 0]);
        let center = ((9 * 20 + 9) * 4) as usize;
        assert_eq!(&decoded.px[center..center + 4], &[0, 0, 255, 255]);
    }

    #[test]
    fn tray_kill_rules_block_windows_dir_self_and_mismatched_pid_or_start() {
        let win = r"C:\Windows";
        assert!(is_in_windows_dir(r"C:\Windows\System32\SecurityHealthSystray.exe", win));
        assert!(is_in_windows_dir(r"c:\windows\explorer.exe", win));
        assert!(is_in_windows_dir(r"\\?\C:\Windows\SysWOW64\foo.exe", win));
        assert!(!is_in_windows_dir(r"C:\WindowsExtra\app.exe", win));
        assert!(!is_in_windows_dir(r"C:\Program Files\Discord\Discord.exe", win));

        assert!(can_kill_process(4242, 100, Some(r"C:\Apps\Discord.exe"), win, Some(500)));
        assert!(!can_kill_process(4242, 100, Some(r"C:\Windows\System32\app.exe"), win, Some(500)));
        assert!(!can_kill_process(100, 100, Some(r"C:\Apps\pilune.exe"), win, Some(500)));
        assert!(!can_kill_process(0, 100, Some(r"C:\Apps\Discord.exe"), win, Some(500)));
        assert!(!can_kill_process(4242, 100, None, win, Some(500)));
        assert!(!can_kill_process(4242, 100, Some(r"C:\Apps\Discord.exe"), win, None));

        // Check the PID, the start time and whether it still runs again, right before the process is ended.
        assert!(should_force_terminate(false, 4242, 4242, Some(500), 500, false));
        assert!(!should_force_terminate(true, 4242, 4242, Some(500), 500, false));
        assert!(!should_force_terminate(false, 9999, 4242, Some(500), 500, false));
        assert!(!should_force_terminate(false, 4242, 4242, Some(501), 500, false));
        assert!(!should_force_terminate(false, 4242, 4242, None, 500, false));
        assert!(!should_force_terminate(false, 4242, 4242, Some(500), 500, true));
    }

    #[test]
    fn resume_recovery_fixes_only_the_detected_failure() {
        let ok = ResumeProbe {
            on_top: true,
            slipped: false,
            saved_target: Some((10, 100)),
            current_target: Some((10, 100)),
            taskband_ok: true,
            has_dead_icons: false,
        };
        assert_eq!(decide_resume_fix(ok), ResumeFix::default());

        // It only fell below the real tray -> bring it up again and ask for the icons that were missed.
        assert_eq!(
            decide_resume_fix(ResumeProbe { on_top: false, ..ok }),
            ResumeFix { bring_front: true, retarget: false, ask_readd: true, drop_dead: false }
        );

        // Explorer restarted during sleep -> connect again, bring it up and ask for the icons again.
        assert_eq!(
            decide_resume_fix(ResumeProbe { current_target: Some((20, 200)), taskband_ok: false, ..ok }),
            ResumeFix { bring_front: true, retarget: true, ask_readd: true, drop_dead: false }
        );

        // There are only icons of dead processes -> only those are cleaned up, without touching the z-order or
        // TaskbarCreated.
        assert_eq!(
            decide_resume_fix(ResumeProbe { has_dead_icons: true, ..ok }),
            ResumeFix { bring_front: false, retarget: false, ask_readd: false, drop_dead: true }
        );

        // Explorer is not up again yet -> only the target becomes empty, and TaskbarCreated is not sent yet.
        assert_eq!(
            decide_resume_fix(ResumeProbe { current_target: None, taskband_ok: false, ..ok }),
            ResumeFix { bring_front: false, retarget: true, ask_readd: false, drop_dead: false }
        );

        // It fell down right at waking up and TIMER_CHECK brought it up in time -> the missed icons are still asked
        // for, and bring_front is no longer needed.
        assert_eq!(
            decide_resume_fix(ResumeProbe { slipped: true, ..ok }),
            ResumeFix { bring_front: false, retarget: false, ask_readd: true, drop_dead: false }
        );
    }
}
