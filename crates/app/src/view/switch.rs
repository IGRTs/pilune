//! Alt+Tab.

use pilune_core::{t, tf};
use pilune_core::color::{BLACK, Color, MUTED, WHITE};
use pilune_core::data::{AppEntry, AppWindow, WindowId};
use pilune_core::msg::Action;
use pilune_core::switch::Switch;
use pilune_core::config::{AltTabStyle, AltTabStyle::*, StartConfig};
use pilune_ui::node::{Align, Fill, Gesture, Key, Kind, Len, Motion, Node, Shape, col, icon, row, shape, stack, text};

use super::{Cx, ellipsis, exact};

const PAD: f32 = 14.0;
/// From the edge of a preview cell to its picture. The ring takes the outer 2 px.
const INSET: f32 = 5.0;
const PREVIEW_W: f32 = 184.0;
const ASPECT: f32 = 1.6;
/// Title and app under a preview.
const LINES_H: f32 = 42.0;
/// One line of text under the cells.
const CAPTION_H: f32 = 36.0;
const RING: f32 = 2.0;
const RADIUS: f32 = 18.0;
/// The number and the close button lie on the picture, this far from its corners.
const MARK: f32 = 6.0;
const NUMBER: f32 = 18.0;
const CLOSE: f32 = 22.0;
/// The close button is pressed on a little more than is seen.
const PRESS: f32 = 28.0;
const HINT_H: f32 = 22.0;
const QUIET: Color = WHITE.alpha(0.45);
// Panel padding, search row, the bar above it and clearance on both sides.
const AROUND: f32 = 2.0 * PAD + MARK + HINT_H + 80.0;

type N = Node<Action>;

#[derive(Clone, Copy)]
pub(super) struct Options {
    pub style: AltTabStyle,
    pub size: f32,
    pub dim: f32,
    pub titles: bool,
}

impl Options {
    pub fn new(c: &StartConfig) -> Self {
        Self {
            style: c.alt_tab_style,
            size: c.alt_tab_size as f32 / 100.0,
            dim: c.alt_tab_dim as f32 / 100.0,
            titles: c.alt_tab_titles,
        }
    }

    fn picked_title(self) -> bool {
        self.style == Icons || (self.style == Previews && !self.titles)
    }

    /// Between two cells, and from the edge of a cell to what it shows.
    fn space(self) -> (f32, f32) {
        if self.style == Previews { (2.0, INSET) } else { (4.0, 9.0) }
    }

    fn grid(self, count: usize, room: f32, height: f32) -> Grid {
        let (gap, inset) = self.space();
        if self.style == List {
            let width = (460.0 * self.size).min(room);
            let h = (46.0 * self.size).max(36.0);
            let rows = ((height + gap) / (36.0 + gap)).floor().max(1.0).min(count as f32);
            let h = h.min(((height + gap) / rows - gap).floor());
            return Grid { cols: 1, rows: rows as usize, w: width, h, gap };
        }
        let (wanted, min, ratio, extra) = if self.style == Icons {
            (64.0 * self.size, 36.0, 1.0, 2.0 * inset)
        } else {
            (PREVIEW_W * self.size, 150.0, ASPECT, 2.0 * inset + if self.titles { LINES_H } else { 0.0 })
        };
        let across = 2.0 * inset + gap;
        let down = extra + gap;
        let min = wanted.min(min);
        let max_cols = (((room + gap) / (min + across)) as usize).max(1);
        let max_rows = (((height + gap) / (min / ratio + down)) as usize).max(1);
        let mut best = Grid { cols: 1, rows: 1, w: 0.0, h: 0.0, gap };
        // Prefer fewer rows on ties. Beyond capacity, keep whole rows and scroll.
        for rows in count.div_ceil(max_cols).min(max_rows)..=max_rows.min(count) {
            let cols = count.div_ceil(rows).min(max_cols);
            let w = (room + gap) / cols as f32 - across;
            let h = (height + gap) / rows as f32 - down;
            let width = w.min(h * ratio).min(wanted).floor();
            if width + 2.0 * inset > best.w {
                best = Grid { cols, rows, w: width + 2.0 * inset, h: (width / ratio).round() + extra, gap };
            }
            // A row that is only a little narrow beats a second one.
            if width >= (wanted * if self.style == Previews { 0.9 } else { 1.0 }).floor() {
                break;
            }
        }
        best
    }

