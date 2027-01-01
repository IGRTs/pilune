//! The tiles in the main panel as the user wants them, and the page Pill to arrange them.
//!
//! When the environment variable `PILUNE_OUT` is a folder, the PNG pictures are written there to be looked at.

use std::collections::{HashMap, HashSet};

use pilune::view::{self, Cx};
use pilune_core::app::App;
use pilune_core::config::{Edge, Shape};
use pilune_core::data::{MonitorInfo, Rect, ShelfItem};
use pilune_core::msg::{Action, Card, Msg, Page, Place, Sorted};
use pilune_core::sample;
use pilune_core::settings::{Do, Tab, code};
use pilune_core::widget::online::{Forecast, HourWeather, WeatherReport};
use pilune_core::widget::{ALL, intern};
use pilune_ui::hit;
use pilune_ui::layer::LayerOp;
use pilune_ui::node::{Gesture, Key, Kind, Node};
use pilune_ui::{Ink, Laid, RectF, changes, covered, layout, paint, sample_pic, save_png};

fn walk(n: &Node<Action>, l: &Laid, f: &mut impl FnMut(&Node<Action>, RectF)) {
    f(n, l.rect);
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        k.iter().zip(&l.kids).for_each(|(c, l)| walk(c, l, f));
    }
}

fn draw(name: &str, ink: &Ink, n: &Node<Action>) -> Laid {
    let laid = layout(ink, n, 1200.0, 2000.0);
    if let Ok(dir) = std::env::var("PILUNE_OUT") {
        let out = std::path::Path::new(&dir);
        std::fs::create_dir_all(out).unwrap();
        save_png(&paint(ink, n, &laid, 1.0), &out.join(format!("{name}.png"))).unwrap();
    }
    laid
}

/// The tiles that can be dragged (without the entries that are only a source in the store), in their order on the
/// screen.
fn tiles(n: &Node<Action>, laid: &Laid) -> Vec<(u64, RectF)> {
    let mut out = vec![];
    walk(n, laid, &mut |n, r| {
        out.extend(n.sort.as_ref().filter(|s| s.make.is_some() && !s.source).map(|s| (s.id, r)));
    });
    out
}

/// The entries that are only a source to drag from the store on the right.
fn sources(n: &Node<Action>, laid: &Laid) -> Vec<(u64, RectF)> {
    let mut out = vec![];
    walk(n, laid, &mut |n, r| {
        out.extend(n.sort.as_ref().filter(|s| s.make.is_some() && s.source).map(|s| (s.id, r)));
    });
    out
}

fn check_settings_invariants(name: &str, n: &Node<Action>, laid: &Laid) {
    let mut keys = HashSet::new();
    walk(n, laid, &mut |node, r| {
        assert!(
            r.x + r.w <= laid.rect.w + 0.5,
            "{name}: nút {:?} tràn ngang ({r:?} > {})",
            node.label,
            laid.rect.w
        );
        if node.on.iter().any(|(g, _)| *g == Gesture::Click) {
            assert!(r.w >= 28.0 && r.h >= 28.0, "{name}: vùng bấm {:?} nhỏ {r:?}", node.label);
        }
        if let Kind::Text(s, _) = &node.kind {
            assert!(!s.contains('—'), "{name}: không dùng gạch ngang dài: {s}");
        }
        if let Some(k) = node.key {
            assert!(keys.insert(k), "{name}: trùng khoá {k:?} ở {:?}", node.label);
        }
    });
    let bad = covered(n, laid);
    assert!(bad.is_empty(), "{name}: có nút bị che bởi lớp: {bad:?}");
}

fn labels(n: &Node<Action>, laid: &Laid) -> Vec<String> {
    let mut out = vec![];
    walk(n, laid, &mut |n, r| {
        if n.on.iter().any(|(g, _)| *g == Gesture::Click) {
            assert!(r.w >= 28.0 && r.h >= 28.0, "vùng bấm {:?} nhỏ {r:?}", n.label);
        }
        out.extend(n.label.clone());
    });
    out
}

fn app(ink: &Ink) -> App {
    let mut app = sample::coding(&|name| sample_pic(ink, name));
    app.config.bar.right = vec!["apps".into(), "github".into()];
    app
}

fn home(name: &str, ink: &Ink, app: &App) -> (Vec<(u64, RectF)>, Vec<String>, f32) {
    let n = view::panel(&Cx::new(app, 0, ink), Page::Home);
    let laid = draw(name, ink, &n);
    (tiles(&n, &laid), labels(&n, &laid), laid.rect.h)
}

