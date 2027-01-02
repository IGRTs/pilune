//! Builds the four clusters of the bar (computer, AI quotas, apps, status) and works out the place of each one.

use pilune_core::{t, tf};
use pilune_core::config::Edge;
use std::sync::{Arc, OnceLock};

use pilune_core::app::{BarItem, Pill};
use pilune_core::color::{BLACK, MUTED, OK, WARN, WHITE};
use pilune_core::config::{Magnify, group_key};
use pilune_core::data::{AppEntry, Battery, Bitmap, Pic, Quota, QuotaKind, QuotaState, Rect, TrayClick, TrayIcon, TrayId, Workspace};
use pilune_core::desks::Tile;
use pilune_core::msg::{Action, Card, ControlPage, Hot, Menu, Place, Tab};
use pilune_core::settings::{self, Part, Zone};
use pilune_core::tiling::Axis;
use pilune_core::widget::{WidgetId, chat, intern};
use pilune_ui::node::{Swell, Align, Fill, Gesture, Key, Kind, Len, Motion, Node, Shape, col, icon, pic, row, shape, stack};
use pilune_ui::{RectF, layout};

use super::pill::{LYRIC_ALONE_W, LYRIC_MAX_W, LYRIC_W};
use super::exact::text;
use super::{BAR_TEXT, Cx, digits, key_const, library, speaker_icon, tool_logo, widget, wifi_icon, with_count};

const FLOAT_H: f32 = 34.0;

const CLUSTER_GAP: f32 = 6.0;
/// The margin at both ends of a cluster in the Floating shape.
const PAD_X: f32 = 11.0;
/// Room beside the content of a button that lights up inside a cluster. What is left of [`PAD_X`] is as much as the plate
/// keeps from the top and the bottom of the cluster.
const PLATE_PAD: f32 = 7.0;
/// The Windows logo fills its whole box, so it is drawn smaller than the app icons, which have a margin of their own.
const START_LOGO: f32 = 0.8;
const TRAY_ICON_MAX: f32 = 16.0;
/// The app cluster keeps this many slots before it makes room for the other clusters on its side.
const MIN_APP_SLOTS: usize = 12;
/// The `Sort` group of single app icons (not group 0, which is for the clusters of the bar).
pub(crate) use pilune_core::msg::APP_SORT_GROUP;

/// The icon right under the pointer grows this many times.
const ZOOM: f32 = 1.65;
fn dock_step(cx: &Cx) -> f32 {
    if cx.edge.vertical() { side_step(cx) } else { slot_width(cx) }
}

/// An icon three slots or more away from the pointer keeps its normal size.
fn reach(cx: &Cx) -> f32 { 3.0 * dock_step(cx) }
/// The gap between the largest icons shrinks this much, so the cluster does not swell until it touches the pill.
const SQUEEZE: f32 = 6.0;
/// The row stays in place while icons grow, so they grow downwards and not past the top edge of the cluster.
const ZOOM_Y: f32 = 3.0;
/// The icon row is in a frame taller than the cluster, enough for the largest icon to hang out.
pub const DOCK_H: f32 = 54.0;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Cluster {
    Machine,
    Quota,
    Apps,
    Status,
    Project,
    GitHub,
    /// The left corner: a small picture of the wallpaper.
    Walls,
    /// A widget drawn with the common face, built in or from a plugin.
    Widget(WidgetId),
}

impl Cluster {
    /// The name in the `[bar]` section of the configuration.
    pub fn id(self) -> &'static str {
        match self {
            Cluster::Machine => "machine",
            Cluster::Quota => "quota",
            Cluster::Apps => "apps",
            Cluster::Status => "status",
            Cluster::Project => "project",
            Cluster::GitHub => "github",
            Cluster::Walls => "wallpaper",
            Cluster::Widget(id) => id,
        }
    }

    pub fn of(id: WidgetId) -> Self {
        const DRAWN: [Cluster; 7] = [
            Cluster::Machine,
            Cluster::Quota,
            Cluster::Apps,
            Cluster::Status,
            Cluster::Project,
            Cluster::GitHub,
            Cluster::Walls,
        ];
        DRAWN.into_iter().find(|c| c.id() == id).unwrap_or(Cluster::Widget(id))
    }

    /// Whether there is anything to show.
    pub(super) fn shows(self, cx: &Cx) -> bool {
        if !cx.app.cluster_enabled(cx.monitor, self.id()) {
            return false;
        }
        match self {
            Cluster::Quota => !visible_quotas(cx).is_empty(),
            Cluster::Project => cx.app.coding.project.is_some(),
            Cluster::GitHub => cx.app.coding.github.is_some() || !cx.app.coding.commits.days.is_empty(),
            Cluster::Walls => cx.theme().thumb.is_some(),
            Cluster::Widget("workspaces") => cx.app.workspaces.as_ref().is_some_and(|list| list.iter().any(|w| w.shown || !w.windows.is_empty())),
            Cluster::Widget(settings::CLOCK_ID) => !cx.edge.vertical() && super::pill::clock_pill(cx).is_some(),
            Cluster::Widget(id) => widget::has(cx, id),
            Cluster::Machine | Cluster::Apps | Cluster::Status => true,
        }
    }
}

/// The key of the arrow that opens the hidden tray, so the window layer knows where to drop the tray card.
pub const ARROW: Key = key_const("tray-arrow");

/// The notification icon, so its card opens below it.
pub const BELL: Key = key_const("bar-notices");
pub const UNREAD: Key = key_const("bar-notices-count");

/// The key of an icon pinned on the bar, so the window layer can tell the app where it is.
pub fn tray_key(id: TrayId) -> Key {
    Key::at("tray", id)
}

/// A 32 px high fading strip along the edge of the screen when the bar has the Notch shape.
pub fn notch_bar(cx: &Cx, screen_w: f32) -> Node<Action> {
    let theme = cx.theme();
    let fill = match &theme.strip {
        Some(p) => Fill::Pic(p[usize::from(cx.below())].clone()),
        None => Fill::Color(theme.surface.notch_strip),
    };
    Node::new(Kind::Space).size(screen_w, bar_h(cx)).fill(fill).wheel(bar_wheel)
}

pub(crate) fn bar_wheel(steps: i32) -> Action {
    wheel(None, steps)
}

fn wheel(id: Option<String>, steps: i32) -> Action {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_SHIFT};
    // SAFETY: Read the state of a key on the thread that handles the mouse event.
    unsafe {
        Action::BarWheel(id, steps, GetKeyState(i32::from(VK_CONTROL.0)) < 0, GetKeyState(i32::from(VK_SHIFT.0)) < 0)
    }
}

/// Build the interface tree of one cluster. It can be dragged from any point.
pub fn cluster(cx: &Cx, c: Cluster) -> Node<Action> {
    let mut n = body(cx, c).wheel(bar_wheel);
    // Dock magnification already follows the pointer and scales the icon on press.
    if c != Cluster::Apps || cx.pointer.is_none() || cx.app.config.dock.labels {
        super::button_feedback(&mut n, None);
    }
    movable(cx, n, c.id()).on(Gesture::Right, Action::Open(Place::Menu(Menu::Cluster(c.id()))))
}

/// Let `n` be dragged like cluster `id` on the bar, unless the bar is locked.
pub fn movable(cx: &Cx, n: Node<Action>, id: WidgetId) -> Node<Action> {
    if cx.app.config.bar.locked {
        return n;
    }
    n.sort(settings::code(id), Some(|id, step| Action::Settings(settings::Do::Sort { id, step, bar: true })))
}

fn body(cx: &Cx, c: Cluster) -> Node<Action> {
    if cx.edge.vertical() {
        let inner = match c {
            Cluster::Machine => cluster_machine(cx),
            Cluster::Quota => cluster_quota(cx),
            Cluster::Apps => cluster_apps(cx),
            Cluster::Status => cluster_status(cx),
            Cluster::Project => icon("k-code-bracket", 19.).button("Git", Action::Toggle(Place::Card(Card::Project))),
            Cluster::GitHub => icon("i-github", 20.).button("GitHub", Action::Toggle(Place::Card(Card::GitHub))),
            Cluster::Walls => library::walls_cluster(cx),
            Cluster::Widget("workspaces") => workspaces(cx),
            Cluster::Widget(id) => widget::cluster(cx, id).unwrap_or_else(|| row([])),
        };
        let (width, align) = if c == Cluster::Apps {
            (dock_height(cx), side_align(cx))
        } else { (cx.thickness(), Align::Center) };
        let mut node = col([inner]).align(align).w(Len::Px(width)).pad(0., 8., 0., 8.);
        if !cx.notch() {
            node = node.fill(Fill::Fade(vec![(0., cx.theme().top), (1., cx.theme().deep)])).radius(17.);
        }
        return node;
    }
    match c {
        Cluster::Machine => cluster_machine(cx),
        Cluster::Quota => cluster_quota(cx),
        Cluster::Apps => cluster_apps(cx),
        Cluster::Status => cluster_status(cx),
        Cluster::Project => island(cx, library::project_cluster(cx), PAD_X, 7.0),
        Cluster::GitHub => island(cx, library::github_cluster(cx), PAD_X, 7.0),
        Cluster::Walls => island(cx, library::walls_cluster(cx), library::wall_margin(cx), 4.0),
        Cluster::Widget("workspaces") => workspaces(cx),
        Cluster::Widget("discord") => super::voice::cluster(cx),
        Cluster::Widget(settings::CLOCK_ID) => super::pill::clock_pill(cx).unwrap_or_else(|| row([])),
        Cluster::Widget(id) => island(cx, widget::cluster(cx, id).unwrap_or_else(|| row([])), widget::margin(cx, id, PAD_X), 7.0),
    }
}

/// The width of the app cluster at rest with `visible` app slots out of `total` apps.
fn apps_width(cx: &Cx, pad: f32, total: usize, visible: usize) -> f32 {
    let slots = 1 + visible + usize::from(visible < total);
    2.0 * pad + slots as f32 * slot_width(cx)
}

/// The most app slots that fit in the width `room` (with space for the Windows logo, and for the "…" button when not
/// all are shown).
fn fit_apps(cx: &Cx, pad: f32, total: usize, room: f32) -> usize {
    if room + 0.01 >= apps_width(cx, pad, total, total) {
        return total;
    }
    let slots = ((room + 0.01 - 2.0 * pad) / slot_width(cx)).floor().max(0.0) as usize;
    slots.saturating_sub(2).min(total)
}

/// `cx` with less in it when that saves a cluster its place: next to an open panel the corner goes without
/// the date.
pub(crate) fn make_room<'a>(cx: &Cx<'a>, screen_w: f32, pill: Span) -> Cx<'a> {
    let panel = cx.app.open.as_ref().is_some_and(|o| o.monitor == cx.monitor && matches!(o.place, Place::Panel(_)));
    let can = !cx.edge.vertical() && panel && !cx.apart();
    let tight = Cx { tight: true, ..*cx };
    let count = |cx: &Cx| bar(&Cx { pointer: None, apps_cap: None, ..*cx }, screen_w, pill).len();
    if can && count(&tight) > count(cx) { tight } else { Cx { ..*cx } }
}

/// How far the pill, with what stands beside it, reaches from the middle of the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub left: f32,
    pub right: f32,
}

impl Span {
    /// Something `w` wide in the middle. Rounded up, so no cluster ever touches it.
    pub fn even(w: f32) -> Span {
        Span::beside(w, 0.0)
    }

    /// The same, with `side` more to the right of it.
    pub fn beside(w: f32, side: f32) -> Span {
        Span { left: w.ceil() * 0.5, right: w.ceil() * 0.5 + side.ceil() }
    }

    pub(crate) fn wider(self, by: f32) -> Span {
        Span { left: self.left + by, right: self.right + by }
    }

    fn max(self, other: Span) -> Span {
        Span { left: self.left.max(other.left), right: self.right.max(other.right) }
    }

    /// Where it starts and ends on a bar this long.
    fn on(self, length: f32) -> (f32, f32) {
        (length * 0.5 - self.left, length * 0.5 + self.right)
    }
}

/// Work out how many app slots are shown from the space that is left. The app cluster keeps 12 slots (and every pinned
/// app) before other clusters are looked at. When space is short, unpinned apps past 12 go into the "…" button first,
/// and only then other clusters are hidden.
pub fn apps_limit(cx: &Cx, screen_w: f32, pill: Span) -> usize {
    if cx.edge.vertical() { return side_layout(cx).0; }
    app_space(cx, screen_w, pill).0
}

