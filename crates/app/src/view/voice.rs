//! People in the Discord voice channel: the avatars beside the pill's own content, and the page that opens below them.

use pilune_core::color::{BAD, BLACK, MUTED, OK, WHITE};
use pilune_core::discord::{Ask, Link, Person, Voice};
use pilune_core::msg::{Action, Page, Place};
use pilune_core::{t, tf};
use pilune_ui::node::{Align, Gesture, Key, Len, Motion, Node, Shape, icon, pic, row, shape, space, stack, text};

use super::control::Slider;
use super::panel::{PANEL_W, SUB_HEADER_H, empty_state, sub_page};
use super::{Cx, ellipsis, icon_button, small_button};

const RING: f32 = 2.0;
const SMALL: f32 = 20.0;
const LARGE: f32 = 32.0;
/// How far one avatar starts after the one before it.
const STEP: f32 = 19.0;
const MOST: usize = 4;
const MORE_W: f32 = 26.0;
/// From the end of the pill to the first avatar.
const LEAD: f32 = 8.0;

/// The ring's room is always there, so nothing moves when someone starts to speak.
fn avatar(p: &Person, d: f32) -> Node<Action> {
    let slot = d + RING * 2.0;
    let face = match &p.pic {
        Some(face) => pic(face, d, d).radius(d * 0.5),
        None => {
            let first = p.name.trim().chars().next().map_or("?".into(), |c| c.to_uppercase().to_string());
            row([text(first, d * 0.48, 700).color(WHITE)]).center().size(d, d).bg(WHITE.alpha(0.22)).radius(d * 0.5)
        }
    };
    let ring = Shape::Ring {
        radius: d * 0.5 + RING * 0.5,
        width: RING,
        value: 1.0,
        color: if p.speaking { OK } else { OK.alpha(0.0) },
        track: OK.alpha(0.0),
    };
    let key = |part: &str| Key::at(part, format!("{}/{d}", p.id));
    let mut layers = vec![
        row([face]).center().size(slot, slot),
        shape(ring, Len::Px(slot), Len::Px(slot)).key(key("voice-ring"), Motion::Value),
    ];
    if p.muted || p.deafened {
        let mark = if p.deafened { "f-speaker-mute" } else { "f-mic-off" };
        let side = (d * 0.55).round();
        let badge = row([icon(mark, side * 0.72).color(WHITE)]).center().size(side, side).bg(BLACK).radius(side * 0.5);
        layers.push(row([badge]).size(slot, slot).justify(Align::End).align(Align::End));
    }
    stack(layers).size(slot, slot).key(key("voice-avatar"), Motion::Slide)
}

/// Width the avatars add to the pill, 0 outside a voice channel.
pub(super) fn people_w(cx: &Cx) -> f32 {
    match cx.app.voice_people().len() {
        0 => 0.0,
        n => {
            let more = if n > MOST { MORE_W } else { 0.0 };
            LEAD + (n.min(MOST) - 1) as f32 * STEP + SMALL + RING * 2.0 + more
        }
    }
}

/// Puts the avatars before what the pill already shows.
pub(super) fn with_people(cx: &Cx, content: Node<Action>, h: f32) -> Node<Action> {
    let people = cx.app.voice_people();
    let n = people.len();
    if n == 0 {
        return content;
    }
    let at = |i: usize| i as f32 * STEP;
    let mut layers: Vec<_> =
        people.iter().take(MOST).enumerate().map(|(i, p)| row([avatar(p, SMALL)]).pad(at(i), 0.0, 0.0, 0.0)).collect();
    if n > MOST {
        let more = row([text(format!("+{}", n - MOST), 12.0, 700).color(WHITE)]).center().size(MORE_W, SMALL + RING * 2.0);
        layers.push(row([more]).pad(at(MOST - 1) + SMALL + RING * 2.0, 0.0, 0.0, 0.0));
    }
    // The whole height reacts, not only the round pictures.
    let cluster = row([stack(layers)])
        .size(people_w(cx), h)
        .pad(LEAD, 0.0, 0.0, 0.0)
        .align(Align::Center)
        .button(
            tf!("Discord: {n} người trong phòng thoại", "Discord: {n} people in the voice channel"),
            Action::Open(Place::Panel(Page::Voice)),
        )
        .on(Gesture::Enter, Action::VoiceEnter)
        .on(Gesture::Leave, Action::VoiceLeave);
    row([cluster, content]).h(Len::Px(h)).align(Align::Center)
}

fn change(ask: Ask) -> Action {
    Action::Voice(ask)
}

/// Discord goes up to 200 % for what you hear.
fn twice(at: f32) -> u16 {
    (at * 200.0).round() as u16
}