fn page(name: &str, ink: &Ink, app: &App) -> (Vec<(u64, RectF)>, Vec<String>) {
    let n = view::settings::settings(&Cx::new(app, 0, ink), app.settings.as_ref().unwrap());
    let laid = draw(name, ink, &n);
    (tiles(&n, &laid), labels(&n, &laid))
}

fn run(app: &mut App, what: Do) {
    app.on(app.now + 10, Msg::Do(0, Action::Settings(what)));
}

#[test]
fn the_panel_shows_exactly_the_tiles_the_user_chose_in_that_order() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    app.config.pill.tiles = ["todos", "agent", "machine", "github", "network", "world_clock", "disks"].map(String::from).into();
    let (shown, names, _) = home("pill-tiles-custom", &ink, &app);
    let ids: Vec<u64> = ["todos", "agent", "machine", "github", "network", "world_clock", "disks"].map(code).into();
    assert_eq!(shown.iter().map(|t| t.0).collect::<Vec<_>>(), ids);
    let wide = |i: usize| shown[i].1.w > 380.0;
    assert_eq!([0, 1, 2, 3, 4, 5, 6].map(wide), [true, true, false, false, false, false, true], "ô lẻ đôi giãn hết hàng");
    assert!(names.contains(&"Máy tính".to_string()) && !names.contains(&"Thông báo".to_string()));

    // A widget without its own page in the pill opens its card.
    let n = view::panel(&Cx::new(&app, 0, &ink), Page::Home);
    let laid = layout(&ink, &n, 500.0, 1000.0);
    let mut opens = vec![];
    walk(&n, &laid, &mut |n, _| opens.extend(n.on.iter().map(|x| x.1.clone())));
    assert!(opens.contains(&Action::Open(Place::Card(Card::Widget(intern("network"))))));
    assert!(opens.contains(&Action::Open(Place::Panel(Page::Todos))));

    // While dragging: the tile is faint in its new place, and when it is dragged all the way out the others close up.
    run(&mut app, Do::TileSort { id: code("network"), step: Sorted::Start });
    run(&mut app, Do::TileSort { id: code("network"), step: Sorted::Near(code("todos"), false) });
    let (shown, _, _) = home("pill-tiles-dragging", &ink, &app);
    assert_eq!(shown[0].0, code("network"));
    run(&mut app, Do::TileSort { id: code("network"), step: Sorted::Away });
    let (shown, _, _) = home("pill-tiles-drag-out", &ink, &app);
    assert_eq!(shown.len(), 6);

    app.config.pill.tiles.clear();
    let (shown, names, _) = home("pill-tiles-empty", &ink, &app);
    assert!(shown.is_empty() && names.contains(&"Thêm ô vào pill".to_string()));
}

#[test]
fn the_pill_page_arranges_tiles_and_the_store_leaves_them_out() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    run(&mut app, Do::Tiles(None));
    let (shown, names) = page("settings-pill", &ink, &app);
    assert_eq!(shown.iter().map(|t| t.0).collect::<Vec<_>>(), app.tiles().iter().map(|id| code(id)).collect::<Vec<_>>());
    for id in app.spare_tiles() {
        let add = format!("Thêm {} vào pill", app.cluster_name(id));
        assert!(names.contains(&add), "{add}");
    }

    run(&mut app, Do::Pick(Some(intern("todos"))));
    let (_, names) = page("settings-pill-picked", &ink, &app);
    assert!(names.contains(&"Hiện trên thanh".to_string()) && names.contains(&"Bỏ khỏi pill".to_string()));
    // Agent is only in the pill, so it is not offered for the bar.
    run(&mut app, Do::Pick(Some(intern("agent"))));
    assert!(!page("settings-pill-agent", &ink, &app).1.contains(&"Hiện trên thanh".to_string()));

    run(&mut app, Do::Widgets);
    run(&mut app, Do::Advanced);
    let store = |app: &App, name: &str| {
        let (_, names) = page(name, &ink, app);
        ALL.iter().filter(|i| names.contains(&format!("Đặt {} lên thanh", i.name))).map(|i| i.id).collect::<Vec<_>>()
    };
    let list = store(&app, "settings-store-widgets");
    assert!(list.contains(&"network"));
    assert!(app.tiles().iter().all(|id| !list.contains(id)), "{list:?}");
    // Removed from the pill, it is back in the store.
    run(&mut app, Do::Tile(intern("todos"), false));
    assert!(store(&app, "settings-store-after-remove").contains(&"todos"));

    // Searching still finds it, and leads to the page Pill.
    run(&mut app, Do::Query("hẹn giờ".into()));
    let (_, names) = page("settings-store-search", &ink, &app);
    assert!(names.contains(&"Hẹn giờ trong pill".to_string()), "{names:?}");
}

