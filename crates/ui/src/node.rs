//! The tree that describes the interface. Plain data that does not call Windows. Every measure is in pixels at 100%
//! scale.
//!
//! Two builds in a row are compared with each other. A node with a [`Node::key`] is on a visual layer of its own: when
//! it changes its place or size, that layer slides there with a spring, and when its content changes, only that layer
//! is drawn again. A node without a key is drawn into the layer of its nearest parent that has one.

// When two equal functions count as different, the click areas are only built once more than needed, and the picture is
// not wrong.
#![allow(unpredictable_function_pointer_comparisons)]

use pilune_core::color::{Color, MUTED, WHITE};
use pilune_core::data::{Pic, WindowId};
use pilune_core::msg::{Nav, Sorted, TrayNav};

/// The name of an icon, the same as its class in `docs/mockup/assets/icons.css`: `f-…` is a filled icon in one color
/// and `m-…` a logo in one color, both painted with [`Node::color`]. `k-…` is a colored icon, `i-…` a logo. Icons of
/// other apps are not here: they are always taken from the app itself, shown with [`Kind::Pic`], and not drawn again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon(pub &'static str);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Len {
    /// As large as its content.
    #[default]
    Fit,
    Px(f32),
    /// A share of the space that is left.
    Fill(f32),
}

/// Where the children are: along the main direction for `justify`, along the other one for `align`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    /// Only for `justify`: push the first and the last child to the two edges.
    Between,
    /// Only for `align`: stretch over the whole other direction.
    Stretch,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Fill {
    Color(Color),
    /// A gradient from top to bottom. The stops are in pixels from the top edge, so a taller frame does not stretch the
    /// colors.
    Down(Vec<(f32, Color)>),
    /// A gradient from top to bottom, with stops as a share of the height from 0 to 1.
    Fade(Vec<(f32, Color)>),
    /// From left to right. The stops are parts of the width, from 0 to 1.
    Across(Vec<(f32, Color)>),
    /// A picture that covers everything and keeps its proportions. What is too wide is cut evenly on both sides, what
    /// is too tall is cut at the bottom.
    Pic(Pic),
    /// Screen-aligned wallpaper, with the monitor bounds relative to the frame in DIPs.
    Mica(Pic, [f32; 4]),
    /// Frosted glass behind the frame (`HostBackdropBrush` + Gaussian Blur), with a translucent color over it.
    Glass(Box<Fill>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Gesture {
    Click,
    Preview,
    DefaultPreview,
    SelectAll,
    Middle,
    Right,
    Double,
    DragEnd,
    Enter,
    Leave,
}

/// How a layer moves when its place, size or content changes. The springs are in section 4.5 of the design.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Motion {
    /// Changes its place with the Slide spring. New content replaces the old one in place.
    #[default]
    Slide,
    /// The background of a selection: the front edge uses the Slide spring and the back edge the Chase spring, so it
    /// stretches and then shrinks. Its color fades.
    Stretch,
    /// Digits: when the content changes, the old number slides up and the new one slides in.
    Roll,
    /// Rings and bars of numbers: the value changes with the Chase spring.
    Value,
    /// A subpage: a new page (with a new key) enters from the right. When the page being looked at changes its content,
    /// it stays still.
    PageForward,
    /// A subpage: the new page enters from the left.
    PageBack,
    /// Changes at once, without motion. For a bar that is being dragged, and for the music wave.
    Jump,
    /// A lyric line, with the delay before it slides in milliseconds.
    Lyric(u16),
    /// A progress bar that runs evenly to its end, with the milliseconds that are left (0 while stopped).
    Progress(u32),
    /// A still cover that drifts with the music. It keeps its picture while stopped or while a video covers it.
    Cover { playing: bool },
    /// The last layer of a shared background, which stays still under content that turns pages.
    PageBackdrop,
    /// A full-height background that follows the viewport during page turns.
    PageShell,
    /// The dots of a musical break that light up after a delay, in milliseconds.
    Interlude { delay: u32, duration: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key(pub u64);

impl Key {
    pub fn of(name: &str) -> Self {
        // FNV-1a, so a key does not change between builds.
        Self(name.bytes().fold(0xcbf29ce484222325, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3)))
    }
    /// A node with this key is shown only when Windows gives no picture of that window. Put it right under
    /// [`Kind::Window`].
    pub fn no_shot(window: WindowId) -> Self {
        Self::at("no-shot", window)
    }
    pub fn at(name: &str, i: impl std::fmt::Display) -> Self {
        Self::of(&format!("{name}/{i}"))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Font {
    #[default]
    Normal,
    Math,
    Code,
    Italic,
    /// Letters other than those of the app, for a name that shows its own font.
    Of(crate::text::Face),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font: Font,
    pub size: f32,
    pub weight: u32,
    /// The space between letters, in pixels.
    pub spacing: f32,
    /// The height of a line, times the font size. The mockup uses 1.25.
    pub line: f32,
    /// Maximum line count. Zero wraps without a line limit.
    pub lines: u32,
    pub strikethrough: bool,
}

/// The nearest size of the type scale: 12, 14, 16, 18 and so on. The lowercase letters of Figtree are half as tall as
/// the size, so only an even size ends them on a whole pixel, and any other one looks blurred. Tiny badges and big
/// display text keep their own size.
pub const fn crisp(size: f32) -> f32 {
    match size {
        ..11.0 | 24.0.. => size,
        ..=13.0 => 12.0,
        ..=15.0 => 14.0,
        ..=17.0 => 16.0,
        ..=19.0 => 18.0,
        ..=21.0 => 20.0,
        _ => 22.0,
    }
}

impl TextStyle {
    pub const fn new(size: f32, weight: u32) -> Self {
        Self::exact(crisp(size), weight)
    }

    /// Keeps `size` as it is instead of moving it to the type scale.
    pub const fn exact(size: f32, weight: u32) -> Self {
        Self {
            font: Font::Normal,
            size,
            weight,
            spacing: 0.0,
            line: 1.25,
            lines: 1,
            strikethrough: false,
        }
    }
}

/// Shapes drawn by hand, with coordinates inside the frame of the node. `Accent` is not here: the caller gives the real
/// color.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Terminal(std::sync::Arc<crate::grid::Row>),
    /// A ring with a value: centered in the node, starts at the top, clockwise. `value` is from 0 to 1.
    Ring { radius: f32, width: f32, value: f32, color: Color, track: Color },
    /// A horizontal bar with a value that fills the node, with round ends.
    Bar { value: f32, color: Color, track: Color },
    /// The line of a chart. The values are from 0 to 1, from left to right. `area` is the color under it.
    Line { points: Vec<f32>, width: f32, color: Color, area: Option<Color> },
    /// An outline that runs around the node and draws a `value` share of it, starting from the middle of the top edge.
    /// Both ends are round like a pill, unless the node has a [`Node::radius`].
    Edge { width: f32, value: f32, color: Color },
    /// A line along the whole edge of a frame, for a node as large as the frame. It runs on past the edge and the
    /// frame cuts it off, so its outer side is smoothed once. [`Shape::Edge`] there is smoothed twice, by itself and by
    /// the frame, which leaves steps on the curves.
    Rim { width: f32, color: Color },
    /// The foot of a card that lies behind the one above it: only the lowest part of a rounded rectangle.
    Peek { radius: f32, color: Color },
}

// The text and the content of a box can be a pairing code or a password.
impl<A> std::fmt::Debug for Live<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live").field("turn", &self.turn).finish_non_exhaustive()
    }
}

impl<A> std::fmt::Debug for Kind<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Row(_) => "Row", Self::Col(_) => "Col", Self::Stack(_) => "Stack",
            Self::Text(..) => "Text", Self::Icon(..) => "Icon", Self::Pic(_) => "Pic",
            Self::Shape(_) => "Shape", Self::Input { .. } => "Input", Self::Window(_) => "Window",
            Self::Surface(_) => "Surface", Self::Space => "Space",
        })
    }
}

