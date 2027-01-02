//! Places the bar, pill, panels, cards and menus on the screen. Pure functions: the same state gives the same list of
//! frames.

use pilune_core::t;
use pilune_core::color::{BLACK, Color, WHITE, adjust_chroma};
use pilune_core::config::{Config, Edge};
use pilune_core::data::TodoPin;
use pilune_core::msg::{Action, Card, Menu, Page, Place};
use pilune_core::settings;
use pilune_ui::node::{Fill, Gesture, Key, Kind, Len, Motion, Node, Shape as UiShape, row, shape, stack};
use pilune_ui::{Frame, Laid, RectF, Shadow, layout};
use pilune_ui::win::Island;

use crate::view::{self, Cluster, Cx, Span};

const CLEAR: Fill = Fill::Color(BLACK.alpha(0.0));
const EDGE: f32 = 14.0;

/// Work area reservations in logical pixels. An attached pill shares the bar's space.
pub fn reserved(c: &Config, edge: Edge) -> Vec<(Edge, f32)> {
    let pill = c.pill_at(edge);
    let mut bands = Vec::new();
    if !c.bar.auto_hide.enabled() { bands.push((edge, c.reserved_at(edge))); }
    if edge != pill && c.pill.reserve_space { bands.push((pill, c.bar_height_reserved())); }
    bands
}

fn bar_shadow(cx: &Cx) -> Shadow {
    match cx.app.bar_style(false) {
        0 => Shadow::None,
        18 => Shadow::Small,
        percent => Shadow::Bar(percent),
    }
}

/// Every place is worked out as if the bar were at the top. For a bar at the bottom it is mirrored across the middle of
/// the screen.
fn at_edge(cx: &Cx, r: RectF) -> RectF {
    if cx.below() { RectF { y: cx.screen_h() - r.y - r.h, ..r } } else { r }
}

/// The corners of a frame that touches the edge of the screen: only the two inner ones are round.
fn against_edge(cx: &Cx, r: f32) -> [f32; 4] {
    if cx.below() { [r, r, 0.0, 0.0] } else { [0.0, 0.0, r, r] }
}

fn frame(id: Key, rect: RectF, content: Node<Action>) -> Frame<Action> {
    Frame {
        id,
        rect,
        radius: [0.0; 4],
        fill: CLEAR,
        shadow: Shadow::None,
        background_opacity: 1.,
        opacity: 1.0,
        from: None,
        into: None,
        content,
        enter: None,
        leave: None,
    }
}

/// With frosted glass on, a solid background becomes a `Fill::Glass` with the dark color of the theme over it, by the
/// three glass sliders (by default 0.62–0.68, so white text always has a contrast of >= 4.5 even over a pure white
/// background).
pub fn glass_fill(cx: &Cx, fill: Fill) -> Fill {
    tinted_glass(cx, fill, None)
}

/// The least alpha from `least` up that keeps text on these colours readable over a white window.
fn readable_alpha(least: f32, colors: [Color; 2]) -> f32 {
    let readable = |a: f32| colors.into_iter().all(|c| {
        pilune_core::look::bg_contrast_ok(pilune_core::look::blend_over(c.alpha(a), WHITE))
    });
    if readable(least) { return least; }
    let (mut lo, mut hi) = (least, 1.);
    for _ in 0..8 {
        let mid = (lo + hi) * 0.5;
        if readable(mid) { hi = mid; } else { lo = mid; }
    }
    hi
}

/// The glass of an ordinary window: thin at the top, and solid on the way down.
fn window_glass(cx: &Cx, fill: Fill) -> Fill {
    if !cx.app.window_glass(cx.monitor) || is_clear(&fill) || cx.app.fullscreen.get(cx.monitor) == Some(&true) {
        return fill;
    }
    let (first, last) = match &fill {
        Fill::Color(c) => (*c, *c),
        Fill::Down(stops) | Fill::Fade(stops) | Fill::Across(stops) => match (stops.first(), stops.last()) {
            (Some(a), Some(b)) => (a.1, b.1),
            _ => return fill,
        },
        Fill::Pic(_) | Fill::Glass(_) | Fill::Mica(..) => return fill,
    };
    let surface = &cx.theme().surface;
    let thin = if surface.light {
        0.72 + f32::from(surface.glass.opacity.min(100)) * 0.0024
    } else {
        readable_alpha(surface.glass.wash_alpha() - 0.12, [first, last])
    };
    // How far down, and how much of the way to solid.
    let stops = [(0.0, 0.0), (0.3, 0.4), (0.75, 1.0), (1.0, 1.0)].map(|(y, solid)| {
        (y, pilune_core::color::mix_color(first, last, y).alpha(thin + (1.0 - thin) * solid))
    });
    Fill::Glass(Box::new(Fill::Fade(stops.to_vec())))
}

fn tinted_glass(cx: &Cx, fill: Fill, album: Option<(Color, Color)>) -> Fill {
    // Do not make DWM sample the picture of a game right after it went from independent flip to composition.
    if !cx.glass() || is_clear(&fill) || cx.app.fullscreen.get(cx.monitor) == Some(&true) {
        return fill;
    }
    glass_tint(cx.theme(), fill, album)
}

pub(crate) fn glass_tint(t: &pilune_core::color::Theme, fill: Fill, album: Option<(Color, Color)>) -> Fill {
    // Glass is a little denser at the top, unless it has one colour.
    let denser = if t.surface.flat { 0.0 } else { 1.0 };
    let tune = t.surface.glass;
    let mut base_a = tune.wash_alpha();
    let chroma = tune.chroma_scale();
    let tone = |c: Color| {
        if (chroma - 1.0).abs() < 0.01 { c } else { adjust_chroma(c, chroma) }
    };
    let (top, deep) = album.unwrap_or((t.top, t.deep));
    let top_c = tone(top);
    let deep_c = tone(deep);
    if album.is_none() && t.surface.light {
        // Even a black backdrop must leave enough light for secondary ink.
        base_a = 0.72 + f32::from(tune.opacity.min(100)) * 0.0024;
    } else if album.is_none() {
        // Dark glass must still work on a white document. Leave the previous
        // opacity untouched whenever both endpoints already meet the target.
        base_a = readable_alpha(base_a, [top_c, deep_c]);
    } else {
        // Bound every sRGB channel against white so the entire gradient, not just
        // its stops, stays dark enough for white text even on a bright desktop.
        let max_channel = |c: Color| c.r.max(c.g).max(c.b);
        let peak = max_channel(top_c).max(max_channel(deep_c));
        let floor = (255. - 115.) / (255. - f32::from(peak)).max(1.);
        base_a = base_a.max(floor.min(1.));
    }
    let tint = match fill {
        Fill::Down(_) => Fill::Down(vec![
            (0.0, top_c.alpha((base_a + 0.06 * denser).min(1.0))),
            (210.0, deep_c.alpha(base_a)),
        ]),
        Fill::Fade(_) => Fill::Fade(vec![
            (0.0, top_c.alpha((base_a + 0.04 * denser).min(1.0))),
            (1.0, deep_c.alpha(base_a)),
        ]),
        Fill::Color(_) | Fill::Pic(_) | Fill::Across(_) => Fill::Color(deep_c.alpha(base_a)),
        Fill::Glass(_) | Fill::Mica(..) => return fill,
    };
    Fill::Glass(Box::new(tint))
}

/// Multiply the corner factor of the frame. Circles and capsules (`r >= min(w, h) / 2`) always stay round.
pub fn scale_frame_radius(r: RectF, rad: [f32; 4], factor: f32) -> [f32; 4] {
    if (factor - 1.0).abs() < 0.001 {
        return rad;
    }
    let half = (r.w * 0.5).min(r.h * 0.5);
    rad.map(|v| if v > 0.0 && v < half - 0.5 { (v * factor).min(half) } else { v })
}

fn scale_node_radii(n: &mut Node<Action>, l: &Laid, factor: f32) {
    let half = (l.rect.w * 0.5).min(l.rect.h * 0.5);
    if n.radius > 0.0 && n.radius < half - 0.5 {
        n.radius = (n.radius * factor).min(half);
    }
    if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &mut n.kind {
        for (c, cl) in kids.iter_mut().zip(&l.kids) {
            scale_node_radii(c, cl, factor);
        }
    }
}

/// Only template images opt in. Never recolor multicolor tray icons or application artwork.
fn dark_template(pic: &mut pilune_core::data::Pic) {
    use pilune_core::data::{Bitmap, Pic};
    use std::sync::{Arc, Weak};
    type Cache = std::collections::VecDeque<(Weak<Bitmap>, Option<Pic>)>;
    thread_local! { static CACHE: std::cell::RefCell<Cache> = const { std::cell::RefCell::new(Cache::new()) }; }
    if pic.0.px.len() > 256 * 256 * 4 { return; }
    CACHE.with_borrow_mut(|cache| {
        if let Some((_, value)) = cache.iter().find(|(src, _)| src.as_ptr() == Arc::as_ptr(&pic.0)) {
            if let Some(p) = value { *pic = p.clone(); }
            return;
        }
        let template = pic.0.px.as_chunks::<4>().0.iter().all(|&[b,g,r,a]| {
            a < 12 || (b.min(g).min(r) >= a.saturating_sub(12))
        });
        let result = template.then(|| {
            let mut px = pic.0.px.clone();
            for p in px.as_chunks_mut::<4>().0 {
                let a = u16::from(p[3]);
                for (dst, v) in p[..3].iter_mut().zip([37u16, 27, 21]) { *dst = (a * v / 255) as u8; }
            }
            Pic(Arc::new(Bitmap { w: pic.0.w, h: pic.0.h, px }))
        });
        if cache.len() >= 48 { cache.pop_front(); }
        cache.push_back((Arc::downgrade(&pic.0), result.clone()));
        if let Some(p) = result { *pic = p; }
    });
}