/// Scrolling the page Bar and widgets only moves the list of widgets, while the title of the store, the search field
/// and the groups stand still.
#[test]
fn the_store_heading_stays_put_and_bar_placement_lives_in_bar_style() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let scrolled = |app: &App, name: &str| {
        let n = view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
        let laid = draw(name, &ink, &n);
        let (mut all, mut inside) = (vec![], vec![]);
        let text = |n: &Node<Action>, out: &mut Vec<String>| {
            if let Kind::Text(t, _) = &n.kind {
                out.push(t.clone());
            }
            out.extend(n.label.clone());
        };
        walk(&n, &laid, &mut |n, _| text(n, &mut all));
        fn scrolls<'a>(n: &'a Node<Action>, l: &'a Laid, out: &mut Vec<(&'a Node<Action>, &'a Laid)>) {
            if n.scroll {
                out.push((n, l));
            } else if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
                k.iter().zip(&l.kids).for_each(|(c, l)| scrolls(c, l, out));
            }
        }
        let mut found = vec![];
        scrolls(&n, &laid, &mut found);
        let (page, l) = found.into_iter().max_by(|a, b| a.1.rect.x.total_cmp(&b.1.rect.x)).unwrap();
        walk(page, l, &mut |n, _| text(n, &mut inside));
        (all, inside, l.rect)
    };
    run(&mut app, Do::Widgets);
    let (all, inside, area) = scrolled(&app, "settings-store-pin");
    for fixed in ["Kho tiện ích", "Tất cả", "Viết code"] {
        assert!(all.iter().any(|t| t == fixed), "thiếu {fixed}");
    }
    assert!(!inside.iter().any(|t| t == "Kho tiện ích" || t == "Tất cả"));
    assert!(area.h > 300.0, "danh sách còn quá ít chỗ: {area:?}");
    assert!(!all.iter().any(|t| t == "Vị trí thanh"));

    run(&mut app, Do::Query("mạng".into()));
    let (all, inside, _) = scrolled(&app, "settings-store-pin-search");
    assert!(all.iter().any(|t| t == "Kho tiện ích") && !inside.iter().any(|t| t == "Kho tiện ích"));

    let has_other_screens_toggle = |app: &App| {
        let n = view::settings::settings(&Cx::new(app, 0, &ink), app.settings.as_ref().unwrap());
        let laid = layout(&ink, &n, 900., 640.);
        let mut found = false;
        walk(&n, &laid, &mut |node, _| {
            if node.on.iter().any(|(_, a)| matches!(a, Action::Settings(Do::Put(sec, key, _)) if sec == "bar" && key == "other_screens")) {
                found = true;
            }
        });
        found
    };
    run(&mut app, Do::Open(Tab::Bar));
    let (_, inside, _) = scrolled(&app, "settings-bar-style");
    for present in ["Vị trí thanh", "Khi có ứng dụng toàn màn hình", "Hiện thanh Pilune trên màn hình phụ"] {
        assert!(inside.iter().any(|t| t == present), "thiếu {present}");
    }
    assert!(!has_other_screens_toggle(&app));

    app.monitors.truncate(1);
    run(&mut app, Do::Open(Tab::Displays));
    let (_, inside, _) = scrolled(&app, "settings-displays-one-screen");
    assert!(!inside.iter().any(|t| t == "Hiện thanh Pilune trên màn hình phụ"));
    assert!(!has_other_screens_toggle(&app));
    app.monitors = [0, 1920].map(|x| MonitorInfo {
        rect: Rect { x, y: 0, w: 1920, h: 1080 }, scale: 1., hz: 60,
    }).to_vec();
    let (_, inside, _) = scrolled(&app, "settings-displays-two-screens");
    assert!(inside.iter().any(|t| t == "Hiện thanh Pilune trên màn hình phụ"));
    assert!(has_other_screens_toggle(&app));
}

