//! The Discord item pulled off the bar: where it floats, and putting it back.

use crate::app::App;
use crate::config::{Edge, Edit};
use crate::data::{MonitorId, Rect};
use crate::msg::Effect;
use crate::pill::FEEDBACK_MS;
use crate::settings::{DISCORD, Settings};
use crate::t;

/// Space between the resting item and the edges around it, in DIP.
const MARGIN: f32 = 10.0;

fn center(at: [i32; 2], size: [i32; 2]) -> (i32, i32) {
    (at[0].saturating_add(size[0] / 2), at[1].saturating_add(size[1] / 2))
}

fn into(v: i32, from: i32, len: i32) -> i32 {
    v.clamp(from, from + len.max(1) - 1)
}

impl App {
    /// Floating now, or on its way: the bar leaves it out and its own window shows it.
    pub fn voice_floating(&self) -> bool {
        self.config.discord.enabled && self.config.discord.floating.is_some()
    }

    /// Top left corner to draw at: under the mouse while it is dragged, else resting at the left or right edge.
    /// Always in view, whatever happened to the monitors since it was saved.
    pub fn voice_shown_at(&self) -> Option<[i32; 2]> {
        if !self.voice_floating() || self.voice_people().is_empty() {
            return None;
        }
        self.voice_at.map(|at| self.voice_clamp(at)).or_else(|| self.config.discord.floating.map(|at| self.voice_rest(at, self.nearest_screen(at[0], at[1]))))
    }

    /// The monitor the item is on, or the nearest one.
    pub fn voice_monitor_at(&self, at: [i32; 2]) -> MonitorId {
        let (x, y) = center(at, self.voice_size);
        self.nearest_screen(x, y)
    }

    fn nearest_screen(&self, x: i32, y: i32) -> MonitorId {
        let away = |r: Rect| {
            let (dx, dy) = (i128::from(x) - i128::from(into(x, r.x, r.w)), i128::from(y) - i128::from(into(y, r.y, r.h)));
            dx * dx + dy * dy
        };
        (0..self.monitors.len()).min_by_key(|&i| away(self.monitors[i].rect)).unwrap_or(0)
    }

    /// The strip of monitor `i` the bar takes, and what is left for the item.
    fn voice_split(&self, i: MonitorId) -> (Rect, Rect) {
        let m = &self.monitors[i];
        let edge = self.bar_edge(i);
        let px = if self.has_bar(i) { (self.config.reserved_at(edge) * m.scale).round() as i32 } else { 0 };
        let (mut bar, mut rest) = (m.rect, m.rect);
        if edge.vertical() { (bar.w, rest.w) = (px, rest.w - px) } else { (bar.h, rest.h) = (px, rest.h - px) }
        match edge {
            Edge::Top => rest.y += px,
            Edge::Left => rest.x += px,
            Edge::Bottom => bar.y += rest.h,
            Edge::Right => bar.x += rest.w,
        }
        (bar, rest)
    }

    fn voice_clamp(&self, at: [i32; 2]) -> [i32; 2] {
        if self.monitors.is_empty() {
            return at;
        }
        let (_, r) = self.voice_split(self.voice_monitor_at(at));
        let [w, h] = self.voice_size;
        [into(at[0], r.x, r.w - w + 1), into(at[1], r.y, r.h - h + 1)]
    }

    /// The place beside the nearer of the two side edges, at the same height.
    fn voice_rest(&self, at: [i32; 2], i: MonitorId) -> [i32; 2] {
        if self.monitors.is_empty() {
            return at;
        }
        let (_, r) = self.voice_split(i);
        let gap = (MARGIN * self.monitors[i].scale).round() as i32;
        let [w, h] = self.voice_size;
        let left = center(at, self.voice_size).0 < r.x + r.w / 2;
        let x = if left { r.x + gap } else { r.x + r.w - w - gap };
        [x, into(at[1], r.y + gap, r.h - h - 2 * gap + 1)]
    }