#[derive(Clone, PartialEq)]
pub enum Kind<A> {
    Row(Vec<Node<A>>),
    Col(Vec<Node<A>>),
    /// The children lie over each other, the later ones on top.
    Stack(Vec<Node<A>>),
    Text(String, TextStyle),
    Icon(Icon, f32),
    Pic(Pic),
    Shape(Shape),
    /// A text box with one line. `make` makes the action for Enter. `secret` is a box for a secret key: its text is
    /// shown as dots.
    Input { hint: String, style: TextStyle, make: fn(String) -> A, live: Option<Live<A>>, secret: bool },
    /// A live picture of a window that covers the node, with the rest cut off. Windows draws it over everything in the
    /// same window, so nothing can be put on top of this node. Its opacity comes from [`Node::opacity`] and its corners
    /// from [`Node::radius`].
    Window(WindowId),
    /// A `CompositionSurfaceBrush` surface from outside (for example an animated album cover), with round corners, GPU
    /// blur and fading.
    Surface(crate::surface::Surface),
    Space,
}

/// A text box that tells every change and takes its content from outside.
#[derive(Clone, PartialEq)]
pub struct Live<A> {
    /// The content that is known outside. The box takes it only when `turn` changes, and otherwise its text is what the
    /// user typed: typing is faster than the update loop, so it is normal that the two differ.
    pub value: String,
    pub turn: u32,
    pub typed: fn(String) -> A,
    /// Up and down arrows and Enter. The left and right arrows are sent only while the box is empty. With `None` the
    /// box handles the key itself as usual.
    pub nav: fn(Nav) -> Option<A>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wheel<A> {
    /// Dragged up and down line by line, leaving the wheel for turning pages.
    Pan(fn(i32) -> A),
    Plain(fn(i32) -> A),
    Named(String, fn(String, i32) -> A),
}

/// The clock and the character marks of a text layer. Changing them does not make the drawing surface dirty.
#[derive(Clone, Debug, PartialEq)]
pub struct Sweep {
    pub position: u64,
    pub playing: bool,
    pub marks: Vec<(u64, usize)>,
}

/// The foot of a frame hangs down around what grows out of it, as a drop does.
#[derive(Clone, Debug, PartialEq)]
pub struct Swell {
    /// It is the top that rises, as the frame stands at the bottom of the screen.
    pub up: bool,
    /// Where along the frame, from its start, and how far out there. Ordered by place.
    pub foot: Vec<(f32, f32)>,
}

/// A line of text wider than its place, which slides through it while it is sung. The ends fade and blur away.
/// Its clock does not dirty the surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glide {
    /// Milliseconds since the line began, and how long it lasts.
    pub position: u64,
    pub length: u64,
    pub playing: bool,
}

impl Sweep {
    /// Each letter on its line, to jump and light up by itself. The mark at the end of a sentence has no letters, so it
    /// makes no part.
    pub(crate) fn words(&self, s: &str, style: TextStyle, width: f32) -> Vec<SweepWord> {
        let Ok(layout) = crate::text::shape(s, style, width + 0.02) else { return Vec::new() };
        let height = style.line * style.size;
        let place = |index| {
            let (x, y) = crate::text::caret_xy(s, style, width + 0.02, index);
            (x, ((y / height).round() as u32).min(layout.lines.saturating_sub(1)))
        };
        let count = s.chars().count();
        // A sentence with too many marks is merged, so the number of layers does not follow data from the network.
        let step = self.marks.len().div_ceil(MAX_WORDS).max(1);
        let marks: Vec<_> = self.marks.iter().copied().step_by(step)
            .chain(self.marks.last().copied().filter(|_| step > 1)).collect();
        let mut out = Vec::with_capacity(marks.len());
        for (i, &(start, at)) in marks.iter().enumerate() {
            if at >= count {
                break;
            }
            let (x, row) = place(at);
            let next = marks.get(i + 1);
            // Some sources give only when the last word starts.
            let end = next.map_or(start + 400, |n| n.0).max(start + 1);
            let (to, last) = next.filter(|n| n.1 < count).map(|n| place(n.1))
                .unwrap_or((width, layout.lines.saturating_sub(1)));
            // A long word or a group of marks can cover several lines. The same singing time is shared among those
            // lines.
            let first = if i == 0 { 0 } else { row };
            let last = last.max(first);
            let pieces = u64::from(last - first) + u64::from(to > 0. || last == first);
            let time = |part: u64| start + (end - start) * part / pieces;
            for line in first..=last {
                let part = u64::from(line - first);
                if part == pieces { break; }
                let start = time(part);
                out.push(SweepWord {
                    x: if i != 0 && line == row { x } else { 0. },
                    to: if line == last { to } else { width },
                    top: line as f32 * height, height, start, end: time(part + 1).max(start + 1),
                });
            }
        }
        out
    }