/// Resolve semantic colors once, before the tree is shared by the painter and compositor.
/// Keep picture pixels, terminal cells, and opaque swatches in their original color space.
pub(crate) fn light_content<A>(node: &mut Node<A>) {
    dark_ink(node, true, BLACK);
}

// Transparent bars can also request dark ink in the dark theme.
// Preserve their existing wallpaper-dependent palette.
fn dark_ink<A>(node: &mut Node<A>, light_theme: bool, accent: Color) {
    use pilune_core::color::{BAD, INFO, LIGHT_INK, OK, WARN};

    fn ink(c: Color, light_theme: bool) -> Color {
        let base = c.alpha(1.);
        let color = if base == WHITE { LIGHT_INK }
            else if base == BLACK || base == crate::view::control::ON_WHITE { WHITE }
            else if base == OK { Color::rgb(0x00633f) }
            else if base == WARN { Color::rgb(0x854200) }
            else if base == BAD { Color::rgb(0xb22530) }
            else if base == INFO { Color::rgb(0x005b9e) }
            else if light_theme && pilune_core::look::luminance(base) > 0.38 {
                pilune_core::color::mix_color(base, BLACK, 0.48)
            } else { return c };
        let alpha = if light_theme && c.a > 0. { c.a.max(if color == WHITE { 0.82 } else { 0.74 }) }
            else if (0.4..0.8).contains(&c.a) { c.a.max(0.72) }
            else { c.a };
        color.alpha(alpha)
    }

    fn fill(c: Color, light_theme: bool) -> Color {
        if c.alpha(1.) == WHITE && c.a < 0.9 {
            if c == pilune_core::color::TILE { WHITE.alpha(0.64) }
            else if c == pilune_core::color::TILE2 { LIGHT_INK.alpha(0.052) }
            else { LIGHT_INK.alpha((c.a * 0.68).min(if light_theme { 0.22 } else { 1. })) }
        } else if c.alpha(1.) == BLACK && c.a < if light_theme { 0.65 } else { 0.5 } {
            LIGHT_INK.alpha(c.a * 0.32)
        } else {
            c
        }
    }

    fn resolve<A>(n: &mut Node<A>, inherited: Color, in_control: bool, light_theme: bool, accent: Color) {
        let ink = |c| ink(c, light_theme);
        let fill = |c| fill(c, light_theme);
        let in_control = light_theme && (in_control || n.drag.is_some()
            || matches!(n.control, pilune_ui::node::Control::Toggle(_)));
        // Muted buttons still need legible captions against paper.
        if light_theme && !n.on.is_empty() && (0.3..0.9).contains(&n.opacity) {
            n.opacity = 0.9;
        }
        let mut fg = n.color.map_or(inherited, |c| {
            if inherited == WHITE && c.alpha(1.) == WHITE { c } else { ink(c) }
        });
        if let Kind::Pic(p) = &mut n.kind && n.color == Some(WHITE) { dark_template(p); }
        if let Some(Fill::Color(c)) = &mut n.fill {
            if c.a >= 0.65 && !matches!(n.kind, Kind::Space) {
                fg = if pilune_core::look::luminance(*c) < 0.16 { WHITE } else { LIGHT_INK };
            }
            // Sliders and switches share a pale rail and a white thumb.
            // An inset rim separates the thumb from both the rail and paper.
            if in_control && matches!(n.kind, Kind::Space) {
                if n.w == n.h && *c == WHITE {
                    n.kind = Kind::Shape(UiShape::Edge { width: 1.5, value: 1., color: accent });
                    n.color = None;
                    return;
                }
                if c.alpha(1.) == WHITE && (0.15..=0.2).contains(&c.a) {
                    *c = LIGHT_INK.alpha(0.16);
                    if matches!(n.h, Len::Px(h) if h > 20.) {
                        n.kind = Kind::Shape(UiShape::Edge { width: 1.25, value: 1., color: Color::rgb(0x646c78) });
                    }
                    return;
                }
            }
            *c = if in_control && matches!(n.kind, Kind::Space) && c.a == 1.
                && matches!(n.h, Len::Px(h) if h <= 6.)
            {
                accent
            } else if matches!(n.kind, Kind::Space) && n.color == Some(*c) {
                ink(*c)
            } else {
                fill(*c)
            };
        }
        if n.color.is_some() || fg != inherited || matches!(n.kind, Kind::Input { .. }) {
            n.color = Some(fg);
        }
        n.hover = n.hover.map(|c| if c.alpha(1.) == WHITE {
            LIGHT_INK.alpha((c.a * 0.62).min(0.15))
        } else { c });
        match &mut n.kind {
            Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) => {
                for child in kids { resolve(child, fg, in_control, light_theme, accent); }
            }
            Kind::Shape(UiShape::Ring { color, track, .. } | UiShape::Bar { color, track, .. }) => {
                *color = if light_theme && *color == WHITE { accent } else { ink(*color) };
                *track = fill(*track);
            }
            Kind::Shape(UiShape::Line { color, area, .. }) => {
                *color = ink(*color);
                *area = area.map(fill);
            }
            // Decorative outlines should remain subtler than glyphs.
            Kind::Shape(UiShape::Edge { color, .. } | UiShape::Rim { color, .. }) => {
                let mapped = ink(*color);
                *color = if light_theme { mapped.alpha(color.a) } else { mapped };
            }
            _ => {}
        }
    }
    node.color.get_or_insert(WHITE);
    resolve(node, LIGHT_INK, false, light_theme, accent);
}

/// The one place where the common corner factor and the thin 1 px outline are applied to a frame.
fn decorate(cx: &Cx, f: Frame<Action>, allow_border: bool) -> Frame<Action> {
    decorate_frame(cx, f, allow_border, cx.theme().surface.light)
}

// Only these frames use monitor-relative coordinates. Standalone windows keep their own backgrounds.
fn decorate_overlay(cx: &Cx, mut f: Frame<Action>, allow_border: bool) -> Frame<Action> {
    apply_mica(cx, &mut f);
    decorate(cx, f, allow_border)
}

fn decorate_frame(cx: &Cx, mut f: Frame<Action>, allow_border: bool, light: bool) -> Frame<Action> {
    let s = cx.theme().surface;
    let factor = s.corners.factor();
    if (factor - 1.0).abs() >= 0.001 {
        f.radius = scale_frame_radius(f.rect, f.radius, factor);
        let laid = layout(cx.ink, &f.content, f.rect.w, f.rect.h);
        scale_node_radii(&mut f.content, &laid, factor);
    }
    if allow_border && s.thin_border && !is_clear(&f.fill) {
        let edge_r = f.radius[0].max(f.radius[2]);
        let border = shape(
            UiShape::Edge { width: 1.0, value: 1.0, color: WHITE.alpha(0.14 * f.background_opacity) },
            Len::Px(f.rect.w),
            Len::Px(f.rect.h),
        )
        .radius(edge_r);
        f.content = stack([f.content, border]).size(f.rect.w, f.rect.h);
    }
    let album = light && !matches!(f.fill, Fill::Mica(..)) && f.id == Key::of("pill") && !faint(cx) && match open_place(cx) {
        Some(Place::Start | Place::Chat | Place::Panel(_)) => false,
        _ => view::pill::album_colors(cx).is_some(),
    };
    if album {
        // Album art keeps its dark palette. Lift the light theme's dark accent.
        fn on_album(n: &mut Node<Action>, accent: Color) {
            if let Some(Fill::Color(c)) = &mut n.fill && *c == accent {
                *c = pilune_core::color::mix_color(accent, WHITE, 0.65);
            }
            if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &mut n.kind {
                for child in k { on_album(child, accent); }
            }
        }
        on_album(&mut f.content, cx.theme().accent_light);
    } else if light {
        dark_ink(&mut f.content, s.light, cx.theme().accent);
    }
    f
}

/// The point a frame slides out from at the edge of the screen, when the bar hides itself or shows over a fullscreen
/// app (`cham_mep`).
fn off_edge(cx: &Cx, r: RectF) -> Option<RectF> {
    let peeking = cx.app.fullscreen.get(cx.monitor).copied().unwrap_or(false);
    (peeking || cx.app.config.bar.auto_hide.enabled()).then(|| beyond(cx, r))
}