    fn cell(self, grid: &Grid, name: &str, app: &str, image: impl Fn(f32) -> N, preview: impl FnOnce(f32, f32) -> N, minimized: bool) -> N {
        let (w, h) = (grid.w, grid.h);
        let inset = self.space().1;
        let caption = |size, font| {
            let mut line = vec![image(size), ellipsis(name, font, 600).grow()];
            if minimized {
                line.push(text(t!("Thu nhỏ", "Minimized"), 12.0, 500).color(MUTED));
            }
            row(line).gap(7.0).pad(3.0, 0.0, 3.0, 0.0)
        };
        let cell = match self.style {
            Icons => row([image(w - 2.0 * inset)]).center(),
            List => caption(h * 0.58, (h * 0.31).clamp(13.0, 19.0)).pad(13.0, 0.0, 13.0, 0.0),
            Previews => {
                let width = w - 2.0 * INSET;
                let mut kids = vec![preview(width, (width / ASPECT).round())];
                if self.titles {
                    let mut lines = vec![exact::ellipsis(name, 12.5, 600).color(WHITE)];
                    let app = if minimized { tf!("{app} · thu nhỏ", "{app} · minimized") } else { app.to_owned() };
                    if !app.is_empty() { lines.push(exact::ellipsis(app, 11.0, 500).color(WHITE.alpha(0.58))); }
                    kids.push(row([image(22.0), col(lines).grow()]).gap(8.0).pad(3.0, 0.0, 3.0, 0.0).h(Len::Px(LINES_H)));
                }
                col(kids).pad(INSET, INSET, INSET, 0.0)
            }
        };
        cell.size(w, h).radius(RADIUS)
    }
}

struct Grid {
    cols: usize,
    rows: usize,
    w: f32,
    h: f32,
    gap: f32,
}

impl Grid {
    fn draw(&self, mut cells: Vec<N>, picked: usize, dim: f32, tint: f32) -> N {
        for (i, cell) in cells.iter_mut().enumerate() {
            if i != picked {
                cell.opacity = 1.0 - dim;
            }
        }
        let mut cells = cells.into_iter();
        let lines = std::iter::from_fn(|| {
            let line: Vec<_> = cells.by_ref().take(self.cols).collect();
            (!line.is_empty()).then(|| row(line).gap(self.gap))
        });
        let grid = col(lines.collect::<Vec<_>>()).gap(self.gap).align(Align::Start);
        let ring = shape(Shape::Edge { width: RING, value: 1.0, color: WHITE }, Len::Px(self.w), Len::Px(self.h))
            .radius(RADIUS).bg(WHITE.alpha(tint)).key(Key::of("switch-ring"), Motion::Slide);
        let x = (picked % self.cols) as f32 * (self.w + self.gap);
        let y = (picked / self.cols) as f32 * (self.h + self.gap);
        stack([grid, row([ring]).pad(x, y, 0.0, 0.0)]).w(Len::Px(self.width()))
    }

    fn width(&self) -> f32 {
        self.cols as f32 * (self.w + self.gap) - self.gap
    }
}

/// The number of a window and its close button, on a cell of its own.
fn marks(grid: &Grid, i: usize, close: Option<Color>) -> N {
    let shade = BLACK.alpha(0.5);
    let mut layers = vec![row([]).size(grid.w, grid.h)];
    if i < 9 {
        let number = row([exact::text(i + 1, 11.0, 700).color(WHITE)]).center().size(NUMBER, NUMBER).radius(NUMBER * 0.5).bg(shade);
        layers.push(row([number]).pad(INSET + MARK, INSET + MARK, 0.0, 0.0));
    }
    if let Some(back) = close {
        let close = row([icon("f-dismiss", 12.0).color(WHITE)]).center().size(CLOSE, CLOSE).radius(CLOSE * 0.5).bg(back);
        layers.push(row([close]).pad(grid.w - INSET - MARK - CLOSE, INSET + MARK, 0.0, 0.0));
    }
    stack(layers).size(grid.w, grid.h)
}

pub fn switch(cx: &Cx, max_w: f32) -> N {
    build(cx, max_w, false)
}

/// What lies on the live pictures of [`switch`]: numbers, close buttons and the ring. Laid out just the same.
pub fn switch_marks(cx: &Cx, max_w: f32) -> N {
    build(cx, max_w, true)
}

