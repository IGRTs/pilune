use super::*;

fn hello_tool_name(t: Tool) -> &'static str {
    match t {
        Tool::Claude => "Claude Code",
        Tool::Codex => "Codex",
        Tool::Antigravity => "Antigravity",
        Tool::Cursor => "Cursor",
        Tool::CommandCode => "Command Code",
        Tool::OpenCode => "OpenCode",
        Tool::Other => t!("Công cụ khác", "Other tools"),
    }
}

pub(super) fn hello(cx: &Cx, s: &Settings) -> Vec<N> {
    let app = cx.app;
    let c = &app.config;
    let shape = |name, v: BarShape, key| (name, c.pill.shape == v, choose("pill", "shape", key));

    let mut tools: Vec<Tool> = vec![];
    for q in &app.quotas {
        if !tools.contains(&q.tool) {
            tools.push(q.tool);
        }
    }
    let ai_sub = if tools.is_empty() {
        t!("Chưa thấy công cụ AI nào trên máy", "No AI tools found").to_string()
    } else {
        let names: Vec<&str> = tools.iter().map(|&t| hello_tool_name(t)).collect();
        tf!("Đã thấy {}", "{} found", names.join(", "))
    };
    let ai_right = if tools.is_empty() {
        button(t!("AI và GitHub", "AI and GitHub"), act(Do::Open(Tab::Ai)))
    } else {
        row(tools.iter().map(|&t| tool_logo(t, 18.0)).collect::<Vec<_>>()).gap(8.0)
    };

    let mut quick = vec![
        bar_position(cx),
        setting(
            t!("Dáng của pill", "Pill shape"),
            t!("Notch dính liền mép màn hình như MacBook", "Attach the notch to the screen edge like a MacBook"),
            segments(cx, t!("Dáng", "Shape"), &[shape(t!("Nổi", "Floating"), BarShape::Floating, "floating"), shape("Notch", BarShape::Notch, "notch")]),
        ),
        setting(
            t!("Chạy cùng Windows", "Start with Windows"),
            "",
            onoff(cx, t!("Chạy cùng Windows", "Start with Windows"), app.autostart, Action::Autostart(!app.autostart)),
        ),
    ];
    quick.extend(weather_rows(cx, s));
    quick.push(setting(t!("Công cụ AI", "AI tools"), &ai_sub, ai_right));

    let tips = [
        (t!("Trỏ vào pill", "Hover over the pill"), t!("Mở bảng chính với nhạc, hẹn giờ, lịch và thông báo", "Open the panel for music, timers, calendar and alerts")),
        (t!("Phím Win", "Win key"), t!("Mở Start để tìm app, dự án và file", "Open Start to find apps, projects and files")),
        ("Alt+Tab", t!("Chuyển nhanh cửa sổ, có hình xem trước và gõ để lọc", "Switch windows with previews and type to filter")),
        (t!("Bấm phải vào pill", "Right-click the pill"), t!("Chỉnh pill và notch, mở Cài đặt hoặc hiện taskbar của Windows", "Edit the pill and notch, open settings or show the Windows taskbar")),
    ]
    .map(|(title, sub)| line(vec![words(title, sub)]).h(Len::Px(48.0)))
    .into();

    let done = row([text(t!("Xong", "Done"), 14.0, 600).color(BLACK)])
        .h(Len::Px(36.0))
        .pad(24.0, 0.0, 24.0, 0.0)
        .center()
        .bg(cx.theme().accent)
        .hover(WHITE.alpha(0.15))
        .radius(10.0)
        .button(t!("Xong", "Done"), act(Do::Close));

    let mut status = vec![update_row(app)];
    if app.taskbar_shown {
        status.push(setting(
            t!("Taskbar Windows đang hiện", "Windows taskbar is visible"),
            t!("Khi thoát Pilune, taskbar sẽ hiện lại", "It will return when you exit Pilune"),
            button(t!("Ẩn đi", "Hide it"), Action::ShowTaskbar),
        ));
    }
    let mut out = vec![
        screen_map(cx),
        group("", status),
        group(t!("Hay dùng", "Most used"), quick),
        title(t!("Bạn muốn chỉnh gì?", "What do you want to change?")).pad(4.0, 0.0, 0.0, 8.0),
        tiles(vec![
            goal("k-clock-alarm", t!("Dáng pill hoặc notch", "Pill or notch shape"), t!("Nổi, dính mép, vị trí", "Floating, attached, position"), Do::Open(Tab::Pill)),
            goal("k-puzzle-piece", t!("Thêm, bớt tiện ích", "Add or remove widgets"), t!("Kéo thả trên thanh", "Drag them on the bar"), Do::Widgets),
            goal("k-apps-list", t!("Kích cỡ và tự ẩn thanh", "Bar size and hiding"), t!("Chiều cao, trên hoặc dưới", "Height, top or bottom"), Do::Open(Tab::Bar)),
            goal("k-paint-brush", t!("Màu, chủ đề, cỡ chữ", "Colors, theme, text size"), t!("Cả ngôn ngữ và chuyển động", "Language and motion too"), Do::Open(Tab::Look)),
            goal("f-alert", t!("Thông báo trên pill", "Alerts on the pill"), t!("Thời gian hiện, chặn app", "Duration, muted apps"), Do::Open(Tab::Alerts)),
            goal("i-windows11", t!("Phím tắt", "Shortcuts"), t!("Phím Win, Alt+Tab, chụp ảnh", "Win key, Alt+Tab, screenshots"), Do::Open(Tab::Start)),
        ]),
        group(t!("Bốn thao tác hay dùng", "Four quick actions"), tips),
    ];
    let recent: Vec<_> = app.recent_settings.iter().filter(|change| change.recorded()).map(|change| {
        let state = Settings { tab: change.tab, advanced: true, ..Settings::default() };
        let nodes = body(cx, &state);
        let label = recent_title(&nodes, change.field).unwrap_or(change.tab.name());
        setting(label, &change.tab.path(), button(t!("Hoàn tác", "Undo"), act(Do::UndoChange(change.clone()))))
    }).collect();
    if !recent.is_empty() {
        out.insert(1, group(t!("Vừa thay đổi", "Recently changed"), recent));
    }
    if s.hello {
        out.push(row([done]).w(Len::Px(W)).justify(Align::End));
    }
    out
}