    fn voice_over_bar(&self, at: [i32; 2]) -> bool {
        if self.monitors.is_empty() {
            return false;
        }
        // The middle can leave the screen while the pointer is pushed against the edge.
        let i = self.voice_monitor_at(at);
        let (x, y) = center(at, self.voice_size);
        let m = self.monitors[i].rect;
        let (x, y) = (into(x, m.x, m.w), into(y, m.y, m.h));
        let (bar, _) = self.voice_split(i);
        bar.w > 0 && bar.h > 0 && (x, y) == (into(x, bar.x, bar.w), into(y, bar.y, bar.h))
    }

    pub(crate) fn voice_moved(&mut self, now: u64, at: [i32; 2], done: bool, fx: &mut Vec<Effect>) {
        if !self.config.discord.enabled {
            return;
        }
        let over = self.voice_over_bar(at);
        if !done {
            self.voice_at = Some(at);
            if over {
                let hint = t!("Thả tay để đưa về thanh", "Release to put it on the bar");
                self.state.pill.show_said(now, hint.into(), 10 * FEEDBACK_MS);
            } else {
                self.state.pill.clear_said();
            }
            return;
        }
        if over {
            return self.voice_dock(fx);
        }
        self.voice_at = None;
        self.state.pill.clear_said();
        let at = self.voice_rest(at, self.voice_monitor_at(at));
        if self.config.discord.floating != Some(at) {
            self.config.discord.floating = Some(at);
            fx.push(Effect::EditConfig(Edit::DiscordPlace(Some(at))));
        }
    }