/// The strip that takes the mouse for an auto-hidden bar. While hidden it is a clear line at the edge. While shown it
/// covers the full height of the bar, so passing the gaps between the clusters still counts as being on the bar.
fn edge_strip(cx: &Cx, screen_w: f32, tucked: bool) -> Frame<Action> {
    let h = if tucked { 2.0 } else { cx.app.config.reserved_at(cx.edge) + 6.0 };
    let rect = if cx.edge.vertical() { side_band(cx, h) } else { at_edge(cx, RectF { x: 0., y: 0., w: screen_w, h }) };
    let area = row([]).size(rect.w, rect.h);
    let area = if tucked { area.button(t!("Hiện thanh", "Show bar"), Action::BarShow) } else { blank_area(cx, area) };
    // The tucked line stays above apps, like the one Windows keeps for its own hidden taskbar.
    let id = if tucked { "bar-reveal" } else { BAR_SPACE[2] };
    frame(Key::of(id), rect, area)
}

/// The frames that hold the empty parts of the bar: floating, notch and auto-hiding.
/// The strip behind the floating bar. It is in a window of its own, under the panels that open from the bar.
pub const BACKDROP: &str = "bar-backdrop";

/// The strip along the whole edge of the screen, as deep as the space the bar keeps free.
pub fn backdrop(cx: &Cx) -> Option<Frame<Action>> {
    use pilune_core::config::Backdrop;
    let bar = &cx.app.config.bar;
    if bar.backdrop == Backdrop::None || cx.notch() || cx.app.bar_tucked(cx.monitor) { return None; }
    let depth = cx.app.config.reserved_at(cx.edge);
    let rect = if cx.edge.vertical() { side_band(cx, depth) } else { at_edge(cx, RectF { x: 0., y: 0., w: cx.screen_w(), h: depth }) };
    let color = pilune_core::color::hex(&bar.backdrop_color).unwrap_or(cx.theme().deep);
    let fill = Fill::Color(color.alpha(f32::from(bar.backdrop_opacity) / 100.));
    let glass = bar.backdrop == Backdrop::Glass && bar.backdrop_blur > 0 && cx.app.glass_block.is_none();
    let slide = off_edge(cx, rect);
    Some(Frame {
        fill: if glass { Fill::Glass(Box::new(fill)) } else { fill },
        from: slide,
        into: slide,
        ..frame(Key::of(BACKDROP), rect, blank_area(cx, row([]).size(rect.w, rect.h)))
    })
}

pub const BAR_SPACE: [&str; 3] = ["bar-space", "notch-band", "bar-edge"];

/// Empty gestures belong below app windows. The painted notch band stays on top.
pub fn desktop_spaces() -> [Key; 3] {
    [BAR_SPACE[0], BAR_SPACE[2], "desktop-corner"].map(Key::of)
}

pub fn dock_clip(clusters: &[(Cluster, RectF)]) -> Option<(Key, RectF)> {
    clusters.iter().find(|(c, _)| *c == Cluster::Apps)
        .map(|(_, rect)| (Key::of("dock"), *rect))
}

pub fn near_bar(frames: &[Frame<Action>], x: f32, y: f32) -> bool {
    let Some(strip) = frames.first().filter(|f| f.id == Key::of(BAR_SPACE[2])) else { return false };
    let r = strip.rect;
    x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h
}

fn blank_area(cx: &Cx, mut n: Node<Action>) -> Node<Action> {
    use pilune_core::config::BlankAction;
    let bar = &cx.app.config.bar;
    n = n.on(Gesture::Right, Action::Open(Place::Menu(Menu::Windows)));
    if bar.double_click != BlankAction::None {
        n = n.on(Gesture::Double, Action::BlankBar(false));
    }
    if bar.middle_click != BlankAction::None {
        n = n.on(Gesture::Middle, Action::BlankBar(true));
    }
    if bar.wheel { n = n.wheel(view::bar_wheel); }
    n
}

/// The place of `r` once it has slid past the edge of the screen.
fn beyond(cx: &Cx, r: RectF) -> RectF {
    match cx.edge {
        Edge::Left => RectF { x: -r.w - 4., ..r },
        Edge::Right => RectF { x: cx.screen_w() + 4., ..r },
        Edge::Bottom => RectF { y: cx.screen_h() + 4., ..r },
        Edge::Top => RectF { y: -r.h - 4., ..r },
    }
}

/// The background and corners of the root node go to the frame, so the frame can stretch without being drawn again.
fn lift(content: &mut Node<Action>) -> (Fill, f32) {
    // A clickable root still paints its own hover after the background moves to the frame.
    let radius = content.radius;
    if content.hover.is_none() {
        content.radius = 0.;
    }
    (content.fill.take().unwrap_or(CLEAR), radius)
}

fn centered(screen_w: f32, y: f32, (w, h): (f32, f32)) -> RectF {
    RectF { x: (screen_w - w) * 0.5, y, w, h }
}

pub fn cluster_key(c: Cluster) -> Key {
    Key::at("cluster", c.id())
}

/// The place that is open on this screen.
fn open_place<'a>(cx: &Cx<'a>) -> Option<&'a Place> {
    cx.app.open.as_ref().filter(|o| o.monitor == cx.monitor).map(|o| &o.place)
}

pub fn tucked_strip(cx: &Cx, screen_w: f32) -> Frame<Action> {
    let mut strip = edge_strip(cx, screen_w, true);
    (strip.enter, strip.leave) = (Some(Action::BarNear(true)), Some(Action::BarNear(false)));
    strip
}

pub(crate) fn bar_pill_span(cx: &Cx) -> Span {
    if cx.apart() { return Span::even(0.0); }
    let Some(w) = open_width(cx) else { return view::pills_span(cx) };
    Span::beside(w, beside_open(cx, w, cx.screen_w()).map_or(0.0, |cx| view::pill::side_room(&cx)))
}

/// How wide the pill is while it has grown into something.
fn open_width(cx: &Cx) -> Option<f32> {
    Some(match open_place(cx)? {
        Place::Panel(Page::Home) => view::drawer::panel_width(cx) * view::panel_scale(cx),
        Place::Panel(_) => view::PANEL_W * view::panel_scale(cx),
        Place::Chat => view::ask::width(cx),
        Place::Start => view::start_width(cx),
        _ => return None,
    })
}

/// How the small pill stands beside something `w` wide: with the date, unless a cluster or an app would have to leave
/// the bar for it. `None` when the screen ends before it.
fn beside_open<'a>(cx: &Cx<'a>, w: f32, screen_w: f32) -> Option<Cx<'a>> {
    let short = Cx { short_clock: true, ..*cx };
    let fits = |cx: &Cx| (screen_w + w) * 0.5 + view::pill::side_room(cx) + view::SHOULDER_SZ <= screen_w;
    if !fits(&short) { return None; }
    let left = |cx: &Cx| {
        let span = Span::beside(w, view::pill::side_room(cx));
        let cx = view::bar::make_room(cx, screen_w, span);
        (view::bar(&Cx { pointer: None, apps_cap: None, ..cx }, screen_w, span).len(), view::apps_limit(&cx, screen_w, span))
    };
    let whole = Cx { short_clock: false, ..*cx };
    Some(if fits(&whole) && (cx.edge.vertical() || left(&whole) >= left(&short)) { whole } else { short })
}

/// The date, the time and the weather, a part of the bar while the pill shows something else.
pub const CLOCK: Cluster = Cluster::Widget(settings::CLOCK_ID);

/// Where the clock stands by default: to the right of the main pill, or of the panel the pill has grown into. `None` when
/// it is elsewhere, or when the pill window draws it, because the pill is not in this bar or the bar is out of sight.
fn clock_place<'a>(cx: &Cx<'a>, screen_w: f32) -> Option<(Cx<'a>, RectF)> {
    if cx.apart() || cx.app.bar_tucked(cx.monitor) { return None; }
    let wide = open_width(cx);
    let cx = match wide {
        Some(w) => beside_open(cx, w, screen_w)?,
        None => Cx { ..*cx },
    };
    let size = layout(cx.ink, &view::side_pill(&cx)?, screen_w, 100.0).rect;
    let main = wide.unwrap_or_else(|| layout(cx.ink, &view::pill_body(&cx), screen_w, 100.0).rect.w);
    let shoulder = if cx.notch() && wide.is_none() { view::SHOULDER_SZ } else { 0.0 };
    let x = (screen_w + main) * 0.5 + view::PILL_GAP + shoulder;
    Some((cx, RectF { x, y: cx.bar_gap(), w: size.w, h: size.h }))
}