    /// Turn character positions into coordinates on each line, with the same DirectWrite layout that is used for
    /// drawing.
    pub(crate) fn rows(&self, s: &str, style: TextStyle, width: f32) -> Vec<SweepRow> {
        let Ok(layout) = crate::text::shape(s, style, width + 0.02) else { return Vec::new() };
        let height = style.line * style.size;
        let mut rows: Vec<_> = (0..layout.lines).map(|i| SweepRow {
            top: i as f32 * height, height, points: Vec::new(), x: 0.,
        }).collect();
        for &(ms, index) in &self.marks {
            let (x, y) = crate::text::caret_xy(s, style, width + 0.02, index);
            // The first stroke of a letter can be a few pixels off from the top edge of its line.
            let at = ((y / height).round() as usize).min(rows.len().saturating_sub(1));
            for (i, row) in rows.iter_mut().enumerate() {
                let to = if at < i { 0. } else if at > i { width } else { x };
                row.points.push((ms, to));
            }
        }
        for row in &mut rows {
            let i = row.points.partition_point(|&(t, _)| t <= self.position);
            if i == row.points.len() && i > 0 {
                // Some sources give only when the last word starts. Then the whole word lights up, without guessing how
                // long it lasts.
                row.x = width;
            } else if i != 0 {
                let (t, x) = row.points[i-1];
                row.x = row.points.get(i).map_or(x, |&(end, to)| {
                    x + (to - x) * ((self.position - t) as f32 / (end - t) as f32)
                });
            }
        }
        rows
    }
}

const MAX_WORDS: usize = 32;

pub(crate) struct SweepWord {
    pub x: f32,
    pub to: f32,
    pub top: f32,
    pub height: f32,
    pub start: u64,
    pub end: u64,
}

pub(crate) struct SweepRow {
    pub top: f32,
    pub height: f32,
    pub x: f32,
    pub points: Vec<(u64, f32)>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node<A> {
    pub kind: Kind<A>,
    pub w: Len,
    pub h: Len,
    pub max_w: Option<f32>,
    pub max_h: Option<f32>,
    /// Left, top, right, bottom.
    pub pad: [f32; 4],
    pub gap: f32,
    pub justify: Align,
    pub align: Align,
    pub fill: Option<Fill>,
    /// The background under the pointer, laid over `fill`.
    pub hover: Option<Color>,
    /// Light of this colour that comes in from the edges while the pointer is over the button.
    pub glow: Option<Color>,
    pub hover_width: Option<f32>,
    /// Top and bottom hit slop to exclude from hover paint and tooltip anchors.
    pub feedback_inset: [f32; 2],
    pub radius: f32,
    /// The color of text and of icons in one color. A child without one takes that of its parent.
    pub color: Option<Color>,
    pub opacity: f32,
    pub outline: bool,
    pub key: Option<Key>,
    pub motion: Motion,
    /// Scrolls up and down when the content is taller than the frame. The node needs a `key` to remember how far it
    /// scrolled.
    pub scroll: bool,
    /// Animate wheel steps using the compositor scroll spring.
    pub spring_wheel: bool,
    /// Only for a `scroll` node: scroll to a child.
    pub reveal: Option<Reveal>,
    /// Only for a `scroll` node: the app decides where it stands.
    pub place: Option<Place<A>>,
    /// Shrinks to this scale while pressed.
    pub press: f32,
    /// For an icon with a layer of its own: it goes up by this while the pointer is on the button that holds it.
    pub rise: f32,
    /// Dragged sideways far enough, the node flies out and this happens. It needs a key.
    pub swipe: Option<A>,
    pub on: Vec<(Gesture, A)>,
    /// Held with the left button (or a touch) for long enough without being dragged too far.
    pub hold: Option<A>,
    /// Shakes a little around the center of the layer. The value is a seed, so they do not all move together.
    pub wiggle: Option<u64>,
    /// The wheel, with its number of steps.
    pub wheel: Option<Wheel<A>>,
    pub drag: Option<Drag<A>>,
    /// The node can be dragged elsewhere, and a node of the same group takes it where it is dropped: see [`Drop`].
    pub carry: Option<u64>,
    pub accept: Option<Drop<A>>,
    /// An item in a row that can be dragged to another place, see [`Sort`].
    pub sort: Option<Sort<A>>,
    /// A layer on top, like a menu: everything in it gets the mouse before what lies under it, even when that is deeper
    /// in the tree.
    pub over: bool,
    /// Drag this node out to drop files into another app (`DoDragDrop`, `CF_HDROP`).
    pub drag_file: Option<pilune_core::shelf::DragFiles>,
    /// Enlarge the whole layer of this node, like an icon on the Dock. It needs a key.
    pub zoom: Option<Zoom>,
    pub sweep: Option<Box<Sweep>>,
    pub glide: Option<Box<Glide>>,
    /// Set on the root node of a frame: tells where the pointer is along the width each time it moves over a button in
    /// the frame, and `None` once when it leaves.
    pub follow: Option<Follow<A>>,
    /// Pointer and entry progress bits that drove this layout. None lets it settle.
    pub pointer_x: Option<(i32, u32)>,
    /// On the root of a frame: how its foot bulges out, see [`Swell`].
    pub swell: Option<Box<Swell>>,
    /// Set on the root node of a frame without a text box: takes the arrow keys, Enter, `Shift+F10` and the Menu key.
    pub on_nav: Option<fn(TrayNav) -> Option<A>>,
    /// Set on the root node of a frame without a text box: takes more keys to move around (like Space, Ctrl+P and Del
    /// in a preview).
    pub on_keys: Option<fn(Nav) -> Option<A>>,
    /// The name for assistive tools. With `tip` on it is shown after the pointer rests for 0.4 seconds.
    pub label: Option<String>,
    pub control: Control,
    pub tip: bool,
    /// An instant tooltip takes only the area that is drawn, for small data cells close to each other.
    pub instant_tip: bool,
}

/// How a layer is nudged, see `Win::kick`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kick {
    /// Swells a little and goes back to its size, like an icon that just took in a minimized window.
    Swell,
    /// Jump up at once, stretched, and fall back: the app opens or comes to the front.
    Hop,
    /// Get pushed down, squashed, and come back up: the window goes away into the icon.
    Push,
}

