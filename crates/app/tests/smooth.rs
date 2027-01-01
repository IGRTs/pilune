//! Counts the frames that the compositor of Windows misses while panels open and close, on the real screen.
//!
//! `PILUNE_CONFIG` is the path of a config to measure with, as the glass decides most of the work. `PILUNE_ONLY`
//! names the ones to measure, like "glass pill,solid start".

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use pilune::frames;
use pilune::view::{Cluster, Cx};
use pilune_core::app::{App, Open};
use pilune_core::config::Edge;
use pilune_core::data::{MonitorInfo, Rect};
use pilune_core::msg::{Action, Card, ControlPage, Page, Place};
use pilune_core::sample;
use pilune_ui::{RectF, Ui, Win, sample_pic};
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage};

const W: f32 = 1920.0;

fn pump(ms: u64) {
    let until = Instant::now() + Duration::from_millis(ms);
    let mut msg = MSG::default();
    while Instant::now() < until {
        // SAFETY: Runs the message queue of this thread itself.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Runs `play` and returns when each frame of the compositor was done, in milliseconds.
fn watch(play: impl FnOnce()) -> Vec<f64> {
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        let clock = s.spawn(|| {
            let (start, mut at) = (Instant::now(), vec![]);
            while !stop.load(Ordering::Relaxed) {
                // SAFETY: Only waits for the next frame.
                let _ = unsafe { DwmFlush() };
                at.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            at
        });
        play();
        stop.store(true, Ordering::Relaxed);
        clock.join().unwrap()
    })
}

/// The time between frames, for every run in `runs`, shortest first.
fn gaps(runs: &[Vec<f64>]) -> Vec<f64> {
    let mut gaps: Vec<f64> = runs.iter().flat_map(|at| at.windows(2).map(|w| w[1] - w[0])).collect();
    gaps.sort_by(f64::total_cmp);
    gaps
}

/// `refresh` is the time the screen gives each frame, and `set` the longest time this program itself took.
fn report(name: &str, runs: &[Vec<f64>], refresh: f64, set: f64) {
    let gaps = gaps(runs);
    let (shown, all) = (gaps.len() as f64, gaps.iter().sum::<f64>() / refresh);
    println!(
        "{name:<24} usual {:>5.1} ms, lost {:>3.0}%, worst {:>5.1} ms, set {set:>5.1} ms",
        gaps[gaps.len() / 2],
        ((1.0 - shown / all) * 100.0).max(0.0),
        gaps.last().unwrap(),
    );
}

/// Opens every place five times over whatever is on the screen.
#[test]
#[ignore = "Shows panels on the real screen for half a minute and counts the frames that are lost"]
fn frames_lost_while_panels_open() {
    let ui = Ui::new().unwrap();
    let mut app: App = sample::app(&|n| sample_pic(ui.ink(), n));
    if let Ok(path) = std::env::var("PILUNE_CONFIG") {
        app.config = pilune_core::config::parse(&std::fs::read_to_string(path).unwrap()).unwrap();
    }
    app.glass_block = None;
    app.monitors = vec![MonitorInfo { rect: Rect { x: 0, y: 0, w: 1920, h: 1080 }, scale: 1.0, hz: 100 }];
    let look = &app.config.appearance;
    ui.set_glass_blur(pilune_core::look::GlassTune { blur: look.glass_blur, opacity: look.glass_tint, tint: look.glass_saturation }.blur_sigma());
    let still = [watch(|| pump(1500))];
    let refresh = {
        let gaps = gaps(&still);
        gaps[gaps.len() / 2]
    };
    report("nothing moves", &still, refresh, 0.0);
    for glass in [true, false] {
        app.config.appearance.glass = glass;
        let tag = if glass { "glass" } else { "solid" };
        for (name, place) in [
            ("pill", Place::Panel(Page::Home)),
            ("start", Place::Start),
            ("internet", Place::Card(Card::Control(ControlPage::Main))),
        ] {
            if std::env::var("PILUNE_ONLY").is_ok_and(|o| !o.split(',').any(|o| o == format!("{tag} {name}"))) { continue; }
            let card = matches!(place, Place::Card(_));
            let win = Win::<Action>::new(&ui, false, |_| {}).unwrap();
            win.origin(0, 0, 1.0);
            let set = |app: &mut App, open: bool| {
                app.open = open.then(|| Open { monitor: 0, place: place.clone(), held: true });
                let cx = Cx::new(app, 0, ui.ink());
                if !card {
                    win.lights(pilune_ui::node::Key::of("pill"), !matches!(place, Place::Start));
                    win.set(frames::pill(&cx, W));
                } else if open {
                    let (bar, places) = frames::bar(&cx, W);
                    let at = places.iter().find(|p| p.0 == Cluster::Status).map_or(RectF { x: 1500.0, y: 4.0, w: 90.0, h: 30.0 }, |p| p.1);
                    win.islands(frames::islands(bar.iter(), Edge::Top), Edge::Top);
                    win.set(frames::pop(&cx, &place, W, at).into_iter().collect());
                } else {
                    win.set(vec![]);
                }
            };
            set(&mut app, false);
            win.visible(true);
            pump(300);
            // The first time also makes the brushes, and every real run has done that long ago.
            set(&mut app, true);
            pump(500);
            set(&mut app, false);
            pump(400);
            let (mut runs, mut longest) = ([vec![], vec![]], [0.0_f64; 2]);
            for open in [true, false].repeat(5) {
                let way = usize::from(!open);
                let at = watch(|| {
                    let start = Instant::now();
                    set(&mut app, open);
                    longest[way] = longest[way].max(start.elapsed().as_secs_f64() * 1000.0);
                    pump(450);
                });
                runs[way].push(at);
            }
            for (way, name_of) in ["opens", "closes"].into_iter().enumerate() {
                report(&format!("{tag} {name} {name_of}"), &runs[way], refresh, longest[way]);
            }
            win.visible(false);
            pump(100);
        }
    }
}