/// The frames of the bar window, and the place of each cluster.
pub fn bar(cx: &Cx, screen_w: f32) -> (Vec<Frame<Action>>, Vec<(Cluster, RectF)>) {
    // The clusters on both sides move out exactly as far as the pill expands.
    let pill = bar_pill_span(cx);
    let cx = &view::bar::make_room(cx, screen_w, pill);
    if cx.edge.vertical() { return side_bar(cx); }
    let cap = view::apps_limit(cx, screen_w, pill);
    let sized = Cx { apps_cap: Some(cap), ..*cx };
    let dock = view::dock_pointer(&sized, screen_w, pill);
    let cx = &Cx { pointer: dock.map(|d| d.0), zoom: dock.map_or(sized.zoom, |d| d.1), ..sized };
    let mut places = view::bar(cx, screen_w, pill);
    // The clock beside the pill is no part of the rows, until it is dragged into one.
    let clock = clock_place(cx, screen_w);
    places.extend(clock.as_ref().map(|(_, r)| (CLOCK, *r)));
    let mut zones = vec![];
    let carried = cx.app.sorting.as_ref().filter(|s| s.bar == Some(cx.monitor));
    if let Some(s) = carried {
        let (y, h) = places.last().map_or((0.0, 0.0), |p| (p.1.y, p.1.h));
        let c = Cluster::of(s.id);
        zones = drop_zones(cx, &places, s.id, screen_w, pill, (y, h));
        if !places.iter().any(|p| p.0 == c) {
            // Out of the row, or without enough room where it would be dropped: the cluster stays under the pointer.
            let w = layout(cx.ink, &view::cluster(cx, c), screen_w, h).rect.w;
            places.push((c, RectF { x: cx.side_gap(), y, w, h }));
        }
    }
    let mut frames = Vec::with_capacity(places.len() + 2);
    let tucked = cx.app.bar_tucked(cx.monitor);
    let hides = cx.app.config.bar.auto_hide.enabled() || tucked;
    if hides {
        frames.push(edge_strip(cx, screen_w, tucked));
    }
    let bar = &cx.app.config.bar;
    if !hides && !cx.notch() {
        // Up to the screen edge, so a pointer pushed against it still lands here.
        let rect = at_edge(cx, RectF { x: 0., y: 0., w: screen_w, h: cx.bar_gap() + cx.app.bar_height() });
        frames.push(frame(Key::of(BAR_SPACE[0]), rect, blank_area(cx, row([]).size(rect.w, rect.h))));
    }
    if cx.notch() && !tucked {
        let mut band = blank_area(cx, view::notch_bar(cx, screen_w));
        let rect = RectF { x: 0.0, y: 0.0, w: screen_w, h: layout(cx.ink, &band, screen_w, 100.0).rect.h };
        let rect = at_edge(cx, rect);
        let (fill, _) = lift(&mut band);
        let slide = off_edge(cx, rect);
        frames.push(bar_background(cx, Frame { fill, from: slide, into: slide, ..frame(Key::of("notch-band"), rect, band) }));
    }
    let mut places: Vec<_> = places.into_iter().map(|(c, r)| (c, at_edge(cx, r))).collect();
    // A hidden bar still tells the place of each cluster, so a card opened with the keyboard knows where to flow out
    // from.
    let spread = cx.pointer.and_then(|_| {
        places.iter().find(|p| p.0 == Cluster::Apps)?;
        Some(((cx.app.dock?.x?, cx.app.dock_progress().to_bits()), view::bar::beside_apps(cx)))
    });
    for &(c, rect) in places.iter().filter(|_| !tucked) {
        let pointer_x = spread.as_ref().filter(|(_, moves)| moves(&(c, rect))).map(|(x, _)| *x);
        let cx = clock.as_ref().filter(|_| c == CLOCK).map_or(cx, |(short, _)| short);
        let mut content = view::cluster(cx, c);
        let (fill, radius) = lift(&mut content);
        if cx.app.background_opacity() < 100 { bar_contrast(&mut content); }
        // Magnified icons hang out of the cluster, so the icon row has a frame of its own over the background of the
        // cluster.
        let dock = (c == Cluster::Apps).then(|| {
            let mut icons = std::mem::replace(&mut content, view::movable(cx, row([]), c.id()));
            if bar_dark_ink(cx, rect) { dark_ink(&mut icons, cx.theme().surface.light, cx.theme().accent); }
            let h = view::dock_height(cx);
            let y = if cx.below() { rect.y + rect.h - h } else { rect.y };
            let rect = RectF { y, h, ..rect };
            let follow = |x: Option<f32>| Action::Dock(x.map(|x| x as i32));
            let icons = icons.h(Len::Px(rect.h));
            let mut icons = icons.follow(follow);
            icons.pointer_x = pointer_x;
            frame(Key::of("dock"), rect, icons)
        });
        let away = carried.is_some_and(|s| s.away && s.id == c.id());
        let mut f = cluster_frame(cx, c, rect, content, fill, radius);
        f.content.pointer_x = pointer_x;
        if c == Cluster::Apps { f.content.swell = view::bar::swell(cx, rect.w).map(Box::new); }
        if away { f.opacity = 0.5; }
        frames.push(f);
        frames.extend(dock.map(|d| Frame { opacity: if away { 0.5 } else { 1.0 }, from: off_edge(cx, d.rect), into: off_edge(cx, d.rect), ..d }));
    }
    if bar.desktop_corner && !tucked {
        // Never over the last cluster, and always wide enough to hit by pushing the pointer into the corner.
        let w = cx.side_gap().clamp(2.0, 14.0);
        let h = cx.app.bar_height() + cx.bar_gap();
        let rect = at_edge(cx, RectF { x: screen_w - w, y: 0.0, w, h });
        let slide = off_edge(cx, rect);

        let action = Action::Widget(pilune_core::widget::Do::Machine(pilune_core::widget::machine::Do::ShowDesktop));
        let mut area = row([]).size(w, h).hover(WHITE.alpha(0.42)).button(t!("Hiện desktop", "Show desktop"), action);
        area.hover_width = Some(1.5);
        frames.push(Frame { from: slide, into: slide, ..frame(Key::of("desktop-corner"), rect, area) });
    }
    frames.extend(zones);
    if hides {
        for f in &mut frames {
            (f.enter, f.leave) = (Some(Action::BarNear(true)), Some(Action::BarNear(false)));
        }
    }
    if clock.is_some() && view::pill::grown(cx) && let Some(f) = frames.iter_mut().find(|f| f.id == cluster_key(CLOCK)) {
        // On the way to the clock the panel beside it stays open.
        (f.enter, f.leave) = (Some(Action::PillEnter), Some(Action::PillLeave));
    }
    // It is beside the pill, and not one of the clusters that keep their distance to it.
    if clock.is_some() { places.retain(|p| p.0 != CLOCK); }
    (frames, places)
}

/// A visible slot in each of the four places that has nothing in it, while a cluster is being dragged.
fn drop_zones(cx: &Cx, places: &[(Cluster, RectF)], carried: pilune_core::widget::WidgetId, screen_w: f32, pill: Span, (y, h): (f32, f32)) -> Vec<Frame<Action>> {
    use pilune_core::settings::{STATUS_ID, Zone, zone_mark, zone_name};
    const W: f32 = 46.0;
    let bar = &cx.app.config.bar;
    let (edge, pill) = (cx.side_gap(), pill.wider(14.0));
    let filled = |zone| places.iter().any(|p| bar.zone_of(p.0.id()) == Some(zone));
    // The status cluster stands in the corner when no list has it.
    let corner = places.iter().find(|p| p.0 == Cluster::Status && !bar.has(STATUS_ID)).map(|p| p.1.x);
    let mut out: Vec<Frame<Action>> = vec![];
    for zone in Zone::ALL {
        let x = match zone {
            Zone::LeftEdge => edge,
            // Without the pill in the middle there is one row there, so one slot is enough.
            Zone::Left if cx.apart() => (screen_w - W) * 0.5,
            Zone::Right if cx.apart() => continue,
            Zone::Left => screen_w * 0.5 - pill.left - W,
            Zone::Right => screen_w * 0.5 + pill.right,
            Zone::RightEdge => corner.map_or(screen_w - edge, |x| x - 6.0) - W,
        };
        let taken = filled(zone) || cx.apart() && zone == Zone::Left && filled(Zone::Right);
        // Dropped on the corner, the status cluster goes back to its default place even when others stand there.
        let home = zone == Zone::RightEdge && carried == STATUS_ID && bar.has(STATUS_ID);
        let r = RectF { x, y, w: W, h };
        let covered = places.iter().any(|p| p.1.x < r.x + r.w && r.x < p.1.x + p.1.w);
        if (taken && !home) || (covered && !home) {
            continue;
        }
        let ring = shape(UiShape::Edge { width: 1.5, value: 1.0, color: cx.theme().accent.alpha(0.8) }, Len::Fill(1.0), Len::Fill(1.0))
            .radius(cx.app.bar_radius());
        let slot = stack([ring]).size(W, h).radius(cx.app.bar_radius()).bg(BLACK.alpha(0.35))
            .sort(zone_mark(zone), None).tip(zone_name(zone));
        out.push(frame(Key::at("drop-zone", zone_mark(zone)), at_edge(cx, r), slot));
    }
    out
}

fn beside(cx: &Cx, r: RectF, center: f32) -> RectF {
    let gap = cx.thickness() + cx.bar_gap() + 8.;
    let x = if cx.edge == Edge::Left { gap } else { cx.screen_w() - gap - r.w };
    RectF {
        x: x.clamp(0., (cx.screen_w() - r.w).max(0.)),
        y: (center - r.h * 0.5).clamp(EDGE, (cx.screen_h() - EDGE - r.h).max(EDGE)),
        ..r
    }
}

fn side_band(cx: &Cx, w: f32) -> RectF {
    RectF { x: if cx.edge == Edge::Left { 0. } else { cx.screen_w() - w }, y: 0., w, h: cx.screen_h() }
}