fn app_space(cx: &Cx, screen_w: f32, pill: Span) -> (usize, f32) {
    // The music pill gets narrower with the track title, but a new track must not change the number of app icons.
    let pill = if matches!(cx.app.pill, Pill::Media(_)) { pill.max(Span::beside(LYRIC_W, super::pill::side_room(cx))) } else { pill };
    let apps_list = cx.app.slots_on(cx.monitor);
    let total = apps_list.len();
    if total == 0 { return (0, 0.); }
    let fit = |room: f32| {
        let cap = fit_apps(cx, apps_pad(cx), total, room);
        let leftover = room - apps_width(cx, apps_pad(cx), total, total);
        (cap, leftover.max(0.))
    };
    let bar_h = bar_h(cx);
    let pad = apps_pad(cx);
    let main = Cluster::Apps;
    let Some(zone) = zone_of(cx, main) else { return (MIN_APP_SLOTS.min(total), 0.) };
    let still = Cx { pointer: None, apps_cap: None, ..*cx };
    let least = apps_width(cx, pad, total, apps_kept(cx, &apps_list));
    let width = |c: Cluster| CLUSTER_GAP + measure_still(&still, c, screen_w, bar_h);
    let ends = ends(&still, screen_w, pill, least);
    // Clusters that keep their room, then the ones that give way to the apps.
    let (room, kept, after): (f32, Vec<Cluster>, Vec<Cluster>) = if cx.apart() {
        let row = near(&still, Zone::Left).into_iter().chain(near(&still, Zone::Right)).collect();
        (ends.from.max(0.0), ends.left.iter().chain(&ends.right).copied().collect(), row)
    } else {
        let left = matches!(zone, Zone::LeftEdge | Zone::Left);
        let (edge, inside, room) = if left { (&ends.left, Zone::Left, ends.from) } else { (&ends.right, Zone::Right, ends.to) };
        let taken: f32 = edge.iter().map(|&c| if c == main { CLUSTER_GAP + least } else { width(c) }).sum();
        let mut kept = edge.clone();
        kept.extend(beside_pill(&still, inside, screen_w, room - taken, least));
        (room, kept, vec![])
    };
    let used: f32 = kept.into_iter().filter(|&c| c != main).map(width).sum();
    let rem = (room - used).max(0.0);
    let mut after_used = 0.0;
    for c in after.into_iter().filter(|&c| c != main) {
        let need = width(c);
        if least + after_used + need > rem + 0.01 {
            // In one centered row a smaller cluster further on may still fit.
            if cx.apart() { continue; }
            break;
        }
        after_used += need;
    }
    fit((rem - after_used).max(0.0))
}

/// The place of a cluster, `None` when it is not on the bar or stands in the corner by default.
fn zone_of(cx: &Cx, c: Cluster) -> Option<Zone> {
    cx.app.config.bar.zone_of(c.id())
}

/// Clusters of one place that have something to show, from left to right.
fn near(cx: &Cx, zone: Zone) -> Vec<Cluster> {
    let list = Zone::ALL.into_iter().zip(cx.app.config.bar.zones()).find(|(z, _)| *z == zone).map(|(_, l)| l);
    let all = list.into_iter().flatten().map(|id| Cluster::of(intern(id)));
    all.filter(|c| c.shows(cx)).collect()
}

/// The clusters next to the pill that fit in `room`. The outermost give way first, but never the main cluster,
/// which needs at least `least`, or the status cluster.
fn beside_pill(cx: &Cx, zone: Zone, screen_w: f32, room: f32, least: f32) -> Vec<Cluster> {
    let main = Cluster::Apps;
    let mut list = near(cx, zone);
    let width = |c: Cluster| CLUSTER_GAP + if c == main { least } else { measure_still(cx, c, screen_w, bar_h(cx)) };
    while list.iter().map(|&c| width(c)).sum::<f32>() > room + CLUSTER_GAP + 0.01 {
        let stays = |c: &Cluster| *c == main || *c == Cluster::Status;
        let at = if zone == Zone::Left { list.iter().position(|c| !stays(c)) } else { list.iter().rposition(|c| !stays(c)) };
        let Some(at) = at else { break };
        list.remove(at);
    }
    list
}

/// What stands at the two screen edges, and the room on each side of the pill for everything there.
struct Ends {
    left: Vec<Cluster>,
    right: Vec<Cluster>,
    /// Room left of the pill from the edge, or of the whole bar when the pill is elsewhere.
    from: f32,
    /// Room right of the pill up to the status cluster or the edge.
    to: f32,
}

/// `least` is what the main cluster needs. When a side is full, the clusters at its edge give way from the inside,
/// but never the main cluster or the status cluster.
fn ends(cx: &Cx, screen_w: f32, pill: Span, least: f32) -> Ends {
    let (edge, main) = (cx.side_gap(), Cluster::Apps);
    let width = |c: Cluster| CLUSTER_GAP + if c == main { least } else { measure_still(cx, c, screen_w, bar_h(cx)) };
    let corner = zone_of(cx, Cluster::Status).is_none();
    let status = if corner { width(Cluster::Status) } else { 0.0 };
    let (start, end) = pill.wider(if cx.notch() { 13.0 } else { 14.0 }).on(screen_w);
    let (before, after) = ((start - edge).max(0.0), (screen_w - end - edge).max(0.0));
    let (from, to) = if cx.apart() { (screen_w - 2.0 * edge - status, 0.0) } else { (before, (after - status).max(0.0)) };
    let fits = |zone: Zone, inside: Zone, room: f32| {
        let mut list = near(cx, zone);
        // The main cluster keeps its room when it stands next to the pill on this side.
        let other = |z: Zone| zone_of(cx, main) == Some(z);
        let taken = if other(inside) || cx.apart() && !other(zone) { least + CLUSTER_GAP } else { 0.0 };
        // The gap after the last cluster is not needed.
        while list.iter().map(|&c| width(c)).sum::<f32>() + taken > room + CLUSTER_GAP + 0.01 {
            let stays = |c: &Cluster| *c == main || *c == Cluster::Status;
            let at = if zone == Zone::LeftEdge { list.iter().rposition(|c| !stays(c)) } else { list.iter().position(|c| !stays(c)) };
            let Some(at) = at else { break };
            list.remove(at);
        }
        list
    };
    let left = fits(Zone::LeftEdge, Zone::Left, from);
    let used = if cx.apart() { left.iter().map(|&c| width(c)).sum() } else { 0.0 };
    let right = fits(Zone::RightEdge, Zone::Right, if cx.apart() { from - used } else { to });
    Ends { left, right, from, to }
}

/// The slots that never give way to other clusters: every pinned app and group, at least [`MIN_APP_SLOTS`].
fn apps_kept(cx: &Cx, items: &[BarItem<'_>]) -> usize {
    let pins = cx.app.config.apps.pinned.as_deref().unwrap_or(&[]);
    let pinned = items.iter().filter(|i| i.is_pinned(pins)).count();
    pinned.max(MIN_APP_SLOTS).min(items.len())
}

/// A bar without a pill in the middle: the clusters stand together in one row in the middle of the screen, like the
/// Dock.
fn joined(cx: &Cx, screen_w: f32) -> Vec<(Cluster, RectF)> {
    let (y, h) = (cx.bar_gap(), bar_h(cx));
    let edge = cx.side_gap();
    let place = |c, x, w| (c, RectF { x, y, w, h });
    let width = |c: Cluster| layout(cx.ink, &cluster(cx, c), screen_w, h).rect.w;
    let (left, right) = (near(cx, Zone::Left), near(cx, Zone::Right));
    let (mut out, from, to) = edges(cx, screen_w, Span::even(screen_w), y);
    let mut middle = left.len();
    let mut row: Vec<(Cluster, f32)> =
        left.into_iter().chain(right).map(|c| (c, measure_still(cx, c, screen_w, h))).collect();
    let total = |row: &[(Cluster, f32)]| row.iter().map(|c| c.1 + CLUSTER_GAP).sum::<f32>() - CLUSTER_GAP;
    // When space is short, drop clusters from the outside, first on the wider side. The app row and the status cluster
    // stay the longest.
    while row.len() > 1 && total(&row) > to - from + 0.01 {
        let stays = |c: &(Cluster, f32)| c.0 == Cluster::Apps || c.0 == Cluster::Status;
        let wider_left = total(&row[..middle]) >= total(&row[middle..]);
        let (first, last) = (row.iter().position(|c| !stays(c)), row.iter().rposition(|c| !stays(c)));
        let at = match (first, last) {
            (Some(a), Some(b)) => if wider_left && a < middle { a } else { b },
            _ => row.len() - 1,
        };
        row.remove(at);
        middle -= usize::from(at < middle);
    }
    let whole = total(&row);
    let mut x = ((screen_w - whole) * 0.5).clamp(from, (to - whole).max(from));
    for (c, w) in row {
        out.push(place(c, x, w));
        x += w + CLUSTER_GAP;
    }
    if !out.iter().any(|p| p.0 == Cluster::Status) {
        let w = width(Cluster::Status);
        out.push(place(Cluster::Status, screen_w - edge - w, w));
    }
    out.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    out
}

/// What the main cluster needs before the clusters around it have to give way.
fn main_least(cx: &Cx) -> f32 {
    let apps = cx.app.slots_on(cx.monitor);
    let total = apps.len();
    apps_width(cx, apps_pad(cx), total, apps_kept(cx, &apps))
}

/// The clusters at both screen edges, and where the room between them starts and ends.
/// The status cluster in its default corner is counted but not placed.
fn edges(cx: &Cx, screen_w: f32, pill: Span, y: f32) -> (Vec<(Cluster, RectF)>, f32, f32) {
    let (edge, h) = (cx.side_gap(), bar_h(cx));
    let least = main_least(cx);
    let ends = ends(&Cx { apps_cap: None, ..*cx }, screen_w, pill, least);
    let width = |c: Cluster| layout(cx.ink, &cluster(cx, c), screen_w, h).rect.w;
    let mut out = vec![];
    let mut from = edge;
    // Nothing goes over the pill, however narrow the screen is.
    let (inner, outer) = if cx.apart() { (screen_w, 0.0) } else { pill.on(screen_w) };
    for c in ends.left {
        let w = width(c);
        if from + w > inner { break; }
        out.push((c, RectF { x: from, y, w, h }));
        from += w + CLUSTER_GAP;
    }
    let mut to = screen_w - edge;
    if zone_of(cx, Cluster::Status).is_none() {
        to -= width(Cluster::Status) + CLUSTER_GAP;
    }
    for c in ends.right.into_iter().rev() {
        let w = width(c);
        if to - w < outer { break; }
        to -= w;
        out.push((c, RectF { x: to, y, w, h }));
        to -= CLUSTER_GAP;
    }
    (out, from, to)
}

/// Work out the place of each cluster. It drops clusters that do not fit and never puts one over the pill.
///
/// `pill` is the place of [`super::pill`] and the small pill beside it. In the Notch shape it already has both 9 px
/// curved shoulders.
pub fn bar(cx: &Cx, screen_w: f32, pill: Span) -> Vec<(Cluster, RectF)> {
    if cx.edge.vertical() { return side_layout(cx).1; }
    let cap = cx.apps_cap.unwrap_or_else(|| apps_limit(cx, screen_w, pill));
    let cx = &Cx { apps_cap: Some(cap), ..*cx };
    // Which clusters are there is decided with the icons at rest. With magnified icons the app row would lose its place
    // as soon as the pointer touches it.
    let mut out = still(&Cx { pointer: None, ..*cx }, screen_w, pill);
    align_apps(cx, &mut out, screen_w, pill);
    spread(cx, &mut out, cx.pointer);

    out
}

fn spread(cx: &Cx, out: &mut [(Cluster, RectF)], pointer: Option<f32>) {
    let apps = out.iter().find(|p| p.0 == Cluster::Apps).map(|p| p.1);
    if let (Some(p), Some(apps)) = (pointer, apps) {
        // The app row grows to both sides around the pointer, and the clusters on its side move along.
        let most = zoom_most(cx);
        let (before, after) = (push(cx, p, most), push(cx, apps.w - 2.0 * apps_pad(cx) - p, most));
        let moving = beside_apps(cx);
        for (c, r) in out.iter_mut().filter(|p| moving(p)) {
            r.x += if r.x > apps.x { after } else { -before };
            if *c == Cluster::Apps {
                r.w += before + after;
            }
        }
    }
}

/// Which clusters move when the app row grows: those in the same part of the bar that are not fixed in a corner.
pub(crate) fn beside_apps<'a>(cx: &'a Cx) -> impl Fn(&(Cluster, RectF)) -> bool + 'a {
    // Without the pill between them, both places next to it are one row.
    let place = |c| zone_of(cx, c).map(|z| if cx.apart() && z == Zone::Right { Zone::Left } else { z });
    let same = place(Cluster::Apps);
    move |(c, _)| same.is_some() && place(*c) == same
}

/// How much the app row can grow to each side without touching the pill, a cluster in the corner or the edge of the
/// screen.
fn dock_room(cx: &Cx, screen_w: f32, pill: Span, places: &[(Cluster, RectF)], apps: RectF) -> f32 {
    let moving = beside_apps(cx);
    let group = || places.iter().filter(|p| moving(p)).map(|p| p.1);
    let first = group().map(|r| r.x).fold(apps.x, f32::min);
    let last = group().map(|r| r.x + r.w).fold(apps.x + apps.w, f32::max);
    let edge = cx.side_gap();
    let (mut from, mut to) = (edge, screen_w - edge);
    for (_, r) in places.iter().filter(|p| !moving(p)) {
        if r.x > last {
            to = to.min(r.x - CLUSTER_GAP);
        } else if r.x + r.w < first {
            from = from.max(r.x + r.w + CLUSTER_GAP);
        }
    }
    if !cx.apart() {
        // On the side of the pill a narrow gap is enough, as when the app row stands right beside it.
        let (left, right) = pill.on(screen_w);
        if apps.x > screen_w * 0.5 { from = from.max(right + 0.5) } else { to = to.min(left - 0.5) }
    }
    (first - from).min(to - last).max(0.0)
}