/// The action for the place of the pointer, see [`Node::follow`].
pub type Follow<A> = fn(Option<f32>) -> A;

/// The layer grows `by` times around the middle of the line `y` of the node, while its place in the layout stays. With
/// this value the layer is drawn at the large size from the start, so changing `by` does not draw it again and it stays
/// sharp when enlarged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zoom {
    pub by: f32,
    pub y: f32,
}

/// Scroll to the child with the key `key` each time `turn` changes. While `turn` stays, the user can scroll anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reveal {
    pub follow_end: bool,
    pub key: Key,
    pub turn: u32,
    /// Bring the child up to the top edge. Otherwise it scrolls just enough to see the whole child, and stays still
    /// when it is already seen.
    pub top: bool,
}

/// What the user did to a scroll node whose place the app keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Scrolled {
    /// By so many pixels, with a glide or not. It cannot go further than `max`.
    By { px: f32, glide: bool, max: f32 },
    /// The thumb was dragged to this place.
    To(f32),
}

impl Scrolled {
    /// In the pixels of an app whose node was shrunk by `k`.
    pub(crate) fn unscaled(self, k: f32) -> Self {
        match self {
            Self::By { px, glide, max } => Self::By { px, glide, max: max / k },
            Self::To(px) => Self::To(px / k),
        }
    }
}

/// Where a scroll node stands, for a list of which only the rows in view are built.
#[derive(Clone, Debug, PartialEq)]
pub struct Place<A> {
    pub at: f32,
    /// How large a pixel of the app is, when the node was shrunk.
    pub scale: f32,
    /// Glide there from where it was.
    pub glide: bool,
    pub make: fn(Scrolled) -> A,
}

/// A horizontal drag in the node, or a click at a place in it.
#[derive(Clone, Debug, PartialEq)]
pub struct Drag<A> {
    /// Gets `slot` and the place from 0 to 1.
    pub make: fn(u64, f32) -> A,
    pub slot: u64,
    /// How far 0 and 1 are from the ends of the node, which is the radius of the knob.
    pub inset: f32,
    pub vertical: bool,
}

impl<A> Drag<A> {
    pub fn value(&self, x: f32, y: f32, w: f32, h: f32) -> A {
        if self.vertical { self.at(y, h) } else { self.at(x, w) }
    }

    /// The action when the pointer is at `x`, counted from the left edge of a node that is `w` wide.
    pub fn at(&self, x: f32, w: f32) -> A {
        (self.make)(self.slot, ((x - self.inset) / (w - 2.0 * self.inset).max(1.0)).clamp(0.0, 1.0))
    }
}

/// A node that takes what is being dragged. `make` gets the `carry` value of the dragged node.
#[derive(Clone, Debug, PartialEq)]
pub struct Drop<A> {
    pub make: fn(u64, u64) -> A,
    /// The second parameter of `make`, to know where it was dropped.
    pub slot: u64,
}

/// An item in a horizontal row that the user drags to another place. During the drag `make` is told each time it comes
/// near another item, so the row is arranged again at once from outside and the others move aside. For the root node of
/// a frame the whole frame follows the pointer, for other nodes it is their shadow.
#[derive(Clone, Debug, PartialEq)]
pub struct Sort<A> {
    pub id: u64,
    /// A dragged item only changes places with items of the same group (clusters and apps are apart).
    pub group: u64,
    /// `None` is an item that stays still and is only a mark for the others.
    pub make: Option<fn(u64, Sorted) -> A>,
    /// Dragged over the middle of another item, tell [`Sorted::Over`] instead of changing places at once.
    pub nest: bool,
    /// How far from the row [`Sorted::Away`] is told. `0` uses the default.
    pub away: f32,
    /// It can only be dragged away and is no mark for the others (like an item of the store that is dragged into the
    /// pill).
    pub source: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Plain,
    Toggle(bool),
    Slider { min: u8, max: u8, value: u8 },
    ListItem,
}

