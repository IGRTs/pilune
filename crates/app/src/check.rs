//! `pilune --bar --keep-taskbar --check`: opens every page and card by itself, measures memory, prints the result and
//! ends. It does not take the keyboard and clicks nothing of Windows.

use pilune_core::{t, tf};
use pilune_core::app::App;
use pilune_core::config::OpenBy;
use pilune_core::data::WallTab;
use pilune_core::msg::{Action, Card, ControlPage, Hot, Menu, Page, Place, Tab};
use pilune_core::{settings, widget};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsWindowVisible};

pub const STEP_MS: u32 = 450;
/// The surfaces of a card are dropped after 15 seconds, and its memory is given back at most 15 seconds after that.
const REST_MS: u32 = 32_000;

pub struct Check {
    step: usize,
    front: HWND,
    start: Option<(f64, f64)>,
    cpu: u64,
    hovering: bool,
    failed: Vec<String>,
}

/// The next step: what to do, and how long to wait before the one after. `None` means done.
pub type Next = Option<(Option<Action>, u32)>;

/// A stop: a place on the bar, a page of the Settings window, or closing that window.
#[derive(Clone)]
enum Stop {
    Place(Place),
    Settings(settings::Tab),
    CloseSettings,
}

impl Stop {
    fn action(&self) -> Action {
        match self {
            Stop::Place(p) => Action::Open(p.clone()),
            Stop::Settings(tab) => Action::Settings(settings::Do::Open(*tab)),
            Stop::CloseSettings => Action::Settings(settings::Do::Close),
        }
    }
}

fn stops() -> Vec<Stop> {
    let pages = [
        Page::Home,
        Page::Agents,
        Page::Quota,
        Page::Timer,
        Page::Focus,
        Page::Todos,
        Page::Notices,
        Page::Project,
        Page::Ports,
        Page::Sites,
        Page::Clips,
        Page::Code,
        Page::Hooks,
        Page::Shelf,
        Page::Layouts,
        Page::Sort,
    ];
    let cards = [
        Card::Machine(Tab::Cpu),
        Card::Machine(Tab::Gpu),
        Card::Machine(Tab::Ram),
        Card::Machine(Tab::Procs),
        Card::Machine(Tab::Clean),
        Card::Quota,
        Card::Tray,
        Card::Notices,
        Card::Windows(String::new()),
        Card::Project,
        Card::GitHub,
        Card::Walls(WallTab::Art),
        Card::Walls(WallTab::Nature),
        Card::Walls(WallTab::Minimal),
        Card::Walls(WallTab::Mine),
    ];
    let mut all: Vec<Place> = pages.map(Place::Panel).into();
    all.extend(cards.map(Place::Card));
    let control = [
        ControlPage::Main,
        ControlPage::Wifi,
        ControlPage::Bluetooth,
        ControlPage::Sound,
        ControlPage::Display,
        ControlPage::Power,
        ControlPage::Awake,
    ];
    all.extend(control.map(|page| Place::Card(Card::Control(page))));
    // Opening a card really starts the source of that widget, and closing the card stops it.
    let own = widget::ALL.iter().skip(7).filter(|i| i.page.is_none());
    all.extend(own.map(|i| Place::Card(Card::Widget(i.id))));
    all.extend([Place::Start, Place::Menu(Menu::Windows), Place::Menu(Menu::Pill)]);
    let mut all: Vec<Stop> = all.into_iter().map(Stop::Place).collect();
    all.extend(settings::Tab::ALL.map(Stop::Settings));
    all.push(Stop::CloseSettings);
    all
}

/// The name of the open place, to be printed. Without the id of the app, because that can be a private path.
fn name(place: Option<&Place>) -> String {
    match place {
        Some(Place::Menu(Menu::App(_))) => t!("menu của một app", "app menu").into(),
        Some(Place::Menu(Menu::Group(_))) => t!("menu của một nhóm app", "app group menu").into(),
        Some(Place::Card(Card::Group(_))) => t!("hàng của một nhóm app", "app group row").into(),
        Some(Place::Card(Card::Windows(id))) if !id.is_empty() => t!("thẻ cửa sổ của một app", "app window card").into(),
        Some(place) => format!("{place:?}"),
        None => t!("không mở gì", "nothing open").into(),
    }
}

/// Whether Pilune is the window in front.
fn in_front() -> bool {
    let mut pid = 0;
    // SAFETY: Only reads, and pid is a valid place to write to.
    unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    pid == std::process::id()
}

/// Private RAM and committed memory, in MB.
pub(crate) fn memory() -> (f64, f64) {
    let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
    // SAFETY: The buffer has the right type and exactly the size that is given.
    unsafe {
        let _ = GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut m).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of_val(&m) as u32,
        );
    }
    (m.PrivateWorkingSetSize as f64 / 1_048_576.0, m.PrivateUsage as f64 / 1_048_576.0)
}

/// The CPU time of the process, in milliseconds.
pub(crate) fn cpu_ms() -> u64 {
    let (mut a, mut b, mut kernel, mut user) = Default::default();
    // SAFETY: Four separate FILETIMEs that live until the call ends.
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user);
    }
    let ticks = |t: windows::Win32::Foundation::FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
    (ticks(kernel) + ticks(user)) / 10_000
}

impl Check {
    pub fn new() -> Self {
        // SAFETY: Only reads which window is in front.
        Self { step: 0, front: unsafe { GetForegroundWindow() }, start: None, cpu: 0, hovering: false, failed: Vec::new() }
    }