fn header(name: &str, in_room: bool) -> Node<Action> {
    let back = row([icon("f-chevron-left", 16.0).color(WHITE)])
        .size(28.0, 28.0)
        .bg(WHITE.alpha(0.12))
        .hover(WHITE.alpha(0.18))
        .radius(14.0)
        .center()
        .button(t!("Quay lại", "Back"), Action::Back);
    let mut kids = vec![back, ellipsis(name, 16.0, 600).color(WHITE).grow()];
    if in_room {
        kids.push(small_button(t!("Rời phòng", "Leave"), change(Ask::Leave)).bg(BAD.alpha(0.85)).hover(BAD));
    }
    row(kids).w(Len::Px(PANEL_W)).h(Len::Px(SUB_HEADER_H)).pad(18.0, 0.0, 18.0, 0.0).gap(10.0)
}

/// A switch, its slider and the number, on one line.
fn level(mark: &'static str, off: bool, name: &str, flip: Action, value: u16, slider: Slider) -> Node<Action> {
    let mut button = icon_button(mark, 17.0, name, flip);
    if off {
        button = button.bg(BAD.alpha(0.85)).hover(BAD);
    }
    row([
        button,
        slider.thin().opacity(if off { 0.45 } else { 1.0 }),
        space(),
        text(format!("{value}%"), 13.0, 600).color(MUTED),
    ])
    .gap(12.0)
    .h(Len::Px(44.0))
    .align(Align::Center)
}

fn own(voice: &Voice) -> [Node<Action>; 2] {
    let name = |s: &str| s.to_string();
    [
        level(
            if voice.mute { "f-mic-off" } else { "f-mic" },
            voice.mute,
            if voice.mute { t!("Bật mic", "Unmute") } else { t!("Tắt mic", "Mute") },
            change(Ask::Mute(!voice.mute)),
            voice.input.into(),
            Slider {
                name: name(t!("Âm lượng mic", "Microphone volume")),
                value: voice.input,
                w: 300.0,
                slot: 0,
                make: |_, at| change(Ask::Input((at * 100.0).round() as u8)),
            },
        ),
        level(
            if voice.deaf { "f-speaker-mute" } else { "f-speaker-2" },
            voice.deaf,
            if voice.deaf { t!("Bật tiếng", "Undeafen") } else { t!("Tắt tiếng", "Deafen") },
            change(Ask::Deafen(!voice.deaf)),
            voice.output,
            Slider {
                name: name(t!("Âm lượng nghe", "Sound volume")),
                value: (voice.output / 2) as u8,
                w: 300.0,
                slot: 1,
                make: |_, at| change(Ask::Output(twice(at))),
            },
        ),
    ]
}

fn person(p: &Person, me: bool) -> Node<Action> {
    let mut kids = vec![avatar(p, LARGE), ellipsis(&p.name, 14.0, 600).color(WHITE).grow()];
    // Discord's ids are numbers, which a slider needs to know whom it belongs to.
    if !me && let Ok(slot) = p.id.parse() {
        let slider = Slider {
            name: tf!("Âm lượng của {}", "Volume of {}", p.name),
            value: (p.volume / 2) as u8,
            w: 130.0,
            slot,
            make: |slot, at| change(Ask::Person { id: slot.to_string(), volume: Some(twice(at)), mute: None }),
        };
        let off = p.muted_by_me;
        let (mark, name) = if off {
            ("f-speaker-mute", tf!("Nghe lại {}", "Hear {} again", p.name))
        } else {
            ("f-speaker-2", tf!("Không nghe {}", "Stop hearing {}", p.name))
        };
        let mut button =
            icon_button(mark, 16.0, name, change(Ask::Person { id: p.id.clone(), volume: None, mute: Some(!off) }));
        if off {
            button = button.bg(BAD.alpha(0.85)).hover(BAD);
        }
        kids.extend([slider.thin().opacity(if off { 0.45 } else { 1.0 }), button]);
    }
    row(kids).gap(10.0).h(Len::Px(48.0)).align(Align::Center).key(Key::at("voice-person", &p.id), Motion::Slide)
}

pub(super) fn page(cx: &Cx, max_h: f32) -> Node<Action> {
    let discord = &cx.app.discord;
    let Some(room) = discord.room.as_ref().filter(|_| !cx.app.voice_people().is_empty()) else {
        let empty = empty_state(t!("Bạn chưa vào phòng thoại nào", "You are not in a voice channel"));
        return sub_page("voice", header("Discord", false), vec![empty], 4.0, max_h);
    };
    let me = match &discord.link {
        Link::Ready { id, .. } => id.as_str(),
        _ => "",
    };
    let mut items: Vec<_> = own(&discord.shown_voice()).into();
    items.push(space().h(Len::Px(8.0)));
    items.extend(room.people.iter().map(|p| person(p, p.id == me)));
    sub_page("voice", header(&room.channel, true), items, 2.0, max_h)
}