fn build(cx: &Cx, max_w: f32, marks_only: bool) -> N {
    let Some(s) = &cx.app.switch else { return col([]) };
    let c = &cx.app.config.start;
    let options = Options::new(c);
    let count = s.windows.len() + usize::from(s.has_desktop());
    let room = max_w - 2.0 * PAD;
    let show_title = options.picked_title() && count > 0;
    let height = cx.screen_h() - AROUND - if show_title { CAPTION_H } else { 0.0 };
    let grid = options.grid(count.max(1), room, height);
    let mut cells = Vec::with_capacity(count);
    let mut title = String::new();
    for (i, &id) in s.windows.iter().enumerate() {
        let Some((app, window)) = find(cx, id) else { continue };
        let shade = if s.hover == Some(id) { Color::rgb(0x3a3a3c).alpha(0.9) } else { BLACK.alpha(0.5) };
        let marks = (options.style == Previews).then(|| marks(&grid, i, Some(shade)));
        if marks_only {
            let cell = marks.unwrap_or_else(|| row([]).size(grid.w, grid.h));
            cells.push(cell.key(cell_key(id), Motion::Slide));
            continue;
        }
        let name = if cx.app.browser_profiles.contains_key(&app.id) && !window.title.trim().is_empty() {
            tf!("{} · {}", "{} · {}", app.name, window.title)
        } else {
            window_name(app, window)
        };
        if show_title && i == s.picked {
            title.clone_from(&name);
        }
        let image = |size| cx.app_pic(app, size).unwrap_or_else(|| icon("f-desktop", size));
        let title = window.title.trim();
        let title = if options.style == Previews && !title.is_empty() { title } else { name.as_str() };
        let cell = options.cell(&grid, title, &app.name, image, |w, h| shot(cx, app, window, w, h, 1.0).radius(RADIUS - INSET), window.minimized);
        let enter = Action::SwitchHover(Some(id));
        let leave = Action::SwitchHover(None);
        let edge = (PRESS - CLOSE) * 0.5;
        // The circle itself lights up, as the window below it is hovered too.
        let close = |node: N| row([node.size(CLOSE, CLOSE).radius(CLOSE * 0.5)]).center().size(PRESS, PRESS).radius(PRESS * 0.5)
            .on(Gesture::Enter, enter.clone()).on(Gesture::Leave, leave.clone())
            .button(t!("Đóng cửa sổ", "Close window"), Action::WindowClose(id));
        let cell = if let Some(marks) = marks {
            let close = close(row([]));
            stack([cell, marks, row([close]).pad(grid.w - INSET - MARK - CLOSE - edge, INSET + MARK - edge, 0., 0.)]).size(grid.w, grid.h)
        } else if s.hover == Some(id) {
            let close = close(row([icon("f-dismiss", 12.0)]).center().bg(cx.theme().deep));
            stack([cell, row([close]).pad(grid.w - MARK - CLOSE - edge, MARK - edge, 0., 0.)]).size(grid.w, grid.h)
        } else {
            cell
        };
        cells.push(cell.key(cell_key(id), Motion::Slide).on(Gesture::Enter, enter).on(Gesture::Leave, leave)
            .button(name, Action::SwitchClick(id)));
    }
    if s.has_desktop() {
        let name = t!("Màn hình nền", "Desktop");
        if s.picked == 1 {
            title = name.into();
        }
        let desktop = if marks_only { row([]).size(grid.w, grid.h) } else { options.cell(&grid, name, "", |size| icon("f-desktop", size), |w, h| {
            row([icon("f-desktop", 52.0)]).center().size(w, h).bg(cx.theme().surface.shot).radius(RADIUS - INSET)
        }, false) };
        let desktop = desktop.key(Key::of("switch-desktop"), Motion::Slide);
        cells.push(if marks_only { desktop } else { desktop.button(name, Action::SwitchDesktop) });
    }
    let body = if count == 0 {
        row([text(if marks_only { "" } else { t!("Không có cửa sổ nào khớp", "No matching windows") }, 14.0, 500).color(MUTED)]).center().h(Len::Px(120.0))
    } else {
        let mut body = grid.draw(cells, s.picked, options.dim, if options.style == Previews { 0.0 } else { 0.12 });
        if count.div_ceil(grid.cols) > grid.rows {
            body = body.max_h(grid.rows as f32 * (grid.h + grid.gap) - grid.gap)
                .key(Key::of("switch-scroll"), Motion::Slide).scroll()
                .reveal(s.windows.get(s.picked).copied().map_or(Key::of("switch-desktop"), cell_key), s.picked as u32, false);
        }
        // From the left while the panel is wider, as the numbers count from there.
        row([body]).justify(if options.style == Previews { Align::Start } else { Align::Center })
    };
    let mut parts = vec![body];
    if show_title {
        parts.push(picked_title(if marks_only { "" } else { &title }));
    }
    parts.push(if marks_only { row([]).h(Len::Px(HINT_H + MARK)) } else { hint(s, c.alt_tab_hints).pad(8.0, MARK, 8.0, 0.0) });
    let min_width: f32 = if c.alt_tab_hints { 472.0 } else if show_title { 340.0 } else { 260.0 };
    let mut panel = col(parts)
        .w(Len::Px(grid.width().max(min_width.min(room)) + 2.0 * PAD))
        .pad(PAD, PAD, PAD, PAD);
    if marks_only { return panel.radius(super::PANEL_RAD); }
    panel = panel
        .fill(Fill::Down(vec![(0.0, cx.theme().top), (190.0, cx.theme().surface.bottom)]))
        .radius(super::PANEL_RAD);
    super::button_feedback(&mut panel, Some("switch-button"));
    panel
}