/// The place of each cluster while the icons have their normal size.
fn still(cx: &Cx, screen_w: f32, pill: Span) -> Vec<(Cluster, RectF)> {
    if cx.apart() {
        return joined(cx, screen_w);
    }
    let notch = cx.notch();
    let bar_y = cx.bar_gap();
    let bar_h = bar_h(cx);
    let edge = cx.side_gap();
    // In the Notch shape the body of the pill and a cluster are 22 px apart. Without the 9 px shoulder that leaves 13
    // px.
    let pill_gap = if notch { 13.0 } else { 14.0 };

    // Rounded up to match the whole `offsetWidth` of the mockup and to keep the cluster off the edge of the pill.
    let (pill_left, pill_right) = pill.on(screen_w);

    let measure = |c| measure_still(cx, c, screen_w, bar_h);
    let (at_edges, from, to) = edges(cx, screen_w, pill, bar_y);

    // From the pill outwards. When a cluster does not fit, it and those further out are hidden.
    let mut left = pill_left - pill_gap;
    let mut out = vec![];
    // Whoever fits is decided by the least the main cluster needs, as when its size was chosen.
    let row = |zone, room| beside_pill(&Cx { apps_cap: None, ..*cx }, zone, screen_w, room, main_least(cx));
    let beside = row(Zone::Left, pill_left - pill_gap - from);
    for c in beside.into_iter().rev() {
        let w = measure(c);
        let x = left - w;
        if x < from - 0.01 {
            break;
        }
        out.push((c, RectF { x, y: bar_y, w, h: bar_h }));
        left = x - CLUSTER_GAP;
    }
    // Returned in order from left to right.
    out.reverse();

    let sw = measure(Cluster::Status);
    let sx = (screen_w - edge - sw).max(pill_right + pill_gap);
    let status_w = sw.min((screen_w - sx).max(0.0));
    let mut right = pill_right + pill_gap;
    for c in row(Zone::Right, to - pill_right - pill_gap) {
        let w = measure(c);
        if right + w > to + 0.01 {
            break;
        }
        out.push((c, RectF { x: right, y: bar_y, w, h: bar_h }));
        right += w + CLUSTER_GAP;
    }
    out.extend(at_edges);
    // The status cluster never goes away: by default, or when there is no room where it was dragged to, it is in the
    // right corner.
    if !out.iter().any(|p| p.0 == Cluster::Status) {
        // Drop the right clusters that would overlap the right corner when the screen is too narrow.
        out.retain(|(c, r)| *c == Cluster::Status || r.x + r.w + CLUSTER_GAP <= sx + 0.01 || r.x < pill_left);
        out.push((Cluster::Status, RectF { x: sx, y: bar_y, w: status_w, h: bar_h }));
    }
    out.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
    out
}

/// Free room on both sides of the row next to the pill, which reaches at least as far as `pill`.
pub(crate) fn free_sides(cx: &Cx, places: &[(Cluster, RectF)], screen_w: f32, pill: Span) -> (f32, f32) {
    let margin = if cx.notch() { 14.0 } else { cx.side_gap() };
    let middle = screen_w * 0.5;
    let (mut first, mut last) = pill.on(screen_w);
    let (mut from, mut to) = (margin, screen_w - margin);
    for (c, r) in places {
        if matches!(zone_of(cx, *c), Some(Zone::Left | Zone::Right)) {
            (first, last) = (first.min(r.x), last.max(r.x + r.w));
        } else if r.x < middle {
            from = from.max(r.x + r.w + CLUSTER_GAP);
        } else {
            to = to.min(r.x - CLUSTER_GAP);
        }
    }
    (first - from, to - last)
}

/// How wide the pill can get while every shown cluster still fits, even with a magnified app row.
pub fn lyric_room(cx: &Cx, screen_w: f32) -> f32 {
    if cx.edge.vertical() { return LYRIC_MAX_W.min(screen_w - 2. * (cx.thickness() + cx.bar_gap())); }
    if cx.apart() {
        return LYRIC_ALONE_W.min((screen_w * 0.6).floor());
    }
    // The small pill beside the lyrics needs its room too.
    let base = Span::beside(LYRIC_W, super::pill::side_room(cx));
    let spare = |places: &[(Cluster, RectF)]| {
        let (left, right) = free_sides(cx, places, screen_w, base.wider(14.0));
        left.min(right)
    };
    let calm = bar(&Cx { pointer: None, ..*cx }, screen_w, base);
    let mut free = spare(&calm);
    if let Some(&(_, apps)) = calm.iter().find(|p| p.0 == Cluster::Apps) {
        // The same row at rest, only the part that moves with the pointer is different.
        let mut moved = calm.clone();
        for x in [0.0, apps.w * 0.5, apps.w] {
            moved.copy_from_slice(&calm);
            spread(cx, &mut moved, Some(x));
            free = free.min(spare(&moved));
        }
    }
    (LYRIC_W + 2.0 * free.max(0.0)).floor().min(LYRIC_MAX_W)
}

/// The width of a cluster while the pointer is not on the app row.
fn measure_still(cx: &Cx, c: Cluster, screen_w: f32, bar_h: f32) -> f32 {
    // Unlabelled slots have fixed widths. Avoid building the entire dock just to measure it.
    if c == Cluster::Apps && !cx.app.config.dock.labels && let Some(cap) = cx.apps_cap {
        let total = cx.app.slots_on(cx.monitor).len();
        return apps_width(cx, apps_pad(cx), total, cap.min(total));
    }
    let still = Cx { pointer: None, ..*cx };
    layout(cx.ink, &cluster(&still, c), screen_w, bar_h).rect.w
}

fn apps_pad(cx: &Cx) -> f32 {
    if cx.notch() { 2.5 } else { 6.5 }
}

/// The value for [`Cx::pointer`] when the pill has this width. With it comes the largest zoom that fits the space
/// around the app row.
pub fn dock_pointer(cx: &Cx, screen_w: f32, pill: Span) -> Option<(f32, f32)> {
    if cx.app.sorting.is_some() || cx.app.app_sorting.is_some() {
        return None;
    }
    let dock = cx.app.dock.filter(|d| d.monitor == cx.monitor)?;
    let x = dock.x? as f32;
    if cx.app.config.dock.magnify == Magnify::Off || cx.app.config.dock.labels {
        return None;
    }
    let places = bar(&Cx { pointer: None, ..*cx }, screen_w, pill);
    let apps = places.iter().find(|p| p.0 == Cluster::Apps)?.1;
    // The reverse of `push`: each side grows by `most * REACH / 2` at most.
    let most = dock_room(cx, screen_w, pill, &places, apps) / (reach(cx) * 0.5);
    Some((x - apps.x - apps_pad(cx), 1.0 + (SQUEEZE + most * slot_width(cx)) / cx.app.bar_icon()))
}

/// The icon right under the pointer grows this many times.
fn zoom_most(cx: &Cx) -> f32 {
    zoom_wanted(cx).min(cx.zoom)
}

fn zoom_wanted(cx: &Cx) -> f32 {
    if cx.app.config.dock.magnify == Magnify::Medium { 1.0 + (ZOOM - 1.0) * 0.55 } else { ZOOM }
}

/// The zoom of an icon whose center is `away` from the pointer, like the Dock of macOS.
fn icon_zoom(cx: &Cx, away: f32, most: f32) -> f32 {
    let t = (away / reach(cx)).clamp(-1., 1.);
    1.0 + cx.app.dock_progress() * (most - 1.0) * (0.5 + 0.5 * (std::f32::consts::PI * t).cos())
}

/// A point that is `away` from the pointer moves this much further out. It is the sum of the growth from the pointer to
/// there, so the slots always touch.
fn push(cx: &Cx, away: f32, zoom: f32) -> f32 {
    use std::f32::consts::{PI, TAU};
    let reach = reach(cx);
    let t = away.clamp(-reach, reach);
    let most = (cx.app.bar_icon() * (zoom - 1.0) - SQUEEZE) / dock_step(cx);
    let most = if cx.edge.vertical() { most.max(0.) } else { most };
    cx.app.dock_progress() * most * (t * 0.5 + reach / TAU * (PI * t / reach).sin())
}

/// How far a big icon reaches past its place, away from the edge of the screen.
fn growth(cx: &Cx, zoom: f32) -> f32 {
    ((bar_h(cx) + cx.app.bar_icon()) * 0.5 - ZOOM_Y) * (zoom - 1.0).max(0.0)
}

/// The foot of the apps on the bar hangs down around the icons that have grown, `w` wide with them. So they keep the
/// space they have at rest.
pub(crate) fn swell(cx: &Cx, w: f32) -> Option<Swell> {
    const STEPS: usize = 48;
    let p = cx.pointer.filter(|_| !cx.edge.vertical() && !cx.notch() && !cx.app.config.dock.labels)?;
    let (pad, most) = (apps_pad(cx), zoom_most(cx));
    if most <= 1.0 { return None; }
    let before = push(cx, p, most);
    // At rest it is as wide as this, since both sides moved by what the icons between them grew.
    let mut rest = w - before;
    for _ in 0..12 { rest = w - before - push(cx, rest - 2.0 * pad - p, most); }
    let foot = (0..=STEPS).map(|i| {
        let x = rest * i as f32 / STEPS as f32 - pad;
        ((x + pad + before + push(cx, x - p, most)).clamp(0.0, w), growth(cx, icon_zoom(cx, x - p, most)))
    }).collect();
    Some(Swell { up: cx.below(), foot })
}

fn island(cx: &Cx, content: Node<Action>, pad_x_float: f32, pad_x_notch: f32) -> Node<Action> {
    island_ends(cx, content, (pad_x_float, pad_x_notch), (pad_x_float, pad_x_notch))
}

/// The same with its own space at each end: on the floating bar, then on the notch.
pub(super) fn island_ends(cx: &Cx, content: Node<Action>, left: (f32, f32), right: (f32, f32)) -> Node<Action> {
    if cx.edge.vertical() { return content; }
    let notch = cx.notch();
    if notch {
        content.h(Len::Px(bar_h(cx))).pad(left.1, 0.0, right.1, 0.0)
    } else {
        let theme = cx.theme();
        let h = bar_h(cx);
        content
            .h(Len::Px(h))
            .pad(left.0, 0.0, right.0, 0.0)
            .fill(Fill::Fade(vec![(0.0, theme.top), (1.0, theme.deep)]))
            .radius(cx.app.bar_radius())
    }
}

/// How far the running mark is from the bottom of the cluster. At the edge of the screen it keeps a little space, so
/// the bezel does not swallow it.
fn indicator(cx: &Cx, ind: Node<Action>, length: f32) -> Node<Action> {
    if cx.edge.vertical() {
        let align = if cx.edge == Edge::Left { Align::Start } else { Align::End };
        return row([ind.size(2.5, length)]).align(Align::Center).justify(align).pad(2., 0., 2., 0.);
    }
    row([ind]).justify(Align::Center).align(Align::End).pad(0., 0., 0., indicator_pad(cx))
}

fn indicator_pad(cx: &Cx) -> f32 {
    match (cx.notch(), cx.below()) {
        (true, false) => 0.0,
        (false, _) => 1.0,
        (true, true) => 1.5,
    }
}

fn slot_width(cx: &Cx) -> f32 {
    cx.app.bar_icon() + f32::from(cx.app.icon_spacing())
}

/// Where what opens from an icon begins, counted from the bar's edge. Icons that grow need more room.
pub(crate) fn dock_reach(cx: &Cx) -> f32 {
    let grown = if cx.app.config.dock.magnify == Magnify::Off { 0.0 } else { growth(cx, zoom_wanted(cx)) };
    // Close to the drop that hangs from the icon, and still in reach of the bar when that is gone.
    bar_h(cx) + (grown + 2.).max(8.)
}

pub(crate) fn dock_height(cx: &Cx) -> f32 {
    if cx.edge.vertical() { return side_extent(cx, ZOOM).ceil(); }
    (bar_h(cx) + (bar_h(cx) + cx.app.bar_icon()) * 0.5 * (ZOOM - 1.)).ceil().max(DOCK_H)
}

fn bar_h(cx: &Cx) -> f32 {
    cx.app.bar_height()
}

fn cluster_machine(cx: &Cx) -> Node<Action> {
    let s = cx.app.sample;
    let shown = cx.app.bar_parts("machine").into_iter().filter(|p| p.1);
    let items = shown.map(|(part, _)| {
        let (card, name, image, value) = match part {
            Part::Machine(Tab::Gpu) => (Card::Machine(Tab::Gpu), "GPU", "k-gpu", s.gpu.unwrap_or(0)),
            Part::Machine(Tab::Ram) => (Card::Machine(Tab::Ram), "RAM", "k-ram", s.ram.percent().min(100)),
            Part::Disk => (Card::Widget("disks"), t!("Ổ đĩa", "Disk"), "k-database", cx.app.widgets.machine.disk_busy.unwrap_or(0)),
            _ => (Card::Machine(Tab::Cpu), "CPU", "k-cpu", s.cpu),
        };
        if cx.edge.vertical() {
            return col([icon(image, 16.), text(format!("{value}%"), 11., 600).color(WHITE)])
                .align(Align::Center).button(name, Action::Toggle(Place::Card(card)));
        }
        row([icon(image, 16.0), percent(cx, &format!("bar-{name}"), value)])
            .h(Len::Px(bar_h(cx)))
            .gap(6.0)
            .pad(PLATE_PAD, 0.0, PLATE_PAD, 0.0)
            .button(name, Action::Toggle(Place::Card(card)))
    });
    let items = items.collect::<Vec<_>>();
    // The space between two values belongs to their buttons, so the plate under the pointer has room around its content.
    let items = if cx.edge.vertical() { col(items).align(Align::Center).gap(6.) } else { row(items) };
    island(cx, items, PAD_X - PLATE_PAD, 0.0)
}