    /// Trying the pointer on the pill: the keyboard moves as in the real app, to catch it taking the window of another
    /// app.
    pub fn hovering(&self) -> bool {
        self.hovering
    }

    pub fn next(&mut self, app: &App, windows: &[HWND], pop_frames: usize) -> Next {
        let places = stops();
        let step = self.step;
        self.step += 1;
        match step {
            // The first round warms up the caches for text and pictures, and only the next one counts.
            0 => Some((None, 2_500)),
            s if s <= 2 * places.len() => {
                if s > 1 {
                    self.opened(app, &places[(s - 2) % places.len()], pop_frames);
                }
                Some((Some(places[(s - 1) % places.len()].action()), STEP_MS))
            }
            // Alt+Tab has to be warmed up too, because it has a window of its own.
            s if s == 2 * places.len() + 1 => Some((Some(Action::Hot(Hot::Switch { back: false })), 800)),
            s if s == 2 * places.len() + 2 => Some((Some(Action::Hot(Hot::Cancel)), STEP_MS)),
            s if s == 2 * places.len() + 3 => Some((Some(Action::Dismiss), REST_MS)),
            s if s == 2 * places.len() + 4 => {
                self.start = Some(memory());
                self.cpu = cpu_ms();
                // SAFETY: Only asks for the state of a window of its own.
                let hidden = windows.iter().filter(|w| unsafe { !IsWindowVisible(**w).as_bool() }).count();
                if hidden > 0 {
                    self.failed.push(tf!("{hidden} cửa sổ không hiện", "{hidden} hidden windows"));
                }
                Some((Some(places[0].action()), 1_000))
            }
            s if s == 2 * places.len() + 5 => {
                self.hovering = true;
                Some((Some(Action::Hot(Hot::Switch { back: false })), 800))
            }
            s if s == 2 * places.len() + 6 => {
                let windows: usize = app.apps.iter().map(|a| a.windows.len()).sum();
                if app.switch.is_some() != (windows > 0) {
                    self.failed.push(tf!("có {windows} cửa sổ nhưng Alt+Tab không mở đúng", "Alt+Tab failed with {windows} windows"));
                }
                if in_front() {
                    self.failed.push(t!("Alt+Tab giành quyền gõ", "Alt+Tab took focus").into());
                }
                Some((Some(Action::Hot(Hot::Cancel)), STEP_MS))
            }
            s if s == 2 * places.len() + 7 => Some((Some(Action::PillEnter), 100)),
            s if (2 * places.len() + 8..2 * places.len() + 18).contains(&s) => {
                let message = t!("trỏ vào pill mà Pilune giành quyền gõ", "Hovering over the pill took focus");
                if in_front() && self.failed.last().is_none_or(|f| f != message) {
                    self.failed.push(message.into());
                }
                Some((None, 100))
            }
            s if s == 2 * places.len() + 18 => {
                let opened = app.open.as_ref().is_some_and(|o| matches!(o.place, Place::Panel(_)) && !o.held);
                // While the pill shows news it does not open, on purpose.
                if !opened && app.config.pill.open_by == OpenBy::Hover && !app.pill.is_news() {
                    self.failed.push(t!("trỏ vào pill nhưng bảng không mở", "Hovering did not open panel").into());
                }
                Some((Some(Action::PillLeave), 1_000))
            }
            s if s == 2 * places.len() + 19 => {
                if app.open.is_some() {
                    self.failed.push(t!("chuột đã rời pill nhưng bảng không đóng", "Panel stayed open after leaving pill").into());
                }
                self.hovering = false;
                Some((None, REST_MS))
            }
            _ => {
                let (ws, commit) = memory();
                let (ws0, commit0) = self.start.unwrap_or_default();
                println!(
                    "man_hinh={} cua_so={} ram={ws:.1}MB commit={commit:.1}MB lech={:+.1}MB/{:+.1}MB cpu={}ms",
                    app.monitors.len(),
                    windows.len(),
                    ws - ws0,
                    commit - commit0,
                    cpu_ms() - self.cpu,
                );
                if ws - ws0 > 5.0 || commit - commit0 > 5.0 {
                    self.failed.push(t!("bộ nhớ không về mức đầu", "Memory above baseline").into());
                }
                None
            }
        }
    }

    fn opened(&mut self, app: &App, want: &Stop, pop_frames: usize) {
        let want = match want {
            Stop::Place(p) => p,
            Stop::Settings(tab) => {
                if app.settings.as_ref().is_none_or(|s| s.tab != *tab) {
                    self.failed.push(tf!("Cài đặt không mở trang {tab:?}", "Settings did not open {tab:?}"));
                }
                return;
            }
            Stop::CloseSettings => {
                if app.settings.is_some() {
                    self.failed.push(t!("Cài đặt không đóng", "Settings stayed open").into());
                }
                return;
            }
        };
        let open = app.open.as_ref().map(|o| &o.place);
        if open != Some(want) {
            self.failed.push(tf!("mở {} nhưng đang là {}", "Opened {}, got {}", name(Some(want)), name(open)));
        }
        if !matches!(want, Place::Panel(_) | Place::Start) && pop_frames != 1 {
            self.failed.push(tf!("{} có {pop_frames} khung", "{} has {pop_frames} frames", name(Some(want))));
        }
    }

    /// Every problem that was found. Empty means it passed.
    pub fn finish(mut self) -> Vec<String> {
        // SAFETY: Only reads which window is in front.
        if self.front != unsafe { GetForegroundWindow() } {
            println!("ghi chú: cửa sổ đang ở trước đã đổi trong lúc kiểm tra");
        }
        std::mem::take(&mut self.failed)
    }
}
