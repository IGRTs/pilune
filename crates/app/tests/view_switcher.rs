//! Alt+Tab: chỗ của từng phần so với mockup, và các trường hợp không có trong mockup.

use pilune::view::{self, Cx};
use pilune_core::app::App;
use pilune_core::data::{AppWindow, MonitorInfo, Rect};
use pilune_core::msg::Action;
use pilune_core::sample;
use pilune_ui::node::{Kind, Node};
use pilune_ui::{Ink, Laid, RectF, layout, paint, sample_pic};

fn app(ink: &Ink) -> App {
    sample::switch(&|name| sample_pic(ink, name))
}

fn view(ink: &Ink, app: &App, w: f32) -> (Node<Action>, Laid) {
    let node = view::switch(&Cx::new(app, 0, ink), w);
    let laid = layout(ink, &node, w, f32::INFINITY);
    (node, laid)
}

/// Mọi nút kèm chỗ của nó, từ ngoài vào trong.
fn walk<'a>(n: &'a Node<Action>, l: &Laid, out: &mut Vec<(&'a Node<Action>, RectF)>) {
    out.push((n, l.rect));
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        for (n, l) in k.iter().zip(&l.kids) {
            walk(n, l, out);
        }
    }
}

fn all<'a>(n: &'a Node<Action>, l: &Laid) -> Vec<(&'a Node<Action>, RectF)> {
    let mut out = vec![];
    walk(n, l, &mut out);
    out
}

fn words(n: &Node<Action>, l: &Laid) -> Vec<(String, RectF)> {
    let text = |(n, r): &(&Node<Action>, RectF)| if let Kind::Text(s, _) = &n.kind { Some((s.clone(), *r)) } else { None };
    all(n, l).iter().filter_map(text).collect()
}

#[track_caller]
fn near(r: RectF, x: f32, y: f32) {
    assert!((r.x - x).abs() <= 1.0 && (r.y - y).abs() <= 1.0, "ở {:.1},{:.1}, mockup {x},{y}", r.x, r.y);
}

#[test]
fn parts_sit_where_the_mockup_puts_them() {
    let ink = Ink::new().unwrap();
    let app = app(&ink);
    let (node, laid) = view(&ink, &app, 1892.0);
    assert!((laid.rect.w - 1358.0).abs() <= 1.0 && (laid.rect.h - 277.75).abs() <= 1.0, "{:?}", laid.rect);
    let live: Vec<_> = all(&node, &laid).into_iter().filter(|(n, _)| matches!(n.kind, Kind::Window(_))).collect();
    assert_eq!(live.len(), 4, "cửa sổ thu nhỏ không có ảnh");
    for (i, (n, r)) in live.iter().enumerate() {
        near(*r, 25.0 + 266.0 * i as f32, 25.0);
        assert_eq!((r.w, r.h), (244.0, 150.0));
        assert_eq!(n.opacity, if i == 1 { 1.0 } else { 0.5 });
    }
    let at = |s: &str| words(&node, &laid).into_iter().find(|w| w.0 == s).unwrap_or_else(|| panic!("thiếu '{s}'")).1;
    near(at("login.tsx, du-an-web"), 63.0, 184.0);
    near(at("T3 Code"), 329.0, 201.5);
    near(at("ytm-rs, thu nhỏ"), 1127.0, 201.5);
    near(at("Tab"), 1099.7, 244.7);
    near(at("Del"), 1271.9, 244.7);
    // Vẽ được, không hoảng khi không có ảnh cửa sổ.
    let bmp = paint(&ink, &node, &laid, 1.0);
    assert!(bmp.w >= 1358);
}

#[test]
fn forty_windows_fit_and_scroll() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let long = "Một tiêu đề rất dài có emoji 🎉 ".repeat(8);
    app.apps[0].windows = (0..40)
        .map(|id| AppWindow { id, title: long.clone(), monitor: 0, minimized: id == 7, active: false, attention: false, used: 0 })
        .collect();
    let s = app.switch.as_mut().unwrap();
    (s.windows, s.picked) = ((0..40).collect(), 39);
    let (node, laid) = view(&ink, &app, 1366.0 - 28.0);
    assert!(laid.rect.w <= 1338.0 && laid.rect.h <= 706.0 - 24.0, "{:?}", laid.rect);
    let scroll = all(&node, &laid).into_iter().find(|(n, _)| n.scroll).expect("phải cuộn được").0;
    assert!(scroll.reveal.is_some());
    for (s, r) in words(&node, &laid) {
        assert!(r.w <= 1338.0, "'{s}' tràn ra ngoài");
    }
}

#[test]
fn few_windows_still_leave_room_for_the_hint() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.switch.as_mut().unwrap().windows = vec![21];
    app.switch.as_mut().unwrap().picked = 0;
    let (node, laid) = view(&ink, &app, 1892.0);
    let texts = words(&node, &laid);
    let find = |s: &str| texts.iter().find(|w| w.0 == s).unwrap().1;
    assert!(find("Gõ để tìm cửa sổ").w > 90.0);
    assert!(find("đóng").x + find("đóng").w <= laid.rect.w - 16.0);
}