impl<A> Node<A> {
    pub fn new(kind: Kind<A>) -> Self {
        Self {
            kind,
            w: Len::Fit,
            h: Len::Fit,
            max_w: None,
            max_h: None,
            pad: [0.0; 4],
            gap: 0.0,
            justify: Align::Start,
            align: Align::Start,
            fill: None,
            hover: None,
            glow: None,
            hover_width: None,
            feedback_inset: [0.; 2],
            radius: 0.0,
            color: None,
            opacity: 1.0,
            outline: false,
            key: None,
            motion: Motion::Slide,
            scroll: false,
            spring_wheel: false,
            reveal: None,
            place: None,
            press: 1.0,
            rise: 0.0,
            swipe: None,
            on: vec![],
            hold: None,
            wiggle: None,
            wheel: None,
            drag: None,
            carry: None,
            accept: None,
            sort: None,
            over: false,
            drag_file: None,
            zoom: None,
            sweep: None,
            glide: None,
            follow: None,
            pointer_x: None,
            swell: None,
            on_nav: None,
            on_keys: None,
            label: None,
            control: Control::Plain,
            tip: false,
            instant_tip: false,
        }
    }
    pub fn size(self, w: f32, h: f32) -> Self {
        self.w(Len::Px(w)).h(Len::Px(h))
    }
    pub fn w(mut self, v: Len) -> Self {
        self.w = v;
        self
    }
    pub fn h(mut self, v: Len) -> Self {
        self.h = v;
        self
    }
    /// Takes all the width that is left.
    pub fn grow(self) -> Self {
        self.w(Len::Fill(1.0))
    }
    pub fn max_w(mut self, v: f32) -> Self {
        self.max_w = Some(v);
        self
    }
    pub fn max_h(mut self, v: f32) -> Self {
        self.max_h = Some(v);
        self
    }
    /// Left, top, right, bottom.
    pub fn pad(mut self, l: f32, t: f32, r: f32, b: f32) -> Self {
        self.pad = [l, t, r, b];
        self
    }
    pub fn gap(mut self, v: f32) -> Self {
        self.gap = v;
        self
    }
    pub fn justify(mut self, v: Align) -> Self {
        self.justify = v;
        self
    }
    pub fn align(mut self, v: Align) -> Self {
        self.align = v;
        self
    }
    /// Children are centered both ways.
    pub fn center(self) -> Self {
        self.justify(Align::Center).align(Align::Center)
    }
    pub fn fill(mut self, v: Fill) -> Self {
        self.fill = Some(v);
        self
    }
    pub fn bg(self, c: Color) -> Self {
        self.fill(Fill::Color(c))
    }
    pub fn hover(mut self, c: Color) -> Self {
        self.hover = Some(c);
        self
    }
    /// While the pointer is over it, the button is lit from its edges inwards in this colour and the ones next to it.
    /// The light flows to the side of the pointer, and the middle stays dark so that the content is easy to read.
    pub fn glow(mut self, c: Color) -> Self {
        self.glow = Some(c);
        self.hover.get_or_insert(c.alpha(0.0));
        self
    }
    pub fn radius(mut self, v: f32) -> Self {
        self.radius = v;
        self
    }
    pub fn color(mut self, c: Color) -> Self {
        self.color = Some(c);
        self
    }
    pub fn opacity(mut self, v: f32) -> Self {
        self.opacity = v;
        self
    }
    pub fn key(mut self, k: Key, m: Motion) -> Self {
        self.key = Some(k);
        self.motion = m;
        self
    }
    pub fn scroll(mut self) -> Self {
        self.scroll = true;
        self
    }
    pub fn control(mut self, control: Control) -> Self {
        self.control = control;
        self
    }

    /// A button: takes a left click, has a name, and sinks a little when pressed.
    pub fn button(mut self, label: impl Into<String>, a: A) -> Self {
        self.label = Some(label.into());
        self.press = 0.96;
        self.on(Gesture::Click, a)
    }
    pub fn on(mut self, g: Gesture, a: A) -> Self {
        self.on.push((g, a));
        self
    }
    /// Held for ~500 ms without being dragged too far. Letting go does not send a [`Gesture::Click`] too.
    pub fn on_hold(mut self, a: A) -> Self {
        self.hold = Some(a);
        self
    }
    pub fn swipe(mut self, a: A) -> Self {
        self.swipe = Some(a);
        self
    }
    pub fn wiggle(mut self, seed: u64) -> Self {
        self.wiggle = Some(seed);
        self
    }
    pub fn pan_lines(mut self, f: fn(i32) -> A) -> Self {
        self.wheel = Some(Wheel::Pan(f));
        self
    }
    pub fn wheel(mut self, f: fn(i32) -> A) -> Self {
        self.wheel = Some(Wheel::Plain(f));
        self
    }
    pub fn wheel_for(mut self, id: String, f: fn(String, i32) -> A) -> Self {
        self.wheel = Some(Wheel::Named(id, f));
        self
    }
    pub fn reveal(mut self, key: Key, turn: u32, top: bool) -> Self {
        self.reveal = Some(Reveal {
            key,
            turn,
            top,
            follow_end: false,
        });
        self
    }
    /// Scrolls, and the app keeps the place.
    pub fn scroll_at(mut self, at: f32, glide: bool, make: fn(Scrolled) -> A) -> Self {
        self.scroll = true;
        self.place = Some(Place { at, scale: 1.0, glide, make });
        self
    }
    pub fn drag_y(mut self, slot: u64, inset: f32, make: fn(u64, f32) -> A) -> Self {
        self.drag = Some(Drag { make, slot, inset, vertical: true });
        self
    }

    pub fn drag(mut self, slot: u64, inset: f32, make: fn(u64, f32) -> A) -> Self {
        self.drag = Some(Drag { make, slot, inset, vertical: false });
        self
    }
    pub fn over(mut self) -> Self {
        self.over = true;
        self
    }
    pub fn sort(self, id: u64, make: Option<fn(u64, Sorted) -> A>) -> Self {
        self.sort_in(0, id, make)
    }
    pub fn sort_in(mut self, group: u64, id: u64, make: Option<fn(u64, Sorted) -> A>) -> Self {
        self.sort = Some(Sort { id, group, make, nest: false, away: 0.0, source: false });
        self
    }
    pub fn sort_source(mut self) -> Self {
        if let Some(s) = &mut self.sort {
            s.source = true;
        }
        self
    }
    pub fn sort_nest(mut self) -> Self {
        if let Some(s) = &mut self.sort {
            s.nest = true;
        }
        self
    }
    pub fn sort_away(mut self, px: f32) -> Self {
        if let Some(s) = &mut self.sort {
            s.away = px;
        }
        self
    }
    pub fn carry(mut self, id: u64) -> Self {
        self.carry = Some(id);
        self
    }
    pub fn accept(mut self, slot: u64, make: fn(u64, u64) -> A) -> Self {
        self.accept = Some(Drop { make, slot });
        self
    }
    /// Drag this node out of the window to drop files into another app (`DoDragDrop`, `CF_HDROP`).
    pub fn drag_file(self, path: impl Into<String>) -> Self {
        self.drag_files(pilune_core::shelf::DragFiles { path: path.into(), group: None })
    }

    pub fn drag_files(mut self, paths: pilune_core::shelf::DragFiles) -> Self {
        self.drag_file = Some(paths);
        if self.carry.is_none() {
            self.carry = Some(u64::MAX);
        }
        self
    }
    pub fn zoom(mut self, by: f32, y: f32) -> Self {
        self.zoom = Some(Zoom { by, y });
        self
    }
    pub fn follow(mut self, f: Follow<A>) -> Self {
        self.follow = Some(f);
        self
    }
    pub fn on_nav(mut self, f: fn(TrayNav) -> Option<A>) -> Self {
        self.on_nav = Some(f);
        self
    }
    pub fn on_keys(mut self, f: fn(Nav) -> Option<A>) -> Self {
        self.on_keys = Some(f);
        self
    }
    pub fn instant_tip(mut self, label: impl Into<String>) -> Self {
        self.instant_tip = true;
        self.tip(label)
    }
    pub fn tip(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self.tip = true;
        self
    }

