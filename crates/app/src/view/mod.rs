//! What is needed to build the interface, and the pieces shared by the bar, pill, panel and cards.

pub mod ask;
pub mod bar;
pub mod billing;
pub mod cards;
mod coding;
pub mod control;
mod library;
pub mod drawer;
mod lyrics;
mod notice_pick;
pub use lyrics::lyrics;
mod math;
pub mod panel;
pub mod picker;
pub mod pill;
pub(crate) mod voice;
mod procs;
pub mod term;
pub mod settings;
pub mod snap;
pub mod sort;
pub mod start;
pub mod switch;
pub mod taskmgr;
mod widget;

use pilune_core::app::App;
use pilune_core::color::{BLACK, Color, Theme, WHITE};
use pilune_core::config::{Edge, Shape};
use pilune_core::data::{MonitorId, Net, Tool, TrayIcon, Volume};
use pilune_core::msg::Action;
use pilune_ui::Ink;
use pilune_ui::node::{Align, Key, Kind, Len, Motion, Node, icon, pic, row, stack, text};

pub(crate) use bar::{bar_wheel, dock_height, dock_reach, free_sides};
pub use bar::{ARROW, BELL, UNREAD, Cluster, DOCK_H, Span, apps_limit, bar, cluster, dock_pointer, lyric_room, movable, notch_bar, tray_key};
pub use cards::{card, menu, quotas};
pub use control::control;
pub use drawer::{BODY_KEY, panel_width};
pub use panel::{PANEL_RAD, PANEL_W, panel, panel_scale};
pub use pill::{LYRIC_W, NOTCH_RADIUS, PILL_GAP, SHOULDER_SZ, SIDE_PILL, TUCKED, pill, pill_body, pills_span, shoulders, side_pill};
pub use start::{START_SEARCH_W, START_W, start, start_width};
pub use switch::{switch, switch_marks};

/// The information needed to build the tree of the interface for one screen.
#[derive(Clone, Copy)]
pub struct Cx<'a> {
    pub app: &'a App,
    pub monitor: MonitorId,
    pub ink: &'a Ink,
    /// The height of the four columns of the music wave as a share, `0..=1`. `1.0` by default.
    pub wave: [f32; 4],
    /// The same for the voice of whoever speaks on Discord.
    pub voice_wave: [f32; 4],
    /// Where the pointer is on the app row, from the left edge of the first slot while the icons have their normal
    /// size.
    pub pointer: Option<f32>,
    /// The icon under the pointer may only grow to this size, so the app row does not run out of space, see
    /// [`dock_pointer`].
    pub zoom: f32,
    /// The pill with lyrics may be this wide without pushing a cluster away, see [`lyric_room`].
    pub lyric_room: f32,
    /// The most app slots on the bar for the current width. `None` works it out from the width of the screen.
    pub apps_cap: Option<usize>,
    pub preview_width: Option<f32>,
    /// Too little room for every cluster: the corner shows only the time.
    /// See [`bar::make_room`].
    pub tight: bool,
    /// Beside an open panel the date would cost the bar something, so the small pill goes without it.
    pub short_clock: bool,
    /// What is being drawn is at the bottom edge of the screen. By default that is the edge of the bar, see
    /// [`Cx::for_pill`].
    pub edge: Edge,
    /// The surface of the animated album cover that is ready for the main panel (`None` on the closed pill and on the
    /// model of the pill).
    pub video: Option<&'a pilune_ui::Surface>,
    pub art: Option<&'a pilune_ui::Surface>,
}

static FALLBACK_THEME: Theme = Theme {
    accent: Color::rgb(0x8ab4ff),
    accent_light: Color::rgb(0xbbd4ff),
    top: Color::rgb(0x202020),
    deep: Color::rgb(0x101010),
    backdrop: None,
    strip: None,
    thumb: None,
    surface: pilune_core::color::Surface::WALLPAPER_DEFAULT,
};

impl<'a> Cx<'a> {
    pub fn new(app: &'a App, monitor: MonitorId, ink: &'a Ink) -> Self {
        Self { app, monitor, ink, wave: [1.0; 4], voice_wave: [0.45, 1.0, 0.65, 0.85], pointer: None, zoom: f32::INFINITY, lyric_room: LYRIC_W, apps_cap: None, preview_width: None, tight: false, short_clock: false, edge: app.bar_edge(monitor), video: None, art: None }
    }

