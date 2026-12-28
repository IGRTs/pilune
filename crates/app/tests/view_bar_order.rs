use pilune::{frames, view::{self, Cx}};
use pilune_core::msg::{Action, Msg};
use pilune_core::sample;
use pilune_core::settings::{Do, Tab};
use pilune_ui::{Ui, layout, sample_pic};

#[test]
fn every_page_fills_a_window_of_any_size() {
    let ui = Ui::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(ui.ink(), name));
    for (px, scale) in [((1908, 1134), 1.25), ((950, 1134), 1.25), ((1130, 560), 1.25), ((3800, 2000), 1.0)] {
        let (size, scale) = view::settings::fit_window(px, scale);
        assert!((size.0 * scale - px.0 as f32).abs() < 0.1 && (size.1 * scale - px.1 as f32).abs() < 0.1);
        assert!(size.0 >= 899.9 && size.1 >= 399.9, "{size:?}");
        for tab in Tab::ALL_WITH_HELLO {
            for arrange in [false, true] {
                app.on(1, Msg::Do(0, Action::Settings(Do::Open(tab))));
                app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(arrange))));
                app.settings.as_mut().unwrap().window = Some(size);
                let f = frames::settings(&Cx::new(&app, 0, ui.ink()), app.settings.as_ref().unwrap());
                let l = layout(ui.ink(), &f.content, f.rect.w, f.rect.h);
                assert_eq!((f.rect.w, f.rect.h), size, "{tab:?}");
                assert!((l.rect.w - size.0).abs() < 0.1 && (l.rect.h - size.1).abs() < 0.1, "{tab:?}: {:?}", l.rect);
                let page = l.kids[1].rect;
                assert!((page.x + page.w - size.0).abs() < 0.1, "{tab:?}: {page:?}");
            }
        }
    }
}

#[test]
fn pictures() {
    let Some(dir) = std::env::var_os("PILUNE_OUT") else { return };
    let ui = Ui::new().unwrap();
    let mut app = sample::app(&|name| sample_pic(ui.ink(), name));
    let (size, _) = view::settings::fit_window((1908, 1134), 1.25);
    for (tab, arrange) in [(Tab::Bar, true), (Tab::Bar, false), (Tab::Pill, true), (Tab::Look, false), (Tab::Walls, false), (Tab::Sort, false), (Tab::Hello, false)] {
        app.on(1, Msg::Do(0, Action::Settings(Do::Open(tab))));
        app.on(2, Msg::Do(0, Action::Settings(Do::Arrange(arrange))));
        app.settings.as_mut().unwrap().window = Some(size);
        let f = frames::settings(&Cx::new(&app, 0, ui.ink()), app.settings.as_ref().unwrap());
        let n = f.content.clone().fill(f.fill.clone());
        let l = layout(ui.ink(), &n, f.rect.w, f.rect.h);
        let name = format!("wide-{tab:?}-{arrange}.png");
        pilune_ui::save_png(&pilune_ui::paint(ui.ink(), &n, &l, 1.0), &std::path::Path::new(&dir).join(name)).unwrap();
    }
}
