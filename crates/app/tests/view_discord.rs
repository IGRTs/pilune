//! Discord on the pill, its page and its setup. Every test goes through the view functions the app uses.
//! With PILUNE_OUT set, the pictures are saved to look at.
use pilune::view::settings::settings;
use pilune::view::{self, Cx};
use pilune_core::app::{App, Pill};
use pilune_core::config::Shape;
use pilune_core::discord::{Ask, Fault, Link, Person, Room, Voice};
use pilune_core::msg::{Action, Page, Place};
use pilune_core::settings::discord::{Do as Discord, Wizard};
use pilune_core::settings::{Do, Settings, Tab};
use pilune_core::{lang, sample};
use pilune_ui::node::{Gesture, Kind, Node};
use pilune_ui::{Ink, Laid, RectF, layout, paint, sample_pic, save_png};

const ID: &str = "123456789012345678";
const NAMES: [&str; 9] = ["Minh", "Lan Anh", "Một cái tên rất là dài không vừa một dòng", "bob", "Quỳnh", "dev", "x", "Hà", "Tú"];

fn app(ink: &Ink, people: usize) -> App {
    let mut app = sample::app(&|name| sample_pic(ink, name));
    app.config.discord.enabled = true;
    app.discord.link = Link::Ready { id: "100".into(), account: "Minh".into() };
    let person = |i: usize| Person {
        id: (100 + i).to_string(),
        name: NAMES[i].into(),
        pic: (i == 1).then(|| sample_pic(ink, "cover")),
        speaking: false,
        muted: i == 2,
        deafened: i == 3,
        volume: 100,
        muted_by_me: i == 3,
    };
    app.discord.room = (people > 0).then(|| Room { id: "c".into(), channel: "Phòng chung".into(), people: (0..people).map(person).collect() });
    app.discord.voice = Voice { mute: false, deaf: false, input: 80, output: 150 };
    app
}

fn walk(n: &Node<Action>, l: &Laid, f: &mut impl FnMut(&Node<Action>, &Laid)) {
    f(n, l);
    if let Kind::Row(k) | Kind::Col(k) | Kind::Stack(k) = &n.kind {
        k.iter().zip(&l.kids).for_each(|(c, l)| walk(c, l, f));
    }
}

/// Lays the view out, saves the picture, and checks that nothing sticks out and every button can be hit.
fn look(name: &str, ink: &Ink, n: &Node<Action>) -> Laid {
    let laid = layout(ink, n, 1200.0, 3000.0);
    if let Ok(dir) = std::env::var("PILUNE_OUT") {
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        save_png(&paint(ink, n, &laid, 2.0), &dir.join(format!("discord-{name}.png"))).unwrap();
    }
    walk(n, &laid, &mut |n, l| {
        assert!(l.rect.x >= -0.5 && l.rect.x + l.rect.w <= laid.rect.w + 0.5, "{name}: {:?} sticks out, {:?}", n.label, l.rect);
        if !n.on.is_empty() && n.label.is_some() {
            assert!(l.rect.w >= 26.0 && l.rect.h >= 26.0, "{name}: {:?} is too small, {:?}", n.label, l.rect);
        }
    });
    laid
}

fn actions(n: &Node<Action>, l: &Laid) -> Vec<(Gesture, Action)> {
    let mut out = vec![];
    walk(n, l, &mut |n, _| out.extend(n.on.iter().cloned()));
    out
}

fn texts(n: &Node<Action>, l: &Laid) -> Vec<String> {
    let mut out = vec![];
    walk(n, l, &mut |n, _| {
        if let Kind::Text(s, _) = &n.kind {
            out.push(s.clone());
        }
    });
    out
}

fn cluster(n: &Node<Action>, l: &Laid) -> Option<RectF> {
    let mut found = None;
    walk(n, l, &mut |n, l| {
        let has = |g, a: &Action| n.on.iter().any(|(on, act)| *on == g && act == a);
        if has(Gesture::Enter, &Action::VoiceEnter) {
            assert!(has(Gesture::Leave, &Action::VoiceLeave));
            assert!(has(Gesture::Click, &Action::Open(Place::Panel(Page::Voice))));
            found = Some(l.rect);
        }
    });
    found
}

fn song(app: &App) -> Pill {
    Pill::Media(app.media.clone().unwrap())
}

