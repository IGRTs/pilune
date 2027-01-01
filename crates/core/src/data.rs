//! The data types shared by the sources, the logic and the interface.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// A rising time in milliseconds (`GetTickCount64`). Only for measuring how long something takes.
pub type Ms = u64;

/// Why Windows does not allow frosted glass now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassBlock {
    Unsupported,
    /// "Transparency effects" is off in the Settings of Windows.
    Transparency,
    /// The battery saver is on.
    Saver,
    /// The PC is controlled through Remote Desktop.
    Remote,
}
/// Unix seconds.
pub type Unix = i64;
/// The place of a screen in the current list. 0 is the main one.
pub type MonitorId = usize;
/// An `HWND` as a number.
pub type WindowId = isize;

/// A BGRA picture with premultiplied alpha. Two `Pic`s are equal when they point to the same picture, so comparing
/// costs nothing.
#[derive(Clone)]
pub struct Pic(pub Arc<Bitmap>);

pub struct Bitmap {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Bitmap {
    /// Make it smaller until its longest side is at most `side`, averaging the pixels. A small one is only copied.
    pub fn shrunk(&self, side: u32) -> Pic {
        let long = self.w.max(self.h);
        if long <= side || self.px.len() < self.w as usize * self.h as usize * 4 {
            return Pic(Arc::new(Bitmap { w: self.w, h: self.h, px: self.px.clone() }));
        }
        let fit = |v: u32| ((u64::from(v) * u64::from(side) / u64::from(long)) as u32).max(1);
        let (w, h) = (fit(self.w), fit(self.h));
        let edge = |i: u32, from: u32, to: u32| (u64::from(i) * u64::from(from) / u64::from(to)) as usize;
        let mut px = Vec::with_capacity(w as usize * h as usize * 4);
        for y in 0..h {
            let (top, bottom) = (edge(y, self.h, h), edge(y + 1, self.h, h));
            for x in 0..w {
                let (left, right) = (edge(x, self.w, w), edge(x + 1, self.w, w));
                let mut sum = [0_u32; 4];
                for row in top..bottom {
                    let at = row * self.w as usize * 4;
                    for p in self.px[at + left * 4..at + right * 4].as_chunks::<4>().0 {
                        for c in 0..4 {
                            sum[c] += u32::from(p[c]);
                        }
                    }
                }
                let n = ((bottom - top) * (right - left)) as u32;
                px.extend(sum.map(|s| ((s + n / 2) / n) as u8));
            }
        }
        Pic(Arc::new(Bitmap { w, h, px }))
    }
}

impl PartialEq for Pic {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}
impl std::fmt::Debug for Pic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Pic({}x{})", self.0.w, self.0.h)
    }
}

/// Local time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    pub unix: Unix,
    pub year: i32,
    pub month: u8,
    pub day: u8,
    /// 0 is Monday, 6 is Sunday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInfo {
    /// Real pixels.
    pub rect: Rect,
    /// 1.0 is 100%.
    pub scale: f32,
    pub hz: u32,
}

// ---- Apps ----

#[derive(Clone, Debug, PartialEq)]
pub struct AppEntry {
    /// The AppUserModelID. An app without one uses the path of its executable in lower case.
    pub id: String,
    pub name: String,
    pub icon: Option<Pic>,
    /// The window used last comes first. Empty for a pinned app that is not open.
    pub windows: Vec<AppWindow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub monitor: Option<MonitorId>,
    pub axis: Option<crate::tiling::Axis>,
    pub name: String,
    pub label: String,
    pub focused: bool,
    pub shown: bool,
    pub windows: Vec<WindowId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppWindow {
    pub id: WindowId,
    pub title: String,
    pub monitor: MonitorId,
    pub minimized: bool,
    pub active: bool,
    pub attention: bool,
    /// When it was used last, a larger number is newer. Only for comparing windows with each other.
    pub used: u64,
}

// ---- The state in the right corner ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Net {
    /// The signal bars, 1 to 4.
    Wifi(u8),
    Ethernet,
    Airplane,
    #[default]
    Offline,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Volume {
    /// 0 to 100.
    pub level: u8,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    pub percent: u8,
    pub charging: bool,
}

/// The names of the apps that use the microphone and the camera.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Privacy {
    pub mic: Vec<String>,
    pub camera: Vec<String>,
}

// ---- System tray ----