fn side_bar(cx: &Cx) -> (Vec<Frame<Action>>, Vec<(Cluster, RectF)>) {
    let (cap, mut places) = view::bar::side_layout(cx);
    let dock = view::bar::side_dock(cx, &mut places);
    let pointer = dock.map(|d| d.0);
    let cx = &Cx { apps_cap: Some(cap), pointer, zoom: dock.map_or(cx.zoom, |d| d.1), ..*cx };
    let tracking = pointer.and_then(|_| Some((cx.app.dock?.x?, cx.app.dock_progress().to_bits())));
    let tucked = cx.app.bar_tucked(cx.monitor);
    let hides = tucked || cx.app.config.bar.auto_hide.enabled();
    let mut out = Vec::new();
    if hides { out.push(edge_strip(cx, cx.screen_w(), tucked)); }
    let band = side_band(cx, cx.thickness() + cx.bar_gap());
    if !tucked && (cx.notch() || !hides) {
        let area = blank_area(cx, row([]).size(band.w, band.h));
        let mut base = frame(Key::of(BAR_SPACE[usize::from(cx.notch())]), band, area);
        if cx.notch() {
            base.fill = Fill::Color(cx.theme().surface.notch_strip);
            base.from = off_edge(cx, band);
            base.into = base.from;
            base = bar_background(cx, base);
        }
        out.push(base);
    }
    if let Some(s) = cx.app.sorting.as_ref().filter(|s| s.bar == Some(cx.monitor)) {
        let c = Cluster::of(s.id);
        if !places.iter().any(|p| p.0 == c) {
            let w = cx.thickness();
            let h = layout(cx.ink, &view::cluster(cx, c), w, f32::INFINITY).rect.h;
            let x = if cx.edge == Edge::Left { cx.bar_gap() } else { cx.screen_w() - band.w };
            places.push((c, RectF { x, y: 14., w, h }));
        }
    }
    for &(c, rect) in places.iter().filter(|_| !tucked) {
        let mut content = view::cluster(cx, c);
        let (fill, radius) = lift(&mut content);
        if cx.app.background_opacity() < 100 { bar_contrast(&mut content); }
        let icons = (c == Cluster::Apps).then(|| {
            let base = view::movable(cx, row([]).size(rect.w, rect.h), c.id());
            let mut icons = std::mem::replace(&mut content, base);
            if bar_dark_ink(cx, rect) { dark_ink(&mut icons, cx.theme().surface.light, cx.theme().accent); }
            let w = view::dock_height(cx);
            let x = if cx.edge == Edge::Left { rect.x } else { rect.x + rect.w - w };
            let bounds = RectF { x, w, ..rect };
            icons.pointer_x = tracking;
            let icons = icons.follow(|y| Action::Dock(y.map(|v| v as i32)));
            let slide = off_edge(cx, bounds);
            Frame { from: slide, into: slide, ..frame(Key::of("dock"), bounds, icons) }
        });
        let mut f = cluster_frame(cx, c, rect, content, fill, radius);
        f.content.pointer_x = tracking;
        if c == Cluster::Apps {
            // Pointer tracking is read from the frame root, including any border wrapper.
            f.content = f.content.follow(|y| Action::Dock(y.map(|v| v as i32)));
        }
        if cx.app.sorting.as_ref().is_some_and(|s| s.bar == Some(cx.monitor) && s.away && s.id == c.id()) {
            f.opacity = 0.5;
        }
        let opacity = f.opacity;
        out.push(f);
        out.extend(icons.map(|d| Frame { opacity, ..d }));
    }
    if let Some(s) = cx.app.sorting.as_ref().filter(|s| s.bar == Some(cx.monitor) && !cx.app.config.bar.locked) {
        // A side bar has a separate horizontal pill. Its two lists meet in the
        // open interval between the upper and lower clusters.
        let bar = &cx.app.config.bar;
        let mut top = EDGE;
        let mut bottom = band.h - EDGE;
        let mut taken = [false; 2];
        for &(c, r) in &places {
            if s.away && c.id() == s.id { continue; }
            let upper = matches!(bar.zone_of(c.id()), Some(settings::Zone::LeftEdge | settings::Zone::Left));
            if upper { top = top.max(r.y + r.h); } else { bottom = bottom.min(r.y); }
            if c != Cluster::Status || cx.app.side_of(c.id()).is_some() {
                taken[usize::from(!upper)] = true;
            }
        }
        let mid = (band.h * 0.5).clamp(top, bottom.max(top));
        let mut zone = |id, key, y, h| {
            if h > 0. {
                let r = RectF { y, h, ..band };
                out.push(frame(Key::of(key), r, row([]).size(r.w, r.h).sort(id, None)));
            }
        };
        if !taken[0] {
            let h = (mid - top).min(46.);
            zone(settings::LEFT_END, "left-end", mid - h, h);
        }
        if s.id == settings::STATUS_ID && cx.app.side_of(s.id).is_some() {
            zone(settings::RIGHT_EDGE, "right-end", band.h - 60., 46.);
        } else if !taken[1] {
            zone(settings::RIGHT_END, "right-end", mid, (bottom - mid).min(46.));
        }
    }
    if !tucked && cx.app.config.bar.desktop_corner {
        let h = view::bar::side_corner(cx);
        let r = RectF { y: band.h - h, h, ..band };
        let action = Action::Widget(pilune_core::widget::Do::Machine(pilune_core::widget::machine::Do::ShowDesktop));
        let area = row([]).size(r.w, r.h).hover(WHITE.alpha(0.42)).button(t!("Hiện desktop", "Show desktop"), action);
        out.push(frame(Key::of("desktop-corner"), r, area));
    }
    if hides {
        for f in &mut out {
            (f.enter, f.leave) = (Some(Action::BarNear(true)), Some(Action::BarNear(false)));
        }
    }
    (out, places)
}

fn bar_contrast(node: &mut Node<Action>) {
    match &mut node.kind {
        Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) => kids.iter_mut().for_each(bar_contrast),
        Kind::Text(..) | Kind::Icon(..) => {
            node.outline = true;
            if let Some(c) = &mut node.color && c.alpha(1.) == WHITE && c.a >= 0.5 {
                c.a = 1.;
            }
        }
        _ => {}
    }
}

fn apply_mica(cx: &Cx, frame: &mut Frame<Action>) {
    let t = cx.theme();
    let mat = t.surface.material;
    if mat.is_mica() && !is_clear(&frame.fill) {
        frame.fill = match &t.thumb {
            Some(src) => Fill::Mica(
                pilune_ui::paint::material_sample(src, mat, t.surface.light, t.surface.strength),
                [-frame.rect.x, -frame.rect.y, cx.screen_w(), cx.screen_h()],
            ),
            None => Fill::Color(t.deep),
        };
    }
}

/// So little background is left that text needs an edge of its own in what opens from the bar.
fn faint(cx: &Cx) -> bool {
    cx.app.background_opacity() < 50
}

/// The opacity and the material chosen for the bar. The pills and what opens from them have it too.
fn bar_background(cx: &Cx, mut frame: Frame<Action>) -> Frame<Action> {
    let opacity = cx.app.background_opacity();
    if opacity == 0 {
        frame.fill = CLEAR;
        frame.shadow = Shadow::None;
    } else {
        frame.background_opacity = f32::from(opacity) / 100.;
        frame.fill = glass_fill(cx, frame.fill);
        apply_mica(cx, &mut frame);
    }
    frame
}

/// Sample the cached wallpaper thumbnail at the cluster, never the desktop.
fn bar_dark_ink(cx: &Cx, rect: RectF) -> bool {
    let Some(here) = bar_ground(cx, rect) else { return cx.theme().surface.light };
    // Both inks read at about 3:1 on a middle tone. The whole bar picks one there, so neighbors never differ.
    if !(0.10..0.30).contains(&here) { return here > 0.19; }
    let bar = RectF { x: 0., y: 0., w: cx.screen_w(), h: cx.screen_h() };
    bar_ground(cx, bar).is_some_and(|all| all > 0.24)
}

/// Luminance under a part of the bar, or None when the theme alone decides.
fn bar_ground(cx: &Cx, rect: RectF) -> Option<f32> {
    let t = cx.theme();
    let opacity = f32::from(cx.app.background_opacity()) / 100.;
    if opacity >= 1. { return None; }
    let pic = t.thumb.as_ref()?;
    let (w, h) = (pic.0.w as usize, pic.0.h as usize);
    if w == 0 || h == 0 || pic.0.px.len() / 4 < w * h { return None; }
    let mut rgb = [0u32; 3];
    for i in 0..12 {
        let fraction = (i as f32 + 0.5) / 12.;
        let (x, y) = if cx.edge.vertical() {
            let y = (rect.y + rect.h * fraction) / cx.screen_h().max(1.);
            (if cx.edge == Edge::Left { 0 } else { w - 1 }, ((y * h as f32) as usize).min(h - 1))
        } else {
            let x = (rect.x + rect.w * fraction) / cx.screen_w().max(1.);
            (((x * w as f32) as usize).min(w - 1), if cx.below() { h - 1 } else { 0 })
        };
        let offset = (y * w + x) * 4;
        for (sum, channel) in rgb.iter_mut().zip(&pic.0.px[offset..]) { *sum += u32::from(*channel); }
    }
    let [b,g,r] = rgb.map(|v| (v / 12) as u8);
    let wash = if !cx.glass() { 1. } else if t.surface.light {
        0.72 + f32::from(t.surface.glass.opacity.min(100)) * 0.0024
    } else { t.surface.glass.wash_alpha() };
    let ground = pilune_core::look::blend_over(t.deep.alpha(opacity * wash), Color { r, g, b, a: 1. });
    Some(pilune_core::look::luminance(ground))
}