#[test]
fn avatars_stand_before_the_usual_content_in_both_shapes() {
    let ink = Ink::new().unwrap();
    for shape in [Shape::Floating, Shape::Notch] {
        let width = |people: usize, music: bool| {
            let mut app = app(&ink, people);
            app.config.pill.shape = shape;
            app.pill = if music { song(&app) } else { Pill::Date };
            let n = view::pill(&Cx::new(&app, 0, &ink));
            let l = look(&format!("pill-{shape:?}-{people}-{music}"), &ink, &n);
            (l.rect.w, cluster(&n, &l).map(|r| r.w))
        };
        for music in [false, true] {
            let (plain, none) = width(0, music);
            assert_eq!(none, None);
            for people in [1, 4, 9] {
                let (w, cluster) = width(people, music);
                let extra = cluster.unwrap();
                assert!((w - plain - extra).abs() < 1.0, "{shape:?} {people} music {music}: {w} = {plain} + {extra}");
            }
            assert_eq!(width(5, music).0, width(9, music).0, "+N keeps the width");
        }
    }
}

#[test]
fn speaking_moves_nothing() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink, 4);
    app.pill = Pill::Date;
    let rects = |app: &App, name: &str| {
        let mut all = vec![];
        for (part, n) in [("pill", view::pill(&Cx::new(app, 0, &ink))), ("page", view::panel(&Cx::new(app, 0, &ink), Page::Voice))] {
            let l = look(&format!("{part}-{name}"), &ink, &n);
            walk(&n, &l, &mut |_, l| all.push((l.rect.x, l.rect.y, l.rect.w, l.rect.h)));
        }
        all
    };
    let quiet = rects(&app, "quiet");
    app.discord.room.as_mut().unwrap().people[1].speaking = true;
    assert_eq!(rects(&app, "speaking"), quiet);
}

#[test]
fn news_takes_the_pill_without_avatars_and_off_shows_none() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink, 3);
    let shown = |app: &App| {
        let n = view::pill(&Cx::new(app, 0, &ink));
        cluster(&n, &layout(&ink, &n, 1200.0, 100.0)).is_some()
    };
    app.pill = Pill::Date;
    assert!(shown(&app));
    app.pill = Pill::Notice(app.notices.first().unwrap().clone());
    assert!(!shown(&app));
    app.pill = Pill::Date;
    app.config.discord.enabled = false;
    assert!(!shown(&app));
}

#[test]
fn the_page_controls_the_right_thing() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink, 4);
    let n = view::panel(&Cx::new(&app, 0, &ink), Page::Voice);
    let l = look("page", &ink, &n);
    let asks: Vec<_> = actions(&n, &l).into_iter().filter_map(|(_, a)| if let Action::Voice(a) = a { Some(a) } else { None }).collect();
    let hear = |id: &str, mute| Ask::Person { id: id.into(), volume: None, mute: Some(mute) };
    // Not one for the own user, "100".
    assert_eq!(asks, [Ask::Leave, Ask::Mute(true), Ask::Deafen(true), hear("101", true), hear("102", true), hear("103", false)]);
    let mut slides = vec![];
    walk(&n, &l, &mut |n, _| {
        if let Some(d) = &n.drag {
            slides.push((d.make)(d.slot, 0.25));
        }
    });
    let loud = |id: &str| Action::Voice(Ask::Person { id: id.into(), volume: Some(50), mute: None });
    assert_eq!(slides, [Action::Voice(Ask::Input(25)), Action::Voice(Ask::Output(50)), loud("101"), loud("102"), loud("103")]);
    app.discord.voice = Voice { mute: true, deaf: true, ..app.discord.voice.clone() };
    let n = view::panel(&Cx::new(&app, 0, &ink), Page::Voice);
    let all = actions(&n, &look("page-muted", &ink, &n));
    for ask in [Ask::Mute(false), Ask::Deafen(false)] {
        assert!(all.iter().any(|(_, a)| *a == Action::Voice(ask.clone())));
    }
}