pub type TrayId = u64;

#[derive(Clone, Debug, PartialEq)]
pub struct TrayIcon {
    /// Only has a meaning during this run.
    pub id: TrayId,
    /// Stays the same between runs, to remember pins and order: `exe-name:uid` or a GUID.
    pub key: String,
    /// The name of the app that owns the icon, for the `Shift` + right click menu.
    pub app: String,
    pub tip: String,
    pub icon: Option<Pic>,
    /// Whether "Quit completely" is shown (`false` for a process in the Windows folder).
    pub can_kill: bool,
}

impl TrayIcon {
    /// An icon with a GUID has no file name in its key, so the name of the app is looked at too.
    pub fn is_vietnamese_ime(&self) -> bool {
        is_vietnamese_ime(&self.key) || is_vietnamese_ime(&self.app.to_lowercase())
    }
}

/// Whether an executable or app name, in lower case, belongs to a Vietnamese input method.
pub fn is_vietnamese_ime(name: &str) -> bool {
    ["unikey", "evkey", "openkey", "gotiengviet", "vietkey", "labankey", "winvnkey"].iter().any(|n| name.starts_with(n))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayClick {
    Left,
    Right,
    Middle,
    Double,
    KeySelect,
    KeyMenu,
    HoverIn,
    HoverOut,
}

// ---- Music ----

#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// A small version for the pill and the music tile.
    pub cover: Option<Pic>,
    /// A sharp version that fills the whole panel.
    pub backdrop: Option<Pic>,
    pub playing: bool,
    /// The position at the time `at`. While it plays, the current position is `position + (now - at)`.
    pub position: Ms,
    /// A future anchor holds a confirmed stationary timeline until extrapolation resumes.
    pub at: Ms,
    /// 0 means unknown.
    pub length: Ms,
    /// Playback speed in thousandths.
    pub rate_milli: u32,
    pub can_prev: bool,
    pub can_next: bool,
    /// The music app allows jumping to another place in the track.
    pub can_seek: bool,
    /// A video and not a song.
    pub video: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    Prev,
    Toggle,
    Next,
}

// ---- Agents and quotas ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tool {
    Claude,
    Codex,
    Antigravity,
    Cursor,
    CommandCode,
    OpenCode,
    Other,
}

