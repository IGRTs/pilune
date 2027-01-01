//! The widgets that can be put on the bar, built in or from a plugin.
//!
//! Every widget makes a [`Face`]: the small part on the bar and the blocks of the card. The interface only knows how to
//! draw a [`Bit`] and
//! a [`Block`], so a new widget needs no new drawing code. Built-in widgets work out their face from [`App`] at drawing
//! time,
//! plugins send theirs through [`crate::msg::Event::Plugins`].

// If two functions compare as different, the only cost is one extra rebuild, never a wrong picture.
#![allow(unpredictable_function_pointer_comparisons)]

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::app::App;
use crate::color::Color;
use crate::data::{Ms, Pic, TimerKind, Unix};
use crate::fmt;
use crate::msg::{Action, Card, Effect, Page, Place};
use crate::settings::Part;

pub mod battery_hub;
pub mod chat;
pub mod billing;
pub mod services;
pub mod days;
pub mod downloads;
pub mod era;
pub mod hijri;
pub mod ics;
pub mod jalali;
pub mod lunar;
pub mod machine;
pub mod mail;
pub mod online;
pub mod quote;
pub mod time;
pub mod tools;
pub use time::zones;

// ---- The face of a widget ----

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Face {
    /// On the bar, from left to right. When empty the cluster only has the icon of the widget.
    pub chip: Vec<Bit>,
    /// In the card, from top to bottom. The name of the widget at the top is added by the interface.
    pub card: Vec<Block>,
}