fn picked_title(name: &str) -> N {
    row([ellipsis(name, 14.0, 600)]).center().h(Len::Px(CAPTION_H))
}

fn find<'a>(cx: &Cx<'a>, id: WindowId) -> Option<(&'a AppEntry, &'a AppWindow)> {
    cx.app.apps.iter().find_map(|a| Some((a, a.windows.iter().find(|w| w.id == id)?)))
}

fn cell_key(id: WindowId) -> Key {
    Key::at("switch", id)
}

/// The live picture of a window, over the icon of its app. DWM keeps the last picture of a minimized window.
/// The icon shows when Windows has no picture, such as for a window that started minimized.
pub(super) fn shot(cx: &Cx, app: &AppEntry, window: &AppWindow, w: f32, h: f32, dim: f32) -> Node<Action> {
    let image = cx.app_pic(app, 58.0).unwrap_or_else(|| icon("f-desktop", 58.0));
    let back = Node::new(Kind::Space).size(w, h).bg(cx.theme().surface.shot).radius(12.0);
    let icon = row([image]).center().size(w, h).key(Key::no_shot(window.id), Motion::Slide).opacity(dim);
    let live = Node::new(Kind::Window(window.id)).size(w, h).radius(12.0).opacity(dim);
    let shot = stack([back, icon, live]);
    shot.size(w, h)
}

fn window_name(app: &AppEntry, window: &AppWindow) -> String {
    let title = window.title.trim();
    if title.is_empty() {
        app.name.clone()
    } else if app.name.is_empty() || title.to_lowercase().contains(&app.name.to_lowercase()) {
        title.to_owned()
    } else {
        tf!("{} · {}", "{} · {}", title, app.name)
    }
}

fn hint(s: &Switch, hints: bool) -> N {
    let label = if s.filter.is_empty() {
        exact::text(t!("Gõ để tìm cửa sổ", "Type to find a window"), 12.0, 500).color(QUIET)
    } else {
        exact::ellipsis(&s.filter, 12.0, 600).color(WHITE)
    };
    let find = icon("f-search", 14.0).color(if s.filter.is_empty() { WHITE.alpha(0.6) } else { WHITE });
    let mut items = vec![row([find, label.grow()]).gap(8.0).grow()];
    if hints {
        let word = |s: &str| exact::text(s, 12.0, 500).color(QUIET);
        let key = |s: &str| row([exact::text(s, 11.0, 600).color(WHITE.alpha(0.65))]).center().h(Len::Px(17.0))
            .pad(6.0, 0.0, 6.0, 0.0).bg(WHITE.alpha(0.1)).radius(5.0);
        items.extend([
            key("Tab"), word(t!("tiếp", "next")), key("1"), word("–"), key("9"), word(t!("nhảy tới", "jump")),
            key("Del"), word(t!("đóng", "close")), key("Esc"), word(t!("huỷ", "cancel")),
        ]);
    }
    row(items).h(Len::Px(HINT_H + MARK)).gap(6.0)
}

pub(super) fn sample(mut options: Options) -> N {
    let examples = [
        (t!("Tài liệu", "Documents"), "f-folder", Color::rgb(0xffc664)),
        (t!("Ảnh", "Photos"), "f-image", Color::rgb(0x83c3ff)),
        (t!("Ghi chú", "Notes"), "f-document", Color::rgb(0xa4dac2)),
    ];
    // Keep a fixed viewport so the slider stays under the pointer while dragging.
    let scale = options.size;
    options.size *= if options.style == Previews { 0.35 } else { 0.72 };
    let mut grid = options.grid(examples.len(), 590.0, 185.0);
    if options.style == List {
        grid.h = 26.0 + 16.0 * scale;
        grid.w = 200.0 + 180.0 * scale;
    }
    let cells = examples.iter().map(|&(name, glyph, color)| {
        options.cell(&grid, name, "", |size| icon(glyph, size).color(WHITE), |w, h| {
            row([icon(glyph, h * 0.52).color(WHITE)]).center().size(w, h).radius(9.0).bg(color.alpha(0.15))
        }, false)
    }).collect();
    let mut parts = vec![grid.draw(cells, 1, options.dim, if options.style == Previews { 0.0 } else { 0.12 })];
    if options.picked_title() {
        parts.push(picked_title(examples[1].0));
    }
    col(parts).center().h(Len::Px(184.0))
}
