//! Discord voice channel: avatars on the bar and controls in the widget card.

use pilune_core::color::{BAD, BLACK, MUTED, OK, WHITE};
use pilune_core::config::{BarZone, VoiceStyle};
use pilune_core::discord::{Ask, Link, Person, Voice};
use pilune_core::msg::{Action, Card, Place};
use pilune_core::{t, tf};
use pilune_ui::node::{Align, Gesture, Key, Len, Motion, Node, Shape, col, icon, pic, row, shape, space, stack, text};
use pilune_ui::layout;

use super::control::Slider;
use super::cards::{note, title};
use super::widget::W;
use super::{BAR_TEXT, Cx, ellipsis, exact, icon_button, small_button};

const RING: f32 = 2.0;
const SMALL: f32 = 20.0;
const LARGE: f32 = 32.0;
const MOST: usize = 4;
/// Faces next to the count when not everyone fits.
const SOME: usize = 3;
const BUTTON: f32 = 26.0;
/// From the round end of the item to text or faces, and to a button, whose circle follows that end.
const END: f32 = 11.0;
const BUTTON_END: f32 = 4.0;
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
    let face = row([face]).center().size(slot, slot);
    let mut layers = vec![
        face,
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

/// Opens the card, on click or after the pointer rests here.
fn opens_card(node: Node<Action>, n: usize) -> Node<Action> {
    let name = tf!("Discord: {n} người trong phòng thoại", "Discord: {n} people in the voice channel");
    near(node.button(name, Action::Toggle(Place::Card(Card::Widget("discord")))))
}

/// The pointer is reported to the innermost button, so every one of them has to pass it on.
fn near(n: Node<Action>) -> Node<Action> {
    n.on(Gesture::Enter, Action::VoiceEnter).on(Gesture::Leave, Action::VoiceLeave)
}

/// What the item on the bar draws. The settings draw it too, with people of their own and nothing to press.
struct Item<'a> {
    style: VoiceStyle,
    people: &'a [Person],
    seconds: Option<u64>,
    voice: Voice,
    /// The pointer is on it, or its card is open.
    open: bool,
    /// The user may change the call from here.
    control: bool,
    /// The buttons that come and go stand at the left end.
    first: bool,
    live: bool,
}