fn cluster_frame(cx: &Cx, c: Cluster, rect: RectF, mut content: Node<Action>, fill: Fill, radius: f32) -> Frame<Action> {
    if radius == 0.0 && content.hover.is_some() {
        // The notch band has no islands, so the hover light brings its own corners.
        content.radius = 9.0;
    }
    let slide = off_edge(cx, rect);
    let f = bar_background(cx, Frame {
        fill,
        radius: [radius; 4],
        shadow: if cx.notch() { Shadow::None } else { bar_shadow(cx) },
        from: slide,
        into: slide,
        ..frame(cluster_key(c), rect, content)
    });
    let dark_ink = bar_dark_ink(cx, rect);

    let mut f = decorate_frame(cx, f, !cx.notch(), dark_ink);
    let laid = layout(cx.ink, &f.content, rect.w, rect.h);
    inset_hover(&mut f.content, &laid, (rect.w, rect.h), f.radius[0]);
    if c == Cluster::Widget("discord") && !cx.notch() && view::voice::outlined(cx) { discord_outline(f) } else { f }
}

/// The blue of the Discord brand.
pub const DISCORD_BLUE: Color = Color::rgb(0x5865f2);

/// A line in Discord's blue around its item, so it stands out from the other ones on the bar.
fn discord_outline(mut f: Frame<Action>) -> Frame<Action> {
    let (w, h) = (f.rect.w, f.rect.h);
    let line = shape(UiShape::Rim { width: 1.56, color: DISCORD_BLUE }, Len::Px(w), Len::Px(h)).radius(f.radius[0]);
    f.content = stack([f.content, line]).size(w, h);
    f
}

/// Space between the light under the pointer and the edge of the bar behind it.
pub const HOVER_GAP: f32 = 4.0;

/// Keep the hover light of the buttons in a cluster [`HOVER_GAP`] away from its edges, with corners that follow the
/// corners of the cluster. The place to click stays as large as before.
fn inset_hover(n: &mut Node<Action>, l: &Laid, (w, h): (f32, f32), radius: f32) {
    let r = l.rect;
    // A light as large as the cluster has the very shape of the cluster.
    let whole = r.w >= w - 1.0 && r.h >= h - 1.0;
    if n.hover.is_some() && n.fill.is_none() && !whole {
        let [top, bottom] = n.feedback_inset;
        n.feedback_inset = [top.max(HOVER_GAP - r.y), bottom.max(r.y + r.h - (h - HOVER_GAP))];
        let side = (HOVER_GAP - r.x).max(r.x + r.w - (w - HOVER_GAP)).max(0.0);
        let mut width = n.hover_width.unwrap_or(r.w).min(r.w - 2.0 * side).max(0.0);
        let height = r.h - n.feedback_inset.iter().sum::<f32>();
        // What was a circle stays one when the bar is too low for all of it.
        if n.radius >= r.w * 0.5 - 0.01 { width = width.min(height); }
        n.hover_width = Some(width);
        if radius > 0.0 {
            n.radius = (radius - HOVER_GAP).max(4.0).min(width.min(height) * 0.5);
        }
    }
    if let Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) = &mut n.kind {
        // What scrolls moves away from where it was laid out, and its own frame already cuts it.
        if n.scroll { return; }
        for (kid, laid) in kids.iter_mut().zip(&l.kids) {
            inset_hover(kid, laid, (w, h), radius);
        }
    }
}

/// When a cluster changes its width (for example, the CPU reaches 100%), the whole row has to be worked out again.
pub(crate) fn update_machine(cx: &Cx, screen_w: f32, bar: &pilune_ui::Win<Action>, cache: &mut [Frame<Action>]) -> bool {
    let c = Cluster::Machine;
    if !cx.app.cluster_enabled(cx.monitor, c.id()) || cx.app.bar_tucked(cx.monitor) {
        return true;
    }
    update_cluster(cx, screen_w, bar, cache, c)
}

pub(crate) fn update_clock(cx: &Cx, screen_w: f32, bar: &pilune_ui::Win<Action>, cache: &mut [Frame<Action>]) -> bool {
    if cx.app.bar_tucked(cx.monitor) { return true; }
    if cx.edge.vertical() || !update_cluster(cx, screen_w, bar, cache, Cluster::Status) { return false; }
    if cache.iter().any(|f| f.id == cluster_key(CLOCK)) {
        // Beside an open panel it may go without the date.
        let place = clock_place(cx, screen_w);
        if !update_cluster(place.as_ref().map_or(cx, |p| &p.0), screen_w, bar, cache, CLOCK) { return false; }
    }
    // The time of a call runs on the same tick.
    let call = Cluster::Widget("discord");
    !cache.iter().any(|f| f.id == cluster_key(call)) || update_cluster(cx, screen_w, bar, cache, call)
}

fn update_cluster(cx: &Cx, screen_w: f32, bar: &pilune_ui::Win<Action>, cache: &mut [Frame<Action>], c: Cluster) -> bool {
    let Some(old) = cache.iter_mut().find(|f| f.id == cluster_key(c)) else { return false };
    let mut content = view::cluster(cx, c);
    if layout(cx.ink, &content, screen_w, old.rect.h).rect.w != old.rect.w {
        return false;
    }
    let (fill, radius) = lift(&mut content);
    if cx.app.background_opacity() < 100 { bar_contrast(&mut content); }
    let mut next = cluster_frame(cx, c, old.rect, content, fill, radius);
    next.enter.clone_from(&old.enter);
    next.leave.clone_from(&old.leave);
    if *old != next {
        if !bar.replace_fixed(next.clone()) { return false; }
        *old = next;
    }
    true
}

/// The room for the pill to show lyrics. The clusters beside it change by a few pixels with their numbers, so it
/// changes only when the room is too small or much too large, to keep the pill from stretching all the time.
pub fn steady_room(old: f32, room: f32) -> f32 {
    if (old..=old + 48.0).contains(&room) { old } else { ((room / 8.0).floor() * 8.0 - 8.0).max(view::LYRIC_W) }
}

/// The frames of the pill window: the pill, or the main panel when it is open on this screen. The first frame is the
/// pill.
pub fn pill(cx: &Cx, screen_w: f32) -> Vec<Frame<Action>> {
    if cx.apart() && matches!(open_place(cx), Some(Place::Start)) {
        // The pill is far from the Windows button, so Start slides up from the bar, and the pill gives way until it
        // closes.
        let y = cx.app.bar_height() + 8. + cx.bar_gap();
        let mut start = grown(cx, view::start(cx), screen_w, y);
        if cx.edge.vertical() {
            let y = view::bar::side_layout(cx).1.into_iter().find(|p| p.0 == Cluster::Apps).map_or(EDGE, |p| p.1.y);
            start.rect = beside(cx, start.rect, y + 24.);
        }
        let away = beyond(cx, start.rect);
        (start.id, start.from, start.into) = (Key::of("start"), Some(away), Some(away));
        (start.enter, start.leave) = (Some(Action::PillEnter), Some(Action::PillLeave));
        return vec![start];
    }
    let cx = &cx.for_pill();
    if cx.app.pill_tucked(cx.monitor) && cx.app.terminal_alert.is_none() {
        // Shrunk to a line at the edge: a touch brings the pill out, and it covers almost nothing of the app below.
        let rect = at_edge(cx, centered(screen_w, 0.0, view::TUCKED));
        let handle = row([])
            .size(rect.w, rect.h)
            .button(t!("Hiện pill", "Show pill"), Action::PillClick)
            .on(Gesture::Right, Action::Open(Place::Menu(Menu::Pill)));
        return vec![Frame {
            fill: Fill::Color(BLACK.alpha(0.6)),
            radius: against_edge(cx, rect.h * 0.7),
            enter: Some(Action::PillEnter),
            leave: Some(Action::PillLeave),
            ..frame(Key::of("pill"), rect, handle)
        }];
    }
    let notch = cx.notch();
    let y = cx.bar_gap();
    let mut out = match open_place(cx) {
        Some(Place::Panel(page)) => {
            // Opened by hovering, the panel covers the pill, so it takes the pill's right-click too.
            let panel = view::panel(cx, *page).on(Gesture::Right, Action::Open(Place::Menu(Menu::Pill)));
            let k = view::panel_scale(cx);
            vec![grown(cx, if k < 1.0 { panel.shrink(k).crisp_text() } else { panel }, screen_w, y)]
        }
        Some(Place::Chat) => vec![grown(cx, view::ask::panel(cx), screen_w, y)],
        Some(Place::Start) => vec![grown(cx, view::start(cx), screen_w, y)],
        _ => {
            let mut body = view::pill_body(cx).wheel(view::bar_wheel);
            let size = layout(cx.ink, &body, screen_w, 100.0).rect;
            // The main pill keeps the very middle, whatever the small one beside it shows.
            let rect = at_edge(cx, centered(screen_w, y, (size.w, size.h)));
            let (fill, radius) = lift(&mut body);
            if cx.app.background_opacity() < 100 { bar_contrast(&mut body); }
            let mut main = frame(Key::of("pill"), rect, body);
            let slide = off_edge(cx, rect);
            (main.from, main.into) = (slide, slide);
            let album = view::pill::album_colors(cx);
            if notch {
                let bg = album.map_or(cx.theme().surface.notch, |c| c.0);
                (main.fill, main.radius) = (tinted_glass(cx, Fill::Color(bg), album), against_edge(cx, view::NOTCH_RADIUS));
            } else {
                (main.fill, main.radius, main.shadow) = (tinted_glass(cx, fill, album), [radius; 4], bar_shadow(cx));
            }
            let main = bar_background(cx, main);
            let main = decorate_frame(cx, main, !notch, bar_dark_ink(cx, rect));
            let mut frames = vec![main];
            if notch && !cx.glass() && !matches!(frames[0].fill, Fill::Mica(..)) {
                let (left, right) = view::shoulders(cx);
                let s = view::SHOULDER_SZ;
                let at = |x| at_edge(cx, RectF { x, y: 0.0, w: s, h: s });
                frames.push(frame(Key::of("shoulder-left"), at(rect.x - s), left));
                frames.push(frame(Key::of("shoulder-right"), at(rect.x + rect.w), right));
            }
            frames
        }
    };
    out[0].enter = Some(Action::PillEnter);
    out[0].leave = Some(Action::PillLeave);
    if cx.apart() || cx.app.bar_tucked(cx.monitor) {
        out.extend(side_pill(cx, out[0].rect, screen_w));
    }
    out
}

