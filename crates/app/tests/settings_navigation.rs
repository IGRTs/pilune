use pilune::view::{Cx, settings};
use pilune_core::{lang, sample, settings::{Settings, Tab}};
use pilune_ui::{Ink, layout, paint, sample_pic, save_png};
use std::time::Instant;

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
                if let Some(dir) = &output {
                    save_png(&paint(&ink,&node,&laid,scale), &dir.join(format!("{lang}-{tab:?}-{height}.png"))).unwrap();
                }
            }
        }
    }
}