    /// Back to its former place, or to the end of the left side when it had none.
    pub(crate) fn voice_dock(&mut self, fx: &mut Vec<Effect>) {
        self.voice_at = None;
        self.state.pill.clear_said();
        if self.config.discord.floating.take().is_none() {
            return;
        }
        self.set_open(None, fx);
        fx.push(Effect::EditConfig(Edit::DiscordPlace(None)));
        if self.side_of(DISCORD).is_none() {
            Settings::put_discord_on_bar(&mut self.config.bar, fx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::MonitorInfo;
    use crate::discord::{Link, Person, Room, Update};
    use crate::msg::{Action, Event, Msg, Sorted};
    use crate::settings::{Do, code};

    fn mon(x: i32, y: i32, w: i32, h: i32, scale: f32) -> MonitorInfo {
        MonitorInfo { rect: Rect { x, y, w, h }, scale, hz: 60 }
    }

    fn app() -> App {
        let mut cfg = crate::config::Config::default();
        cfg.discord.enabled = true;
        cfg.bar.left = vec!["machine".into(), DISCORD.into(), "quota".into()];
        let mut app = App::new(cfg, Default::default());
        app.monitors = vec![mon(0, 0, 1920, 1080, 1.0), mon(1920, 0, 2560, 1440, 1.5)];
        app.voice_size = [100, 40];
        app.discord.link = Link::Ready { id: "1".into(), account: "a".into() };
        room(&mut app, true);
        app
    }

    fn room(app: &mut App, on: bool) {
        let person = Person {
            id: "1".into(),
            name: "a".into(),
            pic: None,
            speaking: false,
            muted: false,
            deafened: false,
            volume: 100,
            muted_by_me: false,
        };
        let room = on.then(|| Room { id: "c".into(), channel: "x".into(), people: vec![person] });
        app.discord.apply(true, Update::Room(room));
    }

    fn act(app: &mut App, action: Action) -> Vec<Effect> {
        app.on(1, Msg::Do(0, action))
    }

    fn sort(app: &mut App, id: &str, step: Sorted) -> Vec<Effect> {
        act(app, Action::Settings(Do::Sort { id: code(id), step, bar: true }))
    }

    fn edits(fx: &[Effect]) -> Vec<&Edit> {
        fx.iter().filter_map(|e| if let Effect::EditConfig(e) = e { Some(e) } else { None }).collect()
    }

    fn moved(app: &mut App, at: [i32; 2], done: bool) -> Vec<Effect> {
        act(app, Action::VoiceMoved { at, done })
    }

    #[test]
    fn pulling_it_off_floats_it_and_keeps_its_place_on_the_bar() {
        let mut app = app();
        let before = app.config.bar.left.clone();
        for end in [Sorted::Cancel, Sorted::Drop] {
            sort(&mut app, DISCORD, Sorted::Start);
            sort(&mut app, DISCORD, Sorted::Away);
            let fx = sort(&mut app, DISCORD, end);
            assert_eq!(fx.contains(&Effect::VoiceFloat), end == Sorted::Drop);
            assert!(edits(&fx).is_empty());
            assert_eq!(app.config.bar.left, before);
            assert!(!app.voice_floating());
        }
        moved(&mut app, [500, 500], true);
        assert_eq!(app.voice_shown_at(), Some([10, 500]));
        act(&mut app, Action::VoiceDock);
        assert_eq!((app.voice_shown_at(), &app.config.bar.left), (None, &before));
    }

    #[test]
    fn dragging_lasts_from_the_first_move_to_the_release() {
        let mut app = app();
        for end in [Sorted::Cancel, Sorted::Drop] {
            assert!(!app.dragging_on_bar());
            sort(&mut app, DISCORD, Sorted::Start);
            assert!(app.dragging_on_bar());
            sort(&mut app, DISCORD, end);
        }
        // Closing the card in the middle of a move does not end it.
        moved(&mut app, [500, 500], false);
        act(&mut app, Action::Dismiss);
        assert!(app.dragging_on_bar());
        moved(&mut app, [500, 500], true);
        assert!(!app.dragging_on_bar());
    }

    #[test]
    fn other_items_are_still_removed_by_pulling_them_off() {
        let mut app = app();
        for step in [Sorted::Start, Sorted::Away, Sorted::Drop] {
            assert!(!sort(&mut app, "machine", step).contains(&Effect::VoiceFloat));
        }
        assert_eq!(app.config.bar.left, [DISCORD, "quota"]);
    }

    #[test]
    fn moving_is_saved_once_on_release() {
        let mut app = app();
        let fx = moved(&mut app, [400, 300], true);
        assert_eq!(edits(&fx), [&Edit::DiscordPlace(Some([10, 300]))]);
        assert!(edits(&moved(&mut app, [600, 300], false)).is_empty());
        assert_eq!(app.voice_shown_at(), Some([600, 300]));
        // Capture lost: back to where it was, nothing to write.
        assert!(edits(&moved(&mut app, [10, 300], true)).is_empty());
        assert_eq!(app.voice_shown_at(), Some([10, 300]));
        let text = crate::config::edit("[discord]\nenabled = true\n", &Edit::DiscordPlace(Some([-5, 7]))).unwrap();
        assert_eq!(crate::config::parse(&text).unwrap().discord.floating, Some([-5, 7]));
        let text = crate::config::edit(&text, &Edit::DiscordPlace(None)).unwrap();
        assert_eq!(text, "[discord]\nenabled = true\n");
    }

    #[test]
    fn dropping_on_a_screen_without_a_bar_keeps_the_item_floating() {
        let mut app = app();
        app.config.bar.other_screens = false;
        app.config.bar.position = Edge::Top;
        moved(&mut app, [400, 300], true);
        moved(&mut app, [2000, -20], true);
        assert_eq!(app.voice_shown_at(), Some([1935, 15]));
    }

    #[test]
    fn released_over_the_bar_it_goes_back_on_every_edge() {
        // Pointer pushed into the edge in the middle of the first monitor, so the corner is off the screen.
        for (edge, at) in [
            (Edge::Top, [900, -20]),
            (Edge::Bottom, [900, 1059]),
            (Edge::Left, [-50, 500]),
            (Edge::Right, [1865, 500]),
        ] {
            let mut app = app();
            app.monitors.truncate(1);
            app.config.bar.position = edge;
            moved(&mut app, [900, 500], true);
            moved(&mut app, at, false);
            assert!(matches!(&app.pill, crate::app::Pill::Said(s) if s.contains("thanh")), "{edge:?}");
            let shown = app.voice_shown_at().unwrap();
            assert!(!app.voice_over_bar(shown), "{edge:?}: drawn beside the bar, not on it");
            let fx = moved(&mut app, at, true);
            assert!(!app.voice_floating(), "{edge:?}");
            assert_eq!(edits(&fx), [&Edit::DiscordPlace(None)]);
        }
        let mut app = app();
        app.config.bar.left.clear();
        app.config.bar.right.clear();
        moved(&mut app, [900, 500], true);
        act(&mut app, Action::VoiceDock);
        assert_eq!(app.config.bar.left, [DISCORD]);
    }

    #[test]
    fn it_stays_in_view_on_the_nearest_monitor() {
        let mut app = app();
        app.config.discord.floating = Some([4000, 700]);
        assert_eq!((app.voice_shown_at(), app.voice_monitor_at([4000, 700])), (Some([4365, 700]), 1));
        // That monitor is unplugged: back into view, the saved place stays for when it returns.
        let one = app.monitors[0].clone();
        let two = app.monitors[1].clone();
        let fx = app.on(2, Msg::Event(Event::Monitors(vec![one.clone()])));
        assert!(edits(&fx).is_empty());
        assert_eq!(app.voice_shown_at(), Some([1810, 700]));
        app.on(3, Msg::Event(Event::Monitors(vec![one, two])));
        assert_eq!(app.voice_shown_at(), Some([4365, 700]));
        // The strip of the bar follows the scale of its own monitor.
        let strip = |i| app.voice_split(i).0.h as f32;
        assert!((strip(1) - strip(0) * 1.5).abs() <= 1.0);
    }

    #[test]
    fn let_go_anywhere_it_rests_at_the_nearer_side() {
        let mut app = app();
        app.voice_size = [44, 120];
        for (at, x) in [([930, 400], 10), ([945, 400], 1920 - 44 - 10), ([1925, 400], 1935), ([4470, 400], 4480 - 44 - 15)] {
            moved(&mut app, at, true);
            assert_eq!(app.voice_shown_at(), Some([x, 400]), "{at:?}");
        }
        // More people: it grows away from the lower edge, and comes back when they leave.
        moved(&mut app, [100, 5000], true);
        assert_eq!(app.voice_shown_at(), Some([10, 1080 - 120 - 10]));
        app.voice_size[1] = 400;
        assert_eq!(app.voice_shown_at(), Some([10, 1080 - 400 - 10]));
        app.voice_size[1] = 120;
        assert_eq!(app.voice_shown_at(), Some([10, 1080 - 120 - 10]));
        // Beside a side bar, not under it.
        app.config.bar.position = Edge::Left;
        assert_eq!(app.voice_shown_at().unwrap()[0], app.voice_split(0).0.w + 10);
    }

    #[test]
    fn growth_keeps_the_saved_monitor_across_a_vertical_dpi_boundary() {
        let mut app = app();
        app.monitors = vec![mon(-1920, -1080, 1920, 1080, 2.), mon(-1920, 0, 1920, 1080, 1.)];
        app.config.discord.floating = Some([-1900, -90]);
        app.voice_size = [100, 500];
        assert_eq!(app.voice_shown_at(), Some([-1900, -520]));
        app.config.discord.floating = Some([i32::MAX, i32::MIN]);
        assert!(app.voice_shown_at().is_some());
    }

    #[test]
    fn it_shows_only_in_a_channel_and_while_discord_is_on() {
        let mut app = app();
        moved(&mut app, [400, 300], true);
        room(&mut app, false);
        assert_eq!(app.voice_shown_at(), None);
        room(&mut app, true);
        assert_eq!(app.voice_shown_at(), Some([10, 300]));
        app.config.discord.enabled = false;
        assert_eq!(app.voice_shown_at(), None);
    }
}