    /// Put every text back on the type scale after [`Self::shrink`], and never under 12.
    pub fn crisp_text(mut self) -> Self {
        fn visit<A>(n: &mut Node<A>) {
            match &mut n.kind {
                Kind::Text(_, style) | Kind::Input { style, .. } if style.size > 9.5 => {
                    style.size = if style.size < 24.0 { crisp(style.size.max(12.0)) } else { (style.size * 0.5).round() * 2.0 };
                }
                Kind::Row(kids) | Kind::Col(kids) | Kind::Stack(kids) => kids.iter_mut().for_each(visit),
                _ => {}
            }
        }
        visit(&mut self);
        self
    }

    /// Multiply every pixel measure of the whole tree by `k`, to make it evenly smaller or larger.
    pub fn shrink(self, k: f32) -> Self {
        let Self {
            kind,
            w,
            h,
            max_w,
            max_h,
            pad,
            gap,
            justify,
            align,
            fill,
            hover,
            glow,
            hover_width,
            feedback_inset,
            radius,
            color,
            opacity,
            outline,
            key,
            motion,
            scroll,
            spring_wheel,
            reveal,
            place,
            press,
            rise,
            swipe,
            on,
            hold,
            wiggle,
            wheel,
            drag,
            carry,
            accept,
            sort,
            over,
            drag_file,
            zoom,
            sweep,
            glide,
            follow,
            pointer_x,
            swell,
            on_nav,
            on_keys,
            label,
            control,
            tip,
            instant_tip,
        } = self;
        let kind = match kind {
            Kind::Row(kids) => Kind::Row(kids.into_iter().map(|c| c.shrink(k)).collect()),
            Kind::Col(kids) => Kind::Col(kids.into_iter().map(|c| c.shrink(k)).collect()),
            Kind::Stack(kids) => Kind::Stack(kids.into_iter().map(|c| c.shrink(k)).collect()),
            Kind::Text(s, style) => Kind::Text(s, scale_style(style, k)),
            Kind::Icon(ic, size) => Kind::Icon(ic, size * k),
            Kind::Pic(p) => Kind::Pic(p),
            Kind::Shape(sh) => Kind::Shape(scale_shape(sh, k)),
            Kind::Input { hint, style, make, live, secret } => {
                Kind::Input { hint, style: scale_style(style, k), make, live, secret }
            }
            Kind::Window(win) => Kind::Window(win),
            Kind::Surface(mut s) => {
                s.blur *= k;
                Kind::Surface(s)
            }
            Kind::Space => Kind::Space,
        };
        Self {
            kind,
            w: scale_len(w, k),
            h: scale_len(h, k),
            max_w: max_w.map(|v| v * k),
            max_h: max_h.map(|v| v * k),
            pad: pad.map(|v| v * k),
            gap: gap * k,
            justify,
            align,
            fill: fill.map(|f| scale_fill(f, k)),
            hover,
            glow,
            hover_width,
            feedback_inset: feedback_inset.map(|v| v * k),
            radius: radius * k,
            color,
            opacity,
            outline,
            key,
            motion,
            scroll,
            spring_wheel,
            reveal,
            place: place.map(|p| Place { scale: p.scale * k, ..p }),
            press,
            rise: rise * k,
            swipe,
            on,
            hold,
            wiggle,
            wheel,
            drag: drag.map(|Drag { make, slot, inset, vertical }| Drag { make, slot, inset: inset * k, vertical }),
            carry,
            accept,
            over,
            sort: sort.map(|Sort { id, group, make, nest, away, source }| {
                Sort { id, group, make, nest, away: away * k, source }
            }),
            drag_file,
            sweep,
            glide,
            zoom: zoom.map(|Zoom { by, y }| Zoom { by, y: y * k }),
            follow,
            pointer_x,
            swell,
            on_nav,
            on_keys,
            label,
            control,
            tip,
            instant_tip,
        }
    }

    /// Remove every gesture, drag, drop, scroll, key, label and hover background of the whole tree, and turn text boxes
    /// into dim placeholder text.
    pub fn inert(self) -> Self {
        let Self {
            kind,
            w,
            h,
            max_w,
            max_h,
            pad,
            gap,
            justify,
            align,
            fill,
            hover: _,
            glow: _,
            hover_width: _,
            feedback_inset: _,
            radius,
            color,
            opacity,
            outline,
            key: _,
            motion: _,
            scroll: _,
            spring_wheel: _,
            reveal: _,
            place: _,
            press: _,
            rise: _,
            swipe: _,
            on: _,
            hold: _,
            wiggle: _,
            wheel: _,
            drag: _,
            carry: _,
            accept: _,
            sort: _,
            over: _,
            drag_file: _,
            zoom: _,
            sweep: _,
            glide: _,
            follow: _,
            pointer_x: _,
            swell: _,
            on_nav: _,
            on_keys: _,
            label: _,
            control: _,
            tip: _,
            instant_tip: _,
        } = self;
        let (kind, color) = match kind {
            Kind::Row(kids) => (Kind::Row(kids.into_iter().map(Self::inert).collect()), color),
            Kind::Col(kids) => (Kind::Col(kids.into_iter().map(Self::inert).collect()), color),
            Kind::Stack(kids) => (Kind::Stack(kids.into_iter().map(Self::inert).collect()), color),
            Kind::Input { hint, style, make: _, live: _, secret: _ } => (Kind::Text(hint, style), Some(MUTED)),
            Kind::Text(s, style) => (Kind::Text(s, style), color),
            Kind::Icon(ic, size) => (Kind::Icon(ic, size), color),
            Kind::Pic(p) => (Kind::Pic(p), color),
            Kind::Shape(sh) => (Kind::Shape(sh), color),
            Kind::Window(win) => (Kind::Window(win), color),
            Kind::Surface(s) => (Kind::Surface(s), color),
            Kind::Space => (Kind::Space, color),
        };
        Self {
            kind,
            w,
            h,
            max_w,
            max_h,
            pad,
            gap,
            justify,
            align,
            fill,
            hover: None,
            glow: None,
            hover_width: None,
            feedback_inset: [0.; 2],
            radius,
            color,
            opacity,
            outline,
            key: None,
            motion: Motion::Slide,
            scroll: false,
            spring_wheel: false,
            reveal: None,
            place: None,
            press: 1.0,
            rise: 0.0,
            swipe: None,
            on: vec![],
            hold: None,
            wiggle: None,
            wheel: None,
            drag: None,
            carry: None,
            accept: None,
            sort: None,
            over: false,
            drag_file: None,
            zoom: None,
            sweep: None,
            glide: None,
            follow: None,
            pointer_x: None,
            swell: None,
            on_nav: None,
            on_keys: None,
            label: None,
            control: Control::Plain,
            tip: false,
            instant_tip: false,
        }
    }
}