/// The small pill to the right of the main one, or of the panel the main one has grown into. The bar draws it itself
/// while it is there, see [`clock_place`].
fn side_pill(cx: &Cx, main: RectF, screen_w: f32) -> Option<Frame<Action>> {
    let cx = &match open_width(cx) {
        Some(w) if view::pill::grown(cx) => beside_open(cx, w, screen_w)?,
        _ => Cx { ..*cx },
    };
    let notch = cx.notch();
    let mut body = view::side_pill(cx)?;
    let size = layout(cx.ink, &body, screen_w, 100.0).rect;
    let after = main.x + main.w + view::PILL_GAP + if notch && !view::pill::grown(cx) { view::SHOULDER_SZ } else { 0.0 };
    let rect = at_edge(cx, RectF { x: after, y: cx.bar_gap(), w: size.w, h: size.h });
    let (fill, radius) = lift(&mut body);
    if cx.app.background_opacity() < 100 { bar_contrast(&mut body); }
    let mut f = frame(view::SIDE_PILL, rect, body);
    (f.from, f.into) = (off_edge(cx, rect), off_edge(cx, rect));
    if notch {
        let bg = Fill::Color(cx.theme().surface.notch);
        (f.fill, f.radius) = (tinted_glass(cx, bg, None), against_edge(cx, view::NOTCH_RADIUS));
    } else {
        (f.fill, f.radius, f.shadow) = (tinted_glass(cx, fill, None), [radius; 4], bar_shadow(cx));
    }
    if view::pill::grown(cx) {
        // On the way to the clock the panel beside it stays open.
        (f.enter, f.leave) = (Some(Action::PillEnter), Some(Action::PillLeave));
    } else if cx.app.config.bar.auto_hide.enabled() && !cx.apart() {
        (f.enter, f.leave) = (Some(Action::BarNear(true)), Some(Action::BarNear(false)));
    }
    let f = bar_background(cx, f);
    Some(decorate_frame(cx, f, !notch, bar_dark_ink(cx, rect)))
}

/// About as wide as the pill is with the date in it.
const COVERED_PILL_W: f32 = 200.0;

/// The pill has expanded into the main panel or Start.
fn grown(cx: &Cx, mut content: Node<Action>, screen_w: f32, y: f32) -> Frame<Action> {
    let max_w = if matches!(open_place(cx), Some(Place::Start)) {
        view::start_width(cx)
    } else if matches!(open_place(cx), Some(Place::Panel(Page::Home))) {
        view::panel_width(cx)
    } else {
        view::START_W
    };
    let size = layout(cx.ink, &content, max_w, f32::INFINITY).rect;
    if faint(cx) { bar_contrast(&mut content); }
    let (_, _) = lift(&mut content);
    let r = view::PANEL_RAD;
    let fill = glass_fill(cx, view::panel::panel_fill(cx, 1.0));
    let radius = if cx.notch() { against_edge(cx, r) } else { [r; 4] };
    // Over a fullscreen app the pill is hidden and has no frame to grow, so this one starts at its place and size.
    let covered = cx.app.fullscreen.get(cx.monitor) == Some(&true);
    let from = covered.then(|| at_edge(cx, centered(screen_w, y, (size.w.min(COVERED_PILL_W), cx.app.bar_height()))));
    let f = bar_background(cx, Frame {
            fill,
            from,
            radius,
            shadow: Shadow::Large,
            ..frame(Key::of("pill"), at_edge(cx, centered(screen_w, y, (size.w, size.h))), content)
    });
    decorate(cx, f, !cx.notch())
}

/// The cluster of the bar that this card belongs to.
pub fn home(app: &pilune_core::app::App, c: &Card) -> Cluster {
    match c {
        Card::Machine(_) => Cluster::Machine,
        Card::Quota => Cluster::Quota,
        Card::Tray | Card::Notices | Card::Control(_) => Cluster::Status,
        Card::Windows(_) | Card::Group(_) => Cluster::Apps,
        Card::Project => Cluster::Project,
        Card::GitHub => Cluster::GitHub,
        Card::Walls(_) => Cluster::Walls,
        Card::Widget("disks") if app.side_of("disks").is_none() => Cluster::Machine,
        Card::Widget(id) => Cluster::Widget(id),
    }
}

/// It is still the open card, only its page or numbers change. Then the card keeps its place even if the cluster moves
/// a little.
pub fn same_spot(a: &Place, b: &Place) -> bool {
    match (a, b) {
        (Place::Card(Card::Windows(a)), Place::Card(Card::Windows(b))) => a == b,
        (Place::Card(Card::Group(a)), Place::Card(Card::Group(b))) => a == b,
        (Place::Card(Card::Widget(a)), Place::Card(Card::Widget(b))) => a == b,
        (Place::Card(a), Place::Card(b)) => std::mem::discriminant(a) == std::mem::discriminant(b),
        _ => a == b,
    }
}

/// The Discord item pulled off the bar, in a window of its own whose corner is the item's.
pub fn voice_float(cx: &Cx) -> Frame<Action> {
    let mut content = view::voice::bubble(cx);
    let rect = layout(cx.ink, &content, cx.screen_w(), cx.screen_h()).rect;
    let (_, radius) = lift(&mut content);
    let theme = cx.theme();
    // Any window can be behind it, so it is solid even when the bar is see-through or a notch.
    let fill = Fill::Fade(vec![(0.0, theme.top), (1.0, theme.deep)]);
    discord_outline(decorate(cx, Frame { fill, radius: [radius; 4], shadow: Shadow::Small, ..frame(Key::of("voice-float"), rect, content) }, true))
}

pub fn pinned_todo(cx: &Cx, pin: TodoPin, width: f32, max_h: f32) -> Option<Frame<Action>> {
    let cx = &cx.for_pill();
    let content = view::panel::pinned_todo(cx, pin, width, max_h)?;
    let rect = layout(cx.ink, &content, width, max_h).rect;
    let frame = Frame {
        fill: glass_fill(cx, view::panel::panel_fill(cx, 1.0)),
        radius: [view::PANEL_RAD; 4],
        shadow: Shadow::Large,
        ..frame(Key::of("pinned-todo"), rect, content)
    };
    Some(decorate_overlay(cx, frame, true))
}

