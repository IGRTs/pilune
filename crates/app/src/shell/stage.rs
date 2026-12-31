//! One non-activating overlay per display. Hidden columns own no DWM registrations.
use super::*;
use pilune_core::color::{Color, LIGHT_INK, WHITE};
use pilune_core::data::Pic;
use pilune_core::t;
use pilune_platform::desks::stage::{Column, Update};
use pilune_ui::Shadow;
use pilune_ui::node::{Align, Fill, Kind, Motion, Node, col, icon, pic, row, stack, text};

const WIDTH: f32 = 156.;
const INSET: f32 = 10.;
const LIMIT: usize = 6;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Click {
    Open(WindowId),
    More,
    Back,
}

#[derive(Default)]
pub(super) struct Strip {
    pub dirty: bool,
    columns: Vec<Column>,
    windows: HashMap<usize, Win<Click>>,
    more: Option<usize>,
    peek: Option<usize>,
    edges: Vec<(usize, Rect, bool)>,
    desktop: bool,
}

impl Shell {
    pub(super) fn update_stage(&mut self, event: Update) {
        match event {
            Update::Columns(columns) if columns.is_empty() => self.stage = None,
            Update::Columns(columns) => {
                let strip = self.stage.get_or_insert_default();
                strip.columns = columns;
                strip.dirty = true;
            }
            Update::Peek(i) => if let Some(strip) = &mut self.stage {
                strip.peek = i;
                strip.more = None;
                strip.dirty = true;
            },
        }
    }

    pub(super) fn click_stage(&mut self, i: usize, click: Click) {
        let Some(strip) = &mut self.stage else { return };
        strip.more = (click == Click::More).then_some(i);
        strip.dirty = true;
        if let Click::Open(id) = click && let Some(engine) = &self.src.spaces {
            engine.reveal(id);
        }
    }

    pub(super) fn render_stage(&mut self) {
        let dock = &self.app.config.dock;
        let Some(engine) = self.src.spaces.as_ref().filter(|_| dock.stage) else {
            self.stage = None;
            return;
        };
        let Some(strip) = &mut self.stage else { return };
        if !std::mem::take(&mut strip.dirty) { return; }
        let mut edges = vec![];
        let mut showing = HashSet::new();
        for (i, (column, monitor)) in strip.columns.iter().zip(&self.monitors).enumerate() {
            if column.cards.is_empty() { continue; }
            let info = &monitor.screen.info;
            let r = info.rect;
            let scale = info.scale;
            let right = match self.app.bar_edge(i) {
                Edge::Left => true,
                Edge::Right => false,
                _ => dock.stage_right,
            };
            if column.covered || self.app.fullscreen.get(i) == Some(&true) {
                let w = ((WIDTH + INSET * 2.) * scale).ceil() as i32;
                edges.push((i, Rect { x: if right { r.x + r.w - w } else { r.x }, w, ..r }, right));
                if strip.peek != Some(i) { continue; }
            }
            let cards: Vec<_> = column.cards.iter().map(|&(id, small)| Card::new(&self.app, id, small)).collect();
            let work = usable_rect(&monitor.screen);
            let frame = frame(&cards, right, strip.more == Some(i), self.ui.light(), RectF {
                x: 0., y: (work.y - r.y) as f32 / scale, w: r.w as f32 / scale, h: work.h as f32 / scale,
            });
            if let std::collections::hash_map::Entry::Vacant(entry) = strip.windows.entry(i) {
                let queue = self.queue.clone();
                let Ok(win) = Win::new(&self.ui, false, move |input| {
                    if let Input::Do(click) = input { queue.push(Item::StageClick(i, click)); }
                }) else { continue };
                win.compact_overlay(true);
                entry.insert(win);
            }
            let win = &strip.windows[&i];
            win.origin(r.x, r.y, scale);
            win.set_slide(vec![frame], 19);
            win.visible(true);
            showing.insert(i);
        }
        strip.windows.retain(|i, _| showing.contains(i));
        if strip.edges != edges || strip.desktop != dock.stage_desktop {
            strip.peek = strip.peek.filter(|i| edges.iter().any(|e| e.0 == *i));
            strip.edges = edges;
            strip.desktop = dock.stage_desktop;
            engine.watch_stage(strip.edges.clone(), strip.desktop);
        }
    }
}

struct Card {
    id: WindowId,
    small: bool,
    name: String,
    title: String,
    icon: Option<Pic>,
    #[cfg(test)]
    sample: Option<Pic>,
}