    pub fn thickness(&self) -> f32 {
        if self.edge.vertical() { f32::from(self.app.side_width()) } else { self.app.bar_height() }
    }

    pub fn bar_gap(&self) -> f32 {
        if self.notch() { 0. } else { f32::from(self.app.bar_style(true)) }
    }

    /// From the outer clusters to the left and right screen edges.
    pub fn side_gap(&self) -> f32 {
        if self.notch() { 8.0 } else { self.app.bar_side_gap() }
    }

    /// The Notch shape: the bar touches the edge of the screen. At the bottom it is the mirror image of the top.
    pub fn notch(&self) -> bool {
        self.app.config.pill.shape == Shape::Notch
    }

    pub fn below(&self) -> bool {
        self.edge == Edge::Bottom
    }

    /// The context to draw the pill and what opens from it.
    pub fn for_pill(&self) -> Self {
        Self { edge: self.app.config.pill_at(self.app.bar_edge(self.monitor)), ..*self }
    }

    /// The pill is at the other edge of the screen, not in the middle of the bar.
    pub fn apart(&self) -> bool {
        self.app.apart_on(self.monitor)
    }

    /// The app's icon at `size`, drawn from the source that stays sharp on this display.
    pub fn app_pic(&self, entry: &pilune_core::data::AppEntry, size: f32) -> Option<Node<Action>> {
        let scale = self.app.monitors.get(self.monitor).map_or(1.0, |m| m.scale);
        self.app.icon_at(entry, size * scale).map(|p| pic(p, size, size))
    }

    pub fn screen_w(&self) -> f32 {
        self.app.monitors.get(self.monitor).map_or(1920.0, |m| m.rect.w as f32 / m.scale)
    }

    pub fn screen_h(&self) -> f32 {
        self.app.monitors.get(self.monitor).map_or(1080.0, |m| m.rect.h as f32 / m.scale)
    }

    pub fn theme(&self) -> &Theme {
        self.app.themes.get(self.monitor).unwrap_or(&FALLBACK_THEME)
    }

    pub fn glass(&self) -> bool {
        self.app.glass()
    }

    pub fn menu_glass(&self) -> bool {
        self.app.menu_glass(self.monitor)
    }
}