/// A value below 10 keeps an invisible tens digit, so the units digit stays put when the value crosses 10
/// instead of sliding over the digit that is fading out.
fn percent(cx: &Cx, prefix: &str, value: u8) -> Node<Action> {
    let mut node = super::still_digits(prefix, &format!("{value:02}%"), BAR_TEXT, 600, WHITE);
    if value < 10
        && let Kind::Row(kids) = &mut node.kind
    {
        kids[0].color = Some(WHITE.alpha(0.0));
    }
    if value > 99 {
        return node;
    }
    thread_local! {
        static WIDTH: std::cell::Cell<(u32, f32)> = const { std::cell::Cell::new((u32::MAX, 0.0)) };
    }
    let weight = pilune_ui::text::effective_weight(600);
    let w = WIDTH.with(|cell| {
        let (cached_weight, cached_w) = cell.get();
        if cached_weight == weight {
            cached_w
        } else {
            let measured = layout(cx.ink, &digits("", "88%", BAR_TEXT, 600, WHITE), 200.0, FLOAT_H).rect.w;
            cell.set((weight, measured));
            measured
        }
    });
    node.w(Len::Px(w))
}

fn visible_quotas<'a>(cx: &Cx<'a>) -> Vec<&'a Quota> {
    let shown: Vec<Part> = cx.app.bar_parts("quota").into_iter().filter(|p| p.1).map(|p| p.0).collect();
    cx.app.quotas.iter().filter(|q| shown.contains(&Part::Quota(q.tool))).collect()
}

/// Each AI is a logo inside the ring of its weekly period, with a number. The 5 hour period is in the card, and here
/// only the ring changes color when it is nearly used up.
fn cluster_quota(cx: &Cx) -> Node<Action> {
    const NEARLY: u8 = 90;
    let items = visible_quotas(cx).into_iter().enumerate().map(|(idx, q)| {
        let find = |ok: fn(&QuotaKind) -> bool| q.windows.iter().find(|w| ok(&w.kind)).map(|w| w.used.min(100));
        // A missing period leaves its ring empty, and no other period or group takes its place.
        let week = find(|k| matches!(k, QuotaKind::Week)).or_else(|| find(|k| matches!(k, QuotaKind::Other(_))));
        let week = week.unwrap_or(0);
        let five = find(|k| matches!(k, QuotaKind::FiveHours)).unwrap_or(0);
        let ring = shape(
            Shape::Ring {
                radius: 9.6,
                width: 2.0,
                value: f32::from(week) / 100.0,
                color: if week.max(five) >= NEARLY { WARN } else { cx.theme().accent_light },
                track: WHITE.alpha(0.18),
            },
            Len::Px(22.0),
            Len::Px(22.0),
        )
        .key(Key::at("quota-w", idx), Motion::Value);
        let logo = row([tool_logo(q.tool, 12.0)]).size(22.0, 22.0).center();
        if cx.edge.vertical() {
            return col([stack([ring, logo]).size(22., 22.), text(format!("{week}%"), 11., 600).color(WHITE)]).align(Align::Center);
        }
        let number = digits(&format!("quota-d-{idx}"), &format!("{week}%"), BAR_TEXT, 600, WHITE);
        row([stack([ring, logo]).size(22.0, 22.0), number])
            .gap(6.0)
            .opacity(if q.state == QuotaState::Stale { 0.55 } else { 1.0 })
    });
    let items = items.collect::<Vec<_>>();
    let items = if cx.edge.vertical() { col(items).align(Align::Center).gap(6.) } else { row(items).gap(12.) };
    island(cx, items, PAD_X, 7.0)
        .button(t!("Hạn mức AI", "AI usage"), Action::Toggle(Place::Card(Card::Quota)))
}

/// Number visible buttons first, then the overflow, preserving split window identity.
pub(crate) fn number_slot(cx: &Cx, n: usize) -> usize {
    let (visible, overflow) = split_items(cx);
    if overflow.is_empty() { return n; }
    let Some(slot) = visible.into_iter().chain(overflow).nth(n) else { return n };
    cx.app.slots_on(cx.monitor).iter().position(|item| match (item, &slot) {
        (BarItem::App(a), BarItem::App(b)) => a.id == b.id,
        (BarItem::Window(_, a), BarItem::Window(_, b)) => a.id == b.id,
        (BarItem::Group { index: a, .. }, BarItem::Group { index: b, .. }) => a == b,
        _ => false,
    }).unwrap_or(n)
}

/// The slots shown on the bar, and those that do not fit. Pinned apps and groups stay first, and unpinned apps are cut
/// from the end.
fn split_items<'a>(cx: &Cx<'a>) -> (Vec<BarItem<'a>>, Vec<BarItem<'a>>) {
    let all = cx.app.slots_on(cx.monitor);
    let cap = cx.apps_cap.unwrap_or_else(|| apps_limit(cx, cx.screen_w(), super::pills_span(cx)));
    if all.len() <= cap {
        return (all, vec![]);
    }
    let pins = cx.app.config.apps.pinned.as_deref().unwrap_or(&[]);
    let pinned = |i: &BarItem<'_>| i.is_pinned(pins);
    let pinned_count = all.iter().filter(|i| pinned(i)).count();
    if pinned_count <= cap {
        let mut unpinned_room = cap - pinned_count;
        all.into_iter().partition(|i| {
            if pinned(i) {
                return true;
            }
            let fits = unpinned_room > 0;
            unpinned_room = unpinned_room.saturating_sub(1);
            fits
        })
    } else {
        let mut pinned_room = cap;
        all.into_iter().partition(|i| {
            if !pinned(i) {
                return false;
            }
            let fits = pinned_room > 0;
            pinned_room = pinned_room.saturating_sub(1);
            fits
        })
    }
}

/// The apps or groups that do not fit on the bar, shown in the "More apps" card.
pub(super) fn overflow<'a>(cx: &Cx<'a>) -> Vec<BarItem<'a>> {
    split_items(cx).1
}

/// A group icon: a rounded box with up to four real icons made smaller. An app without an icon leaves its place empty.
pub(super) fn group_icon(apps: &[&AppEntry], size: f32) -> Node<Action> {
    let pad = 2.0;
    let gap = 2.0;
    let mini = ((size - 2.0 * pad - gap) * 0.5).floor().max(6.0);
    let cell = |app: Option<&&AppEntry>| match app.and_then(|a| a.icon.as_ref()) {
        Some(p) => pic(p, mini, mini),
        None => Node::new(Kind::Space).size(mini, mini),
    };
    let grid = if apps.len() <= 2 {
        row([cell(apps.first()), cell(apps.get(1))]).gap(gap)
    } else {
        col([
            row([cell(apps.first()), cell(apps.get(1))]).gap(gap),
            row([cell(apps.get(2)), cell(apps.get(3))]).gap(gap),
        ])
        .gap(gap)
    };
    let rad = if size >= 22.0 { 6.0 } else { 5.5 };
    row([grid]).size(size, size).center().bg(WHITE.alpha(0.14)).radius(rad)
}

/// What stands out behind an icon of the row.
#[derive(Clone, Copy, PartialEq)]
enum Backing {
    /// A window of it asks for attention.
    Amber,
    /// A dragged icon was held over it for the full 400 ms, to make or join a group.
    Merge,
}

/// The icon in the middle of its backing, with the same margin on every side and corners around the same point. Both are
/// one picture, so they rise and grow together.
fn backed(cx: &Cx, icon: Node<Action>, back: Option<Backing>, h: f32) -> Node<Action> {
    let Some(back) = back else { return icon };
    let size = cx.app.bar_icon();
    // Clear of the edge of the bar and of the icons beside it.
    let margin = ((h - size) * 0.5 - ICON_RISE).min(f32::from(cx.app.icon_spacing()) * 0.5).clamp(1.0, 4.0);
    let (side, radius) = (size + 2.0 * margin, (size * ICON_CORNER + margin).round());
    let tile = match back {
        Backing::Amber => Node::new(Kind::Space).size(side, side).bg(WARN.alpha(0.24)),
        Backing::Merge => shape(Shape::Edge { width: 1.75, value: 1.0, color: cx.theme().accent_light }, Len::Px(side), Len::Px(side))
            .bg(cx.theme().accent.alpha(0.18)),
    };
    stack([tile.radius(radius), row([icon]).size(side, side).center()]).size(side, side)
}

/// An odd number, so there are whole tiles on both sides of the gap.
fn start_logo(cx: &Cx) -> f32 {
    ((cx.app.bar_icon() * START_LOGO * 0.5).floor() * 2.0 + 1.0).max(9.0)
}

/// White panes with a soft black shadow on a transparent bar. Keep the shadow
/// outside the requested icon size without enlarging the Start hit target.
fn transparent_start(size: f32) -> Node<Action> {
    static IMAGE: OnceLock<Pic> = OnceLock::new();
    const SIDE: usize = 96;
    const PAD: usize = 12;
    const WIDTH: usize = SIDE + 2 * PAD;
    let image = IMAGE.get_or_init(|| {
        // Distance to the nearest pane on one axis, including the central gap.
        let distance = |p: f32| {
            let d = (p - WIDTH as f32 * 0.5).abs();
            (d - SIDE as f32 * 0.5).max(2. - d).max(0.)
        };
        let mut px = Vec::with_capacity(WIDTH * WIDTH * 4);
        for y in 0..WIDTH {
            for x in 0..WIDTH {
                let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                let dx = distance(x);
                if dx == 0. && distance(y) == 0. {
                    px.extend([255; 4]);
                } else {
                    let dy = distance(y - 3.);
                    let alpha = 80. * (-(dx * dx + dy * dy) / 32.).exp();
                    px.extend([0, 0, 0, alpha.round() as u8]);
                }
            }
        }
        Pic(Arc::new(Bitmap { w: WIDTH as u32, h: WIDTH as u32, px }))
    });
    let margin = size * PAD as f32 / SIDE as f32;
    let side = size + 2. * margin;
    row([pic(image, side, side)]).pad(-margin, -margin, -margin, -margin).size(size, size)
}

fn start_slot(cx: &Cx, size: (f32, Option<f32>)) -> Node<Action> {
    let side = start_logo(cx);
    let logo = if let Some(p) = cx.app.custom_icons.get(pilune_core::app::START_BUTTON) {
        // The user's own picture is as large as the icons of the apps beside it.
        pic(p, cx.app.bar_icon(), cx.app.bar_icon())
    } else if cx.app.background_opacity() == 0 { transparent_start(side) } else { icon("i-windows11", side) };
    start_button(dock_slot(row([logo]), Key::of("app-start"), vec![], bar_h(cx), size, cx))
}

fn start_button(n: Node<Action>) -> Node<Action> {
    icon_button(n, "Start", Action::StartButton).on(Gesture::Right, Action::Open(Place::Menu(Menu::Windows)))
}

fn icon_button(n: Node<Action>, label: impl Into<String>, click: Action) -> Node<Action> {
    let mut n = n.button(label, click);
    n.press = ICON_PRESS;
    n
}

const CHIP_INSET: f32 = 4.;

/// The corner of an app icon, as part of its size.
const ICON_CORNER: f32 = 0.23;

/// An icon moves away from the edge of the screen by this under the pointer, and gets this small while the button is held.
const ICON_RISE: f32 = 2.;
const ICON_PRESS: f32 = 0.92;

fn workspaces(cx: &Cx) -> Node<Action> {
    let native = cx.app.config.dock.workspaces && cx.app.workspace_rest.is_none() && cx.app.config.dock.workspace_source != pilune_core::config::WorkspaceSource::Glazewm;
    let list = cx.app.workspaces.iter().flatten().filter(|w| native || w.shown || !w.windows.is_empty());
    let turn = || cx.app.workspaces.iter().flatten().find(|w| native && w.focused).and_then(|w| w.axis).map(|axis| axis_chip(cx, axis));
    // App icons for each workspace on screen, and for each of the others.
    let chips = |(shown, other)| {
        list.clone().map(|w| workspace_chip(cx, w, if w.shown { shown } else { other })).chain(turn()).collect::<Vec<_>>()
    };
    if cx.edge.vertical() {
        return col(chips((0, 0))).gap(CHIP_INSET).align(Align::Center);
    }
    // Without the apps on the bar, only these icons tell where the windows are.
    let most = cx.screen_w() * if cx.app.config.bar.has(Cluster::Apps.id()) { 0.25 } else { 1.0 / 3.0 };
    let fits = |n: &Node<Action>| layout(cx.ink, n, f32::INFINITY, bar_h(cx)).rect.w <= most;
    let content = |icons| row(chips(icons)).gap(CHIP_INSET);
    // Icons go a few at a time. "+N" counts the apps left out.
    let content = [(3, 3), (2, 2), (1, 1), (3, 0), (1, 0)].into_iter().map(content).find(fits).unwrap_or_else(|| content((0, 0)));
    island(cx, content.align(Align::Center), CHIP_INSET, CHIP_INSET)
}