/// The time bar of the song: the music goes to wherever it is clicked or dragged, and the knob shows under the mouse
/// without moving anything.
#[test]
fn the_song_bar_can_be_dragged_and_shows_a_knob_only_when_needed() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink);
    let bar = |app: &App, name: &str| {
        let n = view::panel(&Cx::new(app, 0, &ink), Page::Home);
        let laid = draw(name, &ink, &n);
        let tree = hit::build(&n, &laid, (0.0, 0.0), &HashMap::new());
        let t = tree.targets.iter().find(|t| t.drag.is_some()).map(|t| (t.rect, t.drag.clone().unwrap()));
        let reached = t.as_ref().map(|(r, _)| {
            // The bar is thin, but its click area is still high enough.
            hit::at(&tree, r.x + r.w * 0.5, r.y + r.h * 0.5 + 12.0).is_some_and(|t| t.drag.is_some())
        });
        (t, reached, laid.rect)
    };
    let (still, reached, size) = bar(&app, "seek-still");
    let (rect, drag) = still.expect("bài đang phát phải kéo được");
    assert_eq!(reached, Some(true));
    assert_eq!(drag.at(0.0, rect.w), Action::Seek(0));
    assert_eq!(drag.at(rect.w, rect.w), Action::Seek(1_000));
    assert_eq!(drag.at(rect.w * 0.5, rect.w), Action::Seek(500));

    app.on(10, Msg::Do(0, Action::SeekNear(true)));
    let (near, _, size_near) = bar(&app, "seek-hover");
    assert_eq!((near.unwrap().0, size_near), (rect, size), "hiện núm thì không được xê dịch gì");
    app.on(20, Msg::Do(0, Action::Seek(800)));
    bar(&app, "seek-dragging");

    app.media.as_mut().unwrap().can_seek = false;
    assert!(bar(&app, "seek-not-allowed").0.is_none(), "app nhạc không cho tua thì không mời kéo");
}

/// A set of 16 tiles like a real configuration, with data for every tile to compare and look at.
fn full_16_tiles_app(ink: &Ink) -> App {
    let mut app = sample::coding(&|name| sample_pic(ink, name));
    app.config.weather.place = "Hà Nội".into();
    let base = sample::NOW - (sample::NOW % 3_600);
    app.widgets.online.weather = Some(WeatherReport {
        lat: 21.0245,
        lon: 105.8412,
        utc_offset: 7 * 3_600,
        read_at: sample::NOW - 120,
        stale: false,
        forecast: Some(Forecast {
            temp: 26.0,
            feels_like: 27.0,
            code: 2,
            is_day: true,
            hourly: vec![
                HourWeather { time: base + 3_600, temp: 26.0, code: 2, is_day: true, rain_prob: 10 },
                HourWeather { time: base + 2 * 3_600, temp: 25.0, code: 1, is_day: true, rain_prob: 10 },
                HourWeather { time: base + 3 * 3_600, temp: 24.0, code: 2, is_day: true, rain_prob: 15 },
                HourWeather { time: base + 4 * 3_600, temp: 22.0, code: 3, is_day: false, rain_prob: 20 },
            ],
            ..Forecast::default()
        }),
        air: None,
    });
    app.shelf = vec![ShelfItem {
        path: r"C:\du-an\bao-cao.pdf".into(),
        name: "bao-cao.pdf".into(),
        folder: "project".into(),
        size: Some(2_400_000),
        icon: None,
        exists: true,
    }];
    app.config.pill.tiles = [
        "music",
        "weather",
        "agent",
        "project",
        "quota",
        "timer",
        "focus",
        "todos",
        "notifications",
        "dev_ports",
        "clipboard",
        "shelf",
        "layouts",
        "coding_time",
        "server",
        "calendar",
    ]
    .map(String::from)
    .into();
    app.config.bar.right = vec!["apps".into(), "github".into()];
    app
}

fn collect_texts(n: &Node<Action>, laid: &Laid) -> Vec<String> {
    let mut out = vec![];
    walk(n, laid, &mut |n, _| {
        if let Kind::Text(s, _) = &n.kind {
            out.push(s.clone());
        }
    });
    out
}