/// Một việc hay chỉnh ở trang Tổng quan, bấm là tới đúng chỗ.
fn goal(image: &'static str, name: &str, sub: &str, to: Do) -> N {
    row([icon(image, 22.0), words(name, sub), icon("f-chevron-right", 14.0).color(MUTED)])
        .gap(12.0)
        .align(Align::Center)
        .size((W - GAP) * 0.5, 58.0)
        .pad(14.0, 0.0, 12.0, 0.0)
        .radius(14.0)
        .bg(TILE)
        .hover(HOVER)
        .button(name, act(to))
}

/// Màn hình thu nhỏ theo đúng cấu hình đang dùng: bấm vào phần nào thì tới trang chỉnh phần đó.
fn screen_map(cx: &Cx) -> N {
    const H: f32 = 172.0;
    const BAR: f32 = 36.0;
    let theme = cx.theme();
    let pill_cx = cx.for_pill();
    let floating = cx.app.config.pill.shape == BarShape::Floating;
    let part = |image: &'static str, label: &str, tip: &str, to: Do| {
        row([icon(image, 16.0), text(label, 13.0, 600)])
            .gap(7.0)
            .center()
            .h(Len::Px(BAR))
            .pad(12.0, 0.0, 12.0, 0.0)
            .radius(BAR * 0.5)
            .hover(CHIP_HOVER)
            .button(tip, act(to))
    };
    let island = |kids: Vec<N>| {
        let n = row(kids).h(Len::Px(BAR)).radius(BAR * 0.5);
        if floating { n.fill(Fill::Fade(vec![(0.0, theme.top), (1.0, theme.deep)])) } else { n }
    };
    let left = island(vec![
        part("i-windows11", "Start", t!("Chỉnh Start và phím tắt", "Edit Start and shortcuts"), Do::Open(Tab::Start)),
        part("k-apps", t!("Ứng dụng", "Apps"), t!("Chỉnh ứng dụng trên thanh", "Edit apps on the bar"), Do::Open(Tab::Apps)),
    ]);
    let right = island(vec![
        part("k-puzzle-piece", t!("Tiện ích", "Widgets"), t!("Chỉnh tiện ích trên thanh", "Edit widgets on the bar"), Do::Widgets),
        part("k-calendar", t!("Giờ", "Clock"), t!("Chỉnh đồng hồ và lịch", "Edit the clock and calendar"), Do::Open(Tab::Clock)),
    ]);
    let edge = if floating { 10.0 } else { 0.0 };
    let ends = row([left, space(), right]).align(Align::Center).size(W, BAR + edge * 2.0).pad(edge, 0.0, edge, 0.0);
    let ends = if floating {
        ends
    } else {
        ends.fill(match &theme.strip {
            Some(p) => Fill::Pic(p[usize::from(cx.below())].clone()),
            None => Fill::Color(BLACK.alpha(0.55)),
        })
    };
    let name = if floating { "Pill" } else { "Notch" };
    let pill = part("k-clock-alarm", name, t!("Chỉnh pill và notch", "Edit the pill and notch"), Do::Open(Tab::Pill)).w(Len::Px(116.0));
    let pill = if floating {
        row([pill.bg(theme.deep)]).pad(0.0, edge, 0.0, edge)
    } else {
        let square = if pill_cx.below() { Align::End } else { Align::Start };
        let cap = row([blank(Len::Px(116.0), 14.0).bg(BLACK)]).size(116.0, BAR).align(square);
        stack([cap, pill.bg(BLACK).radius(13.0)])
    };
    let middle = row([part("k-image", t!("Hình nền", "Wallpaper"), t!("Đổi hình nền", "Change the wallpaper"), Do::Open(Tab::Walls)).bg(BLACK.alpha(0.45))]).size(W, H).center();
    let map = screen(cx, W, H, middle, ends, pill);
    col([map.size(W, H).radius(16.0)]).pad(0.0, 0.0, 0.0, 18.0)
}


