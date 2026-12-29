use pilune::view::{Cx, settings};
use pilune_core::{lang, sample, settings::{Settings, Tab}};
use pilune_ui::{Ink, layout, paint, sample_pic, save_png};
use std::time::Instant;
use pilune_core::{msg::Action, settings::{Do,nav::Category}};
use pilune_ui::{Laid, hit, node::{Node, Kind}};

fn check(node: &Node<Action>, laid: &Laid, width: f32, height: f32, clipped: bool) {
    let r = laid.rect;
    assert!(r.x >= -0.5 && r.x + r.w <= width + 0.5, "{:?} {r:?}", node.label);
    if !clipped {
        assert!(r.y >= -0.5 && r.y + r.h <= height + 0.5, "{:?} {r:?}", node.label);
    }
    if let Kind::Col(k) | Kind::Row(k) | Kind::Stack(k) = &node.kind {
        for (kid, pos) in k.iter().zip(&laid.kids) {
            check(kid, pos, width, height, clipped || node.scroll);
        }
    }
}

fn keyboard(tab: Tab, node: &Node<Action>, laid: &Laid) {
    let tree = hit::build(node, laid, (0.,0.), &Default::default());
    let mut cursor = hit::next_tab(&tree, None, false);
    let mut prev = None;
    for category in Category::ALL {
        let open = category == tab.page().category && category != Category::Overview;
        for page in std::iter::once(category.first()).chain(category.pages().filter(|_| open)) {
            if prev.is_none() && tree.targets[cursor.unwrap()].is_input {
                cursor = hit::next_tab(&tree, cursor, false);
            }
            assert_eq!(hit::activate(&tree, cursor.unwrap()), Some(Action::Settings(Do::Open(page))));
            if prev.is_some() {
                assert_eq!(hit::next_arrow(&tree, prev, hit::Dir::Down), cursor);
            }
            prev = cursor;
            cursor = hit::next_tab(&tree, cursor, false);
        }
    }
}


#[test]
fn settings_navigation() {
    let ink = Ink::new().unwrap();
    let mut app = sample::app(&|s| sample_pic(&ink, s));
    let output = std::env::var_os("PILUNE_SETTINGS_OUT").map(std::path::PathBuf::from);
    if let Some(dir) = &output {
        std::fs::create_dir_all(dir).unwrap();
        let cx = Cx::new(&app, 0, &ink);
        for tab in [Tab::Hello, Tab::Bar] {
            let state = Settings { tab, ..Settings::default() };
            let mut times = Vec::new();
            for _ in 0..101 {
                let start = Instant::now();
                let node = settings::settings(&cx, &state);
                std::hint::black_box(layout(&ink, &node, 900., 640.));
                times.push(start.elapsed());
            }
            times.sort();
            eprintln!("{tab:?} median {:?}, p95 {:?}", times[50], times[95]);
        }
    }
    let deadlines = app.wake_deadlines(0);
    for tab in Tab::ALL_WITH_HELLO {
        app.settings = Some(Settings { tab, ..Settings::default() });
        assert_eq!(app.wake_deadlines(0), deadlines);
    }
    app.settings = None;
    for (lang, english) in [("vi", false), ("en", true)] {
        lang::set_english(english);
        for (height, scale) in [(1080, 1.), (660, 1.5)] {
            app.monitors[0].rect.h = height;
            app.monitors[0].scale = scale;
            let cx = Cx::new(&app, 0, &ink);
            let (w,h) = settings::window_size(&cx);
            for tab in Tab::ALL_WITH_HELLO {
                let state = Settings { tab, ..Settings::default() };
                let node = settings::settings(&cx, &state);
                let laid = layout(&ink, &node, w, h);
                assert_eq!((laid.rect.w,laid.rect.h),(w,h));
                check(&node, &laid, w, h, false);
                keyboard(tab, &node, &laid);
                if let Some(dir) = &output {
                    save_png(&paint(&ink,&node,&laid,scale), &dir.join(format!("{lang}-{tab:?}-{height}.png"))).unwrap();
                }
            }
        }
    }
}