#[test]
fn pill_page_renders_all_states_with_simulated_pill_and_spare_list() {
    let ink = Ink::new().unwrap();

    // 0. The picture of the real main panel with the same 16 tiles, to look at side by side.
    let mut full = full_16_tiles_app(&ink);
    let real_home = view::panel(&Cx::new(&full, 0, &ink), Page::Home);
    let _ = draw("main-panel-reference", &ink, &real_home);

    // 1. The page Pill, the part "Arrange tiles" with 16 tiles, with content and faint ones without content mixed.
    let mut mixed = full_16_tiles_app(&ink);
    mixed.config.weather.place.clear();
    mixed.coding.ports.clear();
    mixed.coding.containers = None;
    mixed.coding.clips.clear();
    mixed.shelf.clear();
    mixed.coding.sites.clear();
    run(&mut mixed, Do::Tiles(None));
    let n_mixed = view::settings::settings(&Cx::new(&mixed, 0, &ink), mixed.settings.as_ref().unwrap());
    let l_mixed = draw("settings-pill-16-tiles", &ink, &n_mixed);
    check_settings_invariants("settings-pill-16-tiles", &n_mixed, &l_mixed);
    let pill_tiles = tiles(&n_mixed, &l_mixed);
    let spare_srcs = sources(&n_mixed, &l_mixed);
    assert_eq!(pill_tiles.len(), 16, "cả ô mờ lẫn ô sáng đều phải nằm trong pill giả lập");
    assert!(!spare_srcs.is_empty(), "mục ở cột kho phải có cờ nguồn để kéo được");
    let texts_mixed = collect_texts(&n_mixed, &l_mixed);
    assert!(texts_mixed.iter().any(|t| t == "Các ô trong bảng"));
    assert!(texts_mixed.iter().any(|t| t == "Dáng và cách mở"));
    assert!(texts_mixed.iter().any(|t| t == "Chưa có trong pill"));
    assert!(texts_mixed.iter().any(|t| t == "Kéo ô lên số trang để chuyển, kéo ra ngoài để bỏ."));
    assert!(texts_mixed.iter().any(|t| t.contains("tự hiện khi")), "ô mờ phải ghi khi nào tự hiện");

    // Checks that every button in the pretend pill only sends Do::Pick (and never Media/Open/Widget/Seek).
    let mut bad_actions = vec![];
    walk(&n_mixed, &l_mixed, &mut |node, r| {
        if r.x >= 244.0 && r.x + r.w <= 244.0 + 26.0 + 289.0 + 1.0 && r.y >= 114.0 && r.y + r.h <= 580.0 {
            for (_, a) in &node.on {
                if !matches!(a, Action::Settings(Do::Pick(_))) {
                    bad_actions.push(a.clone());
                }
            }
            assert!(node.drag.is_none(), "ô trong pill giả lập không được kéo thanh tua thật");
            assert!(!matches!(node.kind, Kind::Input { .. }), "ô trong pill giả lập không được gõ thật");
        }
    });
    assert!(bad_actions.is_empty(), "nút trong pill giả lập phát hành động thật: {bad_actions:?}");

    // 1b. The version with content in all 16 tiles (exactly like bang-chinh-tham-khao.png).
    run(&mut full, Do::Tiles(None));
    let n_full = view::settings::settings(&Cx::new(&full, 0, &ink), full.settings.as_ref().unwrap());
    let l_full = draw("settings-pill-full-16-tiles", &ink, &n_full);
    check_settings_invariants("settings-pill-full-16-tiles", &n_full, &l_full);

    // 2. Dragging an entry from the store ("mang") into the middle of the pill (before "viec").
    let mut dragging = full_16_tiles_app(&ink);
    run(&mut dragging, Do::Tiles(None));
    run(&mut dragging, Do::TileSort { id: code("network"), step: Sorted::Start });
    run(&mut dragging, Do::TileSort { id: code("network"), step: Sorted::Near(code("todos"), false) });
    let n_drag = view::settings::settings(&Cx::new(&dragging, 0, &ink), dragging.settings.as_ref().unwrap());
    let l_drag = draw("settings-pill-drag-from-store", &ink, &n_drag);
    check_settings_invariants("settings-pill-drag-from-store", &n_drag, &l_drag);
    let drag_ids: Vec<u64> = tiles(&n_drag, &l_drag).into_iter().map(|(id, _)| id).collect();
    let network_pos = drag_ids.iter().position(|&id| id == code("network")).expect("ô đang kéo phải hiện trong pill");
    let todo_pos = drag_ids.iter().position(|&id| id == code("todos")).unwrap();
    assert_eq!(network_pos + 1, todo_pos);

    // 3. A tile is chosen ("viec").
    let mut picked = full_16_tiles_app(&ink);
    run(&mut picked, Do::Tiles(None));
    run(&mut picked, Do::Pick(Some(intern("todos"))));
    let n_pick = view::settings::settings(&Cx::new(&picked, 0, &ink), picked.settings.as_ref().unwrap());
    let l_pick = draw("settings-pill-selecting", &ink, &n_pick);
    check_settings_invariants("settings-pill-selecting", &n_pick, &l_pick);
    let pick_labels = labels(&n_pick, &l_pick);
    assert!(pick_labels.contains(&"Hiện trên thanh".to_string()));
    assert!(pick_labels.contains(&"Bỏ khỏi pill".to_string()));

    // 4. An empty pill: the tile "Drag an entry here" shows as the target (id 0, not a source).
    let mut empty = full_16_tiles_app(&ink);
    empty.config.pill.tiles.clear();
    run(&mut empty, Do::Tiles(None));
    let n_empty = view::settings::settings(&Cx::new(&empty, 0, &ink), empty.settings.as_ref().unwrap());
    let l_empty = draw("settings-pill-empty", &ink, &n_empty);
    check_settings_invariants("settings-pill-empty", &n_empty, &l_empty);
    assert!(collect_texts(&n_empty, &l_empty).iter().any(|t| t == "Kéo một mục vào đây"));
    let mut has_drop_slot = false;
    walk(&n_empty, &l_empty, &mut |node, _| {
        if node.sort.as_ref().is_some_and(|s| s.id == 0 && s.make.is_none() && !s.source) {
            has_drop_slot = true;
        }
    });
    assert!(has_drop_slot, "pill trống phải có ô mốc nhận thả");

    // 5. The part "Style", and the search that jumps to that line.
    let mut behavior = full_16_tiles_app(&ink);
    run(&mut behavior, Do::Open(Tab::Pill));
    let n_beh = view::settings::settings(&Cx::new(&behavior, 0, &ink), behavior.settings.as_ref().unwrap());
    let l_beh = draw("settings-pill-style", &ink, &n_beh);
    check_settings_invariants("settings-pill-style", &n_beh, &l_beh);
    let beh_texts = collect_texts(&n_beh, &l_beh);
    assert!(beh_texts.iter().any(|t| t == "Mở bảng chính khi"));
    for want in ["Dáng Pill / Notch", "Notch", "Vị trí pill"] {
        assert!(beh_texts.iter().any(|t| t == want), "{want}");
    }
    assert!(beh_texts.iter().any(|t| t == "Nhớ 30 thứ vừa chép trong RAM, mục ghim lưu mã hoá trên máy này"));
    let hits = view::settings::search_index_hits(&Cx::new(&behavior, 0, &ink), "lời bài hát");
    assert!(hits.contains(&(Tab::Music, "Hiện lời bài hát chạy theo nhạc".into())), "{hits:?}");
    run(&mut behavior, Do::Jump { tab: Tab::Music, row: "Hiện lời bài hát chạy theo nhạc".into() });
    assert_eq!(behavior.settings.as_ref().unwrap().tab, Tab::Music);
    assert!(!behavior.settings.as_ref().unwrap().arrange);

    // 6. A window only 500 px high: both columns shrink with it, without passing 500 px.
    let mut low = full_16_tiles_app(&ink);
    low.monitors = vec![MonitorInfo { rect: Rect { x: 0, y: 0, w: 1920, h: 556 }, scale: 1.0, hz: 60 }];
    run(&mut low, Do::Tiles(None));
    let n_low = view::settings::settings(&Cx::new(&low, 0, &ink), low.settings.as_ref().unwrap());
    let l_low = draw("settings-pill-short-500", &ink, &n_low);
    check_settings_invariants("settings-pill-short-500", &n_low, &l_low);
    assert!((l_low.rect.h - 500.0).abs() < 0.5, "cửa sổ phải co còn 500 px: {}", l_low.rect.h);
    // Checks that the lowest line (about_tile) is still completely within 500 px.
    let mut saw_about = false;
    walk(&n_low, &l_low, &mut |node, r| {
        if let Kind::Text(s, _) = &node.kind
            && s.contains("Kéo ô lên số trang")
        {
            saw_about = true;
            assert!(r.y + r.h <= 500.5, "dòng hướng dẫn bị tràn khỏi 500 px: {r:?}");
        }
    });
    assert!(saw_about);

    // 7. The bar at the bottom + the notch (with a backdrop), and the notch without one.
    let mut notch_bot = full_16_tiles_app(&ink);
    notch_bot.config.bar.position = Edge::Bottom;
    notch_bot.config.pill.shape = Shape::Notch;
    run(&mut notch_bot, Do::Tiles(None));
    let n_nb = view::settings::settings(&Cx::new(&notch_bot, 0, &ink), notch_bot.settings.as_ref().unwrap());
    let l_nb = draw("settings-pill-notch-bottom", &ink, &n_nb);
    check_settings_invariants("settings-pill-notch-bottom", &n_nb, &l_nb);

    let mut no_bg = full_16_tiles_app(&ink);
    no_bg.config.pill.shape = Shape::Notch;
    no_bg.themes[0].backdrop = None;
    run(&mut no_bg, Do::Tiles(None));
    let n_nobg = view::settings::settings(&Cx::new(&no_bg, 0, &ink), no_bg.settings.as_ref().unwrap());
    let l_nobg = draw("settings-pill-notch-no-background", &ink, &n_nobg);
    check_settings_invariants("settings-pill-notch-no-background", &n_nobg, &l_nobg);
}