/// Works out an FNV-1a key in a `const` context, exactly the same as [`Key::of`].
pub(crate) const fn key_const(name: &str) -> Key {
    let bytes = name.as_bytes();
    let mut h = 0xcbf2_9ce4_8422_2325_u64;
    let mut i = 0;
    while i < bytes.len() {
        h = (h ^ bytes[i] as u64).wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    Key(h)
}

/// How wide a node wants to be when nothing limits it.
fn node_width(cx: &Cx, node: &Node<Action>) -> f32 {
    pilune_ui::layout::layout(cx.ink, node, 4096.0, 4096.0).rect.w
}

fn item_count(n: usize) -> String {
    pilune_core::tf!("{} mục", "{} items" | "{} item" if n == 1, n)
}

/// Remove line breaks and join everything into one line, so it does not break the row.
pub fn single_line(s: &str) -> String {
    if !s.contains(['\n', '\r']) {
        return s.to_string();
    }
    s.split(['\r', '\n'])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A line of text that shrinks by itself and is cut with an ellipsis when there is not enough space.
pub fn ellipsis(s: impl AsRef<str>, size: f32, weight: u32) -> Node<Action> {
    text(single_line(s.as_ref()), size, weight)
}

/// Give ordinary buttons a press layer without changing layout or using translated labels as IDs.
/// Keep explicit keys, custom hover colours and controls that opt out of press feedback.
fn button_feedback(node: &mut Node<Action>, scope: Option<&str>) {
    // Long lists use the shared hover plate for press feedback instead of a surface per row.
    fn visit(n: &mut Node<Action>, scope: Option<&str>, index: &mut usize) {
        if n.press < 1.0 {
            n.hover.get_or_insert(WHITE.alpha(0.07));
            if n.key.is_none() && let Some(scope) = scope {
                n.key = Some(Key::at(scope, *index));
                n.motion = Motion::Jump;
            }
            *index += 1;
        }
        if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &mut n.kind {
            for child in kids {
                visit(child, scope, index);
            }
        }
    }
    visit(node, scope, &mut 0);
}

/// The shared small button (`.sm`, 28 px high, radius 9 px).
pub fn small_button(label: impl Into<String>, action: Action) -> Node<Action> {
    let label = label.into();
    row([text(&label, 13.0, 600)])
        .h(Len::Px(28.0))
        .pad(11.0, 0.0, 11.0, 0.0)
        .bg(WHITE.alpha(0.12))
        .hover(WHITE.alpha(0.18))
        .radius(9.0)
        .center()
        .button(label, action)
}

/// A small square icon button of 28×28 px (`.sm.sq1`).
pub fn icon_button(
    name: &'static str,
    icon_size: f32,
    label: impl Into<String>,
    action: Action,
) -> Node<Action> {
    row([icon(name, icon_size)])
        .size(28.0, 28.0)
        .bg(WHITE.alpha(0.12))
        .hover(WHITE.alpha(0.18))
        .radius(9.0)
        .center()
        .button(label, action)
}

/// The icon of an AI tool. A logo in one color uses its `m-` version, to be painted for its background.
pub fn tool_icon(tool: Tool) -> &'static str {
    match tool {
        Tool::Claude => "i-claude",
        Tool::Codex => "i-codex",
        Tool::Antigravity => "i-antigravity",
        Tool::Cursor => "m-cursor",
        Tool::CommandCode => "m-commandcode",
        Tool::OpenCode => "i-opencode",
        Tool::Other => "f-bot",
    }
}

/// The logo of an AI tool without a background (for the bar and the pill).
pub fn tool_logo(tool: Tool, size: f32) -> Node<Action> {
    let name = tool_icon(tool);
    let n = icon(name, size);
    if name.starts_with("i-") { n } else { n.color(WHITE) }
}

/// The logo of an AI tool in a rounded tile (`.lg` 27 px or `.lg.xl` 38 px, for the panel and cards).
pub fn tool_badge(tool: Tool, large: bool) -> Node<Action> {
    let (box_sz, rad, ic_sz) = if large { (38.0, 11.0, 25.0) } else { (27.0, 8.0, 19.0) };
    let (bg, inner) = match tool {
        Tool::Claude => (Color::rgb(0xd97757), icon("m-claude", ic_sz).color(WHITE)),
        Tool::Other => (WHITE.alpha(0.12), icon("f-bot", ic_sz).color(WHITE)),
        Tool::Cursor | Tool::CommandCode => (WHITE, icon(tool_icon(tool), ic_sz).color(BLACK)),
        _ => (WHITE, icon(tool_icon(tool), ic_sz)),
    };
    row([inner]).size(box_sz, box_sz).bg(bg).radius(rad).center()
}

/// The red bubble with the number of new messages, and its width.
fn count_bubble(count: usize) -> (Node<Action>, f32) {
    let (label, w) = match count {
        0..=9 => (count.to_string(), 14.0),
        10..=99 => (count.to_string(), 19.0),
        _ => ("99+".into(), 25.0),
    };
    (row([text(label, 10.0, 700).color(WHITE)]).size(w, 14.0).radius(7.0).bg(NEW_MARK).center(), w)
}

/// An icon with the number of new messages in its upper right corner. Takes [`NEW_MARK_ROOM`] more each way.
pub(crate) fn with_count(image: Node<Action>, size: f32, count: usize) -> Node<Action> {
    let side = size + NEW_MARK_ROOM;
    stack([
        row([image]).size(side, side).justify(Align::Center).align(Align::Center),
        row([count_bubble(count).0]).size(side, side).justify(Align::End).align(Align::Start),
    ])
    .size(side, side)
}

/// The same in a row of the bar: the bubble sticks out to the right, so that a long number leaves the icon visible.
pub(crate) fn with_count_beside(image: Node<Action>, size: f32, count: usize) -> Node<Action> {
    let (bubble, wide) = count_bubble(count);
    let (w, h) = (size + wide - 7.0, size + NEW_MARK_ROOM);
    stack([
        row([image]).size(w, h).justify(Align::Start).align(Align::Center),
        row([bubble]).size(w, h).justify(Align::End).align(Align::Start),
    ])
    .size(w, h)
}

pub(crate) const NEW_MARK_ROOM: f32 = 8.0;
/// Deeper than `BAD`, so that the white number on it is easy to see.
pub(crate) const NEW_MARK: Color = Color::rgb(0xe5322d);

/// The real tray icon of the app. A picture smaller than its tile keeps its size and is not enlarged. Without a picture
/// the tile stays empty.
pub(crate) fn tray_image(t: &TrayIcon, max: f32) -> Node<Action> {
    let Some(p) = &t.icon else {
        return Node::new(Kind::Space).size(max, max);
    };
    let (w, h) = (p.0.w as f32, p.0.h as f32);
    let s = (max / w).min(max / h).min(1.0);
    pic(p, w * s, h * s).color(WHITE)
}

/// The network icon for the state and the signal bars of the Wi-Fi.
pub fn wifi_icon(net: Net) -> &'static str {
    match net {
        Net::Wifi(4..) => "f-wifi-1",
        Net::Wifi(3) => "f-wifi-2",
        Net::Wifi(2) => "f-wifi-3",
        Net::Wifi(0..=1) => "f-wifi-4",
        Net::Ethernet => "f-globe",
        Net::Airplane => "f-airplane",
        Net::Offline => "f-wifi-off",
    }
}