fn chip_radius(cx: &Cx) -> f32 {
    (cx.app.bar_radius() - CHIP_INSET).max(0.)
}

/// Which way new windows in this workspace go. A click turns it, like Alt+V.
fn axis_chip(cx: &Cx, axis: Axis) -> Node<Action> {
    let side = bar_h(cx) - 2.0 * CHIP_INSET;
    let across = axis == Axis::Row;
    let (w, h) = if across { (5.5, 13.0) } else { (13.0, 5.5) };
    let pane = |strong: f32| Node::new(Kind::Space).size(w, h).radius(1.5).bg(WHITE.alpha(strong));
    let panes = [pane(0.95), pane(0.5)];
    let sign = if across { row(panes) } else { col(panes) };
    let tip = if across {
        t!("Cửa sổ mới xếp cạnh nhau. Bấm để đổi hướng", "New windows go side by side. Click to turn")
    } else {
        t!("Cửa sổ mới xếp trên dưới. Bấm để đổi hướng", "New windows go below each other. Click to turn")
    };
    row([sign.gap(2.0)])
        .center()
        .size(side, side)
        .radius(chip_radius(cx))
        .bg(WHITE.alpha(0.08))
        .key(Key::of("workspace-axis"), Motion::Slide)
        .button(t!("Đổi hướng xếp cửa sổ", "Turn the tiling direction"), Action::Hot(Hot::Tile(Tile::Turn)))
        .tip(tip)
}

fn workspace_chip(cx: &Cx, w: &Workspace, icons: usize) -> Node<Action> {
    let apps: Vec<_> = cx.app.apps.iter().filter(|app| app.windows.iter().any(|v| w.windows.contains(&v.id))).collect();
    let h = bar_h(cx) - 2.0 * CHIP_INSET;
    let side = (cx.app.bar_icon() - 4.0).min(h - 4.0);
    let color = if w.focused || w.shown { WHITE } else { WHITE.alpha(0.75) };
    let label_w = if cx.edge.vertical() { cx.thickness() - 2.0 * CHIP_INSET - 4.0 } else { 120.0 };
    let mut kids = vec![super::exact::ellipsis(cx.app.workspace_label(w), BAR_TEXT, 600).color(color).max_w(label_w)];
    for app in apps.iter().take(icons) {
        kids.push(match cx.app.app_icon(&app.id).or(app.icon.as_ref()) {
            Some(p) => pic(p, side, side),
            None => Node::new(Kind::Space).size(side, side),
        });
    }
    if icons > 0 && apps.len() > icons {
        kids.push(text(format!("+{}", apps.len() - icons), 11.0, 600).color(MUTED));
    }
    let back = if w.focused {
        cx.theme().accent.alpha(0.45)
    } else if w.shown {
        WHITE.alpha(0.2)
    } else {
        WHITE.alpha(0.08)
    };
    let names: Vec<&str> = apps.iter().map(|a| a.name.as_str()).collect();
    let title = tf!("Không gian làm việc {}", "Workspace {}", &w.label);
    let tip = if names.is_empty() { title.clone() } else { format!("{title}: {}", names.join(", ")) };
    let chip = if cx.edge.vertical() {
        col(kids).gap(4.0).align(Align::Center).w(Len::Px(cx.thickness() - 2.0 * CHIP_INSET)).pad(2.0, 5.0, 2.0, 5.0)
    } else {
        row(kids).gap(5.0).align(Align::Center).h(Len::Px(h)).pad(9.0, 0.0, 9.0, 0.0)
    };
    let chip = chip.radius(chip_radius(cx))
        .bg(back)
        .key(Key::at("workspace", &w.name), Motion::Slide)
        .tip(tip);
    if cx.app.config.dock.workspaces && cx.app.workspace_rest.is_none() && cx.app.config.dock.workspace_source != pilune_core::config::WorkspaceSource::Glazewm {
        let chip = chip.button(&title, Action::Workspace(w.name.clone()));
        if let Ok(n @ 1..=9) = w.name.parse::<usize>() {
            return chip.on(Gesture::Right, Action::Hot(Hot::ToWorkspace(n - 1)));
        }
        chip
    } else { chip }
}

fn message_label(label: &str, new: usize) -> String {
    if new > 0 { tf!("{}, có tin mới", "{}, new messages", label) } else { label.to_owned() }
}

/// The gap after the name of an app.
const LABEL_GAP: f32 = 8.0;
/// A name is not cut shorter than this, and never gets longer than [`LABEL_MAX`].
const LABEL_MIN: f32 = 40.0;
const LABEL_MAX: f32 = 160.0;

fn app_label(name: &str) -> Node<Action> {
    super::exact::ellipsis(name, BAR_TEXT, 500)
}

/// How wide the name of every slot is, 0 for a slot without one.
fn app_labels(cx: &Cx, visible: &[BarItem<'_>], whole: bool) -> Vec<f32> {
    let none = vec![0.0; visible.len()];
    if cx.edge.vertical() || !cx.app.config.dock.labels || !whole { return none; }
    let entry = |item: &BarItem<'_>| match item {
        BarItem::App(a) => (!a.windows.is_empty()).then(|| (a.name.clone(), a.windows.iter().any(|w| w.active))),
        BarItem::Window(a, w) => Some((a.name.clone(), w.active)),
        BarItem::Group { .. } => None,
    };
    let named: Vec<(usize, f32, bool)> = visible.iter().enumerate()
        .filter_map(|(i, item)| entry(item).map(|(name, active)| {
            let w = layout(cx.ink, &app_label(&name), 1000.0, bar_h(cx)).rect.w.ceil();
            (i, w.min(LABEL_MAX), active)
        }))
        .collect();
    if named.is_empty() { return none; }
    let room = cx.preview_width.map_or_else(
        || app_space(cx, cx.screen_w(), super::pills_span(cx)).1,
        |width| (width - apps_width(cx, apps_pad(cx), visible.len(), visible.len())).max(0.0),
    );
    share_labels(visible.len(), &named, room)
}

/// Share `room` between the names `(slot, width, active)`. Long names are cut first. When even short ones do not all fit,
/// the app in use keeps its name, and then as many others as fit, from the left.
fn share_labels(slots: usize, named: &[(usize, f32, bool)], room: f32) -> Vec<f32> {
    let mut out = vec![0.0; slots];
    let spare = room - LABEL_GAP * named.len() as f32;
    let total = |cut: f32| named.iter().map(|n| n.1.min(cut)).sum::<f32>();
    if total(LABEL_MIN) <= spare {
        // The longest cut that fits, to the pixel.
        let mut cut = LABEL_MIN;
        while cut < LABEL_MAX && total(cut + 1.0) <= spare { cut += 1.0; }
        for &(i, w, _) in named { out[i] = w.min(cut); }
        return out;
    }
    let mut left = room;
    let active = named.iter().filter(|n| n.2);
    for &(i, whole, active) in active.chain(named.iter().filter(|n| !n.2)) {
        let fits = (left - LABEL_GAP).max(0.0).floor();
        let w = if active { whole.min(fits) } else { whole };
        if w > fits || w < whole.min(LABEL_MIN) { continue; }
        out[i] = w;
        left -= w + LABEL_GAP;
    }
    out
}

#[test]
fn names_of_open_apps_share_the_room() {
    let named = [(0, 30.0, false), (2, 120.0, false), (3, 60.0, true)];
    // Plenty of room: every name whole, and the slot without a window has none.
    assert_eq!(share_labels(4, &named, 400.0), [30.0, 0.0, 120.0, 60.0]);
    // Less: only the long name is cut.
    assert_eq!(share_labels(4, &named, 194.0), [30.0, 0.0, 80.0, 60.0]);
    // Too little for all: the app in use first, then what fits.
    assert_eq!(share_labels(4, &named, 110.0), [30.0, 0.0, 0.0, 60.0]);
    assert_eq!(share_labels(4, &named, 60.0), [0.0, 0.0, 0.0, 52.0]);
    assert_eq!(share_labels(4, &named, 20.0), [0.0; 4]);
}

fn cluster_apps(cx: &Cx) -> Node<Action> {
    let marks = chat::Marks::new(cx.app);
    let new = |item: &BarItem<'_>| match item {
        BarItem::App(a) | BarItem::Window(a, _) => marks.count([*a]),
        BarItem::Group { apps, .. } => marks.count(apps.iter().copied()),
    };
    let h = bar_h(cx);
    let (visible, trimmed) = split_items(cx);
    let labels = app_labels(cx, &visible, trimmed.is_empty());
    let most = zoom_most(cx);
    let sorting = labels.iter().any(|w| *w > 0.0) || cx.app.sorting.is_some() || cx.app.app_sorting.is_some();
    // The width of slot `i`, and the zoom of the icon in it.
    let size = |i: usize| {
        let step = dock_step(cx);
        if sorting || (cx.edge.vertical() && cx.app.config.dock.magnify == Magnify::Off) {
            return (step, None);
        }
        let x = i as f32 * step;
        let zooming = cx.app.dock.is_some_and(|d| d.monitor == cx.monitor);
        match cx.pointer {
            Some(p) => (
                step + push(cx, x + step - p, most) - push(cx, x - p, most),
                Some(icon_zoom(cx, x + step * 0.5 - p, most)),
            ),
            None => (step, zooming.then_some(1.0)),
        }
    };

    let mut kids = Vec::with_capacity(visible.len() + 2);
    kids.push(start_slot(cx, size(0)));
    for (item, label) in visible.iter().zip(labels) {
        let slot_sz = size(kids.len());
        match item {
            BarItem::App(entry) => kids.push(app_slot(cx, entry, None, h, slot_sz, label, new(item))),
            BarItem::Window(entry, win) => kids.push(app_slot(cx, entry, Some(win), h, slot_sz, label, new(item))),
            BarItem::Group { index, name, apps } => kids.push(group_slot(cx, *index, name, apps, h, slot_sz, new(item))),
        }
    }
    if !trimmed.is_empty() {
        let more_attn = trimmed.iter().any(BarItem::attention);
        let dots = icon("f-more-horizontal", 18.0).color(if more_attn { WARN } else { MUTED });
        let more_new = marks.count(trimmed.iter().flat_map(|item| match item {
            BarItem::App(a) | BarItem::Window(a, _) => std::slice::from_ref(a),
            BarItem::Group { apps, .. } => apps.as_slice(),
        }).copied());
        let dots = row([if more_new > 0 { with_count(dots, 18.0, more_new) } else { dots }]);
        let dots = backed(cx, dots, more_attn.then_some(Backing::Amber), h);
        let mut more_under = vec![];
        if more_attn {
            let ind = Node::new(Kind::Space)
                .size(15.0, 2.5)
                .bg(WARN)
                .radius(1.25)
                .key(Key::of("app-more-ind"), Motion::Stretch);
            more_under.push(indicator(cx, ind, 15.));
        }
        let more = dock_slot(dots, Key::of("app-more"), more_under, h, size(kids.len()), cx);
        let more = icon_button(more, message_label(t!("Ứng dụng khác", "More apps"), more_new), Action::Toggle(Place::Card(Card::Windows(String::new()))));
        kids.push(more);
    }

    let pad = apps_pad(cx);
    if cx.edge.vertical() { return col(kids).align(side_align(cx)); }
    island(cx, row(kids).align(Align::Start), pad, pad)
}

/// One slot of the Dock. The icon is a layer of its own that grows around the line [`ZOOM_Y`]. `under` is at the bottom of
/// the slot and is pushed down by the icon.
fn dock_slot(
    image: Node<Action>,
    key: Key,
    under: Vec<Node<Action>>,
    h: f32,
    (w, zoom): (f32, Option<f32>),
    cx: &Cx,
) -> Node<Action> {
    if cx.edge.vertical() {
        let width = cx.thickness();
        let side = cx.app.bar_icon();
        let z = zoom.unwrap_or(1.);
        let extent = side_extent(cx, z);
        let align = side_align(cx);
        let mut layers = Vec::new();
        // Windows uses the keyed layer for the input region. Keep it tight around the bitmap.
        let mut image = image.size(side, side).center().key(key, Motion::Slide);
        image.rise = ICON_RISE;
        let image = if zoom.is_some() { image.zoom(z, side * 0.5) } else { image };
        let offset = side_center(cx, z) - side * 0.5;
        let (l, r) = if cx.edge == Edge::Left { (offset, 0.) } else { (0., offset) };
        layers.push(row([image]).size(extent, w).pad(l, 0., r, 0.).justify(align).align(Align::Center));
        layers.extend(under.into_iter().map(|n| n.size(width, w)));
        return stack(layers).size(extent, w).justify(align).align(Align::Center);
    }
    let below = cx.below();
    let mut image = image.size(slot_width(cx), h).center().key(key, Motion::Slide);
    image.rise = ICON_RISE;
    if let Some(z) = zoom {
        image = image.zoom(z, if below { h - ZOOM_Y } else { ZOOM_Y });
    }
    // Keep the full hit area. Only the part of the zoomed bitmap that
    // protrudes past the island should push a tooltip away from the bar.
    let inset = (h - cx.app.bar_icon()) * 0.5;
    let growth = (h - inset - ZOOM_Y) * (zoom.unwrap_or(1.) - 1.);
    let visible_h = h + (growth - inset).max(0.);
    if below {
        // With the bar at the bottom the icon grows upwards, while the background of the slot and the mark stay at the
        // bottom.
        let mut layers = Vec::with_capacity(under.len() + 1);
        layers.push(row([image]).size(w, dock_height(cx)).justify(Align::Center).align(Align::End));
        layers.extend(under.into_iter().map(|n| n.size(w, dock_height(cx))));
        let mut slot = stack(layers).size(w, dock_height(cx));
        slot.feedback_inset[0] = (dock_height(cx) - visible_h).max(0.);
        return slot;
    }
    let slot_h = h + growth;
    let mut layers = Vec::with_capacity(under.len() + 1);
    layers.push(row([image]).size(w, slot_h).justify(Align::Center).align(Align::Start));
    layers.extend(under.into_iter().map(|n| n.size(w, slot_h)));
    let mut slot = stack(layers).size(w, slot_h);
    slot.feedback_inset[1] = (slot_h - visible_h).max(0.);
    slot
}

