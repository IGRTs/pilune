//! Discord voice channel: avatars on the bar and controls in the widget card.

use pilune_core::color::{BAD, MUTED, OK, WHITE};
use pilune_core::discord::{Ask, Link, Person, Voice};
use pilune_core::msg::{Action, Card, Place};
use pilune_core::{t, tf};
use pilune_ui::node::{Align, Gesture, Key, Len, Motion, Node, Shape, col, icon, pic, row, shape, space, stack, text};

use super::control::Slider;
use super::cards::{note, title};
use super::widget::W;
use super::{Cx, ellipsis, icon_button, small_button};

const RING: f32 = 2.0;
const SMALL: f32 = 20.0;
const LARGE: f32 = 32.0;
const STEP: f32 = 19.0;
const MOST: usize = 4;
const MORE_W: f32 = 26.0;
const PAD: f32 = 5.0;
const GAP: f32 = 4.0;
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
        let badge = row([icon(mark, side * 0.72).color(WHITE)]).center().size(side, side).bg(BAD).radius(side * 0.5);
        layers.push(row([badge]).size(slot, slot).justify(Align::End).align(Align::End));
    }
    stack(layers).size(slot, slot).key(key("voice-avatar"), Motion::Slide)
}

/// Avatars shown as the `discord` widget on the bar; stacked on a side bar.
pub(super) fn cluster(cx: &Cx) -> Node<Action> {
    let people = cx.app.voice_people();
    let n = people.len();
    let slot = SMALL + RING * 2.0;
    let side = cx.edge.vertical();
    let at = |i: usize, node: Node<Action>| {
        let gap = i as f32 * STEP;
        if side { row([node]).pad(0.0, gap, 0.0, 0.0) } else { row([node]).pad(gap, 0.0, 0.0, 0.0) }
    };
    let mut kids = vec![stack(people.iter().take(MOST).enumerate().map(|(i, p)| at(i, avatar(p, SMALL))).collect::<Vec<_>>())];
    if n > MOST {
        kids.push(row([text(format!("+{}", n - MOST), 12.0, 700).color(WHITE)]).center().size(MORE_W, slot));
    }
    if n == 0 {
        // The channel ended while the item was being dragged.
        kids = vec![row([icon("m-sub-discord", 17.0)]).center().size(slot, slot)];
    }
    let place = Place::Card(Card::Widget("discord"));
    if side { col(kids).pad(8.0, 2.0, 8.0, 2.0) } else { row(kids) }
        .align(Align::Center)
        .button(tf!("Discord: {n} người trong phòng thoại", "Discord: {n} people in the voice channel"), Action::Toggle(place))
        .on(Gesture::Enter, Action::VoiceEnter)
        .on(Gesture::Leave, Action::VoiceLeave)
}

/// The item off the bar: a column of everyone in the channel, as wide as one avatar.
pub(crate) fn bubble(cx: &Cx) -> Node<Action> {
    let people = cx.app.voice_people();
    let n = people.len();
    let slot = LARGE + RING * 2.0;
    let room = ((cx.screen_h() * 0.7 - PAD * 2.0) / (slot + GAP)).max(2.0) as usize;
    let shown = if n > room { room - 1 } else { n };
    let mut kids: Vec<_> = people.iter().take(shown).map(|p| avatar(p, LARGE)).collect();
    if n > shown {
        kids.push(row([text(format!("+{}", n - shown), 13.0, 700).color(WHITE)]).center().size(slot, slot));
    }
    col(kids)
        .gap(GAP)
        .pad(PAD, PAD, PAD, PAD)
        .radius(slot * 0.5 + PAD)
        .button(tf!("Discord: {n} người trong phòng thoại", "Discord: {n} people in the voice channel"), Action::Toggle(Place::Card(Card::Widget("discord"))))
        .on(Gesture::Enter, Action::VoiceEnter)
        .on(Gesture::Leave, Action::VoiceLeave)
}

fn change(ask: Ask) -> Action {
    Action::Voice(ask)
}

fn twice(at: f32) -> u16 {
    (at * 200.0).round() as u16
}

fn header(cx: &Cx, name: &str) -> Node<Action> {
    let mut kids = vec![ellipsis(name, 16.0, 600).color(WHITE).grow()];
    if cx.app.voice_floating() {
        kids.push(small_button(t!("Đưa về thanh", "Put on the bar"), Action::VoiceDock));
    }
    if !cx.app.discord.read_only {
        kids.push(small_button(t!("Rời phòng", "Leave"), change(Ask::Leave)).bg(BAD.alpha(0.85)).hover(BAD));
    }
    row(kids).w(Len::Px(W)).h(Len::Px(44.0)).gap(10.0).align(Align::Center)
}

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
                w: W - 120.0,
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
                w: W - 120.0,
                slot: 1,
                make: |_, at| change(Ask::Output(twice(at))),
            },
        ),
    ]
}

fn person(p: &Person, me: bool) -> Node<Action> {
    let mut kids = vec![avatar(p, LARGE), ellipsis(&p.name, 14.0, 600).color(WHITE).grow()];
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

pub(super) fn card(cx: &Cx) -> Vec<Node<Action>> {
    let discord = &cx.app.discord;
    let name = cx.app.cluster_name("discord").to_string();
    let Some(room) = discord.room.as_ref().filter(|_| !cx.app.voice_people().is_empty()) else {
        return vec![
            title(&name).pad(0.0, 0.0, 0.0, 12.0),
            note(t!("Bạn chưa vào phòng thoại nào", "You are not in a voice channel")),
        ];
    };
    let me = match &discord.link {
        Link::Ready { id, .. } => id.as_str(),
        _ => "",
    };
    let mut items = vec![header(cx, &room.channel).pad(0.0, 0.0, 0.0, 8.0)];
    if !discord.read_only { items.extend(own(&discord.shown_voice())); }
    items.push(space().h(Len::Px(8.0)));
    items.extend(room.people.iter().map(|p| person(p, discord.read_only || p.id == me)));
    items
}