/// The order and the rows (whole rows / pairs of half rows) of the pretend pill are the same as in the real panel when
/// every tile has content.
#[test]
fn simulated_pill_matches_real_panel_order_and_row_packing() {
    let ink = Ink::new().unwrap();
    let mut app = full_16_tiles_app(&ink);
    // Takes out a half-row tile in the middle, to check that a tile left alone widens to the whole row too.
    // Home shows the weather in its header, not as a tile.
    app.config.pill.tiles.retain(|x| x != "layouts" && x != "weather");
    run(&mut app, Do::Tiles(None));

    let real_n = view::panel(&Cx::new(&app, 0, &ink), Page::Home);
    let real_l = layout(&ink, &real_n, 438.0, 4000.0);
    let real_tiles = tiles(&real_n, &real_l);

    let sim_n = view::settings::settings(&Cx::new(&app, 0, &ink), app.settings.as_ref().unwrap());
    let sim_l = layout(&ink, &sim_n, 900.0, 640.0);
    let sim_tiles = tiles(&sim_n, &sim_l);

    assert_eq!(real_tiles.len(), sim_tiles.len());
    let classify = |list: &[(u64, RectF)], full_thresh: f32| -> Vec<(u64, usize, bool)> {
        let mut row_idx = 0usize;
        let mut prev_y: Option<f32> = None;
        list.iter()
            .map(|&(id, r)| {
                if let Some(py) = prev_y
                    && (r.y - py).abs() > 4.0
                {
                    row_idx += 1;
                }
                prev_y = Some(r.y);
                (id, row_idx, r.w > full_thresh)
            })
            .collect()
    };
    let real_pack = classify(&real_tiles, 300.0);
    let sim_pack = classify(&sim_tiles, 200.0);
    assert_eq!(sim_pack, real_pack, "cách ghép hàng của pill giả lập phải trùng bảng thật");
}