/// A transparent bar has no material separating app icons from the wallpaper.
/// Keep the original bitmap for other views and reuse the result across zoom frames.
fn transparent_icon(source: &Pic, size: f32) -> Node<Action> {
    use std::{cell::RefCell, sync::Weak};
    thread_local! {
        static CACHE: RefCell<Vec<(Weak<Bitmap>, Pic)>> = const { RefCell::new(Vec::new()) };
    }
    let b = &source.0;
    if b.w != b.h || b.w == 0 || b.w > 256 || b.px.len() != (b.w * b.h * 4) as usize {
        return pic(source, size, size);
    }
    let step = (b.w as usize + 16) / 32;
    let pad = 2 * step.max(1);
    let image = CACHE.with_borrow_mut(|cache| {
        if let Some((_, image)) = cache.iter().find(|(src, _)| src.as_ptr() == Arc::as_ptr(b)) {
            return image.clone();
        }
        cache.retain(|(src, _)| src.strong_count() > 0);
        if cache.len() >= 64 { cache.remove(0); }
        let image = shaded_icon(b, pad);
        cache.push((Arc::downgrade(b), image.clone()));
        image
    });
    // Extend only the shadow past the icon box. Badges and hit targets stay put.
    let extra = size * pad as f32 / b.w as f32;
    let side = size + 2. * extra;
    row([pic(&image, side, side)]).pad(-extra, -extra, -extra, -extra).size(size, size)
}

fn shaded_icon(b: &Bitmap, pad: usize) -> Pic {
    let w = b.w as usize;
    let side = w + 2 * pad;
    let mut px = vec![0u8; side * side * 4];
    // A soft black shadow one step below the silhouette, at up to 25% opacity.
    let step = pad / 2;
    for (i, p) in b.px.as_chunks::<4>().0.iter().enumerate() {
        let at = (i / w + pad) * side + i % w + pad;
        for (dy, wy) in [(0, 1), (step, 2), (pad, 1)] {
            for (dx, wx) in [(0, 1), (step, 2), (pad, 1)] {
                px[(at + dy * side + dx - step) * 4 + 3] += ((u16::from(p[3]) * wx * wy + 32) / 64) as u8;
            }
        }
    }
    for (i, p) in b.px.as_chunks::<4>().0.iter().enumerate() {
        let at = ((i / w + pad) * side + i % w + pad) * 4;
        let dst = &mut px[at..at + 4];
        dst[..3].copy_from_slice(&p[..3]);
        dst[3] = p[3] + ((u16::from(dst[3]) * u16::from(255 - p[3]) + 127) / 255) as u8;
    }
    Pic(Arc::new(Bitmap { w: side as u32, h: side as u32, px }))
}

fn app_slot(cx: &Cx, entry: &AppEntry, window: Option<&pilune_core::data::AppWindow>, h: f32, size: (f32, Option<f32>), label: f32, new: usize) -> Node<Action> {
    let slot_id = match window {
        Some(w) if entry.windows.first() != Some(w) => format!("{}:{}", entry.id, w.id),
        _ => entry.id.clone(),
    };
    let running = !entry.windows.is_empty();
    let active = window.map_or_else(|| entry.windows.iter().any(|w| w.active), |w| w.active);
    let attention = window.map_or_else(|| entry.windows.iter().any(|w| w.attention), |w| w.attention);
    let carried = cx.app.app_sorting.as_ref().is_some_and(|s| s.id == entry.id && s.monitor == cx.monitor);
    let merging = cx
        .app
        .app_sorting
        .as_ref()
        .is_some_and(|s| s.monitor == cx.monitor && s.merge_target.as_deref() == Some(entry.id.as_str()));

    let icon_size = cx.app.bar_icon();
    let pic_node = match cx.app_pic(entry, icon_size) {
        Some(node) if cx.app.background_opacity() == 0 => match &node.kind {
            Kind::Pic(source) => transparent_icon(source, icon_size),
            _ => node,
        },
        Some(node) => node,
        None => Node::new(Kind::Space).size(icon_size, icon_size),
    };
    let pic_node = if new > 0 { with_count(pic_node, icon_size, new) } else { pic_node };
    let back = if merging { Some(Backing::Merge) } else { attention.then_some(Backing::Amber) };
    let mut image = row([backed(cx, pic_node, back, h)]).size(slot_width(cx), h).center();
    if carried {
        image = image.opacity(0.3);
    }
    let mut under = vec![];
    if running {
        let (iw, col) = if attention {
            (15.0, WARN)
        } else if active {
            (15.0, WHITE)
        } else {
            (5.0, WHITE.alpha(0.55))
        };
        let mut ind = Node::new(Kind::Space)
            .size(iw, 2.5)
            .bg(col).color(col)
            .radius(1.25)
            .key(Key::at("app-ind", &slot_id), Motion::Stretch);
        if carried {
            ind = ind.opacity(0.3);
        }
        under.push(indicator(cx, ind, iw));
    }

    let slot = dock_slot(image, Key::at("app", &slot_id), under, h, size, cx);
    let slot = if label > 0. && running {
        let title = app_label(&entry.name).color(WHITE).max_w(label);
        let title = row([title]).h(Len::Px(h)).pad(0., 0., LABEL_GAP, 0.).align(Align::Center);
        row([slot, title]).align(if cx.below() { Align::End } else { Align::Start })
    } else { slot };
    let click = window.map_or_else(|| Action::AppClick(entry.id.clone()), |w| Action::WindowClick(w.id));
    let middle = match window {
        Some(w) if cx.app.config.dock.middle_click_closes => Action::WindowClose(w.id),
        _ => Action::AppMiddle(entry.id.clone()),
    };
    let mut slot = icon_button(slot, message_label(&entry.name, new), click)
        .wheel_for(entry.id.clone(), |id, steps| wheel(Some(id), steps))
        .on(Gesture::Middle, middle)
        .on(Gesture::Right, Action::Open(Place::Menu(Menu::App(entry.id.clone()))))
        .on(Gesture::Enter, Action::AppEnter(entry.id.clone()))
        .on(Gesture::Leave, Action::AppLeave)
        .sort_in(APP_SORT_GROUP, settings::code(&entry.id), Some(Action::AppSort))
        .sort_nest();
    // For an open app the preview already has the title of the window.
    slot.tip = !running;
    slot
}

fn group_slot(cx: &Cx, index: usize, name: &str, apps: &[&AppEntry], h: f32, size: (f32, Option<f32>), new: usize) -> Node<Action> {
    let gkey = group_key(index);
    let running = apps.iter().any(|a| !a.windows.is_empty());
    let active = apps.iter().any(|a| a.windows.iter().any(|w| w.active));
    let attention = apps.iter().any(|a| a.windows.iter().any(|w| w.attention));
    let carried = cx.app.app_sorting.as_ref().is_some_and(|s| s.id == gkey && s.monitor == cx.monitor);
    let merging = cx
        .app
        .app_sorting
        .as_ref()
        .is_some_and(|s| s.monitor == cx.monitor && s.merge_target.as_deref() == Some(gkey.as_str()));

    let image = group_icon(apps, cx.app.bar_icon());
    let image = if new > 0 { with_count(image, cx.app.bar_icon(), new) } else { image };
    let back = if merging { Some(Backing::Merge) } else { attention.then_some(Backing::Amber) };
    let mut image = row([backed(cx, image, back, h)]).size(slot_width(cx), h).center();
    if carried {
        image = image.opacity(0.3);
    }
    let mut under = vec![];
    if running {
        let (iw, col) = if attention {
            (15.0, WARN)
        } else if active {
            (15.0, WHITE)
        } else {
            (5.0, WHITE.alpha(0.55))
        };
        let mut ind = Node::new(Kind::Space)
            .size(iw, 2.5)
            .bg(col)
            .radius(1.25)
            .key(Key::at("group-ind", index), Motion::Stretch);
        if carried {
            ind = ind.opacity(0.3);
        }
        under.push(indicator(cx, ind, iw));
    }

    let label = if !name.is_empty() { name.to_string() } else { tf!("Nhóm ({} app)", "Group ({} apps)" | "Group ({} app)" if apps.len() == 1, apps.len()) };
    icon_button(dock_slot(image, Key::at("group", index), under, h, size, cx), message_label(&label, new), Action::GroupClick(index))
        .on(Gesture::Right, Action::Open(Place::Menu(Menu::Group(index))))
        .on(Gesture::Enter, Action::GroupEnter(index))
        .on(Gesture::Leave, Action::AppLeave)
        .sort_in(APP_SORT_GROUP, settings::code(&gkey), Some(Action::AppSort))
}

/// The network and the sound icon as one button.
pub(super) const NET_SOUND: &str = "net_sound";

/// The page a status icon stands for.
fn status_page(id: &str) -> Action {
    let card = match id {
        "wifi" => Card::Control(ControlPage::Wifi),
        "sound" => Card::Control(ControlPage::Sound),
        "battery" | "battery_percent" => Card::Control(ControlPage::Batteries),
        "time" | "date" => Card::Widget("calendar"),
        _ => return Action::StatusClick,
    };
    Action::Toggle(Place::Card(card))
}