#[test]
fn an_empty_room_says_so_and_a_full_one_fits() {
    let ink = Ink::new().unwrap();
    let empty = app(&ink, 0);
    let n = view::panel(&Cx::new(&empty, 0, &ink), Page::Voice);
    let l = look("page-empty", &ink, &n);
    assert!(texts(&n, &l).iter().any(|s| s == "Bạn chưa vào phòng thoại nào"));
    assert!(!actions(&n, &l).iter().any(|(_, a)| matches!(a, Action::Voice(_))));
    let full = app(&ink, 9);
    let n = view::panel(&Cx::new(&full, 0, &ink), Page::Voice);
    look("page-9", &ink, &n);
}

fn guide(wizard: Wizard) -> Settings {
    Settings { tab: Tab::Pill, discord: Wizard { open: true, ..wizard }, ..Settings::default() }
}

fn shown(ink: &Ink, app: &App, s: &Settings, name: &str) -> (Vec<Action>, Vec<String>) {
    let n = settings(&Cx::new(app, 0, ink), s);
    let l = look(name, ink, &n);
    (actions(&n, &l).into_iter().map(|(_, a)| a).collect(), texts(&n, &l))
}

#[test]
fn the_guide_opens_the_right_pages_and_connects_only_with_an_id() {
    let ink = Ink::new().unwrap();
    let app = app(&ink, 0);
    let connect = Action::Settings(Do::Discord(Discord::Connect));
    let site = Action::Url("https://discord.com/developers/applications".into());
    let oauth = Action::Url(format!("https://discord.com/developers/applications/{ID}/oauth2"));
    let (acts, _) = shown(&ink, &app, &guide(Wizard::default()), "guide");
    assert!(acts.contains(&site) && acts.contains(&Action::Copy("http://127.0.0.1".into())));
    let (acts, texts) = shown(&ink, &app, &guide(Wizard { client_id: "12ab".into(), ..Wizard::default() }), "guide-wrong");
    assert!(!acts.contains(&connect) && !acts.iter().any(|a| matches!(a, Action::Url(u) if u.contains("oauth2") || u.is_empty())));
    assert!(texts.iter().any(|s| s.contains("17 đến 20")));
    let (acts, _) = shown(&ink, &app, &guide(Wizard { client_id: ID.into(), ..Wizard::default() }), "guide-id");
    assert!(acts.contains(&connect) && acts.contains(&oauth));
    let waiting = guide(Wizard { client_id: ID.into(), pending: Some(1), ..Wizard::default() });
    let (acts, texts) = shown(&ink, &app, &waiting, "guide-waiting");
    assert!(!acts.contains(&connect) && acts.contains(&Action::Settings(Do::Discord(Discord::CancelAttempt))));
    assert!(texts.iter().any(|s| s.contains("Authorize")));
}

#[test]
fn every_fault_and_state_has_its_text_in_both_languages() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink, 0);
    for english in [false, true] {
        lang::set_english(english);
        for fault in [Fault::NotRunning, Fault::Refused, Fault::AppSetup, Fault::NoAccess, Fault::Offline, Fault::Other] {
            let s = guide(Wizard { client_id: ID.into(), error: Some(fault), ..Wizard::default() });
            let (_, texts) = shown(&ink, &app, &s, &format!("guide-{fault:?}-{english}"));
            assert!(texts.iter().any(|t| t == fault.text()), "{fault:?}");
        }
        let page = Settings { tab: Tab::Pill, ..Settings::default() };
        let mut seen = vec![];
        for (name, link) in [
            ("ready", Link::Ready { id: "1".into(), account: "Minh".into() }),
            ("waiting", Link::WaitingForDiscord),
            ("connecting", Link::Connecting),
            ("sign-in", Link::NeedsSignIn),
            ("failed", Link::Failed(Fault::AppSetup)),
        ] {
            app.discord.link = link;
            seen.push(shown(&ink, &app, &page, &format!("row-{name}-{english}")).1);
        }
        seen.dedup();
        assert_eq!(seen.len(), 5, "each state looks different");
    }
    lang::set_english(false);
}

#[test]
fn the_privacy_page_lists_discord_only_while_it_is_on() {
    let ink = Ink::new().unwrap();
    let mut app = app(&ink, 0);
    let page = Settings { tab: Tab::Privacy, ..Settings::default() };
    let listed = |app: &App| shown(&ink, app, &page, "privacy").1.iter().any(|s| s.contains("cdn.discordapp.com"));
    assert!(listed(&app));
    app.config.discord.enabled = false;
    assert!(!listed(&app));
}