/// The speaker icon for the volume and mute.
pub fn speaker_icon(vol: Volume) -> &'static str {
    if vol.muted || vol.level == 0 {
        "f-speaker-mute"
    } else if vol.level < 40 {
        "f-speaker-1"
    } else {
        "f-speaker-2"
    }
}

/// Text on the bar and on the resting pill, measured on Oriel: its digits are 9 px tall.
pub const BAR_TEXT: f32 = 13.0;

/// Text that keeps its size instead of moving to the type scale, for the bar and the pill.
pub(crate) mod exact {
    use super::{Action, Kind, Node, single_line};
    use pilune_ui::node::TextStyle;

    pub fn text(s: impl ToString, size: f32, weight: u32) -> Node<Action> {
        Node::new(Kind::Text(s.to_string(), TextStyle::exact(size, weight)))
    }

    pub fn ellipsis(s: impl AsRef<str>, size: f32, weight: u32) -> Node<Action> {
        text(single_line(s.as_ref()), size, weight)
    }
}

/// Make each digit a node with a key and [`Motion::Roll`], so only a digit that changes slides.
pub(crate) fn digits(prefix: &str, s: &str, size: f32, weight: u32, color: Color) -> Node<Action> {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let nodes: Vec<Node<Action>> = chars
        .into_iter()
        .enumerate()
        .map(|(i, ch)| {
            let n = exact::text(ch, size, weight).color(color);
            if ch.is_ascii_digit() {
                // Numbered from right to left, so the ones keep their key when the number gets more or fewer digits.
                n.key(Key::at(prefix, len - 1 - i), Motion::Roll)
            } else {
                n
            }
        })
        .collect();
    row(nodes).gap(0.0)
}

/// The same digits without the rolling. Loads change every second, and that much motion draws the eye.
pub(crate) fn still_digits(prefix: &str, s: &str, size: f32, weight: u32, color: Color) -> Node<Action> {
    let mut number = digits(prefix, s, size, weight, color);
    if let Kind::Row(kids) = &mut number.kind {
        for digit in kids {
            digit.motion = Motion::Jump;
        }
    }
    number
}

/// The rows `kids` of a long list, with empty room for those that are not in view. Its scroll bar is on the right.
pub(crate) fn rolling(rows: pilune_core::roll::Rows, kids: Vec<Node<Action>>, (w, h): (f32, f32), make: fn(pilune_ui::node::Scrolled) -> Action) -> Node<Action> {
    let room = |n: usize| cards::blank(Len::Px(1.0), n as f32 * rows.row_h);
    let mut all = Vec::with_capacity(kids.len() + 2);
    all.push(room(rows.start));
    all.extend(kids);
    all.push(room(rows.total - rows.end));
    pilune_ui::node::col(all).w(Len::Px(w)).h(Len::Px(h)).scroll_at(rows.at, rows.glide, make)
}

/// What the user did to a list, for its [`pilune_core::roll::Roll`].
pub(crate) fn rolled(how: pilune_ui::node::Scrolled) -> pilune_core::roll::Do {
    match how {
        pilune_ui::node::Scrolled::By { px, glide, max } => pilune_core::roll::Do::By { px, glide, max },
        pilune_ui::node::Scrolled::To(at) => pilune_core::roll::Do::To(at),
    }
}