fn scale_len(len: Len, k: f32) -> Len {
    match len {
        Len::Fit => Len::Fit,
        Len::Px(v) => Len::Px(v * k),
        Len::Fill(v) => Len::Fill(v),
    }
}

fn scale_style(style: TextStyle, k: f32) -> TextStyle {
    TextStyle { size: style.size * k, spacing: style.spacing * k, ..style }
}

fn scale_fill(fill: Fill, k: f32) -> Fill {
    match fill {
        Fill::Color(c) => Fill::Color(c),
        Fill::Down(stops) => Fill::Down(stops.into_iter().map(|(y, c)| (y * k, c)).collect()),
        Fill::Fade(stops) => Fill::Fade(stops),
        Fill::Across(stops) => Fill::Across(stops),
        Fill::Pic(p) => Fill::Pic(p),
        Fill::Mica(p, bounds) => Fill::Mica(p, bounds.map(|v| v * k)),
        Fill::Glass(inner) => Fill::Glass(Box::new(scale_fill(*inner, k))),
    }
}

fn scale_shape(shape: Shape, k: f32) -> Shape {
    match shape {
        Shape::Terminal(row) => Shape::Terminal(row),
        Shape::Ring { radius, width, value, color, track } => {
            Shape::Ring { radius: radius * k, width: width * k, value, color, track }
        }
        Shape::Bar { value, color, track } => Shape::Bar { value, color, track },
        Shape::Peek { radius, color } => Shape::Peek { radius: radius * k, color },
        Shape::Line { points, width, color, area } => Shape::Line { points, width: width * k, color, area },
        Shape::Edge { width, value, color } => Shape::Edge { width: width * k, value, color },
        Shape::Rim { width, color } => Shape::Rim { width: width * k, color },
    }
}

pub fn row<A>(c: impl Into<Vec<Node<A>>>) -> Node<A> {
    Node::new(Kind::Row(c.into())).align(Align::Center)
}
pub fn col<A>(c: impl Into<Vec<Node<A>>>) -> Node<A> {
    Node::new(Kind::Col(c.into())).align(Align::Stretch)
}
pub fn stack<A>(c: impl Into<Vec<Node<A>>>) -> Node<A> {
    Node::new(Kind::Stack(c.into()))
}
pub fn text<A>(s: impl Into<String>, size: f32, weight: u32) -> Node<A> {
    Node::new(Kind::Text(s.into(), TextStyle::new(size, weight)))
}
/// `size` is the side of the box that holds the icon.
pub fn icon<A>(name: &'static str, size: f32) -> Node<A> {
    Node::new(Kind::Icon(Icon(name), size)).size(size, size)
}
pub fn pic<A>(p: &Pic, w: f32, h: f32) -> Node<A> {
    Node::new(Kind::Pic(p.clone())).size(w, h)
}
pub fn surface<A>(s: crate::surface::Surface, w: f32, h: f32) -> Node<A> {
    Node::new(Kind::Surface(s)).size(w, h)
}
pub fn shape<A>(s: Shape, w: Len, h: Len) -> Node<A> {
    Node::new(Kind::Shape(s)).w(w).h(h)
}
pub fn space<A>() -> Node<A> {
    Node::new(Kind::Space).grow()
}