/// A small picture. The icon name must be in the icon set of `pilune-ui`.
#[derive(Clone, Debug, PartialEq)]
pub enum Glyph {
    Icon(&'static str),
    Pic(Pic),
    /// A round swatch.
    Swatch(Color),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Plain,
    Muted,
    Accent,
    Good,
    Warn,
    Bad,
}

/// One piece on the bar. All ratios go from 0 to 1.
#[derive(Clone, Debug, PartialEq)]
pub enum Bit {
    Glyph(Glyph),
    /// An icon with the number of new things on it, as on a phone.
    New(Glyph, usize),
    Text(String, Tone),
    /// A number that changes often: only the digits that change slide.
    Number(String),
    Meter(f32),
    Ring(f32),
    Line(Vec<f32>, Tone),
    Bars(Vec<f32>),
    Dots(Vec<Tone>),
    /// A ring with an icon in the middle, like the battery of a device. `dim` is for a value that is old or unknown.
    Gauge { id: String, icon: &'static str, value: f32, tone: Tone, dim: bool, tip: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Hero(Hero),
    /// Two to four small tiles in a row. More than that wrap, three tiles per row.
    Tiles(Vec<Tile>),
    /// The title of the part right below.
    Section(String),
    Lines(Vec<Line>),
    Chart(Chart),
    /// Lighter and darker squares by day, oldest first, one column per week. The last number is today.
    Heat(Vec<u32>),
    /// A row of small columns: hours and weather, the seven days of the week, seven nights of the moon.
    Strip(Vec<Cell>),
    Month(Month),
    /// An analogue clock face: hours, minutes.
    Clock(u8, u8),
    Picture(Pic),
    Note(String),
    Buttons(Vec<Button>),
    /// Pick one of several.
    Choices(Vec<Choice>),
    /// An input box, sent with Enter.
    Field(Field),
}

/// The largest part, at the top of the card.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Hero {
    pub mark: Mark,
    /// A large number or text, with its small unit right after.
    pub value: String,
    pub unit: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Mark {
    #[default]
    None,
    Glyph(Glyph),
    /// A gauge ring with text in the middle.
    Ring(f32, String),
    /// Four bars like the signal of a phone, and how many are lit.
    Bars(u8),
    /// A half circle with a dot at the current position, for example the sun during the day.
    Arc(f32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tile {
    pub value: String,
    pub label: String,
    /// The third line, fainter. Empty means there is none.
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub mark: Option<Glyph>,
    pub title: String,
    /// The small line under `title`.
    pub sub: String,
    pub value: String,
    pub tone: Tone,
    /// The small line chart before `value`.
    pub spark: Vec<f32>,
    /// The small mark right before `value`, like the bolt while charging.
    pub badge: Option<Glyph>,
    pub track: Track,
    pub end: End,
    pub action: Option<Action>,
    /// Fades the whole row, like a task that is done.
    pub dim: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Track {
    #[default]
    None,
    /// The long bar under the text.
    Under(f32),
    /// The short bar at the end of the row.
    Side(f32),
    /// The range from low to high on a shared scale, like the temperature of one day in the week.
    Span(f32, f32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum End {
    Button(&'static str, Action),
    #[default]
    None,
    Switch(bool, Action),
    Remove(Action),
    /// The round check mark at the start of the row.
    Check(bool, Action),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Chart {
    pub points: Vec<f32>,
    pub bars: bool,
    /// The text under the chart: one per column, or a few spread from edge to edge. May be empty.
    pub labels: Vec<String>,
    /// The index of the selected column, painted in the accent colour.
    pub picked: Option<usize>,
    /// The action for pointing at or clicking each column (in the order of `points`).
    pub actions: Option<Vec<Action>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub top: String,
    pub mark: Option<Glyph>,
    pub bottom: String,
    pub on: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Month {
    /// For example "Tháng 12, 2026".
    pub title: String,
    /// Six rows of seven days each, starting on Monday.
    pub days: Vec<Day>,
    pub back: Action,
    pub next: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Day {
    pub day: u8,
    /// The small line under the day number, for example the lunar day.
    pub sub: String,
    /// Belongs to another month.
    pub dim: bool,
    pub today: bool,
    pub picked: bool,
    /// Has events.
    pub dot: bool,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub action: Action,
    /// Each card has at most one button in the accent colour.
    pub main: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub label: String,
    pub on: bool,
    pub action: Action,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub hint: String,
    pub make: fn(String) -> Action,
}

impl Hero {
    pub fn new(value: impl Into<String>, note: impl Into<String>) -> Self {
        Self { value: value.into(), note: note.into(), ..Self::default() }
    }
    pub fn unit(mut self, unit: impl Into<String>) -> Self {
        self.unit = unit.into();
        self
    }
    pub fn mark(mut self, mark: Mark) -> Self {
        self.mark = mark;
        self
    }
}

impl Tile {
    pub fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self { value: value.into(), label: label.into(), note: String::new() }
    }
    pub fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }
}

impl Line {
    pub fn new(title: impl Into<String>, value: impl Into<String>) -> Self {
        Self { title: title.into(), value: value.into(), ..Self::default() }
    }
    pub fn under(mut self, sub: impl Into<String>) -> Self {
        self.sub = sub.into();
        self
    }
    pub fn mark(mut self, mark: Glyph) -> Self {
        self.mark = Some(mark);
        self
    }
    pub fn badge(mut self, badge: Option<Glyph>) -> Self {
        self.badge = badge;
        self
    }
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
    pub fn track(mut self, track: Track) -> Self {
        self.track = track;
        self
    }
    pub fn end(mut self, end: End) -> Self {
        self.end = end;
        self
    }
    pub fn action(mut self, action: Action) -> Self {
        self.action = Some(action);
        self
    }
}

impl Button {
    pub fn new(label: impl Into<String>, action: Action) -> Self {
        Self { label: label.into(), action, main: false }
    }
    pub fn main(mut self) -> Self {
        self.main = true;
        self
    }
}

// ---- The catalogue ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Code,
    Machine,
    Time,
    Weather,
    Work,
    Online,
}

impl Group {
    pub const ALL: [Group; 6] =
        [Group::Code, Group::Machine, Group::Time, Group::Weather, Group::Work, Group::Online];

    pub fn name(self) -> &'static str {
        self.with_label(crate::lang::label)
    }

    pub fn localized(self, english: bool) -> &'static str {
        self.with_label(|vi, en| if english { en } else { vi })
    }

    fn with_label(self, label: impl FnOnce(&'static str, &'static str) -> &'static str) -> &'static str {
        match self {
            Group::Code => label("Viết code", "Code"),
            Group::Machine => label("Máy tính", "PC"),
            Group::Time => label("Ngày giờ", "Date and time"),
            Group::Weather => label("Thời tiết", "Weather"),
            Group::Work => label("Công việc", "Work"),
            Group::Online => label("Trên mạng", "Online"),
        }
    }
}

/// The name of a cluster on the bar: [`Info::id`] or the name of the plugin folder, see [`intern`].
pub type WidgetId = &'static str;

pub struct Info {
    pub id: WidgetId,
    pub name: &'static str,
    pub group: Group,
    pub icon: &'static str,
    pub about: &'static str,
    /// Where it sends network requests. Empty means it does not use the network.
    pub net: &'static str,
    /// A click opens this page of the main panel instead of a card of its own.
    pub page: Option<Page>,
}

const fn info(id: WidgetId, name: &'static str, group: Group, icon: &'static str, about: &'static str) -> Info {
    Info { id, name, group, icon, about, net: "", page: None }
}

impl Info {
    const fn net(self, net: &'static str) -> Self {
        Self { net, ..self }
    }
    const fn page(self, page: Page) -> Self {
        Self { page: Some(page), ..self }
    }
}

/// The first seven clusters have their own drawing code, the rest are drawn with [`Face`].
pub static ALL: crate::lang::Table<Info> = crate::lang::table!(label, [
    info("wallpaper", label("Hình nền", "Wallpaper"), Group::Work, "k-image", label("Đổi hình nền từng màn hình", "Change wallpaper on each display")).net(label("openaccess-api.clevelandart.org, wallhaven.cc và máy chủ ảnh của hai trang này", "openaccess-api.clevelandart.org, wallhaven.cc and their image servers")),
    info("project", label("Dự án", "Projects"), Group::Code, "k-branch", label("Nhánh và file chưa commit của repo đang làm", "Current branch and uncommitted files")),
    info("machine", label("Máy tính", "PC"), Group::Machine, "k-cpu", label("CPU, GPU, RAM đang chạy thế nào và nút dọn RAM", "CPU, GPU and RAM usage. Free up RAM")),
    info("quota", label("Hạn mức AI", "AI usage"), Group::Code, "k-bot-sparkle", label("Claude, Codex và Antigravity còn bao nhiêu", "Remaining Claude, Codex and Antigravity usage")),
    info("apps", label("Ứng dụng", "Apps"), Group::Work, "k-apps", label("App ghim và app đang mở", "Pinned and open apps")),
    info("github", "GitHub", Group::Code, "m-github", label("PR, review và CI của bạn", "Your PRs, reviews and CI")).net(label("api.github.com, qua lệnh gh", "api.github.com via gh")),
    info("workspaces", label("Không gian làm việc", "Workspaces"), Group::Work, "f-window-multiple", label("Danh sách chỉ đọc từ GlazeWM trên máy này", "Read-only list from GlazeWM on this PC")),
    info("dev_ports", label("Cổng dev", "Dev ports"), Group::Code, "f-plug-connected", label("Server đang chạy trên máy và container", "Local servers and containers")).page(Page::Ports),
    info("server", label("Server", "Servers"), Group::Code, "f-server", label("Các địa chỉ đang theo dõi còn sống không", "Check if your sites are up"))
        .page(Page::Sites)
        .net(label("các địa chỉ bạn thêm", "sites you add")),
    info("coding_time", label("Thời gian code", "Coding time"), Group::Code, "f-code", label("Hôm nay viết code bao lâu", "Time spent coding today")).page(Page::Code),
    info("dev_tools", label("Đồ nghề", "Tools"), Group::Code, "k-wrench-screwdriver", label("JSON, Base64, URL, băm, UUID, giờ Unix, hệ cơ số", "JSON, Base64, URL, hashes, UUID, Unix time and bases")),
    info("color_picker", label("Lấy màu", "Color picker"), Group::Code, "k-paint-brush", label("Lấy màu ở bất kỳ đâu trên màn hình rồi chép mã", "Pick a screen color and copy its code")),
    info("network", label("Mạng", "Network"), Group::Machine, "k-data-trending", label("Tốc độ tải và địa chỉ IP", "Transfer speed and IP address")).net(label("ipwho.is, khi bấm xem địa chỉ ngoài", "ipwho.is when you check your public IP")),
    info("ping", label("Độ trễ", "Latency"), Group::Machine, "k-heart", label("Mạng phản hồi nhanh hay chậm", "Network response time")).net("1.1.1.1"),
    info("cleanup", label("Dọn máy", "Clean up PC"), Group::Machine, "f-broom", label("Quét file rác trên ổ đĩa", "Scan for junk files")).page(Page::Sweep),
    info("disks", label("Ổ đĩa", "Drives"), Group::Machine, "f-hard-drive", label("Còn trống bao nhiêu, đang đọc ghi thế nào", "Free space and read/write speeds")),
    info("recycle_bin", label("Thùng rác", "Recycle bin"), Group::Machine, "f-delete", label("Mở và dọn thùng rác", "Open or empty the recycle bin")),
    info("battery", label("Pin", "Battery"), Group::Machine, "f-battery-8", label("Chỉ dùng cho máy có pin", "Requires a system battery")),
    info("device_batteries", label("Pin thiết bị", "Device batteries"), Group::Machine, "k-headphones", label("Tai nghe, chuột và bàn phím không dây", "Wireless headphones, mice and keyboards")),
    info("battery_hub", "BatteryHub", Group::Machine, "f-mouse", label("Pin chuột, tai nghe và bàn phím từ app BatteryHub", "Mouse, headset and keyboard batteries from the BatteryHub app")),
    info("uptime", label("Máy chạy được", "Uptime"), Group::Machine, "k-history", label("Từ lúc bật máy tới giờ", "Time since startup")),
    info("screen_time", label("Thời gian dùng máy", "Screen time"), Group::Machine, "k-data-line", label("Hôm nay dùng app nào bao lâu", "Time spent in each app today")),
    info("quick_commands", label("Nút nhanh", "Shortcuts"), Group::Machine, "k-lightbulb", label("Chụp màn hình, hiện desktop, bàn phím ảo và các việc hay làm", "Screenshots, desktop, on-screen keyboard and more")),
    info("subscriptions", label("Gói đăng ký", "Subscriptions"), Group::Time, "k-calendar-clock", label("Kỳ thanh toán và tổng chi tháng này", "Renewals and spending this month")),
    info("calendar", label("Lịch", "Calendar"), Group::Time, "k-calendar", label("Lịch tháng có âm lịch, sự kiện từ Google hoặc Outlook", "Lunar dates and events from Google or Outlook")).net(label("địa chỉ lịch bạn thêm", "calendar URLs you add")),
    info("world_clock", label("Giờ thế giới", "World clock"), Group::Time, "k-globe", label("Giờ ở các thành phố khác", "Time in other cities")),
    info("timer", label("Hẹn giờ", "Timer"), Group::Time, "k-clock", label("Đếm lùi rồi kêu", "Count down and ring")).page(Page::Timer),
    info("focus", label("Tập trung", "Focus timer"), Group::Time, "f-beaker", label("25 phút làm việc không bị báo tin", "Mute notifications for 25 minutes")).page(Page::Focus),
    info("stopwatch", label("Bấm giờ", "Stopwatch"), Group::Time, "k-clock-alarm", label("Đo thời gian và ghi từng vòng", "Track time and laps")),
    info("countdown", label("Đếm ngược", "Countdown"), Group::Time, "k-calendar-clock", label("Còn bao nhiêu ngày tới một ngày", "Days until a date")),
    info("breaks", label("Nghỉ mắt", "Eye breaks"), Group::Time, "f-drink-coffee", label("Nhắc đứng dậy sau một lúc ngồi máy", "Reminders to stand up and move")),
    info("progress", label("Ngày, tháng, năm", "Time progress"), Group::Time, "k-data-pie", label("Hôm nay, tháng này và năm nay đã qua bao nhiêu", "How much of the day, month and year has passed")),
    info("weather", label("Thời tiết", "Weather"), Group::Weather, "k-w-partly-cloudy-day", label("Bây giờ, từng giờ và bảy ngày tới", "Now, hourly and the next seven days"))
        .net(label("api.open-meteo.com, geocoding-api.open-meteo.com khi tìm nơi", "api.open-meteo.com, geocoding-api.open-meteo.com for location search")),
    info("air_quality", label("Không khí", "Air quality"), Group::Weather, "k-w-wind", label("Chỉ số AQI và từng chất", "AQI and pollutants")).net("air-quality-api.open-meteo.com"),
    info("sun", label("Mặt trời", "Sun"), Group::Weather, "k-w-sunrise", label("Giờ mọc, giờ lặn và tia UV", "Sunrise, sunset and UV")).net("api.open-meteo.com"),
    info("moon", label("Mặt trăng", "Moon"), Group::Weather, "k-w-moon-waxing-crescent", label("Trăng đêm nay và rằm sắp tới", "Tonight’s moon and the next full moon")),
    info("todos", label("Việc cần làm", "To-do"), Group::Work, "f-task-list-square-ltr", label("Việc chưa xong", "Open tasks")).page(Page::Todos),
    info("teleprompter", label("Nhắc lời", "Teleprompter"), Group::Work, "k-document-text", label("Cuộn kịch bản dưới webcam", "Scroll a script below the camera")),
    info("notes", label("Ghi chú", "Notes"), Group::Work, "k-document-text", label("Vài dòng để đó, bấm vào là chép", "Click a note to copy it")),
    info("clipboard", label("Kho tạm", "Clipboard"), Group::Work, "k-clipboard", label("30 thứ vừa chép", "Last 30 items")).page(Page::Clips),
    info("shelf", label("Kệ file", "Stash"), Group::Work, "f-folder", label("File thả vào pill, để đó dùng sau", "Drop files on the pill for later")).page(Page::Shelf),
    info("file_sort", label("Sắp xếp file", "Sort files"), Group::Work, "f-layer", label("Sắp xếp file vào thư mục theo luật", "Move files into folders by rule")).page(Page::Sort),
    info("screenshot", label("Ảnh chụp", "Screenshots"), Group::Work, "f-screenshot", label("Chụp màn hình, vẽ, lấy chữ và 20 ảnh gần nhất", "Capture, draw, extract text and see recent shots")),
    info("downloads", label("Tải xuống", "Downloads"), Group::Work, "f-arrow-download", label("Tải nhiều kết nối, tạm dừng và nối tiếp, dùng chung với hyperdownload", "Parallel downloads, pause and resume with hyperdownload"))
        .net(label("các địa chỉ bạn tải", "download URLs")),
    info("unit_converter", label("Đổi đơn vị", "Unit converter"), Group::Work, "f-scales", label("Dài, nặng, dung lượng, nhiệt độ và hơn thế", "Length, weight, storage, temperature and more")),
    info("quote", label("Mỗi ngày một câu", "Daily quote"), Group::Work, "f-sparkle", label("Ca dao, tục ngữ và danh ngôn mỗi ngày", "A proverb or quote each day")),
    info("currency", label("Tỷ giá", "Exchange rates"), Group::Online, "k-coin-multiple", label("Đổi tiền, có đồng Việt Nam", "Convert currencies including VND")).net("cdn.jsdelivr.net"),
    info("news", label("Tin tức", "News"), Group::Online, "k-news", label("Tin mới từ các trang RSS bạn chọn", "Latest stories from your RSS feeds")).net(label("các trang bạn chọn", "feeds you choose")),
    info("mail", label("Thư", "Mail"), Group::Online, "k-mail", label("Số thư chưa đọc và thư mới nhất", "Unread count and latest mail"))
        .net(label("dịch vụ thư đã thêm", "Mail services for your accounts")),
    info("messages", label("Tin nhắn", "Messages"), Group::Online, "f-chat", label("Tin mới từ Zalo, Messenger, WhatsApp, Telegram và các app chat", "New messages from Zalo, Messenger, WhatsApp, Telegram and more")),
    info("discord", label("Discord", "Discord"), Group::Online, "m-sub-discord", label("Avatar mọi người trong phòng thoại", "Avatars of people in the voice channel"))
        .net(label("discord.com và cdn.discordapp.com", "discord.com and cdn.discordapp.com")),
]);

pub fn find(id: &str) -> Option<&'static Info> {
    ALL.iter().find(|i| i.id == id)
}

/// Tiles that only exist in the pill's main panel and cannot be put on the bar.
pub static PILL_ONLY: crate::lang::Table<Info> = crate::lang::table!(label, [
    info("music", label("Nhạc đang phát", "Now playing"), Group::Work, "f-play", label("Bìa, tên bài và nút chuyển bài, khi có nhạc", "Cover art, song title and playback controls")),
    info("agent", label("Agent", "Agents"), Group::Code, "f-bot", label("Agent đang chạy và agent chờ bạn duyệt", "Running agents and pending approvals")).page(Page::Agents),
    info("notifications", label("Thông báo", "Notifications"), Group::Work, "f-alert", label("Thông báo mới từ các app", "New app notifications")).page(Page::Notices),
    info("layouts", label("Bố cục", "Layouts"), Group::Work, "f-layout-column-two-split-right", label("Xếp cửa sổ và mở lại bố cục đã lưu", "Arrange windows and restore saved layouts"))
        .page(Page::Layouts),
]);

/// Like [`find`], including the tiles that only exist in the pill.
pub fn find_tile(id: &str) -> Option<&'static Info> {
    find(id).or_else(|| PILL_ONLY.iter().find(|i| i.id == id))
}

/// What a click on this widget opens, when it does not come from the cluster on the bar.
pub fn place(id: WidgetId) -> Place {
    match id {
        "wallpaper" => Place::Card(Card::Walls(Default::default())),
        "project" => Place::Card(Card::Project),
        "machine" => Place::Card(Card::Machine(crate::msg::Tab::Cpu)),
        "quota" => Place::Card(Card::Quota),
        "github" => Place::Card(Card::GitHub),
        _ => find_tile(id).and_then(|i| i.page).map_or(Place::Card(Card::Widget(id)), Place::Panel),
    }
}

/// A name that is not in [`ALL`] belongs to a plugin. One copy is kept for the whole run, so comparing and copying cost
/// nothing.
/// A computer has very few plugins, so what is kept does not matter.
pub fn intern(id: &str) -> WidgetId {
    static OTHER: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if let Some(i) = find_tile(id) {
        return i.id;
    }
    let mut other = OTHER.lock().unwrap();
    if let Some(known) = other.get(id) {
        return known;
    }
    let id: &'static str = Box::leak(id.into());
    other.insert(id);
    id
}

// ---- Data ----

/// The widget part of [`App`].
#[derive(Default)]
pub struct Widgets {
    pub downloads: downloads::State,
    pub machine: machine::State,
    pub mail: mail::State,
    pub online: online::State,
    pub quote: quote::State,
    pub time: time::State,
    pub tools: tools::State,
    pub plugins: Vec<Plugin>,
    /// The sub-page selected in each card.
    pub tab: HashMap<WidgetId, usize>,
    /// What `platform` has already been told to read, see [`Effect::Widgets`].
    pub(crate) wanted: (Vec<WidgetId>, Option<WidgetId>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Plugin {
    pub id: WidgetId,
    pub name: String,
    pub about: String,
    pub group: String,
    /// An image in the plugin folder, or a built-in icon name passed through [`intern`].
    pub icon: Option<Glyph>,
    /// Comes with the app, not added by the user.
    pub bundled: bool,
    /// Where it sends its requests.
    pub hosts: Vec<String>,
    /// The commands it runs on the computer. Empty means it runs none.
    pub command: String,
    pub steps: Vec<crate::plugin::SetupStep>,
    pub fields: Vec<PluginField>,
    pub login: Option<(String, LoginState)>,
    /// The page that explains how to get a key.
    pub help: String,
    pub key_page: Option<String>,
    pub state: PluginState,
    pub face: Face,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginState {
    /// Uses an existing session through the official tool on the computer, only when the user chooses it.
    Local { tool: &'static str, connected: bool },
    Ready,
    Waiting,
    Connected,
    SigningOut,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PluginField {
    pub detail: String,
    pub key: String,
    pub name: String,
    pub hint: String,
    /// It is in Credential Manager. Then `value` only says whether it exists, it is not the real key.
    pub secret: bool,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// Not on the bar, so it does not run.
    Off,
    /// A required field is not filled in yet.
    NeedsSetup,
    Loading,
    Ok(Unix),
    /// A short reason, without keys or full addresses.
    Failed(String),
}

/// The numbers from `platform`.
#[derive(Clone, Debug)]
pub enum Data {
    Downloads(downloads::Data),
    Machine(machine::Data),
    Mail(mail::Data),
    Online(online::Data),
    Time(time::Data),
    /// The colour just picked, `None` means the user gave up halfway.
    Color(Option<Color>),
}

/// What the user does in the card of a widget.
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Tab(WidgetId, usize),
    Downloads(downloads::Do),
    Machine(machine::Do),
    Online(online::Do),
    Quote(quote::Do),
    Time(time::Do),
    Tools(tools::Do),
}

/// The work `platform` has to do for a widget.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Downloads(downloads::Ask),
    Machine(machine::Ask),
    Online(online::Ask),
    Time(time::Ask),
    PickColor,
}

/// The part kept between runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub machine: machine::Kept,
    pub time: time::Kept,
    pub tools: tools::Kept,
}

// ---- Connecting to `App` ----

impl App {
    /// The current face of a widget. `None` means there is no such widget.
    pub fn face(&self, id: &str) -> Option<Face> {
        if let Some(p) = self.widgets.plugins.iter().find(|p| p.id == id) {
            return Some(p.face.clone());
        }
        find(id)?;
        if id == "discord" {
            // The bar and the card draw the avatars themselves; a pill tile shows the channel.
            let room = self.discord.room.as_ref().filter(|_| !self.voice_people().is_empty());
            let chip = room.map_or(vec![], |r| vec![Bit::Text(r.channel.clone(), Tone::Plain), Bit::Number(r.people.len().to_string())]);
            return Some(Face { chip, card: vec![] });
        }
        if id == "screenshot" {
            return Some(crate::snap::face(self));
        }
        downloads::face(self, id)
            .or_else(|| machine::face(self, id))
            .or_else(|| mail::face(self, id))
            .or_else(|| chat::face(self, id))
            .or_else(|| online::face(self, id))
            .or_else(|| quote::face(self, id))
            .or_else(|| time::face(self, id))
            .or_else(|| days::face(self, id))
            .or_else(|| tools::face(self, id))
            .or_else(|| self.page_face(id))
    }

    /// The widget opens a page of the main panel: it only has the part on the bar.
    fn page_face(&self, id: &str) -> Option<Face> {
        let muted = |s: String| Bit::Text(s, Tone::Muted);
        let plain = |s: String| Bit::Text(s, Tone::Plain);
        let left = |kind: TimerKind| match &self.saved.timer {
            Some(t) if t.kind == kind => vec![plain(fmt::until(self.unix(), t.ends_at))],
            _ => vec![],
        };
        let chip = match id {
            "dev_ports" => match self.coding.ports.as_slice() {
                [] => vec![muted(crate::t!("không có", "none").into())],
                [one] => vec![Bit::Number(one.port.to_string()), muted(one.name.clone())],
                many => vec![Bit::Number(many.len().to_string()), muted(crate::t!("cổng", "ports").into())],
            },
            "server" => {
                let sites = &self.coding.sites;
                let dots = sites.iter().take(6).map(|s| if s.down.is_some() { Tone::Bad } else { Tone::Good });
                let up = sites.iter().filter(|s| s.down.is_none()).count();
                if sites.is_empty() {
                    vec![muted(crate::t!("chưa có", "none yet").into())]
                } else {
                    vec![Bit::Number(format!("{up}/{}", sites.len())), Bit::Dots(dots.collect())]
                }
            }
            "coding_time" => {
                let secs: u32 = self.code_today().iter().map(|a| a.1).sum();
                vec![Bit::Number(format!("{}:{:02}", secs / 3_600, secs / 60 % 60))]
            }
            "timer" => left(TimerKind::Timer),
            "focus" => left(TimerKind::Focus),
            "todos" => {
                let mut todo = self.saved.todos.iter().filter(|t| !t.done);
                match todo.next() {
                    Some(first) => vec![Bit::Number((1 + todo.count()).to_string()), muted(first.text.clone())],
                    None => vec![muted(crate::t!("xong hết", "all done").into())],
                }
            }
            "clipboard" => vec![Bit::Number(self.coding.clips.len().to_string())],
            "shelf" => vec![Bit::Number(self.shelf.len().to_string())],
            "file_sort" => {
                let n = self.sort.pending_total();
                if n > 0 {
                    vec![Bit::Number(n.to_string()), muted(crate::t!("file chờ xếp", "pending").into())]
                } else {
                    vec![]
                }
            }
            _ => return None,
        };
        Some(Face { chip, card: vec![] })
    }

    pub fn tab(&self, id: &str) -> usize {
        self.widgets.tab.get(id).copied().unwrap_or(0)
    }

    /// The widgets on the bar, the left ones first.
    pub fn on_bar(&self) -> impl Iterator<Item = WidgetId> {
        self.config.bar.zones().into_iter().flatten().map(|id| intern(id))
    }

    /// The main panel (the real one, or the pretend one in Settings → Pill) is in front of the user.
    fn panel_home(&self) -> bool {
        !self.away
            && (matches!(self.open.as_ref().map(|o| &o.place), Some(Place::Panel(Page::Home)))
                || self.pill_preview_open())
    }

    /// This tile of the main panel is in front of the user.
    pub(crate) fn tile_visible(&self, id: &str) -> bool {
        self.panel_home() && self.tile_page(id) == Some(self.page_index())
    }

    pub(crate) fn widget_event(&mut self, now: Ms, data: Data, fx: &mut Vec<Effect>) {
        match data {
            Data::Downloads(d) => downloads::event(self, now, d, fx),
            Data::Machine(d) => machine::event(self, now, d, fx),
            Data::Mail(d) => mail::event(self, now, d, fx),
            Data::Online(d) => online::event(self, now, d, fx),
            Data::Time(d) => time::event(self, now, d, fx),
            Data::Color(c) => tools::color(self, now, c, fx),
        }
    }

    pub(crate) fn widget_do(&mut self, now: Ms, what: Do, fx: &mut Vec<Effect>) {
        match what {
            Do::Tab(id, n) => {
                self.back = n < self.tab(id);
                self.widgets.tab.insert(id, n);
            }
            Do::Downloads(d) => downloads::act(self, now, d, fx),
            Do::Machine(d) => machine::act(self, now, d, fx),
            Do::Online(d) => online::act(self, now, d, fx),
            Do::Quote(d) => quote::act(self, now, d, fx),
            Do::Time(d) => time::act(self, now, d, fx),
            Do::Tools(d) => tools::act(self, now, d, fx),
        }
    }

    /// Called after each message: only widgets on the bar or with an open card may read.
    pub(crate) fn widgets_after(&mut self, fx: &mut Vec<Effect>) {
        machine::after(self, fx);
        let mut on: Vec<WidgetId> = if self.away { vec![] } else { self.on_bar().collect() };
        if !self.away
            && self.side_of("machine").is_some()
            && self.bar_parts("machine").iter().any(|(p, shown)| *shown && *p == Part::Disk)
        {
            on.push(intern("disk_busy"));
        }
        if self.tile_visible("file_sort") {
            on.push("file_sort");
        }
        // With a calendar connected it still has to be read for the reminders on the pill, even if the Calendar cluster
        // is not on the bar.
        if !self.away && !self.config.calendar.sources.is_empty() {
            on.push(intern("calendar"));
        }
        // The resting pill shows the temperature beside the date.
        if !self.away && !self.config.weather.place.trim().is_empty() {
            on.push(intern("weather"));
        }
        on.sort_unstable();
        on.dedup();
        let open = match self.open.as_ref().map(|o| &o.place) {
            Some(Place::Panel(Page::Sweep)) => Some("cleanup"),
            Some(Place::Panel(Page::Sort)) => Some("file_sort"),
            Some(Place::Card(Card::Widget(id))) if !self.away => Some(*id),
            Some(Place::Card(Card::Control(crate::msg::ControlPage::Main | crate::msg::ControlPage::Batteries))) if !self.away => Some("device_batteries"),
            // Opening the main panel (real or pretend) with a weather place chosen: turns the source on to read again
            // if the numbers are old.
            _ if self.tile_visible("weather") && !self.config.weather.place.trim().is_empty() => {
                Some(intern("weather"))
            }
            _ => None,
        };
        if self.panel_home() {
            on.extend(self.tiles().into_iter().filter(|id| !matches!(*id, "weather" | "calendar")));
            on.sort_unstable();
            on.dedup();
        }
        if !self.away && matches!(self.control_page(), Some(crate::msg::ControlPage::Main | crate::msg::ControlPage::Batteries))
            && !on.contains(&"device_batteries")
        {
            on.push("device_batteries");
        }
        let mut open = open;
        if self.battery.is_none() {
            on.retain(|&id| id != "battery");
            open = open.filter(|&id| id != "battery");
        }
        if (&on, &open) != (&self.widgets.wanted.0, &self.widgets.wanted.1) {
            let was_sort = self.widgets.wanted.0.contains(&"file_sort") || self.widgets.wanted.1 == Some("file_sort");
            let now_sort = on.contains(&"file_sort") || open == Some("file_sort");
            if self.widgets.wanted.1 == Some("dev_tools") && open != Some("dev_tools") {
                tools::closed(self);
            }
            if !on.contains(&"device_batteries") && open != Some("device_batteries")
                && (self.widgets.wanted.0.contains(&"device_batteries") || self.widgets.wanted.1 == Some("device_batteries"))
            {
                self.widgets.machine.bt_batteries = None;
                self.widgets.machine.receiver_batteries = None;
            }
            self.widgets.wanted = (on.clone(), open);
            fx.push(Effect::Widgets(on, open));
            if !was_sort && now_sort && open != Some("file_sort") {
                self.sort_count(fx);
            }
        }
    }

    /// The earliest moment a widget must be built again even if no message arrives.
    pub(crate) fn widgets_wake(&self, now: Ms) -> Option<Ms> {
        [time::wake(self, now), machine::wake(self, now)].into_iter().flatten().min()
    }

    /// Updates the periodic state of the widgets (like the eye break reminder).
    pub(crate) fn widgets_tick(&mut self, now: Ms, fx: &mut Vec<Effect>) {
        time::tick(self, now, fx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_interned_once() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(ALL[i + 1..].iter().all(|b| b.id != a.id), "trùng {}", a.id);
        }
        let name = String::from("coin-price");
        assert!(std::ptr::eq(intern(&name), intern("coin-price")));
        assert!(std::ptr::eq(intern("network"), find("network").unwrap().id));
    }

    #[test]
    fn opening_home_panel_activates_weather_source_only_when_city_is_set() {
        use crate::config::Config;
        use crate::data::Saved;
        use crate::msg::Msg;

        let mut app = App::new(Config::default(), Saved::default());
        // No place chosen -> opening the main panel does not turn on the weather source.
        let fx = app.on(10, Msg::Do(0, Action::Open(Place::Panel(Page::Home))));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Widgets(_, Some("weather")))));
        app.on(20, Msg::Do(0, Action::Dismiss));

        // A place is chosen -> opening the main panel sets `open = Some("thoi_tiet")`, closing it goes back to `None`.
        app.config.weather.place = "Hà Nội".into();
        let fx = app.on(30, Msg::Do(0, Action::Open(Place::Panel(Page::Home))));
        assert!(fx.iter().any(|e| matches!(e, Effect::Widgets(_, Some("weather")))));
        let fx = app.on(40, Msg::Do(0, Action::Dismiss));
        assert!(fx.iter().any(|e| matches!(e, Effect::Widgets(_, None))));
    }

    #[test]
    fn disk_busy_source_only_when_disk_part_is_on_the_bar() {
        use crate::config::Config;
        use crate::data::Saved;
        use crate::msg::Msg;
        use crate::settings::Part;

        let mut app = App::new(Config::default(), Saved::default());
        app.config.bar.left = vec!["machine".into()];
        let id = intern("machine");
        let mut fx = Vec::new();
        app.widgets_after(&mut fx);
        assert!(!app.widgets.wanted.0.contains(&"disk_busy"));

        app.on(1, Msg::Do(0, crate::msg::Action::Settings(crate::settings::Do::Part(id, Part::Disk))));
        assert!(app.widgets.wanted.0.contains(&"disk_busy"));

        app.on(2, Msg::Do(0, crate::msg::Action::Settings(crate::settings::Do::Part(id, Part::Disk))));
        assert!(!app.widgets.wanted.0.contains(&"disk_busy"));
    }

    #[test]
    fn disk_busy_clears_when_hidden_from_the_bar() {
        use crate::config::Config;
        use crate::data::Saved;
        use crate::msg::{Event, Msg};
        use crate::settings::Part;
        use machine::Data;

        let mut app = App::new(Config::default(), Saved::default());
        app.config.bar.left = vec!["machine".into()];
        app.config.machine.show = vec!["cpu".into(), "disk".into()];
        let id = intern("machine");
        let mut fx = Vec::new();
        app.widgets_after(&mut fx);
        app.on(10, Msg::Event(Event::Widget(crate::widget::Data::Machine(Data::DiskBusy(42)))));
        assert_eq!(app.widgets.machine.disk_busy, Some(42));

        app.on(20, Msg::Do(0, crate::msg::Action::Settings(crate::settings::Do::Part(id, Part::Disk))));
        fx.clear();
        app.widgets_after(&mut fx);
        assert_eq!(app.widgets.machine.disk_busy, None);
    }
}