// Both views use the actual wallpaper and the independent bar and pill edges.
fn screen(cx: &Cx, w: f32, h: f32, middle: N, ends: N, pill: N) -> N {
    let theme = cx.theme();
    let wall = match &theme.backdrop {
        Some(p) => Fill::Pic(p.clone()),
        None => Fill::Down(vec![(0., theme.top), (h, theme.deep)]),
    };
    let at = |n: N, below| row([n]).size(w,h).justify(Align::Center)
        .align(if below { Align::End } else { Align::Start });
    stack([blank(Len::Px(w), h).fill(wall), middle, at(ends, cx.below()), at(pill, cx.for_pill().below())])
}

pub(super) fn miniature(cx: &Cx, area: settings::nav::Area) -> N {
    use settings::nav::Area::*;
    let accent = cx.theme().accent;
    let part = |target, w| blank(Len::Px(w), 5.).radius(2.)
        .bg(if area == target || (area == Bar && target != Pill) { accent } else { WHITE.alpha(0.45) });
    let ends = row([part(Start, 5.), part(Apps, 10.), space(), part(Widgets, 10.), part(Clock, 5.)])
        .gap(2.).size(66., 11.).pad(3., 0., 3., 0.).bg(BLACK.alpha(0.65));
    let middle = blank(Len::Px(66.), 38.).bg(if matches!(area, Screen | Desktop) {
        accent.alpha(0.55)
    } else { BLACK.alpha(0.25) });
    screen(cx, 66., 38., middle, ends, row([part(Pill, 17.)]).pad(0.,3.,0.,3.))
        .size(66.,38.).radius(5.)
}

fn recent_title(nodes: &[N], field: pilune_core::config::page::Field) -> Option<&str> {
    nodes.iter().find_map(|node| {
        if let Some((name, _)) = row_title(node) && !name.is_empty() && changed(node, &[field]) {
            return Some(name);
        }
        match &node.kind {
            Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) => recent_title(k, field),
            _ => None,
        }
    })
}
