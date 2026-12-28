//! Alt+Tab.

use pilune_core::{t, tf};
use pilune_core::color::{MUTED, WHITE};
use pilune_core::data::{AppEntry, AppWindow, WindowId};
use pilune_core::msg::Action;
use pilune_core::switch::Switch;
use pilune_ui::node::{Align, Fill, Gesture, Key, Kind, Len, Motion, Node, Shape, col, icon, pic, row, shape, stack, text};

use super::{Cx, ellipsis};

const PAD: f32 = 16.0;
const GAP: f32 = 4.0;
/// Từ mép ô tới ảnh: viền 2 px và lề 7 px.
const INSET: f32 = 9.0;
const CAPTION_H: f32 = 36.0;
const RING: f32 = 2.5;
const RADIUS: f32 = 19.0;
const MIN_SHOT: f32 = 196.0;
const ASPECT: f32 = 16.0 / 9.0;
const CELL_EXTRA: f32 = INSET + CAPTION_H;
// Panel padding, search row and clearance above and below the panel.
const AROUND: f32 = PAD + 14.0 + 32.0 + 24.0;

struct Grid {
    cols: usize,
    rows: usize,
    width: f32,
}

fn grid_size(count: usize, room: f32, screen_h: f32) -> Grid {
    let height = screen_h - AROUND;
    let across = 2.0 * INSET + GAP;
    let down = CELL_EXTRA + GAP;
    let max_cols = (((room + GAP) / (MIN_SHOT + across)) as usize).max(1);
    let max_rows = (((height + GAP) / (MIN_SHOT / ASPECT + down)) as usize).max(1);
    let count = count.max(1);
    // Prefer fewer rows on ties. Beyond capacity, keep whole rows and scroll.
    let cap = (screen_h * 0.35).clamp(320.0, 540.0);
    let mut best = Grid { cols: 1, rows: 1, width: 0.0 };
    for rows in count.div_ceil(max_cols).min(max_rows)..=max_rows.min(count) {
        let cols = count.div_ceil(rows).min(max_cols);
        let w = (room + GAP) / cols as f32 - across;
        let h = (height + GAP) / rows as f32 - down;
        let width = w.min(h * ASPECT).min(cap).floor();
        if width > best.width {
            best = Grid { cols, rows, width };
        }
        if width >= cap.floor() {
            break;
        }
    }
    best
}

/// Hàng cửa sổ của `cx.app.switch`, bo 28. Rộng nhất là `max_w`: thừa thì xuống hàng, thừa hàng thì cuộn.
pub fn switch(cx: &Cx, max_w: f32) -> Node<Action> {
    let Some(s) = &cx.app.switch else {
        return col([]);
    };
    let count = s.windows.len() + usize::from(s.has_desktop());
    let room = max_w - 2.0 * PAD;
    let screen = cx.app.monitors.get(cx.monitor).map_or(1080.0, |m| m.rect.h as f32 / m.scale);
    let Grid { cols, rows, width: shot_w } = grid_size(count, room, screen);
    let shot_h = shot_w / ASPECT;
    let (cell_w, cell_h) = (shot_w + 2.0 * INSET, shot_h + CELL_EXTRA);
    let grid_w = cols as f32 * (cell_w + GAP) - GAP;

    let body = if count == 0 {
        row([text(t!("Không có cửa sổ nào khớp", "No matching windows"), 14.0, 500).color(MUTED)]).center().h(Len::Px(120.0))
    } else {
        let mut cells: Vec<_> = s
            .windows
            .iter()
            .filter_map(|id| Some(cell(cx, find(cx, *id)?, shot_w, shot_h)))
            .collect();
        if s.has_desktop() {
            let desktop = col([
                row([icon("f-desktop", 58.0)]).center().size(shot_w, shot_h).bg(cx.theme().surface.shot).radius(12.0),
                row([text(t!("Màn hình nền", "Desktop"), 14.0, 600)]).center().h(Len::Px(CAPTION_H)),
            ])
            .size(cell_w, cell_h)
            .pad(INSET, INSET, INSET, 0.0)
            .radius(RADIUS)
            .key(Key::of("switch-desktop"), Motion::Slide)
            .button(t!("Màn hình nền", "Desktop"), Action::SwitchDesktop);
            cells.push(desktop);
        }
        let grid = col(cells.chunks(cols).map(|line| row(line.to_vec()).gap(GAP)).collect::<Vec<_>>())
            .gap(GAP)
            .align(Align::Start);
        // Viền chọn là một lớp riêng, trượt theo ô được chọn mà không phải vẽ lại ô nào.
        let ring = shape(Shape::Edge { width: RING, value: 1.0, color: WHITE }, Len::Px(cell_w), Len::Px(cell_h))
            .radius(RADIUS)
            .bg(WHITE.alpha(0.12))
            .key(Key::of("switch-ring"), Motion::Slide);
        let at = |i: usize, size: f32| i as f32 * (size + GAP);
        let ring = row([ring]).pad(at(s.picked % cols, cell_w), at(s.picked / cols, cell_h), 0.0, 0.0);
        let mut grid = stack([grid, ring]).w(Len::Px(grid_w));
        if count.div_ceil(cols) > rows {
            grid = grid
                .max_h(rows as f32 * (cell_h + GAP) - GAP)
                .key(Key::of("switch-scroll"), Motion::Slide)
                .scroll()
                .reveal(s.windows.get(s.picked).copied().map_or(Key::of("switch-desktop"), cell_key), s.picked as u32, false);
        }
        row([grid]).justify(Align::Center)
    };

    col([body, hint(s).pad(6.0, 8.0, 6.0, 0.0)])
        .w(Len::Px(grid_w.max(260.0_f32.min(room)) + 2.0 * PAD))
        .pad(PAD, PAD, PAD, 14.0)
        .fill(Fill::Down(vec![(0.0, cx.theme().top), (190.0, cx.theme().surface.bottom)]))
        .radius(28.0)
}