fn cluster_status(cx: &Cx) -> Node<Action> {
    let h = bar_h(cx);
    let notch = cx.notch();
    let has_pins = !cx.app.tray_pinned.is_empty();
    // With every icon pinned the arrow is still there: its card is where icons are dragged back to be hidden.
    let bar = &cx.app.config.bar;
    let has_arrow = bar.shows("tray") && (has_pins || !cx.app.tray_hidden.is_empty());
    let compact = !cx.edge.vertical() && h < 40.;
    // Room around the date and the time for their hover plates, taken from the gaps between them.
    let edge = if compact { 4. } else { 3. };
    let part = |node: Node<Action>, id| {
        let plate = !cx.edge.vertical() && !cx.app.config.clock.two_lines;
        let open = if bar.direct_status { status_page(id) } else { Action::StatusClick };
        // A hover plate uses the hit rectangle. Negative margins here make
        // neighboring buttons overlap, even though their icons still fit.
        let node = match id {
            "wifi" | "sound" | "battery_percent" => {
                stack([row([]).size(28., 28.), node]).center()
            }
            // Two icons as far apart as two single cells.
            NET_SOUND => row([node]).size(56., 28.).center(),
            "battery" => {
                let w = if cx.edge.vertical() { 30. } else if compact { 33. } else { 37. };
                row([node]).size(w, 28.).center()
            }
            "time" | "date" if plate => row([node]).h(Len::Px(28.)).pad(edge, 0., edge, 0.).center(),
            _ => node,
        };
        let node = if node.on.iter().any(|(g, _)| *g == Gesture::Click) {
            node
        } else {
            let mut node = match id {
                "wifi" => node.button(t!("Mạng", "Network"), open),
                "sound" => node.button(t!("Âm thanh", "Sound"), open),
                NET_SOUND => node.button(t!("Mạng và âm thanh", "Network and sound"), open),
                "battery" => node.button(t!("Pin", "Battery"), open),
                "time" if plate => node.button(t!("Giờ", "Time"), open),
                "date" if plate => node.button(t!("Ngày", "Date"), open),
                _ => node.on(Gesture::Click, open),
            };
            node.press = 0.96;
            node
        };
        let mut node = node.on(Gesture::Right, Action::Open(Place::Menu(Menu::StatusIcon(id))));
        node.radius = match id {
            "tray" => 14.,
            "battery" => 9.,
            _ => 14.,
        };
        if !plate && !cx.edge.vertical() && matches!(id, "time" | "date") {
            row([node]).pad(if compact { 8. } else { 4. }, 0., 0., 0.)
        } else {
            node
        }
    };

    let mut outer_kids = Vec::new();

    // The tray part: the arrow and the pinned icons, as far apart as the icons of the system after them.
    if cx.edge.vertical() {
        if has_arrow { outer_kids.push(part(tray_arrow(cx, 28.), "tray")); }
        outer_kids.extend(cx.app.tray_pinned.iter().map(tray_pin_cell));
    } else { match (has_arrow, has_pins) {
        (true, true) => {
            let arrow = part(tray_arrow(cx, h), "tray");
            let pins = row(cx.app.tray_pinned.iter().map(tray_pin_cell).collect::<Vec<_>>())
                .pad(28.0, 0.0, 0.0, 0.0);
            outer_kids.push(
                stack([arrow, pins])
                    .h(Len::Px(h))
                    .justify(Align::Start)
                    .align(Align::Center),
            );
        }
        (true, false) => {
            outer_kids.push(part(tray_arrow(cx, h), "tray"));
        }
        (false, true) => {
            let pins = row(cx.app.tray_pinned.iter().map(tray_pin_cell).collect::<Vec<_>>());
            outer_kids.push(pins);
        }
        (false, false) => {}
    } }

    // The system status part (a click opens the quick settings, apart from the arrow and the tray icons).
    let mut info_kids = Vec::new();

    if !cx.app.privacy.mic.is_empty() {
        let tip = tf!("{} đang dùng micro", "{} is using the mic", cx.app.privacy.mic.join(", "));
        info_kids.push(row([icon("f-mic", 16.0).color(WARN)]).size(if compact { 28. } else { 24. }, 24.).center().tip(tip));
    }
    if !cx.app.privacy.camera.is_empty() {
        let tip = tf!("{} đang dùng camera", "{} is using the camera", cx.app.privacy.camera.join(", "));
        info_kids.push(row([icon("k-camera", 16.0)]).size(if compact { 28. } else { 24. }, 24.).center().tip(tip));
    }

    if bar.shows("input") && let Some(kb) = &cx.app.keyboard {
        let badge = row([typing_badge(cx, kb)]).size(28., 28.).center()
            .button(t!("Đổi bàn phím", "Switch keyboard"), Action::NextKeyboard).tip(t!("Đổi bàn phím Windows (Win + Space)", "Switch Windows keyboard (Win + Space)"));
        info_kids.push(part(badge, "input"));
    }
    let net = || icon(wifi_icon(cx.app.net), 17.).color(WHITE);
    let sound = || icon(speaker_icon(cx.app.volume), 17.).color(WHITE);
    match (bar.shows("wifi"), bar.shows("sound")) {
        // Both open the same menu, so side by side they are one button. With a page each they stay two.
        (true, true) if !cx.edge.vertical() && !bar.direct_status => info_kids.push(part(row([net(), sound()]).gap(11.), NET_SOUND)),
        (wifi, volume) => {
            if wifi { info_kids.push(part(net(), "wifi")); }
            if volume { info_kids.push(part(sound(), "sound")); }
        }
    }
    if let Some(bat) = cx.app.battery {
        if bar.shows("battery_percent") {
            info_kids.push(part(digits("bar-bat", &bat.percent.min(100).to_string(), BAR_TEXT, 600, WHITE), "battery_percent"));
        }
        if bar.shows("battery") { info_kids.push(part(battery_widget(bat), "battery")); }
    }
    if cx.app.config.pill.notice_icon {
        // The button is a circle that cuts what is in it, so the number lies over it and not inside.
        let mut layers = vec![part(bell(cx), "notices")];
        layers.extend(unread_count(cx));
        info_kids.push(stack(layers).size(28., 28.));
    }

    // The date stays put whatever the pill shows, so the corner does not change its width with every notification.
    let cfg = &cx.app.config.clock;
    let needed = cfg.two_lines || !cfg.pattern.is_empty() || !bar.shows("time");
    // The pill has the clock. Away from the bar it tucks itself in, so the corner keeps one then.
    let clock_here = cx.apart();
    let show_date = clock_here && bar.shows("date") && (needed || cx.edge.vertical() || !cx.tight);
    let color = if notch { WHITE.alpha(0.82) } else { MUTED };
    let date = |size| super::exact::ellipsis(cx.app.bar_date(), size, 500).color(color).max_w(if cx.app.config.calendar.mode.both() { 240. } else { 160. });
    let time = |size| {
        let label = cx.app.bar_time();
        if let Some((value, period)) = label.split_once(' ') {
            row([digits("bar-time", value, size, 600, WHITE), text(format!(" {period}"), size, 600).color(WHITE)]).gap(2.)
        } else {
            digits("bar-time", &label, size, 600, WHITE)
        }
    };
    if cx.edge.vertical() {
        outer_kids.extend(info_kids);
        let columns = if cx.thickness() >= 58. { 2 } else { 1 };
        let mut cells = outer_kids.into_iter();
        let mut rows = Vec::new();
        while let Some(first) = cells.next() {
            let mut pair = vec![first];
            if columns == 2 && let Some(second) = cells.next() { pair.push(second); }
            rows.push(row(pair).center());
        }
        if bar.shows("time") {
            let clock = cx.app.bar_time();
            let time = clock.split([':', ' ']).map(|s| text(s, 17., 600).color(WHITE)).collect::<Vec<_>>();
            rows.push(part(col(time).align(Align::Center).tip(clock), "time"));
        }
        if bar.shows("date") {
            let c = cx.app.clock;
            let gregorian = format!("{:02}/{:02}", c.day, c.month);
            let mode = cx.app.config.calendar.mode;
            let other = mode.era().and_then(|e| e.civil(c.year, c.month, c.day)).map(|t| format!("{:02}/{:02}", t.day, t.month));
            let labels = match other {
                Some(o) if mode.both() => vec![gregorian, o],
                Some(o) => vec![o],
                None => vec![gregorian],
            };
            rows.push(part(col(labels.into_iter().map(|s| text(s, 10., 550).color(color)).collect::<Vec<_>>())
                .align(Align::Center).tip(cx.app.bar_date()), "date"));
        }
        if rows.is_empty() { rows.push(icon("f-settings", 17.)); }
        let room = (cx.screen_h() - 2. * side_step(cx) - 72.).max(28.);
        let mut status = col(rows).align(Align::Center);
        if layout(cx.ink, &status, cx.thickness(), f32::INFINITY).rect.h > room {
            status = status.max_h(room).key(Key::of("status-scroll"), Motion::Slide).scroll();
        }
        return status.button(t!("Trạng thái", "Status"), Action::StatusClick)
            .accept(0, |id, _| Action::TrayDrop { id, pinned: true, before: None });
    }
    let show_time = clock_here && bar.shows("time");
    if cfg.two_lines && show_date && show_time {
        info_kids.push(col([part(time(12.), "time"), part(date(11.), "date")]).center());
    } else {
        let clock = show_date.then(|| part(date(BAR_TEXT), "date")).into_iter().chain(show_time.then(|| part(time(BAR_TEXT), "time")));
        let clock = clock.collect::<Vec<_>>();
        if !clock.is_empty() { info_kids.push(row(clock).pad(if compact { 4. } else { 1. }, 0., 0., 0.)); }
    }
    if info_kids.is_empty() { info_kids.push(row([icon("f-settings", 17.)]).size(28., 28.).center()); }

    // Compact tray and status cells already include the full 28 px hit width.
    let info_pad_l = match (has_arrow, has_pins) {
        (_, true) => if compact { 0. } else { 5. },
        (true, false) => 1.0,
        (false, false) => 0.0,
    };
    let last_plate = !cfg.two_lines && (show_date || show_time);
    let info_pad_r = if notch { 7.0 } else { 13.0 } - if last_plate { edge } else { 0.0 };
    let status_btn = row(info_kids)
        .h(Len::Px(h))
        .radius(h * 0.5)
        .gap(if compact { 0. } else { 2. })
        .pad(info_pad_l, 0.0, info_pad_r, 0.0)
        .button(t!("Trạng thái", "Status"), Action::StatusClick);
    outer_kids.push(status_btn);

    let pad_l = match (has_arrow, has_pins, notch) {
        // The light of the arrow is a circle as well, so it needs its whole gap to the edge.
        (true, ..) => crate::frames::HOVER_GAP,
        (false, true, false) => 10.0,
        (false, true, true) => 4.0,
        (false, false, false) => 13.0,
        (false, false, true) => 7.0,
    };

    let mut root = row(outer_kids)
        .h(Len::Px(h))
        .gap(0.0)
        .pad(pad_l, 0.0, 0.0, 0.0)
        // An icon dragged from the tray card is pinned wherever it is dropped on this cluster. Dropped on an icon, it
        // goes before that one.
        .accept(0, |id, _| Action::TrayDrop { id, pinned: true, before: None });
    if !notch {
        let theme = cx.theme();
        root = root
            .fill(Fill::Fade(vec![(0.0, theme.top), (1.0, theme.deep)]))
            .radius(cx.app.bar_radius());
    }
    root
}

/// Points to where the tray panel will open: with the bar at the bottom the panel is above.
fn tray_arrow(cx: &Cx, h: f32) -> Node<Action> {
    let mut arrow = row([icon(match cx.edge { Edge::Left => "f-chevron-right", Edge::Right => "f-chevron-left", Edge::Bottom => "f-chevron-up", Edge::Top => "f-chevron-down" }, 14.0).color(MUTED)])
        .size(28.0, h)
        .center()
        .key(ARROW, Motion::Slide)
        .radius(14.0)
        .hover(WHITE.alpha(0.14))
        .button(t!("Biểu tượng ẩn", "Hidden icons"), Action::Toggle(Place::Card(Card::Tray)))
        // An icon dropped here goes back to the hidden ones, after the others.
        .accept(0, |id, _| Action::TrayDrop { id, pinned: false, before: None });
    // Match pinned tray buttons while keeping the full-height arrow hit area.
    arrow.feedback_inset = [(h - 28.).max(0.) * 0.5; 2];
    arrow
}

/// The current input language, like the input menu in the menu bar of macOS. A white background means Vietnamese is
/// being typed.
fn bell(cx: &Cx) -> Node<Action> {
    let unread = cx.app.unread();
    let label = if unread > 0 { tf!("{unread} thông báo mới", "{unread} new notifications") } else { t!("Thông báo", "Notifications").into() };
    row([icon("f-alert", 17.0).color(WHITE)]).size(28.0, 28.0).center().key(BELL, Motion::Slide)
        .button(&label, Action::Toggle(Place::Card(Card::Notices))).tip(&label)
}

/// How many notifications are new, in the upper corner of the bell.
fn unread_count(cx: &Cx) -> Option<Node<Action>> {
    let unread = cx.app.unread();
    let count = match unread { 0 => return None, 1..=9 => unread.to_string(), _ => "9+".into() };
    let badge = row([text(count, 9.0, 700).color(BLACK)]).center().size(if unread > 9 { 18.0 } else { 13.0 }, 13.0)
        .radius(6.5).bg(cx.theme().accent_light).key(UNREAD, Motion::Slide);
    Some(row([badge]).size(28.0, 28.0).justify(Align::End).align(Align::Start).pad(0.0, 1.0, 0.0, 0.0))
}

fn typing_badge(cx: &Cx, code: &str) -> Node<Action> {
    let vietnamese = code.trim_end_matches(|c: char| c.is_ascii_digit()) == "VI";
    let (back, ink) = if vietnamese { (WHITE.alpha(0.94), BLACK) } else { (WHITE.alpha(0.20), WHITE) };
    // Fit numbered variants without moving neighboring icons or shrinking the hit target.
    let width = if code.len() > 2 { 28.0 } else { 24.0 };
    let mut label = text(code, 11.5, 700);
    if code.len() > 2 {
        let measured = layout(cx.ink, &label, 128., 28.).rect.w;
        if measured > width - 2. {
            label = text(code, 11.5 * (width - 2.) / measured, 700);
        }
    }
    row([label.color(ink)]).size(width, 17.0).center().radius(5.0).bg(back)
}

fn tray_pin_cell(t: &TrayIcon) -> Node<Action> {
    let zero_rect = Rect { x: 0, y: 0, w: 0, h: 0 };
    let tip = t.tip.as_str();
    row([super::tray_image(t, TRAY_ICON_MAX)])
        .size(28.0, 28.0)
        .radius(14.0)
        .hover(WHITE.alpha(0.14))
        .center()
        .key(tray_key(t.id), Motion::Slide)
        .button(tip, Action::TrayClick(t.id, TrayClick::Left, zero_rect))
        .on(Gesture::Right, Action::TrayClick(t.id, TrayClick::Right, zero_rect))
        .on(Gesture::Middle, Action::TrayClick(t.id, TrayClick::Middle, zero_rect))
        .on(Gesture::Double, Action::TrayClick(t.id, TrayClick::Double, zero_rect))
        .on(Gesture::Enter, Action::TrayClick(t.id, TrayClick::HoverIn, zero_rect))
        .on(Gesture::Leave, Action::TrayClick(t.id, TrayClick::HoverOut, zero_rect))
        .carry(t.id)
        .accept(t.id, |carried, slot| Action::TrayDrop { id: carried, pinned: true, before: Some(slot) })
        .tip(tip)
}

fn battery_widget(bat: Battery) -> Node<Action> {
    let pct = f32::from(bat.percent.min(100)) / 100.0;
    let fill_w = (20.6 * pct).max(0.0);
    let fill_col = if bat.charging {
        OK
    } else if bat.percent < 20 {
        WARN
    } else {
        WHITE
    };
    let bar = Node::new(Kind::Space)
        .size(fill_w, 8.0)
        .bg(fill_col).color(fill_col)
        .radius(2.0)
        .key(Key::of("bat-fill"), Motion::Value);
    let fill_layer = row([bar]).pad(2.7, 3.0, 0.0, 0.0);

    // Keep the 29 px drawing centered. The parent supplies hit padding.
    stack([pic(battery_shell_pic(), 29.0, 14.0).color(WHITE), fill_layer]).size(29.0, 14.0)
}

fn battery_shell_pic() -> &'static Pic {
    static CACHE: OnceLock<Pic> = OnceLock::new();
    CACHE.get_or_init(build_battery_shell)
}

