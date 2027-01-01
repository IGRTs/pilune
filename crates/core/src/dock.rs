//! The Dock-style app row: icons grow with the mouse, and a preview of the windows shows when hovering an app.

use crate::app::{App, Open};
use crate::data::{MonitorId, Ms};
use crate::msg::{Action, Card, Effect, Place};

/// Resting on an icon for this long shows the preview.
const OPEN_MS: Ms = 140;
/// While previewing one app, sliding to another changes almost at once, with just enough delay not to flicker when
/// passing over many icons.
const SWITCH_MS: Ms = 70;
/// Enough for the mouse to cross the gap between the icon and the preview card without hurry.
const CLOSE_MS: Ms = 400;
/// Enough for the icons to shrink all the way back to their usual size.
const SHRINK_MS: Ms = 500;

/// The mouse is over the app row of a screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dock {
    pub monitor: MonitorId,
    /// The horizontal place of the mouse on that screen. `None` when the mouse has just left and the icons are
    /// shrinking back.
    pub x: Option<i32>,
}

const ENTRY_MS: Ms = 128;
/// About how long the slide spring takes to bring the icons back to rest.
const SETTLE_MS: f32 = 170.0;

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

enum DockTarget {
    App(String),
    Group(usize),
    DragApp(String),
    DragWindow(isize),
}

#[derive(Default)]
pub(crate) struct Timers {
    open: Option<(MonitorId, DockTarget, Ms)>,
    close: Option<Ms>,
    entered: Option<Ms>,
    shrunk: Option<Ms>,
    group_preview_open: Option<(String, Ms)>,
    group_preview_close: Option<Ms>,
    /// The mouse is over the icon, or inside the card. They are two different windows: Windows reports "entered" on
    /// this side first and only then
    /// "left" on the other, so the news of leaving one side does not mean the mouse is gone.
    on_icon: bool,
    on_card: bool,
}

impl App {
    pub fn dock_progress(&self) -> f32 {
        let Some(start) = self.state.dock.entered else { return 1.0 };
        smooth(self.now.saturating_sub(start) as f32 / ENTRY_MS as f32)
    }

    /// When the ramp began. A pointer that comes back while the icons still shrink goes on from their size.
    fn entry_start(&self, monitor: MonitorId, now: Ms) -> Ms {
        let t = &self.state.dock;
        let (Some(_), Some(start), Some(rest)) = (self.dock.filter(|d| d.monitor == monitor), t.entered, t.shrunk) else {
            return now;
        };
        let left = rest.saturating_sub(SHRINK_MS);
        let size = smooth(left.saturating_sub(start) as f32 / ENTRY_MS as f32)
            * smooth(1.0 - now.saturating_sub(left) as f32 / SETTLE_MS);
        // Inverse of `smooth`.
        let t = 0.5 - ((1.0 - 2.0 * size).asin() / 3.0).sin();
        now.saturating_sub((t * ENTRY_MS as f32).round() as Ms)
    }

    /// The app previewed because of hovering, not because it was clicked open.
    pub fn previewing(&self) -> Option<&str> {
        match &self.open {
            Some(Open { place: Place::Card(Card::Windows(id)), held: false, .. }) => Some(id),
            _ => None,
        }
    }

    fn hovering_dock(&self) -> bool {
        matches!(&self.open, Some(Open { place: Place::Card(Card::Windows(_) | Card::Group(_)), held: false, .. }))
    }