impl Tool {
    /// The name in the configuration file.
    pub fn key(self) -> &'static str {
        match self {
            Tool::Claude => "claude",
            Tool::Codex => "codex",
            Tool::Antigravity => "antigravity",
            Tool::Cursor => "cursor",
            Tool::CommandCode => "commandcode",
            Tool::OpenCode => "opencode",
            Tool::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    /// Waiting for a command to be approved.
    WaitingCommand,
    /// Waiting for the answer to a question.
    WaitingInput,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub id: String,
    pub title: String,
    pub project: String,
    pub tool: Tool,
    /// The name to show, taken from the model, for example "Astra".
    pub name: String,
    pub state: AgentState,
    /// When it went into the current state.
    pub since: Unix,
    /// Created by another agent.
    pub child: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaKind {
    FiveHours,
    Week,
    /// Antigravity counts Claude and GPT in a quota of their own, apart from Gemini.
    ClaudeGptFiveHours,
    ClaudeGptWeek,
    Other(String),
}

impl QuotaKind {
    /// The same period, but for the Claude and GPT group of Antigravity.
    pub(crate) fn claude_gpt(self) -> Self {
        match self {
            Self::FiveHours => Self::ClaudeGptFiveHours,
            Self::Week => Self::ClaudeGptWeek,
            kind => kind,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaWindow {
    pub kind: QuotaKind,
    /// The percentage that is used.
    pub used: u8,
    pub resets_at: Option<Unix>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaState {
    Ok,
    NotSignedIn,
    /// The tool did not answer as expected. The numbers from the last time stay.
    Unreadable,
    /// Old numbers that could not be asked for again, for example while T3 Code is closed. Shown dimmed.
    Stale,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum QuotaSource {
    Tool,
    T3Code,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quota {
    pub tool: Tool,
    /// Tells the accounts of one tool apart. Empty when there is only one.
    pub account: String,
    pub plan: Option<String>,
    pub windows: Vec<QuotaWindow>,
    pub source: QuotaSource,
    pub state: QuotaState,
    pub read_at: Unix,
}

// ---- Computer ----

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ram {
    /// Byte.
    pub total: u64,
    pub used: u64,
    /// The standby list: Windows can take it back at any time.
    pub cached: u64,
    pub free: u64,
}

impl Ram {
    pub fn percent(&self) -> u8 {
        (self.used * 100).checked_div(self.total).unwrap_or(0) as u8
    }
}

/// One reading, every 2 seconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    pub cpu: u8,
    /// The busiest GPU. `None` when the PC does not tell.
    pub gpu: Option<u8>,
    pub ram: Ram,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Amount {
    Percent(f32),
    Bytes(u64),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TopApp {
    pub name: String,
    pub icon: Option<crate::widget::Glyph>,
    pub amount: Amount,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Gpu {
    pub name: String,
    pub monitors: Vec<MonitorId>,
    /// `None` means it is asleep.
    pub percent: Option<u8>,
    pub mem_used: u64,
    pub mem_total: u64,
    pub temp: Option<u8>,
}

/// The details, read only while the Computer card is open.
#[derive(Clone, Debug, PartialEq)]
pub enum Detail {
    Cpu { cores: Vec<u8>, mhz: u32, temp: Option<u8>, top: Vec<TopApp> },
    Gpu { gpus: Vec<Gpu>, top: Vec<TopApp> },
    Ram { top: Vec<TopApp> },
    /// The measured size of each region, in the order of [`Zone::ALL`].
    Clean { sizes: [Option<u64>; 8] },
}

/// The eight regions to free, in the order they are freed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Zone {
    AppMemory = 1,
    FileCache,
    PendingWrites,
    Modified,
    Standby,
    LowStandby,
    Registry,
    Combine,
}

impl Zone {
    pub const ALL: [Zone; 8] = [
        Zone::AppMemory,
        Zone::FileCache,
        Zone::PendingWrites,
        Zone::Modified,
        Zone::Standby,
        Zone::LowStandby,
        Zone::Registry,
        Zone::Combine,
    ];
    /// Only the first region needs no administrator rights.
    pub fn needs_admin(self) -> bool {
        self != Zone::AppMemory
    }
    /// The two regions that can make the PC stutter.
    pub fn may_stutter(self) -> bool {
        matches!(self, Zone::Modified | Zone::Standby)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cleaned {
    pub at: Unix,
    /// The bytes gained right away. Can be negative.
    pub freed: i64,
    /// The bytes that are still gained after 60 seconds.
    pub freed_after: Option<i64>,
}

// ---- Notifications ----

/// How long duplicate notifications from Phone Link are merged (10 minutes).
pub const PHONE_LINK_DEDUP_SECS: Unix = 10 * 60;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Toast {
    pub scenario: String,
    pub launch: Option<Activation>,
    pub buttons: Vec<ToastButton>,
    pub inputs: Vec<ToastInput>,
}

impl Toast {
    pub fn call(&self) -> bool {
        self.scenario == "incomingCall"
    }

    pub fn persistent(&self) -> bool {
        matches!(self.scenario.as_str(), "incomingCall" | "reminder" | "alarm")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Activation {
    Protocol(String),
    Callback { clsid: u128, args: String, background: bool },
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastButton {
    pub label: String,
    pub input: Option<String>,
    pub style: String,
    pub target: Activation,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToastInput {
    pub id: String,
    pub hint: String,
    pub choices: Vec<(String, String)>,
    pub initial: String,
}

/// Id of a notice Pilune made for an app that draws its own notification windows. Windows does not know it.
pub const POPUP_NOTICE: u32 = 0;

#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub toast: std::sync::Arc<Toast>,
    pub id: u32,
    pub app_id: String,
    pub app: String,
    pub icon: Option<Pic>,
    pub title: String,
    pub body: String,
    pub at: Unix,
}

/// Whether a notification comes from the Phone Link app of Windows.
pub fn is_phone_link(app_id: &str, app: &str) -> bool {
    let id = app_id.to_lowercase();
    let name = app.trim().to_lowercase();
    id.contains("microsoft.yourphone")
        || id.contains("phonelink")
        || name == "phone link"
        || name == "your phone"
        || name == "liên kết điện thoại"
}

/// Remove extra whitespace (several spaces, line breaks, both ends) to compare the text of notifications.
pub fn normalize_notice_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Notice {
    /// Notifications with the same one lie in one stack.
    pub fn stack(&self) -> &str {
        if self.app_id.is_empty() { &self.app } else { &self.app_id }
    }

    pub fn is_phone_link(&self) -> bool {
        is_phone_link(&self.app_id, &self.app)
    }

    /// Two notifications count as duplicates through Phone Link when title and text are the same without extra
    /// whitespace, within 10 minutes, and at least one comes from Phone Link.
    pub fn phone_link_duplicate(&self, other: &Notice) -> bool {
        if !self.is_phone_link() && !other.is_phone_link() {
            return false;
        }
        if self.at.abs_diff(other.at) > PHONE_LINK_DEDUP_SECS as u64 {
            return false;
        }
        let t1 = normalize_notice_text(&self.title);
        let b1 = normalize_notice_text(&self.body);
        if t1.is_empty() && b1.is_empty() {
            return false;
        }
        t1 == normalize_notice_text(&other.title) && b1 == normalize_notice_text(&other.body)
    }
}

/// Remove Phone Link duplicates from the list, always keeping the one of the app on this PC.
pub fn dedup_phone_link_notices(list: Vec<Notice>) -> Vec<Notice> {
    let mut kept: Vec<Notice> = Vec::with_capacity(list.len());
    for notice in list {
        if let Some(existing) = kept.iter_mut().find(|k| k.phone_link_duplicate(&notice)) {
            if existing.is_phone_link() && !notice.is_phone_link() {
                *existing = notice;
            }
        } else {
            kept.push(notice);
        }
    }
    kept
}

// ---- Start ----

/// An app installed on this PC. Icons are apart in `Start::icons`, because there are hundreds of apps and only a few
/// are shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    /// Made the same way as [`AppEntry::id`].
    pub id: String,
    pub name: String,
    /// The name of the executable without its extension, so both `code` and `wt` can be found. Empty when unknown.
    pub exe: String,
    /// When it was installed. `None` means it was already there when Pilune first ran.
    pub since: Option<Unix>,
    /// A portable app that is not in the Start of Windows, like UniKey. It is shown only in a search, not in the A–Z
    /// grid.
    #[serde(default)]
    pub loose: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    /// The full path of the root folder.
    pub path: String,
    pub name: String,
    pub branch: String,
    /// The number of files that are not committed.
    pub dirty: u32,
    /// The number of commits that are not pushed.
    pub ahead: u32,
    pub used: Unix,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Folder,
    Code,
    Document,
    Image,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileHit {
    pub path: String,
    pub name: String,
    /// The name of the folder it is in, or of the project.
    pub folder: String,
    pub kind: FileKind,
    pub used: Option<Unix>,
}

// ---- Control Center ----

/// A password. `Debug` does not print it, so it does not get into a log or an error message.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(…)")
    }
}

/// `None` when the PC does not have this kind of radio.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Radios {
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    pub mobile: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WifiIssue {
    Location,
    Service,
    NoAdapter,
    Unavailable,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wifi {
    pub issue: Option<WifiIssue>,
    pub adapter: Option<u128>,
    /// The connected network. Windows does not give its name when location access is off, and then it is `None`.
    pub name: Option<String>,
    /// `false` when Wi-Fi is on but not connected. Then there is only `others`.
    pub connected: bool,
    /// `None` when Windows does not tell.
    pub locked: Option<bool>,
    pub ip: Option<String>,
    /// Bytes per second, read only while the Wi-Fi page is open.
    pub down: u64,
    pub up: u64,
    /// The other networks nearby, the strongest first.
    pub others: Vec<WifiNet>,
    /// Read only while the Wi-Fi page is open.
    pub about: Option<Box<WifiAbout>>,
}

/// The details of the connected network. Empty, 0 or `None` means Windows does not tell, and the interface hides that
/// row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiAbout {
    /// WPA2, WPA3…
    pub security: &'static str,
    /// Wi-Fi 6, Wi-Fi 7…
    pub standard: &'static str,
    /// The center frequency of the channel, in MHz.
    pub mhz: Option<u32>,
    /// The speed of the connection to the access point, in Mb/s.
    pub rx: u32,
    pub tx: u32,
    /// Percent.
    pub quality: u8,
    pub dbm: Option<i32>,
    /// The MAC addresses of the access point and of this PC.
    pub bssid: String,
    pub mac: String,
    /// The number of bits of the network part of the IPv4 address.
    pub prefix: Option<u8>,
    pub ipv6: Option<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    /// The network has a password and Windows keeps it.
    pub saved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiNet {
    pub name: String,
    /// 1 to 4.
    pub bars: u8,
    pub locked: bool,
    /// Windows keeps the password.
    pub known: bool,
    /// It needs an account, or its kind of security is too old, so it has to go through the Settings of Windows.
    pub account: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    Speaker,
    Headphones,
    Laptop,
    Monitor,
    Mouse,
    Keyboard,
    Phone,
    Gamepad,
    #[default]
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BtDevice {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub connected: bool,
    /// Percent. `None` when the device does not tell.
    pub battery: Option<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    pub outputs: Vec<Output>,
    pub apps: Vec<AppSound>,
    pub mic: Option<Mic>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Output {
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub active: bool,
}

/// All sound sessions of one app are merged into one.
#[derive(Clone, Debug, PartialEq)]
pub struct AppSound {
    /// Only has a meaning during this run.
    pub id: u64,
    pub name: String,
    pub icon: Option<Pic>,
    pub level: u8,
    pub muted: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mic {
    pub name: String,
    pub level: u8,
    pub muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Internal,
    Clone,
    Extend,
    External,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Displays {
    pub list: Vec<Display>,
    /// `None` when there is only one screen.
    pub layout: Option<Layout>,
    /// The PC has a built-in screen, so there is the choice [`Layout::Internal`].
    pub laptop: bool,
    pub internal: Option<MonitorId>,
    /// Dark mode for apps.
    pub dark: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Display {
    pub monitor: MonitorId,
    pub w: u32,
    pub h: u32,
    pub hz: u32,
    /// The refresh rates to choose from at this resolution, from low to high.
    pub rates: Vec<u32>,
    /// 0 to 100. `None` when the screen takes no commands.
    pub brightness: Option<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerMode {
    Saver,
    Balanced,
    Performance,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Power {
    pub mode: Option<PowerMode>,
    /// The minutes of battery left, as Windows estimates it.
    pub left: Option<u32>,
    /// `None` when it cannot be controlled: the button opens the settings page of Windows.
    pub quiet: Option<bool>,
    pub night: Option<bool>,
}

/// A power plan of Windows (`PowerEnumerate`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PowerPlan {
    /// A standard GUID of 36 characters in lower case.
    pub id: String,
    pub name: String,
    pub active: bool,
}

// ---- What the user does, kept in state.json ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TimerKind {
    Timer,
    Focus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    pub kind: TimerKind,
    pub ends_at: Unix,
    /// Seconds.
    pub total: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Todo {
    pub id: u32,
    pub text: String,
    pub done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoPin {
    List,
    Task(u32),
}

// ---- Round 3: coding and wallpapers ----

/// The current project: the repo whose file changed last.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    pub repo: Repo,
    /// Files that are not committed, the last changed first, 6 at most. Empty while the Git card was never opened.
    pub changes: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    /// The path from the root folder, with `/`.
    pub path: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ci {
    /// The repo has no automatic checks.
    None,
    Running,
    Passed,
    /// The number of failed checks.
    Failed(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pull {
    pub url: String,
    /// The name of the repo, without its owner.
    pub repo: String,
    pub number: u32,
    pub title: String,
    pub branch: String,
    pub updated: Unix,
    pub ci: Ci,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitHubState {
    Ok,
    /// `gh` is not signed in.
    LoggedOut,
    /// It could not be read, and the old numbers are kept.
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitHub {
    pub state: GitHubState,
    pub read_at: Unix,
    /// The pull requests that wait for the user's review.
    pub reviews: Vec<Pull>,
    /// The open pull requests of the user, newest first.
    pub mine: Vec<Pull>,
    /// The contributions of each day from GitHub, oldest first, with today as the last item. Use `Coding::days` to show
    /// them.
    pub days: Vec<u32>,
    /// The last calendar day in the data, whenever the API was read.
    pub last_day: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalCommits {
    pub days: Vec<u32>,
    pub last_day: Option<i64>,
    /// The two repos with the most commits of each day. Only names are kept, not paths.
    pub top: std::collections::BTreeMap<i64, Vec<(String, u32)>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub port: u16,
    pub pid: u32,
    /// The key of a logo in the icon set, for example `i-vite`. `None` shows the icon of the app.
    pub logo: Option<&'static str>,
    pub icon: Option<Pic>,
    /// For example "Vite".
    pub name: String,
    /// The name of the project, or "Docker".
    pub place: String,
    /// It answers HTTP, so a browser can open it.
    pub web: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Container {
    pub id: String,
    pub name: String,
    pub image: String,
    /// When it started. `None` means it stopped.
    pub since: Option<Unix>,
    pub ports: Vec<u16>,
}

/// An address that is watched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub name: String,
    pub url: String,
    /// The domain, to be shown.
    pub host: String,
    /// The last 16 checks, the newest at the end: milliseconds, or `None` when there was no answer.
    pub history: Vec<Option<u32>>,
    /// The first time without an answer. Only set after two failures in a row.
    pub down: Option<Unix>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ClipKind {
    Text,
    /// A command line, for example `npm run dev`.
    Command,
    /// Source code with a sure sign. The language is not guessed.
    Code,
    Json,
    Link,
    Color(crate::color::Color),
    /// Width, height.
    Image(u32, u32),
    Files(u32),
}

/// An item of the Clipboard. The full content is in `platform`, and this is only what is shown.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub id: u32,
    pub kind: ClipKind,
    /// One line, 200 characters at most.
    pub line: String,
    pub thumb: Option<Pic>,
    pub at: Unix,
    /// Pinned: stays after the app is closed, and does not move when new items come.
    pub pinned: bool,
}

/// The full content for the preview of a Clipboard item.
#[derive(Clone, Debug, PartialEq)]
pub enum ClipBody {
    /// 200 KB at most. `cut` means the original is longer, and then it is not transformed.
    Text { text: String, cut: bool },
    Image(Pic),
    /// A list of paths, one file per line.
    Files(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallTab {
    Art,
    Nature,
    Minimal,
    /// The local gallery. It is the first one shown.
    #[default]
    Mine,
}

/// The group of pictures being looked at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WallAsk {
    pub tab: WallTab,
    /// The page in Settings is wider than the card, so it loads more pictures.
    pub big: bool,
}

impl From<WallTab> for WallAsk {
    fn from(tab: WallTab) -> Self {
        Self { tab, big: false }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wall {
    pub id: String,
    /// The name of the painting, or of the file.
    pub title: String,
    /// "Claude Monet, 1882", or the size of the picture.
    pub by: String,
    pub thumb: Option<Pic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallsState {
    Loading,
    Ok,
    /// There is no network and no picture was saved yet.
    Offline,
    /// The "Mine" folder has no pictures.
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Walls {
    pub ask: WallAsk,
    pub state: WallsState,
    pub list: Vec<Wall>,
    /// The picture each screen uses, by `Wall::id`.
    pub current: Vec<Option<String>>,
    /// The picture that is being downloaded to be set.
    pub busy: Option<String>,
    /// There is an old picture to go back to.
    pub undo: bool,
}

/// Claude tokens of today.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    /// Sent and received, with what is written to the cache.
    pub used: u64,
    pub cached: u64,
    /// The start of the day where it is counted. T3 Code counts days in UTC.
    pub from: Unix,
}

/// A tool that can be connected to tell the state of its agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hooked {
    pub tool: Tool,
    pub on: bool,
}

// ---- Task 6: file shelf and headphones ----

/// A file or folder on the File shelf.
#[derive(Clone, Debug, PartialEq)]
pub struct ShelfItem {
    pub path: String,
    pub name: String,
    /// The name of the folder it is in, to be shown.
    pub folder: String,
    /// The size in bytes. `None` for a folder, or when it cannot be read.
    pub size: Option<u64>,
    pub exists: bool,
    pub icon: Option<Pic>,
}

/// Bluetooth headphones or a speaker that just connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Headset {
    pub name: String,
    pub kind: DeviceKind,
    /// The battery in percent. `None` when the device does not tell.
    pub battery: Option<u8>,
}

/// A file that a browser is downloading into the Downloads folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveDownload {
    /// The file name without its temporary extension (`.crdownload`, `.part`).
    pub name: String,
    /// The bytes downloaded so far.
    pub bytes: u64,
    /// The current speed (bytes per second).
    pub speed: u64,
}

/// A file that was just downloaded into the Downloads folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownloadDone {
    pub name: String,
    pub path: String,
}

impl DownloadDone {
    /// Only open known document and media formats directly. Scripts, installers,
    /// links and unfamiliar associations need a separate decision in Explorer.
    pub fn can_open_directly(&self) -> bool {
        Self::can_open_path(&self.path)
    }

    pub fn can_open_path(raw: &str) -> bool {
        let path = std::path::Path::new(raw);
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
        path.is_absolute() && !raw.contains('\0')
            && path.file_name().is_some_and(|name| !name.to_string_lossy().contains(':'))
            && matches!(ext.as_str(),
            "pdf" | "txt" | "csv" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp"
            | "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "avif" | "heic"
            | "mp3" | "wav" | "flac" | "m4a" | "ogg" | "mp4" | "mkv" | "mov" | "webm"
            | "zip" | "7z" | "rar")
    }
}

/// The coding time of one day. Only app names and seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeDay {
    /// The days since 1970-01-01 in local time.
    pub day: i64,
    /// The most used first.
    pub apps: Vec<(String, u32)>,
}

impl Saved {
    /// The size of Start on this screen, in shares of the screen. One without its own takes that of another.
    pub fn start_size(&self, screen: &str) -> Option<(u16, u16)> {
        self.start_sizes.get(screen).or_else(|| self.start_sizes.values().next()).copied()
    }
}

/// The content of `%LOCALAPPDATA%\Pilune\state.json`. No notifications, window titles or thread titles are kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub seen_version: String,
    pub start_sizes: std::collections::BTreeMap<String, (u16, u16)>,
    #[serde(skip)]
    pub recovered: bool,
    #[serde(
        default,
        deserialize_with = "crate::focus::read",
        skip_serializing_if = "Option::is_none"
    )]
    pub focus: Option<Box<crate::focus::Focus>>,
    pub timer: Option<Timer>,
    pub todos: Vec<Todo>,
    pub quotas: Vec<Quota>,
    pub cleaned: Option<Cleaned>,
    /// The apps and projects that are opened often, to sort search results. What was typed is not kept.
    pub uses: Vec<Use>,
    /// The last eight days, oldest first.
    pub code: Vec<CodeDay>,
    pub layouts: Vec<crate::layout::Layout>,
    pub widgets: crate::widget::Kept,
    /// Notifications up to this time have been read.
    pub notices_read: Unix,
    /// Notifications newer than `notices_read` that the user marked as read one by one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices_read_ids: Vec<u32>,
    /// Messages that were there when the user visited their app. Its icon no longer counts them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dock_seen: Vec<(u32, Unix)>,
    /// Where the Task Manager window was last open (pixels on the screen).
    pub taskmgr_pos: Option<(i32, i32)>,
    /// Last normal Settings rectangle in physical screen pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_rect: Option<[i32; 4]>,
}

impl Saved {
    /// Apply what changed since the store failed to open to the copy that was just read. The ids used by the interface
    /// stay.
    pub fn recover(&mut self, mut old: Self) {
        if self.recovered { return; }
        if self.focus.is_none() { self.focus=old.focus.take(); }
        // An id given out from an empty store can be the same as an old one.
        macro_rules! merge_ids {
            ($new:expr, $old:expr) => {{
                let mut ids: std::collections::HashSet<_> = $new.iter().chain(&$old).map(|x| x.id).collect();
                let mut next = 0u32;
                for item in &mut $old {
                    if $new.iter().any(|x| x.id == item.id) {
                        loop {
                            next = next.wrapping_add(1);
                            if ids.insert(next) { break; }
                        }
                        item.id = next;
                    }
                }
                $old.append(&mut $new);
                $new = $old;
            }};
        }
        merge_ids!(self.todos, old.todos);
        merge_ids!(self.layouts, old.layouts);
        merge_ids!(self.widgets.time.events, old.widgets.time.events);
        merge_ids!(self.widgets.time.plans, old.widgets.time.plans);
        merge_ids!(self.widgets.time.countdowns, old.widgets.time.countdowns);
        for u in old.uses {
            if let Some(v) = self.uses.iter_mut().find(|v| v.id == u.id) {
                v.count = v.count.saturating_add(u.count);
                v.last = v.last.max(u.last);
            } else {
                self.uses.push(u);
            }
        }
        for q in old.quotas {
            if let Some(v) = self.quotas.iter_mut().find(|v| v.tool == q.tool && v.account == q.account) {
                if v.read_at < q.read_at { *v = q; }
            } else {
                self.quotas.push(q);
            }
        }
        fn merge_apps(apps: &mut Vec<(String, u32)>, old: Vec<(String, u32)>) {
            for (name, seconds) in old {
                if let Some((_, s)) = apps.iter_mut().find(|(n, _)| *n == name) {
                    *s = s.saturating_add(seconds);
                } else {
                    apps.push((name, seconds));
                }
            }
            apps.sort_by_key(|a| std::cmp::Reverse(a.1));
        }
        for day in old.code {
            if let Some(d) = self.code.iter_mut().find(|d| d.day == day.day) {
                merge_apps(&mut d.apps, day.apps);
            } else {
                self.code.push(day);
            }
        }
        self.code.sort_by_key(|d| d.day);
        let usage = &mut self.widgets.machine.usage;
        for day in old.widgets.machine.usage {
            if let Some(d) = usage.iter_mut().find(|d| d.day == day.day) {
                merge_apps(&mut d.apps, day.apps);
                for (s, extra) in d.hours.iter_mut().zip(day.hours) { *s = s.saturating_add(extra); }
            } else {
                usage.push(day);
            }
        }
        usage.sort_by_key(|d| d.day);
        self.widgets.tools.notes.extend(old.widgets.tools.notes);
        for color in old.widgets.tools.colors {
            if !self.widgets.tools.colors.contains(&color) { self.widgets.tools.colors.push(color); }
        }
        self.widgets.tools.colors.truncate(8);
        let time = &mut self.widgets.time;
        let default = crate::widget::time::Kept::default();
        if time.stopwatch == default.stopwatch { time.stopwatch = old.widgets.time.stopwatch; }
        if time.break_every == default.break_every { time.break_every = old.widgets.time.break_every; }
        self.timer = self.timer.take().or(old.timer);
        self.taskmgr_pos = self.taskmgr_pos.or(old.taskmgr_pos);
        self.settings_rect = self.settings_rect.or(old.settings_rect);
        self.cleaned = self.cleaned.take().into_iter().chain(old.cleaned).max_by_key(|c| c.at);
        self.notices_read = self.notices_read.max(old.notices_read);
        self.recovered = true;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Use {
    /// A hash of `Installed::id` or `Repo::path`: this file must not contain paths of the user.
    pub id: String,
    pub count: u32,
    pub last: Unix,
}

pub type Contexts = std::collections::HashMap<String, (u64, Option<u64>)>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Worktree {
    pub path: String,
    pub branch: String,
    pub head: String,
    pub dirty: Option<usize>,
    pub delta: Option<(u32, u32)>,
    pub merged: bool,
    pub changed: Unix,
    pub bytes: Option<u64>,
    pub block: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TreeJob {
    #[default]
    Read,
    Create(String),
    Remove(Vec<Worktree>),
}

#[derive(Default)]
pub struct Trees {
    pub root: Option<String>,
    pub rows: Vec<Worktree>,
    pub confirm: Vec<Worktree>,
    pub counts: std::collections::HashMap<String, usize>,
    pub projects: Vec<String>,
    pub busy: bool,
    pub error: bool,
    pub seq: u64,
}

/// Why Pilune's own workspaces are off although they are wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceRest {
    /// GlazeWM runs and would hide the same windows.
    Glazewm,
    /// Windows no longer hides windows for Pilune, or the file that brings them back cannot be written.
    Broken,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shrinks_by_averaging_and_keeps_the_shape() {
        // Four columns: two black, two white.
        let row: Vec<u8> = [0, 0, 255, 255].iter().flat_map(|&v| [v, v, v, 255]).collect();
        let b = Bitmap { w: 4, h: 2, px: row.repeat(2) };
        let parts = |p: Pic| (p.0.w, p.0.h, p.0.px.clone());
        assert_eq!(parts(b.shrunk(2)), (2, 1, vec![0, 0, 0, 255, 255, 255, 255, 255]));
        assert_eq!(b.shrunk(1).0.px, [128, 128, 128, 255]);
        assert_eq!(parts(b.shrunk(8)), (4, 2, b.px.clone()));
        let odd = Bitmap { w: 1000, h: 3, px: vec![9; 12_000] };
        assert_eq!((odd.shrunk(128).0.w, odd.shrunk(128).0.h), (128, 1));
        assert!(odd.shrunk(128).0.px.iter().all(|&v| v == 9));
    }
}