fn build_battery_shell() -> Pic {
    // Center shell, charge and terminal on the same y = 7 axis.
    const SCALE: u32 = 4;
    const W: u32 = 29 * SCALE;
    const H: u32 = 14 * SCALE;
    let mut px = vec![0u8; (W * H * 4) as usize];

    let sd_rrect = |x: f32, y: f32, x0: f32, y0: f32, rw: f32, rh: f32, r: f32| -> f32 {
        let cx = x0 + rw * 0.5;
        let cy = y0 + rh * 0.5;
        let qx = (x - cx).abs() - (rw * 0.5 - r);
        let qy = (y - cy).abs() - (rh * 0.5 - r);
        qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
    };

    for y in 0..H {
        let ly = (y as f32 + 0.5) / SCALE as f32;
        for x in 0..W {
            let lx = (x as f32 + 0.5) / SCALE as f32;
            let outer = sd_rrect(lx, ly, 0.0, 0.5, 26.0, 13.0, 4.5);
            let inner = sd_rrect(lx, ly, 1.0, 1.5, 24.0, 11.0, 3.5);
            let border_cov = ((0.5 - outer).clamp(0.0, 1.0) - (0.5 - inner).clamp(0.0, 1.0)).clamp(0.0, 1.0);

            // The terminal on the right: x = 27.0..28.7, y = 5.0..9.0, with 1.7 corners on the right.
            let nub_d = sd_rrect(lx, ly, 25.5, 5.0, 3.2, 4.0, 1.7);
            let nub_cov = if lx >= 27.0 { (0.5 - nub_d).clamp(0.0, 1.0) } else { 0.0 };

            let a = (border_cov.max(nub_cov) * 0.5).clamp(0.0, 1.0);
            let v = (a * 255.0).round() as u8;
            let i = ((y * W + x) * 4) as usize;
            // White with premultiplied alpha: B=G=R=A.
            px[i] = v;
            px[i + 1] = v;
            px[i + 2] = v;
            px[i + 3] = v;
        }
    }
    Pic(Arc::new(Bitmap { w: W, h: H, px }))
}


fn side_step(cx: &Cx) -> f32 {
    slot_width(cx).max(32.)
}

fn side_align(cx: &Cx) -> Align {
    if cx.edge == Edge::Left { Align::Start } else { Align::End }
}

// Mirror the horizontal dock's pivot without expanding the bitmap's input bounds.
fn side_center(cx: &Cx, zoom: f32) -> f32 {
    ZOOM_Y + (cx.thickness() * 0.5 - ZOOM_Y) * zoom
}

fn side_extent(cx: &Cx, zoom: f32) -> f32 {
    cx.thickness().max(side_center(cx, zoom) + cx.app.bar_icon() * zoom * 0.5)
}

pub(crate) fn side_corner(cx: &Cx) -> f32 {
    if cx.app.config.bar.desktop_corner { 12. } else { 0. }
}

/// Expand from the resting pointer coordinate, consuming gaps before moving neighbours.
pub(crate) fn side_dock(cx: &Cx, places: &mut [(Cluster, RectF)]) -> Option<(f32, f32)> {
    if cx.app.sorting.is_some() || cx.app.app_sorting.is_some() || cx.app.config.dock.magnify == Magnify::Off {
        return None;
    }
    let y = cx.app.dock.filter(|d| d.monitor == cx.monitor)?.x? as f32;
    let i = places.iter().position(|p| p.0 == Cluster::Apps)?;
    let apps = places[i].1;
    let span = |list: &[(Cluster, RectF)]| list.iter().map(|p| p.1.h + CLUSTER_GAP).sum::<f32>();
    let bottom = cx.screen_h() - side_corner(cx);
    let p = (y - apps.y - 8.).clamp(0., apps.h - 16.);
    // A short list may need only a fraction of the full rise on its tighter side.
    let want = zoom_most(cx);
    let limit = |away, room: f32| {
        let growth = push(cx, away, want);
        if growth <= room || growth <= 0. { return want; }
        let base = 1. + SQUEEZE / cx.app.bar_icon();
        base + (want - base) * (room / growth).max(0.)
    };
    let above = limit(p, apps.y - span(&places[..i]));
    let below = limit(apps.h - 16. - p, bottom - apps.y - apps.h - span(&places[i + 1..]));
    let most = above.min(below);
    let before = push(cx, p, most);
    let after = push(cx, apps.h - 16. - p, most);
    places[i].1.y -= before;
    places[i].1.h += before + after;
    let mut start = apps.y - before;
    for (_, r) in places[..i].iter_mut().rev() {
        r.y = r.y.min(start - CLUSTER_GAP - r.h);
        start = r.y;
    }
    let mut end = apps.y + apps.h + after;
    for (_, r) in &mut places[i + 1..] {
        r.y = r.y.max(end + CLUSTER_GAP);
        end = r.y + r.h;
    }
    Some((p, most))
}

/// Measure the fixed clusters first. Always budget Start and, if needed, More.
pub(crate) fn side_layout(cx: &Cx) -> (usize, Vec<(Cluster, RectF)>) {
    // The four places in their order. A side bar has no pill, so the two upper and the two lower ones each join up.
    let zones = cx.app.config.bar.zones();
    let all = Zone::ALL.into_iter().zip(zones).flat_map(|(zone, list)| list.iter().map(move |id| (zone, Cluster::of(intern(id)))));
    let (top, bottom): (Vec<_>, Vec<_>) = all.filter(|p| p.1.shows(cx)).partition(|p| matches!(p.0, Zone::LeftEdge | Zone::Left));
    let [top, mut bottom] = [top, bottom].map(|list| list.into_iter().map(|p| p.1).collect::<Vec<_>>());
    let main = Cluster::Apps;
    if !top.contains(&Cluster::Status) && !bottom.contains(&Cluster::Status) && Cluster::Status.shows(cx) {
        bottom.push(Cluster::Status);
    }
    let w = cx.thickness();
    let x = if cx.edge == Edge::Left { cx.bar_gap() } else { cx.screen_w() - cx.bar_gap() - w };
    let step = side_step(cx);
    let total = cx.app.slots_on(cx.monitor).len();
    let mut entries: Vec<_> = top.into_iter().map(|c| (c, false)).chain(bottom.into_iter().map(|c| (c, true)))
        .map(|(c, lower)| {
            let h = if c == main { 16. + step * if total > 0 { 2. } else { 1. } }
                else { layout(cx.ink, &cluster(cx, c), w, f32::INFINITY).rect.h };
            (c, lower, h)
        }).collect();
    let room = cx.screen_h() - 28. + CLUSTER_GAP;
    let used = |items: &[(Cluster, bool, f32)]| items.iter().map(|e| e.2 + CLUSTER_GAP).sum::<f32>();
    while used(&entries) > room {
        let Some(i) = entries.iter().rposition(|e| !(e.0 == main || e.0 == Cluster::Status))
            .or_else(|| entries.iter().position(|e| e.0 == Cluster::Status)) else { break };
        entries.remove(i);
    }
    // Reserve only the growth that cannot fit in the outer margins. Keep the
    // same overflow cutoff during a sweep and leave the desktop corner free.
    let extra = (room - used(&entries)).max(0.);
    let growth = if cx.app.reduced_motion || cx.app.config.dock.magnify == Magnify::Off { 0. } else {
        ((zoom_most(cx) - 1.) * cx.app.bar_icon() - SQUEEZE).max(0.) * 1.5
    };
    let before = (growth - 14.).max(0.).min(extra);
    let reserve = (before + (growth + side_corner(cx) - 14.).max(0.)).min(extra);
    let mut cap = 0;
    if let Some(apps) = entries.iter_mut().find(|e| e.0 == main) {
        let slots = ((extra - reserve + apps.2 - 16.) / step).floor() as usize;
        cap = if total < slots { total } else { slots.saturating_sub(2) };
        apps.2 = 16. + step * (1 + cap + usize::from(cap < total)) as f32 + reserve;
    }
    let mut y = 14.;
    let mut end = cx.screen_h() - 14. + CLUSTER_GAP;
    let mut out = Vec::new();
    for &(c, lower, h) in entries.iter().filter(|e| !e.1).chain(entries.iter().rev().filter(|e| e.1)) {
        let at = if lower { end -= h + CLUSTER_GAP; end } else { y += h + CLUSTER_GAP; y - h - CLUSTER_GAP };
        out.push((c, RectF { x, y: at, w, h }));
    }
    out.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    // Keep the gap between lists available for drop targets while moving a cluster.
    if cx.app.sorting.as_ref().is_none_or(|s| s.bar != Some(cx.monitor)) {
        align_apps(cx, &mut out, cx.screen_h(), Span::even(0.));
    }
    if let Some((_, apps)) = out.iter_mut().find(|p| p.0 == main) {
        apps.y += before;
        apps.h -= reserve;
    }
    (cap, out)
}

/// Keep the configured order. The pill and adjacent clusters bound the free interval.
fn align_apps(cx: &Cx, places: &mut [(Cluster, RectF)], length: f32, pill: Span) {
    use pilune_core::config::AppAlignment;
    let Some(alignment) = cx.app.app_alignment() else { return };
    let Some(i) = places.iter().position(|p| p.0 == Cluster::Apps) else { return };
    let vertical = cx.edge.vertical();
    let axis = |r: RectF| if vertical { (r.y, r.h) } else { (r.x, r.w) };
    let (start, size) = axis(places[i].1);
    let mut lo = 14.;
    let mut hi = length - 14.;
    if !cx.apart() {
        let (before, after) = pill.wider(14.).on(length);
        if start < length * 0.5 { hi = before; } else { lo = after; }
    }
    for &(c, r) in places.iter() {
        if c == Cluster::Apps { continue; }
        let (pos, span) = axis(r);
        if pos < start { lo = lo.max(pos + span + CLUSTER_GAP); }
        else { hi = hi.min(pos - CLUSTER_GAP); }
    }
    if hi - lo < size { return; }
    let at = match alignment {
        AppAlignment::Start => lo,
        // With the pill on another edge, unequal side clusters should not shift the dock.
        AppAlignment::Center if cx.apart() => ((length - size) * 0.5).clamp(lo, (hi - size).max(lo)),
        AppAlignment::Center => (lo + hi - size) * 0.5,
        AppAlignment::End => hi - size,
        AppAlignment::At(percent) => lo + (hi - size - lo) * f32::from(percent) / 100.,
    };
    if vertical { places[i].1.y = at; } else { places[i].1.x = at; }
}

#[test]
fn transparent_start_keeps_the_icon_box_and_draws_white_panes_over_a_soft_shadow() {
    let ink = pilune_ui::Ink::new().unwrap();
    let logo = transparent_start(25.);
    let bounds = layout(&ink, &logo, 40., 40.).rect;
    assert_eq!((bounds.w, bounds.h), (25., 25.));
    let Kind::Row(children) = &logo.kind else { panic!("missing wrapper") };
    let Kind::Pic(image) = &children[0].kind else { panic!("missing Start bitmap") };
    let side = image.0.w as usize;
    let pixels = image.0.px.as_chunks::<4>().0;
    let pixel = |x, y| pixels[y * side + x];
    for x in [side / 4, side * 3 / 4] {
        for y in [side / 4, side * 3 / 4] {
            assert_eq!(pixel(x, y), [255; 4]);
        }
    }
    assert_eq!(pixel(0, 0), [0; 4]);
    assert!(matches!(pixel(side / 2, side / 2), [0, 0, 0, 1..=80]));
    assert!(pixel(side / 4, side - 8)[3] > pixel(side / 4, 7)[3]);
}

#[test]
fn number_shortcuts_follow_pins_that_displace_overflow_items() {
    let ink = pilune_ui::Ink::new().unwrap();
    let mut app = pilune_core::sample::app(&|name| pilune_ui::sample_pic(&ink, name));
    app.config.apps.groups.clear();
    app.config.dock.split_windows = false;
    let order: Vec<_> = app.slots_on(0).iter().map(BarItem::slot_key).collect();
    assert!(order.len() >= 3);
    app.config.apps.pinned = Some(vec![order[2].clone()]);
    let cx = Cx { apps_cap: Some(2), ..Cx::new(&app, 0, &ink) };
    let (visible, _) = split_items(&cx);
    assert_eq!(visible[1].slot_key(), order[2]);
    assert_eq!(number_slot(&cx, 1), 2);
    assert_eq!(number_slot(&cx, 2), 1);
}

#[test]
fn fixed_dock_width_matches_rendered_slots() {
    use pilune_core::config::Shape;
    let ink = pilune_ui::Ink::new().unwrap();
    let mut app = pilune_core::sample::app(&|name| pilune_ui::sample_pic(&ink, name));
    app.config.dock.labels = false;
    for shape in [Shape::Notch, Shape::Floating] {
        app.config.pill.shape = shape;
        for cap in 0..=app.slots_on(0).len() + 1 {
            let cx = Cx { apps_cap: Some(cap), ..Cx::new(&app, 0, &ink) };
            let width = measure_still(&cx, Cluster::Apps, cx.screen_w(), bar_h(&cx));
            let dock = cluster(&cx, Cluster::Apps);
            assert_eq!(width, layout(&ink, &dock, cx.screen_w(), bar_h(&cx)).rect.w);
        }
    }
}