fn find<'a>(cx: &Cx<'a>, id: WindowId) -> Option<(&'a AppEntry, &'a AppWindow)> {
    cx.app.apps.iter().find_map(|a| Some((a, a.windows.iter().find(|w| w.id == id)?)))
}

fn cell_key(id: WindowId) -> Key {
    Key::at("switch", id)
}

/// Hình đang chạy của một cửa sổ. Cửa sổ thu nhỏ hoặc không cho lấy ảnh thì hiện icon của app.
pub(super) fn shot(cx: &Cx, app: &AppEntry, window: &AppWindow, w: f32, h: f32, dim: f32) -> Node<Action> {
    let image = match &app.icon {
        Some(p) => pic(p, 58.0, 58.0),
        None => Node::new(Kind::Space).size(58.0, 58.0),
    };
    let back = Node::new(Kind::Space).size(w, h).bg(cx.theme().surface.shot).radius(12.0);
    let icon = row([image]).center().size(w, h);
    // Cửa sổ thu nhỏ thì Windows không còn hình để cho xem.
    let shot = if window.minimized {
        stack([back, icon])
    } else {
        let live = Node::new(Kind::Window(window.id)).size(w, h).radius(12.0).opacity(dim);
        stack([back, icon.key(Key::no_shot(window.id), Motion::Slide).opacity(dim), live])
    };
    shot.size(w, h)
}

fn cell(cx: &Cx, (app, window): (&AppEntry, &AppWindow), w: f32, h: f32) -> Node<Action> {
    let image = |size: f32| match &app.icon {
        Some(p) => pic(p, size, size),
        None => Node::new(Kind::Space).size(size, size),
    };
    let shot = shot(cx, app, window, w, h, 1.0);
    let enter = Action::SwitchHover(Some(window.id));
    let leave = Action::SwitchHover(None);
    let shot = if cx.app.switch.as_ref().and_then(|s| s.hover) == Some(window.id) {
        let close = row([icon("f-dismiss", 14.0)])
            .size(28., 28.).center().radius(9.).bg(cx.theme().deep).hover(WHITE.alpha(0.15))
            .on(Gesture::Enter, enter.clone()).on(Gesture::Leave, leave.clone())
            .button(t!("Đóng cửa sổ", "Close window"), Action::WindowClose(window.id));
        stack([shot, row([close]).pad(w - 33., 5., 0., 0.)]).size(w, h)
    } else {
        shot
    };
    let title = window.title.trim();
    let name = if title.is_empty() {
        app.name.clone()
    } else if app.name.is_empty() || title.to_lowercase().contains(&app.name.to_lowercase()) {
        title.to_owned()
    } else {
        tf!("{} · {}", "{} · {}", title, app.name)
    };
    let mut line = vec![image(20.0), ellipsis(&name, 14.0, 600).grow()];
    if window.minimized {
        line.push(text(t!("Thu nhỏ", "Minimized"), 12.0, 500).color(MUTED));
    }
    let caption = row(line).h(Len::Px(CAPTION_H)).gap(7.0).pad(3.0, 0.0, 3.0, 0.0);
    col([shot, caption])
    .size(w + 2.0 * INSET, h + CELL_EXTRA)
    .pad(INSET, INSET, INSET, 0.0)
    .radius(RADIUS)
    .key(cell_key(window.id), Motion::Slide)
    .on(Gesture::Enter, enter).on(Gesture::Leave, leave)
    .button(name, Action::SwitchClick(window.id))
}

fn hint(s: &Switch) -> Node<Action> {
    let label = if s.filter.is_empty() {
        text(t!("Gõ để tìm cửa sổ", "Type to find a window"), 13.0, 500)
    } else {
        ellipsis(&s.filter, 14.0, 600).color(WHITE)
    };
    row([icon("f-search", 15.0), label.grow()]).h(Len::Px(24.0)).gap(7.0).color(MUTED)
}