impl Card {
    fn new(app: &App, id: WindowId, small: bool) -> Self {
        let found = app.apps.iter().find_map(|a| a.windows.iter().find(|w| w.id == id).map(|w| (a, w)));
        let name = found.map(|(a, _)| a.name.clone()).unwrap_or_else(|| t!("Cửa sổ", "Window").to_owned());
        let title = found.map(|(_, w)| w.title.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| name.clone());
        let icon = found.and_then(|(a, _)| app.app_icon(&a.id).or(a.icon.as_ref())).cloned();
        Self { id, small, name, title, icon, #[cfg(test)] sample: None }
    }

    fn icon(&self, size: f32, ink: Color) -> Node<Click> {
        self.icon.as_ref().map_or_else(|| icon("f-window", size).color(ink), |p| pic(p, size, size))
    }

    fn preview(&self, w: f32, h: f32, ink: Color) -> Node<Click> {
        let fallback = col(vec![self.icon(32_f32.min(h), ink)]).size(w, h).center();
        if self.small { return fallback; }
        #[cfg(test)]
        if let Some(p) = &self.sample { return pic(p, w, h).radius(7.); }
        stack(vec![
            fallback.key(Key::no_shot(self.id), Motion::Jump),
            Node::new(Kind::Window(self.id)).size(w, h).radius(7.),
        ]).size(w, h)
    }
}

fn frame(cards: &[Card], right: bool, more: bool, light: bool, room: RectF) -> Frame<Click> {
    let ink = if light { LIGHT_INK } else { WHITE };
    let bg = Color::rgb(if light { 0xf5f6fa } else { 0x23252b });
    let overflow = cards.len() > LIMIT;
    let list = more && overflow;
    let shown = if list { &cards[LIMIT - 1..] } else if overflow { &cards[..LIMIT - 1] } else { cards };
    let count = (shown.len() + usize::from(overflow)) as f32;
    let h = ((room.h - 32.) / count - 6.).clamp(36., if list { 42. } else { 118. });
    let w = WIDTH - 12.;
    let mut rows = vec![];
    for card in shown {
        let mut kids = vec![];
        let preview = !list && h >= 60.;
        if preview { kids.push(card.preview(w - 8., h - 32., ink)); }
        let caption = if list { &card.title } else { &card.name };
        let mut line = vec![text(caption, 12., 600).color(ink).max_w(w - 40.)];
        if !preview || !card.small { line.insert(0, card.icon(18., ink)); }
        if right { line.reverse(); }
        kids.push(row(line).gap(6.).align(Align::Center).justify(if right { Align::End } else { Align::Start })
            .size(w - 12., if preview { 26. } else { h - 8. }));
        rows.push(col(kids).size(w, h).align(Align::Center).pad(4., 4., 4., 2.)
            .radius(10.).bg(ink.alpha(0.055)).hover(ink.alpha(0.13))
            .button(&card.title, Click::Open(card.id)).tip(&card.title));
    }
    if overflow {
        let (label, action) = if list { (t!("Quay lại thẻ", "Back to cards"), Click::Back) }
            else { (t!("Không gian khác", "More workspaces"), Click::More) };
        let mut kids = vec![];
        if !list { kids.push(text(format!("+{}", cards.len() - shown.len()), 24., 600).color(ink)); }
        if list || h > 62. { kids.push(text(label, 12., 600).color(ink)); }
        rows.push(col(kids).center().size(w, h).radius(10.).bg(ink.alpha(0.055)).hover(ink.alpha(0.13)).button(label, action));
    }
    let height = 6. + count * (h + 6.);
    let content = col(rows).gap(6.).pad(6., 6., 6., 6.).size(WIDTH, height).bg(bg).radius(15.);
    let x = if right { room.x + room.w - WIDTH - INSET } else { room.x + INSET };
    let rect = RectF { x, y: room.y + (room.h - height) / 2., w: WIDTH, h: height };
    Frame {
        id: Key::of("stage"), rect, radius: [15.; 4], fill: Fill::Color(bg), shadow: Shadow::Small,
        opacity: 1., background_opacity: 1., from: None, into: None, content, enter: None, leave: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pilune_ui::{Ink, layout, paint, sample_pic, save_png};

    fn samples(ink: &Ink) -> Vec<Card> {
        ["Edge", "Terminal", "Spotify", "Discord", "VSCode", "Photos", "Mail", "Calendar", "Settings"]
            .into_iter().enumerate().map(|(i, name)| Card {
                id: i as isize + 1, small: i == 1, name: name.into(), title: format!("{name} — Demo"),
                icon: Some(sample_pic(ink, ["i-app-edge", "i-app-terminal", "i-app-spotify", "i-app-discord",
                    "i-app-vscode", "k-image", "k-mail", "k-calendar", "k-settings"][i])),
                sample: Some(sample_pic(ink, ["bierstadt-small", "cover", "gogh-small", "cole-small",
                    "agapanthus-small", "pourville-small"][i % 6])),
            }).collect()
    }

    #[test]
    fn stage_views() {
        let ink = Ink::new().unwrap();
        let cards = samples(&ink);
        let out = std::env::var_os("PILUNE_STAGE_OUT").map(std::path::PathBuf::from);
        let room = RectF { x: 0., y: 0., w: 360., h: 800. };
        for (name, n, right, light, more) in [
            ("left-dark-one", 1, false, false, false),
            ("right-light-six", 6, true, true, false),
            ("left-light-overflow", 9, false, true, false),
            ("right-dark-overflow", 8, true, false, false),
            ("right-dark-list", 9, true, false, true),
        ] {
            let f = frame(&cards[..n], right, more, light, room);
            let laid = layout(&ink, &f.content, f.rect.w, f.rect.h);
            let hits = pilune_ui::hit::build(&f.content, &laid, (0., 0.), &Default::default());
            assert_eq!(hits.targets.iter().filter(|t| !t.on.is_empty()).count(), if more { n - 4 } else { n.min(6) });
            assert!(laid.kids.iter().all(|k| k.rect.y + k.rect.h <= f.rect.h));
            if let Some(dir) = &out {
                let canvas = col(vec![f.content]).size(room.w, room.h).pad(f.rect.x, f.rect.y, 0., 0.)
                    .bg(Color::rgb(if light { 0xc6d7ee } else { 0x10172a }));
                let laid = layout(&ink, &canvas, room.w, room.h);
                save_png(&paint(&ink, &canvas, &laid, 1.), &dir.join(format!("{name}.png"))).unwrap();
            }
        }
        if let Some(dir) = &out {
            let mut app = pilune_core::sample::app(&|name| sample_pic(&ink, name));
            app.config.dock.workspaces = true;
            app.config.dock.stage = true;
            let group = view::settings::workspace_group(&Cx::new(&app, 0, &ink));
            let canvas = col(vec![group]).pad(20., 20., 20., 0.).bg(Color::rgb(0x202127));
            let laid = layout(&ink, &canvas, 900., 900.);
            save_png(&paint(&ink, &canvas, &laid, 1.), &dir.join("settings.png")).unwrap();
        }
    }

    #[test]
    #[ignore = "Run alone to measure process memory and CPU on a private desktop"]
    fn stage_idle() {
        use windows::Win32::System::StationsAndDesktops::{CreateDesktopW, SetThreadDesktop};
        use windows::Win32::UI::WindowsAndMessaging::*;
        // SAFETY: Only this fresh test thread uses the private desktop and its test windows.
        unsafe {
            let desk = CreateDesktopW(w!("PiluneStageIdle"), None, None, Default::default(), 0x1ff, None).unwrap();
            SetThreadDesktop(desk).unwrap();
        }
        let ui = Ui::new().unwrap();
        let mut cards = samples(ui.ink());
        cards.truncate(6);
        for card in &mut cards {
            // SAFETY: Create only test sources on this private desktop.
            let source = unsafe { CreateWindowExW(WS_EX_NOACTIVATE, w!("STATIC"), w!("Demo"), WS_POPUP | WS_VISIBLE,
                0, 0, 480, 320, None, None, None, None) }.unwrap();
            card.id = source.0 as isize;
            card.sample = None;
            card.small = false;
        }
        let pump = |seconds| {
            let end = Instant::now() + Duration::from_secs(seconds);
            let mut msg = MSG::default();
            while Instant::now() < end {
                // SAFETY: Drain only this test thread's messages.
                unsafe {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&msg); }
                    let _ = MsgWaitForMultipleObjects(None, false, end.saturating_duration_since(Instant::now()).as_millis() as u32, QS_ALLINPUT);
                }
            }
        };
        for on in [false, true] {
            let win = on.then(|| {
                let win = Win::new(&ui, false, |_| {}).unwrap();
                win.compact_overlay(true);
                win.set_slide(vec![frame(&cards, false, false, false, RectF { x: 0., y: 0., w: 1280., h: 900. })], 20);
                win.visible(true);
                // SAFETY: Inspect only the test overlay.
                assert_ne!(unsafe { GetWindowLongW(win.hwnd(), GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0, 0);
                win
            });
            pump(2);
            let start = crate::check::cpu_ms();
            pump(5);
            eprintln!("stage={on} cpu_ms/5s={} private_ws_commit_mib={:?} layer_bytes={}",
                crate::check::cpu_ms() - start, crate::check::memory(), win.as_ref().map_or(0, Win::layer_bytes));
        }
        for card in cards {
            // SAFETY: These are our own STATIC test windows.
            unsafe { DestroyWindow(HWND(card.id as _)).unwrap(); }
        }
    }
}