    pub(crate) fn on_dock(&mut self, now: Ms, monitor: MonitorId, action: Action) {
        if self.sorting.is_some() || self.app_sorting.is_some() || self.group_sorting.is_some() {
            return;
        }
        match action {
            Action::AppEnter(_) | Action::GroupEnter(_) => self.state.dock.on_icon = true,
            Action::AppLeave => self.state.dock.on_icon = false,
            Action::PreviewEnter => self.state.dock.on_card = true,
            Action::PreviewLeave => self.state.dock.on_card = false,
            _ => {}
        }
        let leaving = self.hovering_dock().then(|| now.saturating_add(CLOSE_MS));
        match action {
            Action::DragApp(id) => {
                self.state.dock.close = None;
                self.state.dock.open = Some((monitor, DockTarget::DragApp(id), now.saturating_add(500)));
            }
            Action::DragWindow(id) => {
                self.state.dock.close = None;
                self.state.dock.open = Some((monitor, DockTarget::DragWindow(id), now.saturating_add(500)));
            }
            Action::DragAway => {
                self.state.dock.open = None;
                self.state.dock.close = leaving;
            }
            Action::Dock(_) if self.reduced_motion => {}
            Action::Dock(Some(x)) => {
                if !self.dock.is_some_and(|d| d.monitor == monitor && d.x.is_some()) {
                    self.state.dock.entered = Some(self.entry_start(monitor, now));
                }
                self.dock = Some(Dock { monitor, x: Some(x) });
                self.state.dock.shrunk = None;
            }
            Action::Dock(None) => {
                if let Some(d) = &mut self.dock {
                    d.x = None;
                    self.state.dock.shrunk = Some(now.saturating_add(SHRINK_MS));
                }
            }
            Action::AppEnter(id) => {
                self.state.dock.open = None;
                self.state.dock.close = None;
                // When a card, a menu or Start is being kept open, passing over an icon must not close it.
                if self.open.as_ref().is_some_and(|o| o.held) || self.previewing() == Some(id.as_str()) {
                    return;
                }
                if self.config.dock.previews && self.apps.iter().any(|a| a.id == id && !a.windows.is_empty()) {
                    let wait = if leaving.is_some() { SWITCH_MS } else { OPEN_MS };
                    self.state.dock.open = Some((monitor, DockTarget::App(id), now.saturating_add(wait)));
                } else {
                    self.state.dock.close = leaving;
                }
            }
            Action::GroupEnter(idx) => {
                self.state.dock.open = None;
                self.state.dock.close = None;
                let same = matches!(&self.open, Some(Open { place: Place::Card(Card::Group(i)), held: false, .. }) if *i == idx);
                if self.open.as_ref().is_some_and(|o| o.held) || same {
                    return;
                }
                if self.group_apps(idx).len() >= 2 {
                    let wait = if leaving.is_some() { SWITCH_MS } else { OPEN_MS };
                    self.state.dock.open = Some((monitor, DockTarget::Group(idx), now.saturating_add(wait)));
                } else {
                    self.state.dock.close = leaving;
                }
            }
            Action::AppLeave => {
                self.state.dock.open = None;
                if !self.state.dock.on_card {
                    self.state.dock.close = leaving;
                }
            }
            Action::PreviewLeave => {
                // Back on the icon, the card is still open, and the pending switch to another app is still there too.
                if !self.state.dock.on_icon {
                    self.state.dock.open = None;
                    self.state.dock.close = leaving;
                }
                self.state.dock.group_preview_open = None;
                if self.group_preview.is_some() {
                    self.state.dock.group_preview_close = Some(now.saturating_add(CLOSE_MS));
                }
            }
            Action::PreviewEnter => self.state.dock.close = None,
            Action::GroupAppEnter(id) => {
                self.state.dock.close = None;
                self.state.dock.group_preview_open = None;
                self.state.dock.group_preview_close = None;
                if !matches!(self.open, Some(Open { place: Place::Card(Card::Group(_)), .. })) {
                    return;
                }
                if self.group_preview.as_deref() == Some(id.as_str()) {
                    return;
                }
                if self.config.dock.previews && self.apps.iter().any(|a| a.id == id && !a.windows.is_empty()) {
                    let wait = if self.group_preview.is_some() { SWITCH_MS } else { OPEN_MS };
                    self.state.dock.group_preview_open = Some((id, now.saturating_add(wait)));
                } else if self.group_preview.is_some() {
                    self.state.dock.group_preview_close = Some(now.saturating_add(CLOSE_MS));
                }
            }
            Action::GroupAppLeave => {
                self.state.dock.group_preview_open = None;
                if self.group_preview.is_some() {
                    self.state.dock.group_preview_close = Some(now.saturating_add(CLOSE_MS));
                }
            }
            Action::GroupPreviewEnter => {
                self.state.dock.close = None;
                self.state.dock.group_preview_close = None;
            }
            Action::GroupPreviewLeave if self.group_preview.is_some() => {
                self.state.dock.group_preview_close = Some(now.saturating_add(CLOSE_MS));
            }
            _ => {}
        }
    }