/// The frame of a card or menu, which flows out of `anchor` and stays fully on the screen.
pub fn pop(cx: &Cx, place: &Place, screen_w: f32, anchor: RectF) -> Option<Frame<Action>> {
    // When the pill and the bar are at different edges, the card goes with the one it flows out of.
    let low = anchor.y + anchor.h * 0.5 > cx.screen_h() * 0.5;
    let floats = matches!(place, Place::Card(Card::Widget("discord"))) && cx.app.voice_floating();
    let side = !floats && cx.edge.vertical() && !matches!(place, Place::Menu(Menu::Pill | Menu::StartApp(_)));
    let cx = &Cx { edge: if floats { Edge::Top } else if side || !cx.apart() { cx.edge } else if low { Edge::Bottom } else { Edge::Top }, ..*cx };
    let (id, mut content, grows) = match place {
        Place::Card(c) => {
            let key = match c {
                // Passing on to another app or group cross-fades the content.
                Card::Windows(id) if !id.is_empty() => Key::at("card", id.as_str()),
                Card::Group(i) => Key::at("card-group", *i),
                Card::Machine(_) => Key::at("card", "machine"),
                Card::Quota => Key::at("card", "quota"),
                Card::Tray => Key::at("card", "tray"),
                Card::Notices => Key::at("card", "notices"),
                Card::Windows(_) => Key::at("card", "windows"),
                Card::Control(_) => Key::at("card", "control"),
                Card::Project => Key::at("card", "project"),
                Card::GitHub => Key::at("card", "github"),
                Card::Walls(_) => Key::at("card", "walls"),
                Card::Widget(id) => Key::at("card", id),
            };
            // Every card uses the same frame, so a click on another cluster slides the card there and cross-fades its
            // content.
            ("card", view::card(cx, c).key(key, Motion::Slide), true)
        }
        Place::Menu(m) => {
            let key = match m {
                Menu::App(id) | Menu::StartApp(id) => Key::at("menu", id.as_str()),
                Menu::Group(i) => Key::at("menu-group", *i),
                Menu::Pill => Key::at("menu", ""),
                Menu::Windows => Key::at("menu", "windows"),
                Menu::Cluster(id) | Menu::StatusIcon(id) => Key::at("menu", id),
                Menu::Tray(_) => Key::at("menu", "tray"),
            };
            ("menu", view::menu(cx, m).key(key, Motion::Slide), false)
        }
        Place::Panel(_) | Place::Chat | Place::Start => return None,
    };
    let previewing = matches!(place, Place::Card(Card::Windows(id)) if !id.is_empty())
        || matches!(place, Place::Card(Card::Group(_)));
    let hover = match place {
        _ if previewing => Some((Action::PreviewEnter, Action::PreviewLeave)),
        Place::Card(Card::Widget("discord")) => Some((Action::VoiceEnter, Action::VoiceLeave)),
        _ => None,
    };
    let (enter, leave) = hover.unzip();
    let room = if previewing { screen_w - 2.0 * EDGE } else { 440.0 };
    let size = layout(cx.ink, &content, room, f32::INFINITY).rect;
    let (fill, radius) = lift(&mut content);
    let x = (anchor.x + (anchor.w - size.w) * 0.5).clamp(EDGE, (screen_w - EDGE - size.w).max(EDGE));
    let x = match () {
        () if !floats => x,
        () if anchor.x + anchor.w * 0.5 < screen_w * 0.5 => anchor.x + anchor.w + 8.0,
        () => anchor.x - size.w - 8.0,
    };
    let y = match place {
        // The menu of an app in Start is right beside its slot.
        Place::Menu(Menu::StartApp(_)) => {
            (anchor.y + anchor.h - 12.0).min(cx.screen_h() - EDGE - size.h).max(EDGE)
        }
        // Below an icon on the Dock, leave room for the magnified icon.
        Place::Card(Card::Windows(_) | Card::Group(_)) | Place::Menu(Menu::App(_) | Menu::Group(_)) => {
            view::dock_reach(cx) + cx.bar_gap()
        }
        // Beside the floating item, and off a bar at the top or bottom.
        _ if floats => {
            let bar = cx.app.bar_edge(cx.monitor);
            let taken = |edge| if bar == edge { cx.app.bar_height() + 8. + cx.bar_gap() } else { EDGE };
            let top = taken(Edge::Top);
            (anchor.y + (anchor.h - size.h) * 0.5).clamp(top, (cx.screen_h() - taken(Edge::Bottom) - size.h).max(top))
        }
        _ => cx.app.bar_height() + 8. + cx.bar_gap(),
    };
    let rect = RectF { x, y, w: size.w, h: size.h };
    // Over Start a menu keeps its own colour, and what opens beside the floating item stays solid, because any window can
    // be behind it. Everything else is the open part of a pill, with its colours, opacity and material.
    let in_start = matches!(place, Place::Menu(Menu::StartApp(_)));
    let open = !in_start && !floats;
    let fill = if open && !grows {
        let t = cx.theme();
        Fill::Down(vec![(0.0, t.top), (190.0, t.surface.bottom)])
    } else {
        fill
    };
    if open && faint(cx) { bar_contrast(&mut content); }
    let f = Frame {
            enter,
            leave,
            fill: glass_fill(cx, fill),
            radius: [radius; 4],
            shadow: Shadow::Large,
            from: (grows || !cx.app.reduced_motion).then_some(anchor),
            into: grows.then_some(anchor),
            ..frame(Key::of(id), if side {
                let mut r = beside(cx, rect, anchor.y + anchor.h * 0.5);
                if cx.app.config.dock.magnify != pilune_core::config::Magnify::Off
                    && cx.app.dock.is_some_and(|d| d.monitor == cx.monitor && d.x.is_some())
                    && matches!(place, Place::Card(Card::Windows(_) | Card::Group(_)) | Place::Menu(Menu::App(_) | Menu::Group(_) | Menu::Windows))
                {
                    let extra = view::dock_height(cx) - cx.thickness();
                    r.x = (r.x + if cx.edge == Edge::Left { extra } else { -extra }).clamp(0., (screen_w - r.w).max(0.));
                }
                r
            } else if in_start { rect } else { at_edge(cx, rect) }, content)
    };
    Some(if open { decorate(cx, bar_background(cx, f), true) } else { decorate_overlay(cx, f, true) })
}

/// The parts of the bar that what opens beside them runs into like water.
pub fn islands<'a>(frames: impl IntoIterator<Item = &'a Frame<Action>>, edge: Edge) -> Vec<Island> {
    frames.into_iter().filter(|f| f.rect.w.min(f.rect.h) >= 16.).filter_map(|f| Island::of(f, edge)).collect()
}

/// The Alt+Tab frame, in the middle of the top edge of the screen, even with the bar at the bottom.
pub fn switch(cx: &Cx, screen_w: f32) -> Frame<Action> {
    // Leave room for the shadow, so the panel does not reach a screen that runs on another GPU.
    let margin = Shadow::Large.margin();
    let room = screen_w - (2.0 * EDGE).max(margin[0] + margin[2]);
    switch_frame(cx, screen_w, view::switch(cx, room))
}

/// Numbers, close buttons and the ring for the window that lies over [`switch`], in a clear frame that moves with it.
pub fn switch_marks(cx: &Cx, screen_w: f32, under: &Frame<Action>) -> Frame<Action> {
    let margin = Shadow::Large.margin();
    let room = screen_w - (2.0 * EDGE).max(margin[0] + margin[2]);
    Frame { rect: under.rect, from: under.from, into: under.into, fill: CLEAR, shadow: Shadow::None,
        ..switch_frame(cx, screen_w, view::switch_marks(cx, room)) }
}

fn switch_frame(cx: &Cx, screen_w: f32, mut content: Node<Action>) -> Frame<Action> {
    let size = layout(cx.ink, &content, screen_w, f32::INFINITY).rect;
    let (fill, radius) = lift(&mut content);
    decorate_overlay(
        cx,
        Frame {
            fill: glass_fill(cx, fill),
            radius: [radius; 4],
            shadow: Shadow::Large,
            ..frame(Key::of("switch"), centered(screen_w, 10.0, (size.w, size.h)), content)
        },
        true,
    )
}

/// Give the frame of an ordinary window the corners of the Start menu, and a hairline in place of a shadow.
/// A maximized window fills the screen, so it stays square.
pub fn window(cx: &Cx, mut f: Frame<Action>, maximized: bool) -> Frame<Action> {
    if !maximized {
        let r = view::PANEL_RAD * cx.theme().surface.corners.factor();
        let line = if cx.theme().surface.light { BLACK } else { WHITE };
        let edge = shape(UiShape::Edge { width: 1.0, value: 1.0, color: line.alpha(0.14) }, Len::Px(f.rect.w), Len::Px(f.rect.h))
            .radius(r);
        f.radius = [r; 4];
        f.content = stack([f.content, edge]).size(f.rect.w, f.rect.h);
    }
    f
}

/// The only frame of the Settings window. [`window`] adds the corners.
pub fn settings(cx: &Cx, s: &pilune_core::settings::Settings) -> Frame<Action> {
    let mut content = view::settings::settings(cx, s);
    let (fill, _) = lift(&mut content);
    let (w, h) = view::settings::window_size(cx);
    decorate(cx, Frame { fill, ..frame(Key::of("settings"), RectF { x: 0.0, y: 0.0, w, h }, content) }, false)
}

/// The only frame of the Task Manager window. Windows makes its shadow and corners.
pub fn taskmgr(cx: &Cx, tm: &pilune_core::taskmgr::TaskMgrState) -> Frame<Action> {
    let mut content = view::taskmgr::taskmgr(cx, tm);
    let (fill, _) = lift(&mut content);
    let (w, h) = view::taskmgr::window_size(cx);
    let fill = window_glass(cx, fill);
    decorate(cx, Frame { fill, ..frame(Key::of("taskmgr"), RectF { x: 0.0, y: 0.0, w, h }, content) }, false)
}

/// The magnifier while a color is picked.
pub fn loupe(rect: RectF, content: Node<Action>) -> Frame<Action> {
    frame(Key::of("loupe-frame"), rect, content)
}

/// A clear color is still a valid background, for frames without one of their own.
pub fn is_clear(f: &Fill) -> bool {
    matches!(f, Fill::Color(Color { a, .. }) if *a == 0.0)
}