impl Item<'_> {
    /// Nothing moves in the settings, and there are several items there.
    fn keyed(&self, n: Node<Action>, name: &'static str, motion: Motion) -> Node<Action> {
        if self.live { n.key(Key::of(name), motion) } else { n }
    }

    /// Whoever speaks.
    fn speaker(&self) -> Option<&Person> {
        self.people.iter().find(|p| p.speaking)
    }

    fn steady(&self) -> bool {
        matches!(self.style, VoiceStyle::Speaker | VoiceStyle::Classic)
    }

    /// The microphone and the sound, nearest to the faces first. Some styles always show them, the others while the
    /// pointer is on the item; one that is off stays, so it is seen and undone with one click.
    fn switches(&self) -> Vec<Node<Action>> {
        if !self.control || self.people.is_empty() {
            return vec![];
        }
        let v = &self.voice;
        let mic = if v.mute { ("f-mic-off", t!("Bật mic", "Unmute")) } else { ("f-mic", t!("Tắt mic", "Mute")) };
        let ear = if v.deaf { ("k-headphones-off", t!("Bật tiếng", "Undeafen")) } else { ("k-headphones", t!("Tắt tiếng", "Deafen")) };
        let shown = self.steady() || self.open;
        [
            ("voice-mic", mic, v.mute, shown || v.mute || self.style == VoiceStyle::Wave, Ask::Mute(!v.mute)),
            ("voice-ear", ear, v.deaf, shown || v.deaf, Ask::Deafen(!v.deaf)),
            ("voice-leave", ("f-dismiss", t!("Rời phòng", "Leave")), true, self.style == VoiceStyle::Compact && self.open, Ask::Leave),
        ]
        .into_iter()
        .filter(|(.., shown, _)| *shown)
        .map(|(key, (mark, name), red, _, ask)| {
            let rest = if red { BAD.alpha(0.85) } else { WHITE.alpha(0.12) };
            let button = row([icon(mark, 14.0).color(WHITE)]).center().size(BUTTON, BUTTON).radius(BUTTON * 0.5).bg(rest);
            if self.live { near(button.hover(WHITE.alpha(0.2)).button(name, change(ask))).key(Key::of(key), Motion::Slide) } else { button }
        })
        .collect()
    }

    /// Time in the call. As wide as its widest digits, so the bar stands still while it runs.
    fn time(&self, cx: &Cx) -> Option<Node<Action>> {
        let seconds = self.seconds?;
        let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let shown = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
        let widest = ('0'..='9')
            .map(|d| text_width(cx, &shown.chars().map(|c| if c == ':' { c } else { d }).collect::<String>()))
            .fold(0.0, f32::max);
        Some(self.keyed(exact::text(shown, BAR_TEXT, 600).color(OK).w(Len::Px(widest.ceil())), "voice-time", Motion::Jump))
    }

    /// The logo on Discord's blue.
    fn logo(&self) -> Node<Action> {
        const TILE: f32 = SMALL + 2.0;
        let slot = SMALL + RING * 2.0;
        let tile = row([icon("m-sub-discord", 14.0).color(WHITE)]).center().size(TILE, TILE).radius(8.0).bg(crate::frames::DISCORD_BLUE);
        row([tile]).center().size(slot, slot)
    }

    /// The face, the name and the wave of whoever speaks, or of the first one here while all are quiet.
    fn talk(&self, cx: &Cx) -> Vec<Node<Action>> {
        let Some(p) = self.speaker().or(self.people.first()) else { return vec![] };
        // As wide as the longest name, so the bar stands still when somebody else speaks.
        let wide = self.people.iter().map(|p| text_width(cx, &p.name)).fold(0.0, f32::max).ceil().min(NAME_MOST);
        let bars = (0..4).map(|i| {
            let h = if self.speaker().is_some() { super::pill::wave_height(cx.voice_wave[i]) } else { 2.5 };
            let bar = space().size(2.5, h).bg(if self.speaker().is_some() { OK } else { MUTED }).radius(1.25);
            if self.live { bar.key(Key::at(WAVE, i), Motion::Jump) } else { bar }
        });
        vec![
            avatar(p, SMALL),
            exact::ellipsis(&p.name, BAR_TEXT, 600).color(WHITE).w(Len::Px(wide)).pad(5.0, 0.0, 0.0, 0.0),
            row([row(bars.collect::<Vec<_>>()).gap(2.5).h(Len::Px(14.0)).align(Align::Center)]).pad(7.0, 0.0, 2.0, 0.0),
        ]
    }

    /// Everyone here, side by side. Each face has room for its own ring, so the green around one that speaks never lies
    /// over the next face.
    fn faces(&self, cx: &Cx) -> Vec<Node<Action>> {
        let (n, slot, side) = (self.people.len(), SMALL + RING * 2.0, cx.edge.vertical() && self.live);
        let shown = if n > MOST { SOME } else { n };
        let faces: Vec<_> = self.people.iter().take(shown).map(|p| avatar(p, SMALL)).collect();
        let mut kids = vec![if side { col(faces) } else { row(faces) }];
        if n > shown {
            kids.push(row([text(format!("+{}", n - shown), 12.0, 600).color(MUTED)]).center().size(MORE_W, slot));
        }
        kids
    }

    /// The content, and the space at its left and right end.
    fn draw(&self, cx: &Cx) -> (Node<Action>, f32, f32) {
        let slot = SMALL + RING * 2.0;
        // A logo or a single face follows the round end of the item.
        let round = ((cx.app.bar_height() - slot) * 0.5).max(2.0);
        let (mut kids, start) = match self.style {
            VoiceStyle::Room => (self.faces(cx), END),
            VoiceStyle::Wave => (self.talk(cx), round),
            VoiceStyle::Speaker => (vec![self.speaker().map_or_else(|| self.logo(), |p| avatar(p, SMALL))], round),
            VoiceStyle::Classic | VoiceStyle::Compact => (vec![self.logo()], round),
        };
        if self.style != VoiceStyle::Wave && let Some(time) = self.time(cx) {
            let crowded = self.style == VoiceStyle::Room && self.people.len() > MOST;
            kids.push(row([time]).pad(if crowded { 2.0 } else { 6.0 }, 0.0, 0.0, 0.0));
        }
        let mut buttons = self.switches();
        // They come out where the item grows, so what is under the pointer stays under it.
        let first = self.first && matches!(self.style, VoiceStyle::Room | VoiceStyle::Compact);
        let (left, right) = if buttons.is_empty() { (start, END) } else if first { (BUTTON_END, END) } else { (start, BUTTON_END) };
        if !buttons.is_empty() {
            if first {
                buttons.reverse();
            }
            let buttons = row(buttons).gap(GAP).pad(if first { 0.0 } else { 8.0 }, 0.0, if first { 6.0 } else { 0.0 }, 0.0);
            kids.insert(if first { 0 } else { kids.len() }, buttons);
        }
        (row(kids).align(Align::Center), left, right)
    }
}