    pub(crate) fn dock_away(&mut self) {
        // A drag or hover cannot survive a lock. Keep pending close deadlines.
        self.dock = None;
        let timers = &mut self.state.dock;
        timers.open = None;
        timers.group_preview_open = None;
        timers.on_icon = false;
        timers.on_card = false;
    }

    pub(crate) fn dock_tick(&mut self, now: Ms, fx: &mut Vec<Effect>) {
        if let Some((monitor, target, _)) = self.state.dock.open.take_if(|(.., at)| now >= *at) {
            // The card opened because the mouse is over the icon. The old card may have closed without reporting that
            // the mouse left it.
            self.state.dock.on_card = false;
            match target {
                DockTarget::DragWindow(id) => {
                    if self.apps.iter().any(|a| a.windows.iter().any(|w| w.id == id)) {
                        self.set_open(None, fx);
                        fx.push(Effect::Activate(id));
                    }
                }
                DockTarget::DragApp(id) => {
                    if let Some(app) = self.apps.iter().find(|a| a.id == id) {
                        match app.windows.as_slice() {
                            [] => {}
                            [w] => {
                                let wid = w.id;
                                self.set_open(None, fx);
                                fx.push(Effect::Activate(wid));
                            }
                            _ => self.set_open(Some(Open { monitor, place: Place::Card(Card::Windows(id)), held: false }), fx),
                        }
                    }
                }
                DockTarget::App(id) => {
                    if self.apps.iter().any(|a| a.id == id && !a.windows.is_empty()) {
                        self.set_open(Some(Open { monitor, place: Place::Card(Card::Windows(id)), held: false }), fx);
                    }
                }
                DockTarget::Group(idx) => {
                    if self.group_apps(idx).len() >= 2 {
                        self.set_open(Some(Open { monitor, place: Place::Card(Card::Group(idx)), held: false }), fx);
                    }
                }
            }
        }
        if self.state.dock.close.take_if(|at| now >= *at).is_some() && self.hovering_dock() {
            self.set_open(None, fx);
        }
        if self.state.dock.shrunk.take_if(|at| now >= *at).is_some() {
            self.dock = None;
        }
        if let Some((id, _)) = self.state.dock.group_preview_open.take_if(|(_, at)| now >= *at)
            && matches!(self.open, Some(Open { place: Place::Card(Card::Group(_)), .. }))
            && self.apps.iter().any(|a| a.id == id && !a.windows.is_empty())
        {
            self.group_preview = Some(id);
        }
        if self.state.dock.group_preview_close.take_if(|at| now >= *at).is_some() {
            self.group_preview = None;
        }
    }