/// The default text color, when no node sets one.
pub const INK: Color = WHITE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn karaoke_keeps_all_wrapped_rows() {
        let _ink = crate::Ink::new().unwrap();
        let s = "Chở mùa qua ô cửa";
        let style = TextStyle { lines: 12, line: 1.26, ..TextStyle::new(24., 700) };
        let sweep = Sweep { position: 100, playing: false, marks: vec![(0, 0), (900, s.chars().count())] };
        let rows = sweep.rows(s, style, 110.);
        assert!(rows.len() > 1);
        let words = sweep.words(s, style, 110.);
        assert!(rows.iter().all(|row| words.iter().any(|w| w.top == row.top)));
    }

    #[test]
    fn karaoke_uses_real_text_positions() {
        let _ink = crate::Ink::new().unwrap();
        let s = "Chở mùa qua ô cửa";
        let style = TextStyle { lines: 12, line: 1.26, ..TextStyle::new(24., 700) };
        let sweep = Sweep { position: 11500, playing: false, marks: vec![(9000,0),(11000,8),(12000,12),(14000,17)] };
        let rows = sweep.rows(s, style, 386.);
        assert_eq!(rows.len(), 1);
        assert!((80.0..180.0).contains(&rows[0].x), "{:?}", rows[0].points);
        let last = Sweep { position: 12000, playing: false, marks: vec![(9000, 0), (12000, 12)] };
        assert_eq!(last.rows(s, style, 386.)[0].x, 386.);
        let wrapped = sweep.rows(s, style, 110.);
        assert!(wrapped.len() > 1 && wrapped[0].x > 80.);
    }

    #[test]
    fn keys_are_stable_and_distinct() {
        assert_eq!(Key::of("pill"), Key::of("pill"));
        assert_ne!(Key::at("tray", 1), Key::at("tray", 2));
    }

    #[test]
    fn shrink_scales_every_measurement_in_the_tree() {
        let style = TextStyle { font: Font::Code, spacing: -1.0, lines: 2, ..TextStyle::new(20.0, 700) };
        let tree: Node<()> = col([
            row([
                Node::new(Kind::Text("14:05".into(), style)).max_w(100.0).max_h(40.0),
                icon("f-play", 24.0),
                shape(
                    Shape::Ring { radius: 10.0, width: 3.0, value: 0.7, color: WHITE, track: MUTED },
                    Len::Px(24.0),
                    Len::Fill(1.0),
                ),
                shape(Shape::Line { points: vec![0.2, 0.8], width: 2.0, color: WHITE, area: None }, Len::Px(40.0), Len::Px(16.0)),
                shape(Shape::Edge { width: 2.0, value: 1.0, color: WHITE }, Len::Fill(1.0), Len::Fill(1.0)),
                Node::new(Kind::Input { hint: "Gõ".into(), style, make: |_| (), live: None, secret: false }),
            ])
            .gap(10.0)
            .pad(12.0, 8.0, 14.0, 6.0)
            .radius(18.0)
            .drag(1, 6.0, |_, _| ())
            .zoom(1.5, 20.0)
            .sort_in(2, 9, None)
            .sort_away(30.0)
            .sort_source(),
        ])
        .size(200.0, 100.0)
        .fill(Fill::Glass(Box::new(Fill::Down(vec![(0.0, WHITE), (200.0, MUTED)]))));

        let s = tree.shrink(0.5);
        assert_eq!((s.w, s.h), (Len::Px(100.0), Len::Px(50.0)));
        assert_eq!(
            s.fill,
            Some(Fill::Glass(Box::new(Fill::Down(vec![(0.0, WHITE), (100.0, MUTED)]))))
        );
        let Kind::Col(cols) = &s.kind else { panic!() };
        let r = &cols[0];
        assert_eq!((r.gap, r.pad, r.radius), (5.0, [6.0, 4.0, 7.0, 3.0], 9.0));
        assert_eq!(r.drag.as_ref().unwrap().inset, 3.0);
        assert_eq!(r.zoom, Some(Zoom { by: 1.5, y: 10.0 }));
        assert_eq!(r.sort.as_ref().map(|x| (x.away, x.source)), Some((15.0, true)));

        let Kind::Row(kids) = &r.kind else { panic!() };
        assert_eq!((kids[0].max_w, kids[0].max_h), (Some(50.0), Some(20.0)));
        assert_eq!(
            kids[0].kind,
            Kind::Text("14:05".into(), TextStyle { font: Font::Code, spacing: -0.5, lines: 2, ..TextStyle::new(10.0, 700) })
        );
        assert_eq!(kids[1].kind, Kind::Icon(Icon("f-play"), 12.0));
        assert_eq!((kids[1].w, kids[1].h), (Len::Px(12.0), Len::Px(12.0)));
        assert_eq!((kids[2].w, kids[2].h), (Len::Px(12.0), Len::Fill(1.0)));
        assert_eq!(
            kids[2].kind,
            Kind::Shape(Shape::Ring { radius: 5.0, width: 1.5, value: 0.7, color: WHITE, track: MUTED })
        );
        assert_eq!(
            kids[3].kind,
            Kind::Shape(Shape::Line { points: vec![0.2, 0.8], width: 1.0, color: WHITE, area: None })
        );
        assert_eq!(
            kids[4].kind,
            Kind::Shape(Shape::Edge { width: 1.0, value: 1.0, color: WHITE })
        );
        match &kids[5].kind {
            Kind::Input { style: st, .. } => assert_eq!((st.size, st.spacing, st.line), (10.0, -0.5, 1.25)),
            other => panic!("không phải Input: {other:?}"),
        }
    }

    #[test]
    fn inert_strips_all_interactions_keys_scroll_and_turns_input_into_muted_text() {
        let input = Node::new(Kind::Input {
            hint: "Thêm việc".into(),
            style: TextStyle::new(14.0, 500),
            make: |_| (),
            live: Some(Live { value: "abc".into(), turn: 2, typed: |_| (), nav: |_| None }),
            secret: true,
        })
        .color(WHITE)
        .key(Key::of("inp"), Motion::Slide);
        let child = row([input])
            .hover(WHITE.alpha(0.1))
            .button("Nút con", ())
            .tip("Gợi ý")
            .wheel(|_| ())
            .drag(1, 4.0, |_, _| ())
            .carry(5)
            .accept(6, |_, _| ())
            .sort_in(2, 7, Some(|_, _| ()))
            .drag_file("a.txt")
            .zoom(1.3, 10.0)
            .key(Key::of("child"), Motion::Roll);
        let root = col([child])
            .scroll()
            .reveal(Key::of("child"), 1, false)
            .follow(|_| ())
            .on_nav(|_| None)
            .on_keys(|_| None)
            .key(Key::of("root"), Motion::PageForward)
            .inert();

        assert!(root.key.is_none() && !root.scroll && root.reveal.is_none());
        assert!(root.follow.is_none() && root.on_nav.is_none() && root.on_keys.is_none());
        let Kind::Col(cols) = &root.kind else { panic!() };
        let c = &cols[0];
        assert!(c.on.is_empty() && c.hover.is_none() && c.label.is_none() && !c.tip);
        assert!(c.wheel.is_none() && c.drag.is_none() && c.carry.is_none() && c.accept.is_none());
        assert!(c.sort.is_none() && c.drag_file.is_none() && c.zoom.is_none() && c.key.is_none());
        assert_eq!(c.press, 1.0);
        let Kind::Row(kids) = &c.kind else { panic!() };
        assert_eq!(kids[0].kind, Kind::Text("Thêm việc".into(), TextStyle::new(14.0, 500)));
        assert_eq!(kids[0].color, Some(MUTED));
        assert!(kids[0].key.is_none());
    }
}

#[test]
fn vertical_drag_uses_height_and_scroll_grip_tracks_content() {
    let node = row([]).drag_y(0, 5., |_, v| v);
    let drag = node.drag.unwrap();
    assert_eq!(drag.value(0., 50., 10., 100.), 0.5);
    assert_eq!(drag.value(10., -20., 10., 100.), 0.);
    assert_eq!(drag.value(10., 120., 10., 100.), 1.);
    assert_eq!(crate::hit::grip_height(100., 100.), 50.);
    assert_eq!(crate::hit::grip_height(100., 900.), 22.);
}