#[test]
fn empty_filter_result() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let s = app.switch.as_mut().unwrap();
    (s.windows, s.picked, s.filter) = (vec![], 0, "zzz".into());
    let (node, laid) = view(&ink, &app, 1892.0);
    let texts: Vec<String> = words(&node, &laid).into_iter().map(|w| w.0).collect();
    assert!(texts.contains(&"Không có cửa sổ nào khớp".to_string()) && texts.contains(&"zzz".to_string()), "{texts:?}");
}

#[test]
fn every_window_can_be_clicked_and_has_a_name() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.apps[0].windows[0].title = String::new();
    let (node, laid) = view(&ink, &app, 1892.0);
    let nodes = all(&node, &laid);
    let buttons: Vec<_> = nodes.iter().filter(|(n, _)| !n.on.is_empty()).collect();
    assert_eq!(buttons.len(), 5);
    assert!(buttons.iter().all(|(n, r)| n.label.as_ref().is_some_and(|l| !l.is_empty()) && r.w >= 28.0));
}

#[test]
fn low_screens_scroll_instead_of_overflowing() {
    let ink = Ink::new().unwrap();
    let mut app = sample::switch(&|name| sample_pic(&ink, name));
    let (id, windows) = (app.apps[0].id.clone(), app.apps[0].windows[0].clone());
    let entry = app.apps.iter_mut().find(|a| a.id == id).unwrap();
    entry.windows = (0..12).map(|i| AppWindow { id: 100 + i, ..windows.clone() }).collect();
    let s = app.switch.as_mut().unwrap();
    (s.windows, s.picked) = ((100..112).collect(), 11);
    for (w, h, scale) in [(1366, 706, 1.25), (1366, 706, 1.0), (1920, 1080, 1.5), (3840, 2160, 2.0)] {
        app.monitors = vec![MonitorInfo { rect: Rect { x: 0, y: 0, w, h }, scale, hz: 60 }];
        let frame = pilune::frames::switch(&Cx::new(&app, 0, &ink), w as f32 / scale);
        let bottom = frame.rect.y + frame.rect.h;
        assert!(bottom <= h as f32 / scale - 10.0, "{w}x{h} ở {scale}: tới {bottom}");
    }
}

fn scene(ink: &Ink, count: usize, w: i32, h: i32, scale: f32) -> App {
    let mut app = app(ink);
    app.monitors = vec![MonitorInfo { rect: Rect { x: 0, y: 0, w, h }, scale, hz: 60 }];
    let s = app.switch.as_mut().unwrap();
    let originals = s.windows.clone();
    s.windows.clear();
    for i in 0..count {
        let src = originals[i % originals.len()];
        let entry = app.apps.iter_mut().find(|a| a.windows.iter().any(|w| w.id == src)).unwrap();
        let mut window = entry.windows.iter().find(|w| w.id == src).unwrap().clone();
        window.id = 100 + i as isize;
        if i >= originals.len() {
            window.title = format!("{} · {}", window.title, i + 1);
            window.minimized = false;
        }
        s.windows.push(window.id);
        entry.windows.push(window);
    }
    app
}

#[test]
fn readable_previews() {
    let ink = Ink::new().unwrap();
    for (count, min) in [(2, 360.0), (5, 320.0), (9, 290.0), (16, 240.0), (40, 195.0)] {
        let app = scene(&ink, count, 1920, 1080, 1.0);
        let (node, laid) = view(&ink, &app, 1892.0);
        for (n, r) in all(&node, &laid) {
            if matches!(n.kind, Kind::Window(_)) {
                assert!(r.w >= min, "{count}: {r:?}");
                assert_eq!(n.opacity, 1.0);
            }
        }
    }
}

#[test]
#[ignore = "Export sample panels to PILUNE_SWITCH_IMAGES"]
fn render_switcher() {
    fn pictures(ink: &Ink, node: &mut Node<Action>) {
        match &mut node.kind {
            Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) => {
                for child in k {
                    pictures(ink, child);
                }
            }
            Kind::Window(id) => {
                let names = ["cole", "gogh", "agapanthus", "bierstadt", "pourville", "pissarro"];
                let name = names[*id as usize % names.len()];
                node.kind = Kind::Pic(sample_pic(ink, &format!("{name}-small")));
            }
            _ => {}
        }
    }
    let dir = std::path::PathBuf::from(std::env::var_os("PILUNE_SWITCH_IMAGES").unwrap());
    std::fs::create_dir_all(&dir).unwrap();
    let ink = Ink::new().unwrap();
    for (w, h) in [(1920, 1080), (1366, 768)] {
        for count in [2, 5, 9, 16, 40] {
            let app = scene(&ink, count, w, h, 1.0);
            let margin = pilune_ui::Shadow::Large.margin();
            let (mut node, laid) = view(&ink, &app, w as f32 - margin[0] - margin[2]);
            pictures(&ink, &mut node);
            let file = dir.join(format!("{w}x{h}-{count}.png"));
            pilune_ui::save_png(&paint(&ink, &node, &laid, 1.0), &file).unwrap();
        }
    }
}