    pub(crate) fn dock_wake(&self) -> Option<Ms> {
        let t = &self.state.dock;
        [
            t.open.as_ref().map(|o| o.2),
            t.close,
            t.shrunk,
            t.entered.filter(|_| self.dock.is_some_and(|d| d.x.is_some())).and_then(|start| {
                let end = start.saturating_add(ENTRY_MS);
                (self.now < end).then(|| (start + (self.now.saturating_sub(start)) / 16 * 16).saturating_add(16).min(end))
            }),
            t.group_preview_open.as_ref().map(|o| o.1),
            t.group_preview_close,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// The user clicked somewhere, so stop waiting to open or close the preview.
    pub(crate) fn dock_forget(&mut self) {
        self.state.dock.open = None;
        self.state.dock.close = None;
        self.state.dock.group_preview_open = None;
        self.state.dock.group_preview_close = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{AppEntry, AppWindow};
    use crate::msg::{Event, Msg, Page};

    fn entry(id: &str, windows: &[isize]) -> AppEntry {
        let window = |&id| AppWindow {
            id,
            title: "Cửa sổ".into(),
            monitor: 0,
            minimized: false,
            active: false,
            attention: false,
            used: 0,
        };
        AppEntry { id: id.into(), name: id.into(), icon: None, windows: windows.iter().map(window).collect() }
    }

    fn app() -> App {
        let mut app = App::new(Default::default(), Default::default());
        let list = vec![entry("one", &[1]), entry("two", &[2, 3]), entry("closed", &[])];
        app.on(0, Msg::Event(Event::Apps(list)));
        app
    }

    fn enter(app: &mut App, now: Ms, id: &str) {
        app.on(now, Msg::Do(0, Action::AppLeave));
        app.on(now, Msg::Do(0, Action::AppEnter(id.into())));
    }

    fn wake(app: &mut App, now: Ms) -> Option<String> {
        app.on(now, Msg::Event(Event::Wake));
        app.previewing().map(str::to_string)
    }

    #[test]
    fn drag_waits_then_activates_only_the_target_window() {
        let mut app = app();
        let hover = |id: &str| Msg::Do(0, Action::DragApp(id.into()));
        app.on(0, hover("one"));
        assert!(!app.on(499, Msg::Event(Event::Wake)).contains(&Effect::Activate(1)));
        assert!(app.on(500, Msg::Event(Event::Wake)).contains(&Effect::Activate(1)));
        app.on(600, hover("two"));
        assert_eq!(wake(&mut app, 1100).as_deref(), Some("two"));
        app.on(1200, Msg::Do(0, Action::DragWindow(2)));
        app.on(1400, Msg::Do(0, Action::DragWindow(3)));
        assert!(!app.on(1700, Msg::Event(Event::Wake)).contains(&Effect::Activate(2)));
        assert!(app.on(1900, Msg::Event(Event::Wake)).contains(&Effect::Activate(3)));
        app.on(2000, hover("one"));
        app.on(2100, Msg::Do(0, Action::DragAway));
        assert!(!app.on(2500, Msg::Event(Event::Wake)).contains(&Effect::Activate(1)));
    }

    #[test]
    fn resting_on_an_app_shows_its_windows_and_gliding_switches_at_once() {
        let mut app = app();
        enter(&mut app, 0, "one");
        assert_eq!(wake(&mut app, 139), None);
        assert_eq!(wake(&mut app, 140).as_deref(), Some("one"));
        enter(&mut app, 1_000, "two");
        assert_eq!(wake(&mut app, 1_069).as_deref(), Some("one"), "chưa nháy tắt lúc lướt qua");
        assert_eq!(wake(&mut app, 1_070).as_deref(), Some("two"));
        // An app that is not open has nothing to show.
        enter(&mut app, 2_000, "closed");
        assert_eq!(wake(&mut app, 2_400), None);
        assert_eq!(wake(&mut app, 3_000), None);
    }

    #[test]
    fn preview_survives_the_trip_from_icon_to_card() {
        let mut app = app();
        enter(&mut app, 0, "two");
        assert!(wake(&mut app, 350).is_some());
        app.on(400, Msg::Do(0, Action::AppLeave));
        app.on(600, Msg::Do(0, Action::PreviewEnter));
        assert!(wake(&mut app, 5_000).is_some());
        app.on(6_000, Msg::Do(0, Action::PreviewLeave));
        assert!(wake(&mut app, 6_399).is_some());
        assert_eq!(wake(&mut app, 6_400), None);
    }

    /// With a fast mouse, "entered" arrives before "left".
    #[test]
    fn a_late_goodbye_does_not_close_the_preview() {
        let mut app = app();
        enter(&mut app, 0, "two");
        assert!(wake(&mut app, 350).is_some());
        app.on(400, Msg::Do(0, Action::PreviewEnter));
        app.on(401, Msg::Do(0, Action::AppLeave));
        assert!(wake(&mut app, 9_000).is_some(), "chuột đang ở trong thẻ");
        // Back on the very same icon.
        app.on(9_100, Msg::Do(0, Action::AppEnter("two".into())));
        app.on(9_101, Msg::Do(0, Action::PreviewLeave));
        assert!(wake(&mut app, 12_000).is_some(), "chuột đang ở trên icon");
        // Going from the card to another icon changes the card.
        app.on(12_000, Msg::Do(0, Action::PreviewEnter));
        app.on(12_001, Msg::Do(0, Action::AppLeave));
        app.on(12_100, Msg::Do(0, Action::AppEnter("one".into())));
        app.on(12_101, Msg::Do(0, Action::PreviewLeave));
        assert_eq!(wake(&mut app, 12_200).as_deref(), Some("one"));
        // Leaving altogether closes it.
        app.on(13_000, Msg::Do(0, Action::AppLeave));
        assert_eq!(wake(&mut app, 13_400), None);
        // The card closes while the mouse is still in it (a window was clicked): the next opening still closes as
        // usual.
        enter(&mut app, 14_000, "two");
        assert!(wake(&mut app, 14_350).is_some());
        app.on(14_400, Msg::Do(0, Action::PreviewEnter));
        app.on(14_401, Msg::Do(0, Action::AppLeave));
        app.on(14_500, Msg::Do(0, Action::WindowClick(2)));
        enter(&mut app, 15_000, "one");
        assert!(wake(&mut app, 15_350).is_some());
        app.on(15_400, Msg::Do(0, Action::AppLeave));
        assert_eq!(wake(&mut app, 15_800), None);
    }

    #[test]
    fn a_glance_never_closes_what_was_opened_by_hand() {
        let mut app = app();
        let panel = Open { monitor: 0, place: Place::Panel(Page::Home), held: true };
        app.on(0, Msg::Do(0, Action::Open(panel.place.clone())));
        enter(&mut app, 100, "one");
        assert_eq!(wake(&mut app, 2_000), None);
        assert_eq!(app.open, Some(panel));
    }

    #[test]
    fn clicking_an_icon_beats_the_waiting_preview() {
        let mut app = app();
        enter(&mut app, 0, "one");
        app.on(100, Msg::Do(0, Action::AppClick("one".into())));
        assert_eq!(wake(&mut app, 2_000), None);
        // An app with several windows: a click while previewing keeps it open, only another click closes it.
        enter(&mut app, 3_000, "two");
        assert!(wake(&mut app, 3_350).is_some());
        app.on(3_400, Msg::Do(0, Action::AppClick("two".into())));
        assert!(app.open.as_ref().is_some_and(|o| o.held));
        app.on(3_500, Msg::Do(0, Action::AppClick("two".into())));
        assert_eq!(app.open, None);
    }

    #[test]
    fn preview_closes_with_the_last_window() {
        let mut app = app();
        enter(&mut app, 0, "two");
        assert!(wake(&mut app, 350).is_some());
        app.on(400, Msg::Event(Event::Apps(vec![entry("two", &[3])])));
        assert_eq!(app.previewing(), Some("two"), "còn một cửa sổ thì vẫn xem được");
        app.on(500, Msg::Event(Event::Apps(vec![entry("two", &[])])));
        assert_eq!(app.open, None);
    }

    #[test]
    fn entry_wakes_stop_at_full_zoom() {
        let mut app = app();
        for i in 0..=8 {
            app.on(i * 16, Msg::Do(0, Action::Dock(Some(i as i32))));
            assert_eq!(app.dock_wake(), (i < 8).then_some((i + 1) * 16));
        }
    }

    #[test]
    fn coming_back_goes_on_from_the_current_size() {
        let back_after = |away: Ms| {
            let mut app = app();
            app.on(0, Msg::Do(0, Action::Dock(Some(100))));
            app.on(200, Msg::Do(0, Action::Dock(Some(101))));
            app.on(300, Msg::Do(0, Action::Dock(None)));
            assert_eq!(app.dock_wake(), Some(800), "no ramp frames while the icons shrink");
            app.on(300 + away, Msg::Do(0, Action::Dock(Some(102))));
            app.dock_progress()
        };
        assert!(back_after(10) > 0.95);
        assert!((0.35..0.65).contains(&back_after(85)));
        assert_eq!(back_after(200), 0.0);
        // Leaving in the middle of the ramp keeps the smaller size.
        let mut app = app();
        app.on(0, Msg::Do(0, Action::Dock(Some(100))));
        app.on(64, Msg::Do(0, Action::Dock(None)));
        app.on(70, Msg::Do(0, Action::Dock(Some(100))));
        assert!((0.4..0.55).contains(&app.dock_progress()));
    }

    #[test]
    fn icons_shrink_back_then_the_dock_rests() {
        let mut app = app();
        app.on(0, Msg::Do(1, Action::Dock(Some(1_200))));
        assert_eq!(app.dock, Some(Dock { monitor: 1, x: Some(1_200) }));
        app.on(100, Msg::Do(1, Action::Dock(None)));
        assert_eq!(app.dock, Some(Dock { monitor: 1, x: None }));
        app.on(300, Msg::Do(1, Action::Dock(Some(1_210))));
        app.on(1_000, Msg::Event(Event::Wake));
        assert!(app.dock.is_some(), "chuột quay lại thì không được tắt");
        app.on(1_100, Msg::Do(1, Action::Dock(None)));
        app.on(1_600, Msg::Event(Event::Wake));
        assert_eq!(app.dock, None);
        app.reduced_motion = true;
        app.on(2_000, Msg::Do(1, Action::Dock(Some(5))));
        assert_eq!(app.dock, None);
    }

    #[test]
    fn dragging_an_app_icon_stops_zoom_and_preview() {
        let mut app = app();
        enter(&mut app, 0, "one");
        app.on(50, Msg::Do(0, Action::Dock(Some(100))));
        assert!(app.dock.is_some());

        // An icon starts being dragged: turn the magnifier off and cancel the pending preview.
        let id = crate::settings::code("one");
        app.on(100, Msg::Do(0, Action::AppSort(id, crate::msg::Sorted::Start)));
        assert_eq!(app.dock, None);
        app.on(120, Msg::Do(0, Action::Dock(Some(140))));
        assert_eq!(app.dock, None);
        enter(&mut app, 130, "two");
        assert_eq!(wake(&mut app, 1_000), None);
    }

    #[test]
    fn hovering_a_group_opens_its_row_and_hovering_an_app_inside_shows_previews() {
        let mut cfg = crate::config::Config::default();
        cfg.apps.groups = vec![crate::config::AppGroup { name: "Code".into(), apps: vec!["one".into(), "two".into()] }];
        let mut app = App::new(cfg, Default::default());
        app.on(0, Msg::Event(Event::Apps(vec![entry("one", &[1]), entry("two", &[2, 3])])));

        // Pointing at group 0 -> the group row opens after 140 ms (nothing held down).
        app.on(10, Msg::Do(0, Action::GroupEnter(0)));
        app.on(149, Msg::Event(Event::Wake));
        assert_eq!(app.open, None);
        app.on(150, Msg::Event(Event::Wake));
        assert_eq!(app.open, Some(Open { monitor: 0, place: Place::Card(Card::Group(0)), held: false }));

        // Moving the mouse from the group icon down to the group row -> stays open.
        app.on(400, Msg::Do(0, Action::AppLeave));
        app.on(550, Msg::Do(0, Action::PreviewEnter));
        app.on(2_000, Msg::Event(Event::Wake));
        assert_eq!(app.open, Some(Open { monitor: 0, place: Place::Card(Card::Group(0)), held: false }));

        // Pointing at the app `hai` inside the group row -> the window preview shows after 140 ms.
        app.on(2_010, Msg::Do(0, Action::GroupAppEnter("two".into())));
        app.on(2_149, Msg::Event(Event::Wake));
        assert_eq!(app.group_preview, None);
        app.on(2_150, Msg::Event(Event::Wake));
        assert_eq!(app.group_preview.as_deref(), Some("two"));

        // Moving the mouse to the preview and then away -> the preview closes after 400 ms.
        app.on(2_400, Msg::Do(0, Action::GroupAppLeave));
        app.on(2_500, Msg::Do(0, Action::GroupPreviewEnter));
        app.on(4_000, Msg::Event(Event::Wake));
        assert_eq!(app.group_preview.as_deref(), Some("two"));
        app.on(4_100, Msg::Do(0, Action::GroupPreviewLeave));
        app.on(4_500, Msg::Event(Event::Wake));
        assert_eq!(app.group_preview, None);

        // Leaving the group row -> the group row closes after 400 ms.
        app.on(5_000, Msg::Do(0, Action::PreviewLeave));
        app.on(5_399, Msg::Event(Event::Wake));
        assert!(app.open.is_some());
        app.on(5_400, Msg::Event(Event::Wake));
        assert_eq!(app.open, None);
    }
}