/// The clock and the music go on every second: only the layer that changes is drawn again, and the page stands still.
#[test]
fn live_clock_and_media_ticks_only_repaint_changed_layer_in_pill_page() {
    let ink = Ink::new().unwrap();
    let mut app = full_16_tiles_app(&ink);
    run(&mut app, Do::Tiles(None));
    let build = |a: &App| view::settings::settings(&Cx::new(a, 0, &ink), a.settings.as_ref().unwrap());
    let (w, h) = view::settings::SIZE;

    // 1. The music goes on by 1 second: only the layer `tile/nhac` is drawn again.
    let old = build(&app);
    app.now += 1_000;
    let new = build(&app);
    let ops = changes(&ink, &old, &new, w, h);
    assert_eq!(ops, vec![LayerOp::Repaint { key: Key::at("tile", "music"), motion: pilune_ui::node::Motion::Slide }]);

    // 2. The clock goes to the next minute: only the head of the pretend pill (`pill-preview-head`) is drawn again.
    let old2 = build(&app);
    app.clock.minute = (app.clock.minute + 1) % 60;
    let new2 = build(&app);
    let ops2 = changes(&ink, &old2, &new2, w, h);
    assert_eq!(
        ops2,
        vec![LayerOp::Repaint { key: Key::of("pill-preview-head"), motion: pilune_ui::node::Motion::Slide }]
    );
}