/// The bars of the wave, which the window moves by itself.
pub const WAVE: &str = "voice-wave";
/// Longer names are cut.
const NAME_MOST: f32 = 84.0;

fn text_width(cx: &Cx, s: &str) -> f32 {
    layout(cx.ink, &exact::text(s, BAR_TEXT, 600), f32::INFINITY, 100.0).rect.w
}

/// The styles without a blue logo keep a blue line around the item.
pub(crate) fn outlined(cx: &Cx) -> bool {
    matches!(cx.app.config.discord.style, VoiceStyle::Room | VoiceStyle::Wave)
}

/// The `discord` widget on the bar: who is in the channel, for how long, and the user's own switches.
/// A side bar has room for the faces only.
pub(super) fn cluster(cx: &Cx) -> Node<Action> {
    let people = cx.app.voice_people();
    let (n, slot) = (people.len(), SMALL + RING * 2.0);
    let item = Item {
        style: cx.app.config.discord.style,
        people,
        seconds: cx.app.voice_time(),
        voice: cx.app.discord.shown_voice(),
        open: cx.app.voice_open(cx.monitor),
        control: !cx.app.discord.read_only,
        first: matches!(cx.app.config.bar.zone_of("discord"), Some(BarZone::Left | BarZone::RightEdge)) && !cx.apart(),
        live: true,
    };
    if n == 0 {
        // The channel ended while the item was being dragged.
        let mark = row([icon("m-sub-discord", 17.0)]).center().size(slot, slot);
        if cx.edge.vertical() { return opens_card(col([mark]).pad(8.0, 2.0, 8.0, 2.0).align(Align::Center), n); }
        return opens_card(super::bar::island_ends(cx, row([mark]).align(Align::Center), (END, 7.0), (END, 7.0)), n);
    }
    if cx.edge.vertical() {
        return opens_card(col(item.faces(cx)).pad(8.0, 2.0, 8.0, 2.0).align(Align::Center), n);
    }
    let (content, left, right) = item.draw(cx);
    opens_card(super::bar::island_ends(cx, content, (left, 7.0), (right, 7.0)), n)
}

/// One style as it looks on the bar, for the settings.
pub(super) fn sample(cx: &Cx, style: VoiceStyle) -> Node<Action> {
    let people: Vec<_> = ["Ana", "Leo", "Rui"].into_iter().enumerate().map(|(i, name)| Person {
        id: format!("{style:?}{i}"),
        name: name.into(),
        pic: None,
        speaking: i == 0,
        muted: false,
        deafened: false,
        volume: 100,
        muted_by_me: false,
    }).collect();
    let voice = Voice { mute: false, deaf: false, input: 100, output: 100 };
    let cx = &Cx { voice_wave: [0.45, 1.0, 0.65, 0.85], ..*cx };
    let (content, left, right) = Item { style, people: &people, seconds: Some(58), voice, open: false, control: true, first: false, live: false }.draw(cx);
    let blue = matches!(style, VoiceStyle::Room | VoiceStyle::Wave);
    let h = cx.app.bar_height();
    let pill = content.h(Len::Px(h)).pad(left, 0.0, right, 0.0).bg(BLACK).radius(h * 0.5);
    if !blue { return pill; }
    let w = layout(cx.ink, &pill, f32::INFINITY, h).rect.w;
    stack([pill, shape(Shape::Rim { width: 1.56, color: crate::frames::DISCORD_BLUE }, Len::Px(w), Len::Px(h)).radius(h * 0.5)]).size(w, h)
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
    opens_card(col(kids).gap(GAP).pad(PAD, PAD, PAD, PAD).radius(slot * 0.5 + PAD), n)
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
        kids.push(small_button(t!("Rời phòng", "Leave"), change(Ask::Leave)).bg(BAD.alpha(0.85)).hover(WHITE.alpha(0.15)));
    }
    row(kids).w(Len::Px(W)).h(Len::Px(44.0)).gap(10.0).align(Align::Center)
}

fn level(mark: &'static str, off: bool, name: &str, flip: Action, value: u16, slider: Slider) -> Node<Action> {
    let mut button = icon_button(mark, 17.0, name, flip);
    if off {
        button = button.bg(BAD.alpha(0.85)).hover(WHITE.alpha(0.15));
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
            button = button.bg(BAD.alpha(0.85)).hover(WHITE.alpha(0.15));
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