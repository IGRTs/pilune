//! The three kinds of messages: sources send an [`Event`], the user makes an [`Action`], and the logic returns an
//! [`Effect`].

use std::collections::HashMap;
use std::sync::Arc;

use crate::artwork::ArtKey;
use crate::color::Theme;
use crate::config::{Config, Edit};
use crate::control::Awake;
use crate::data::*;
use crate::lyrics::{Lyrics, TrackKey};
use crate::settings;
use crate::snap;
use crate::start;
use crate::widget::{self, WidgetId};
use crate::wifi;

/// The function that sends events to the UI thread. Can be called from any thread.
pub type Emit = Arc<dyn Fn(Event) + Send + Sync>;

#[derive(Clone, Debug)]
pub enum Event {
    FocusMatch(crate::focus::Probe, String),
    FocusBlocked(crate::focus::Probe, String),
    /// The time set by [`Effect::Wake`] has come.
    Wake,
    /// Sent when the minute changes.
    Clock(Clock),
    Config(Box<Config>),
    /// The configuration file is wrong. The current configuration stays, and it is told on the pill.
    ConfigError(String),
    Recovered(Box<Saved>),
    Saved(Box<Saved>),
    Monitors(Vec<MonitorInfo>),
    Theme(MonitorId, Theme),
    /// The user's own themes, read from `%APPDATA%\Pilune\themes.toml`.
    CustomThemes(Vec<crate::look::CustomTheme>),
    /// Animation effects are off in Windows.
    ReducedMotion(bool),
    /// The PC is locked or the screen is off.
    Away(bool),
    Fullscreen(MonitorId, bool),
    /// The full list in the order they were opened, with windows grouped by app.
    Apps(Vec<AppEntry>),
    Workspaces(Option<Vec<crate::data::Workspace>>),
    WorkspaceRest(Option<crate::data::WorkspaceRest>),
    GlazePreview(Option<crate::glaze::Import>),
    /// An app showed its own notification window. Carries the app id.
    AppPopup(String),
    FrontIcons(Vec<Option<Pic>>),
    /// Sharper app icons by app id, for places larger than the normal icon.
    LargeIcons(HashMap<String, Pic>),
    BrowserProfiles(HashMap<String, (String, Pic)>),
    /// Whether it hangs and whether it may be ended by force, for the right-click menu of an app.
    AppTasks(String, Vec<String>),
    AppMenuStatus { app_id: String, hung: Vec<WindowId>, can_kill: bool },
    /// The user's own icons, read from `%LOCALAPPDATA%\Pilune\icon\`.
    CustomIcons(std::collections::HashMap<String, Pic>),
    /// The user just picked an icon file for an app.
    AppIconPicked(String, String, Pic),
    StartPicture(start::Picture, Option<Pic>),
    Net(Net),
    Volume(Volume),
    /// Built-in panel percentage. A resume invalidates the previous reading.
    Brightness(Option<u8>),
    BrightnessWheel(u8),
    WheelResult(Result<String, i32>),
    ChargeTime(u64, Option<u32>),
    BarWindows(Vec<(MonitorId, bool, Rect)>),
    Battery(Option<Battery>),
    Privacy(Privacy),
    /// The current input language. `None` when Windows has only one keyboard.
    Keyboard(Option<String>),
    Tray(Vec<TrayIcon>),
    MediaApps(Vec<(String, bool)>),
    Media(Option<Media>),
    /// `None` when there is no source.
    Contexts(Contexts),
    TreeCounts(Vec<String>, std::collections::HashMap<String, usize>),
    Trees(u64, Vec<Worktree>, bool),
    TreeSize(u64, String, u64),
    Agents(Option<Vec<Agent>>),
    /// The result of one tool. Replaces every [`Quota`] with the same `tool`.
    Quota(Tool, Vec<Quota>),
    Sample(Sample),
    Detail(Detail),
    Procs(crate::procs::Data),
    TaskMgr(crate::taskmgr::Data),
    Cleaned(Cleaned),
    CleanPartial(Cleaned),
    CleanFailed,
    SleepFailed,
    /// A new notification.
    Notice(Notice),
    /// The notifications in the notification center of Windows, newest first.
    Notices(Vec<Notice>),
    NoticeResult(u32, bool),
    /// The taskbar cannot be hidden, with the reason to show.
    TaskbarBusy(String),
    Autostart(bool),
    UpdateTiming { checked: Option<i64>, retry: Option<i64> },
    Update(crate::update::Update),
    /// Every app on the PC, sorted by name. Sent again when one is installed or removed.
    Installed(Vec<Installed>),
    /// The icons that [`Effect::LoadIcons`] asked for. An app without an icon is not in the list.
    Icons(Vec<(String, Pic)>),
    Repos(Vec<Repo>),
    Recent(Vec<FileHit>),
    /// The answer to [`Effect::FindFiles`] with the same number.
    Files(u32, Vec<FileHit>),

    Radios(Radios),
    Sharing(crate::control::Sharing),
    HotspotKey(u64, Option<Secret>),
    Wifi(Option<Wifi>),
    Bluetooth(Vec<BtDevice>),
    Pairing(crate::bluetooth::Update),
    Sound(Option<Sound>),
    Displays(Option<Displays>),
    Power(Power),
    PowerPlans(Vec<PowerPlan>),

    /// `None` when there is no repo or the PC has no `git`.
    Project(Option<Project>),
    /// `None` when the computer does not have `gh`.
    GitHub(Option<GitHub>),
    /// The commits of the user per day in the projects on this PC, with today as the last item.
    Commits(crate::data::LocalCommits),
    Ports(Vec<Port>),
    /// `None` when Docker is not running.
    Containers(Option<Vec<Container>>),
    /// In the order of the configuration file.
    Sites(Vec<Site>),
    /// Newest first.
    Clips(Vec<Clip>),
    ClipUndoRestored(Option<String>),
    /// The full content of a Clipboard item, for its preview.
    ClipBody(u32, Option<ClipBody>),
    Walls(Walls),
    /// The folder just chosen for the local gallery.
    WallFolder(String),
    Tokens(Option<Tokens>),
    /// The installed tools. Empty while the state of agents comes from T3 Code.
    Hooks(Vec<Hooked>),
    /// Neither mouse nor keyboard was touched for over 2 minutes.
    Idle(bool),
    /// Say something short on the pill, for example when a container cannot be stopped.
    Say(String),
    /// The result of [`Set::WifiJoin`].
    WifiTried(String, wifi::Tried),
    /// The password of the connected network, the answer to [`Effect::WifiKey`]. `None` when Windows does not allow
    /// reading it.
    WifiKey(Option<Secret>),
    /// The result of [`Effect::CopyText`], with the code that was copied.
    Copied(String, bool),
    Sweep(crate::sweep::Batch),
    Sort(crate::sort::Batch),
    Widget(widget::Data),
    /// Every plugin that was found, also those turned off.
    Plugins(Vec<widget::Plugin>),
    PluginChecked(widget::WidgetId, crate::data::Ms, std::collections::BTreeMap<String, String>, Result<String, String>),
    /// The files on the File shelf.
    Shelf(Vec<ShelfItem>, Vec<(String, String)>),
    FilePreview(u64, crate::shelf::Preview),
    /// Where the windows are, the answer to [`crate::layout::Ask::Read`].
    Spots(Vec<(WindowId, crate::layout::Spot)>),
    /// The result of looking up the lyrics of a track.
    Lyrics(TrackKey, Option<Lyrics>),
    LyricsFailed(TrackKey),
    /// The result of loading the animated album cover of a track (the path of a local `.mp4`, or `None`).
    Artwork(ArtKey, Option<String>),
    /// The square cover from the same album search, for when the player has no picture that is sharp enough.
    ArtworkStill(ArtKey, Pic),
    /// Bluetooth headphones or a speaker just connected.
    Headset(Headset),
    /// The files that browsers are downloading. Empty when no file is growing any more.
    Downloads(Vec<ActiveDownload>),
    /// A file was just downloaded into the Downloads folder.
    DownloadDone(DownloadDone),
    /// News from the screenshot tool.
    Chat(crate::ask::Update),
    Mcp(u64, crate::settings::McpData),
    Snap(snap::SnapEvent),
    Discord(crate::discord::Update),
    /// WinEvent MOVESIZESTART: shell should start move sampling (~30 ms).
    DrawerMoveBegin { window: crate::data::WindowId },
    /// WinEvent MOVESIZEEND (drop, resize, or unknown window): shell stops sampling.
    DrawerMoveEnd,
    DrawerMoveStart { window: crate::data::WindowId, app_id: String },
    DrawerOverPill(crate::data::MonitorId),
    DrawerOverPanel(bool),
    DrawerLeftPill,
    /// Foreground moved to the docked app (`inside`) or to another process (`!inside`).
    DrawerForeground { inside: bool },
    DrawerDropped { window: crate::data::WindowId, in_panel: bool },
    DrawerPlaced { window: crate::data::WindowId, min_w: i32, min_h: i32 },
    DrawerRefused { window: crate::data::WindowId, reason: DrawerRefuse },
    DrawerClosed(crate::data::WindowId),
    /// Docked window entered or left in-app fullscreen (e.g. video); not bar fullscreen.
    DrawerDockedFullscreen { window: crate::data::WindowId, on: bool },
    Settings(crate::settings::Data),
}

/// The place that is open. Only one is open at a time, on one screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The main panel, with the pill expanded.
    Panel(Page),
    /// Start, with the pill expanded. The current page is in `App::start`.
    Start,
    Chat,
    /// A card that flows out of its cluster.
    Card(Card),
    Menu(Menu),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Image,
    Home,
    Lyrics,
    Agents,
    Quota,
    Timer,
    Focus,
    Todos,
    Notices,
    Reply(u32),
    Project,
    Ports,
    Sites,
    Sweep,
    Clips,
    Code,
    /// Choose the tools that tell the state of agents, on a PC without T3 Code.
    Hooks,
    /// Files that were dropped on the pill.
    Shelf,
    /// Arranging windows, and saved layouts.
    Layouts,
    /// Sorting the files of a folder by rules.
    Sort,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Card {
    Machine(Tab),
    Quota,
    Tray,
    /// The notifications behind the icon on the bar.
    Notices,
    /// The windows of an app, by `AppEntry::id`.
    Windows(String),
    /// The app row of a group on the bar, by its index in `config.ung_dung.groups`.
    Group(usize),
    /// Control Center.
    Control(ControlPage),
    Project,
    GitHub,
    Walls(WallTab),
    Widget(WidgetId),
}

/// The sources that are read only while something open shows them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The current project. `changes` asks for the list of files too.
    pub project: bool,
    pub changes: bool,
    pub github: bool,
    pub ports: bool,
    pub containers: bool,
    pub tokens: bool,
    pub walls: Option<WallAsk>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlPage {
    Main,
    Wifi,
    Bluetooth,
    Batteries,
    Sound,
    Display,
    Power,
    /// Choose how the PC is kept awake.
    Awake,
    Hotspot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Cpu,
    Gpu,
    Ram,
    Procs,
    /// Choose the regions to free, reached from the RAM tile.
    Clean,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Menu {
    App(String),
    /// Right click on an app group of the bar.
    Group(usize),
    Pill,
    /// Right click on the Windows button.
    Windows,
    /// Right click on a cluster of the bar.
    Cluster(WidgetId),
    StatusIcon(&'static str),
    /// Right click on an app in Start. Only used to draw while `Start::menu` has a value. It is not in `App::open`.
    StartApp(String),
    /// `Shift` + right click on a tray icon.
    Tray(TrayId),
}

/// Shared by dock slots, overflow rows and release hit testing.
pub const APP_SORT_GROUP: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OverflowDrop {
    pub id: u64,
    pub target: u64,
    pub after: bool,
    pub into_more: bool,
    pub capacity: usize,
}

/// The steps of dragging an item to another place in its row, see `Node::sort` of `ui`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sorted {
    Start,
    /// Right before (`false`) or right after (`true`) the item with this id.
    Near(u64, bool),
    /// Held over the middle of the item with this id (to make a group).
    Over(u64),
    /// Dragged out of the row.
    Away,
    Drop,
    /// `Esc` or a right click: back to how it was before the drag.
    Cancel,
}

/// The keys Pilune takes from Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hot {
    Terminal,
    /// The Win key was pressed and released without another key.
    Win,
    /// `Win` + number, counted from 0.
    Number(usize),
    /// `Win+A`: open or close the Control Center.
    Control,
    /// `Win+B`: open the panel of tray icons.
    Tray,
    /// `Win+V`: open the Clipboard.
    Clips,
    /// `Win+N`: open the notifications.
    Notices,
    /// `Win+S` or `Win+Q`: open Start to search.
    Search,
    /// `Win+X`: the quick menu of the Windows button.
    Quick,
    /// `Ctrl+Shift+Esc`: open or minimize the Task Manager of Pilune.
    TaskManager,
    /// `Win+Shift` + number, counted from 0: open another window of that app.
    NewWindow(usize),
    AppMenu(usize),
    LastActive(usize),
    Bar,
    /// The keys for volume up, down and mute.
    VolumeUp,
    VolumeDown,
    VolumeMute,
    /// The Print Screen key, or the screenshot shortcut of the user.
    Snap,
    Chat,
    /// Go to one of Pilune's own workspaces, counted from 0.
    Workspace(usize),
    /// Take the window in use there.
    ToWorkspace(usize),
    /// Go back to the workspace before this one.
    LastWorkspace,
    /// A window of Pilune's own workspaces takes another place.
    Tile(crate::desks::Tile),
    /// A line of `[tiling] keys`, counted from 0. With `held` it goes on while the key is down.
    Own { line: usize, held: bool },
    /// Alt+Tab, or Alt+Shift+Tab with `back`. The first one opens it, the next ones move on.
    Switch { back: bool },
    // The keys below are sent only while Alt is held to pick a window.
    /// The keys 1 to 9, counted from 0.
    Jump(usize),
    Type(char),
    Erase,
    /// `Del`: close the selected window.
    Close,
    Cancel,
    /// Alt was released.
    Commit,
}

/// The keys that move around in a search box (Start, Clipboard). Letters go into the box and not through here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nav {
    Up,
    Down,
    Left,
    Right,
    Enter { ctrl: bool, shift: bool },
    /// The keys `1` to `9` while the search box is empty.
    Digit(u8),
    /// `Ctrl+P`: pin or unpin the selected item.
    Pin,
    /// `Del`: delete the selected item.
    Delete,
    /// `Space`: open or close the preview.
    Space,
}

/// The keys that move around in the panel of tray icons opened with `Win+B`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayNav {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Menu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verb {
    Admin,
    /// Open the folder of the app.
    Location,
    /// Open the uninstall page of Windows.
    Uninstall,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoIn {
    /// T3 Code when it is on, otherwise VS Code.
    Default,
    Code,
    Terminal,
}

/// Things the system does, without a state to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sys {
    Lock,
    Sleep,
    Hibernate,
    SignOut,
    Restart,
    ShutDown,
    Screenshot,
    /// The clipboard panel of Windows, like `Win+V`.
    Clipboard,
    Settings,
    SettingsWifi,
    SettingsHotspot,
    SettingsCellular,
    SettingsLocation,
    SettingsKnownNetworks,
    SettingsBluetooth,
    SettingsQuiet,
    SettingsNight,
    SettingsSound,
    SettingsPower,
    /// The Colors page, which has the "Transparency effects" switch.
    SettingsColors,
    Terminal,
    TerminalAdmin,
    TaskManager,
    Explorer,
    Disks,
    Devices,
}

impl Sys {
    /// These close every app, so they take a second press.
    pub fn closes_apps(self) -> bool {
        matches!(self, Self::SignOut | Self::Restart | Self::ShutDown)
    }
}

/// A change in the Control Center.
#[derive(Clone, Debug, PartialEq)]
pub enum Set {
    Wifi(bool),
    Mobile(bool),
    Hotspot(bool),
    HotspotKey(u64),
    Bluetooth(bool),
    /// Turn every radio off and remember which were on, to turn exactly those on again.
    Airplane(bool),
    /// Connect to a network. Without a password when the network is open or Windows keeps it. The answer is
    /// [`Event::WifiTried`].
    WifiJoin(String, Option<Secret>),
    WifiLeave,
    BtConnect(String, bool),
    Pairing(crate::bluetooth::Command),
    Brightness(MonitorId, u8),
    Layout(Layout),
    /// Change the refresh rate for now, without saving it in Windows: the picture can go away when the cable is too
    /// slow.
    Rate(MonitorId, u32),
    /// The picture is still there: save the current rate in Windows.
    KeepRate(MonitorId),
    Dark(bool),
    /// The main volume.
    Volume(u8),
    Mute(bool),
    Output(String),
    AppVolume(u64, u8),
    MicVolume(u8),
    MicMute(bool),
    Mode(PowerMode),
    PowerPlan(String),
    Quiet(bool),
    Night(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub enum BarTarget {
    App(String),
    Window(WindowId),
}

/// What the user does in the interface. The screen is in [`Msg::Do`].
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    QuickKey(u8),
    NameShot(String),
    UndoShot,
    Image(snap::Source),
    Resize(snap::Preset),
    Term(crate::term::Cmd),
    HidePill,
    PillEnter,
    PillLeave,
    VoiceEnter,
    VoiceLeave,
    /// Dragging the floating Discord item: `done` is false while moving, true on release.
    VoiceMoved { at: [i32; 2], done: bool },
    /// Put the floating Discord item back on the bar.
    VoiceDock,
    PillClick,
    RevealDownload,
    DismissDownload,
    Voice(crate::discord::Ask),
    /// The pointer entered or left the edge of a screen with an auto-hidden bar, or the bar itself.
    BarNear(bool),
    /// A click on the edge of the screen: the bar comes at once, without waiting.
    BarShow,
    BlankBar(bool),
    Open(Place),
    /// Open it when it is closed, close it when exactly that place is open. For the clusters.
    Toggle(Place),
    /// `Esc`: from a subpage back to the page before, from the first page it closes.
    Back,
    /// A click outside or `Esc` closes the panel.
    Dismiss,
    /// A window of Pilune lost the keyboard, usually because the focus went to another app.
    DismissFocusLost,

    BarNew(BarTarget),
    BarAdmin(BarTarget),
    BarCycle(BarTarget),
    AppClick(String),
    /// A middle click, or "New window".
    AppTask(String, String),
    AppNew(String),
    AppMiddle(String),
    AppPin(String, bool),
    AppClose(String),
    /// Drag a single app icon to another place in the app row.
    AppSort(u64, Sorted),
    OverflowDrop(OverflowDrop),
    /// Hide it from the bar (`true`) or show it again (`false`).
    AppHide(String, bool),
    /// Open the dialog to pick an icon for the app.
    AppPickIcon(String),
    /// Give the app its original icon back.
    AppResetIcon(String),
    /// End the app by force: has to come twice within 3 seconds.
    AppKill(String),
    /// A click on a group icon of the bar: open or close the app row of the group.
    GroupClick(usize),
    /// The pointer is on a group icon of the bar.
    GroupEnter(usize),
    /// The pointer is on an app in the open row of a group.
    GroupAppEnter(String),
    GroupAppLeave,
    GroupPreviewEnter,
    GroupPreviewLeave,
    /// Drag an app in a group row to reorder it, or out of the row to leave the group.
    GroupAppSort(u64, Sorted),
    /// Take an app out of its group (from Settings, or by dragging it out of the group row).
    GroupRemoveApp(usize, String),
    /// Open all the apps of a group.
    GroupOpenAll(usize),
    /// Split a group into single apps on the bar.
    GroupUngroup(usize),
    /// Start renaming a group in its menu.
    GroupRenameStart(usize),
    /// The name of a group is being typed.
    GroupRenameType(String),
    /// Save the name of the group.
    GroupRenameSave,
    WindowClick(WindowId),
    WindowClose(WindowId),
    /// Switch to the workspace with this name.
    Workspace(String),
    /// The pointer moves over the app row, along the width of the screen. `None` when it leaves.
    Dock(Option<i32>),
    DragApp(String),
    DragWindow(WindowId),
    DragAway,
    AppEnter(String),
    AppLeave,
    PreviewEnter,
    PreviewLeave,
    /// The Windows button on the bar.
    StartButton,
    Hot(Hot),

    /// The search box changed.
    StartType(String),
    StartNav(Nav),
    StartGo(start::View),
    StartGrid(bool),
    /// `false` while the edge is still held. No size: back to the default, or to the saved one while held.
    StartSize(u16, u16, bool),
    StartLetter(char),
    /// The pointer is on a result row or a tile. `None` when it leaves.
    StartPick(Option<usize>),
    /// A click on a result row.
    StartRun(usize),
    /// Open or close the right-click menu of an app.
    StartMenu(Option<String>),
    StartPicture(start::Picture),
    StartPin(String, bool),
    /// Hide an app from Start (`true`) or show it again (`false`).
    StartHide(String, bool),
    /// Drag a pinned app from one slot to another.
    StartMove(usize, usize),
    StartSort(usize, Sorted),
    StartFolder(crate::start::Folder),
    AppOpen(String),
    AppVerb(String, Verb),
    RepoOpen(String, RepoIn),
    FileOpen(String),
    FileReveal(String),

    /// A click on a window card in Alt+Tab.
    SwitchHover(Option<WindowId>),
    SwitchClick(WindowId),
    SwitchDesktop,

    /// Open this port in the browser.
    PortOpen(u16),
    /// End the process that holds the port. Has to come twice within 3 seconds.
    PortKill(u16),
    ContainerRun(String, bool),
    /// Open a web address: a pull request, a GitHub page, a server.
    Url(String),
    /// Copy some text, then say "Copied" on the pill.
    Copy(String),
    ClipCopy(u32),
    ClipDrop(u32),
    ClipClear,
    Clip(crate::coding::ClipDo),
    WallSet(String),
    WallRandom,
    WallUndo,
    /// Pick a picture from the PC.
    WallPick,
    /// Choose the folder of the local gallery.
    WallFolder,
    Hook(Tool, bool),
    /// Open the sign-in window of `gh`.
    GitHubLogin,
    Sweep(crate::sweep::Do),
    Sort(crate::sort::Do),
    Widget(widget::Do),
    Settings(settings::Do),

    /// Files are being dragged over the pill (`true`) or left it (`false`).
    ShelfDrag(bool),
    /// A list of file paths was just dropped on the pill.
    ShelfDrop(Vec<String>),
    ShelfOpen(String),
    ShelfSelect { path: String, ctrl: bool, shift: bool },
    ShelfSelectAll,
    PreviewFile(String),
    ClosePreview,
    TogglePreview,
    ShelfReveal(String),
    ShelfRemove(String),
    ShelfClear,
    /// Open or close the right-click menu of a file on the File shelf.
    ShelfMenu(Option<String>),

    Layout(crate::layout::Do),
    Chat(crate::ask::Do),
    Snap(snap::Do),

    Set(Set),
    Awake(Awake),
    /// Restart and shut down have to come twice within 3 seconds.
    Sys(Sys),
    Wifi(wifi::Do),
    Bt(crate::bluetooth::Do),

    /// A click on the status cluster, outside the arrow and the pinned icons.
    StatusClick,
    /// Go to the next keyboard of Windows, like `Win+Space`.
    NextKeyboard,
    /// The steps of the wheel, positive is up.
    Scroll(i32),
    BarWheel(Option<String>, i32, bool, bool),

    TrayClick(TrayId, TrayClick, Rect),
    /// Moving with the keyboard in the panel of tray icons.
    TrayNav(TrayNav),
    /// End the app that owns a tray icon. Has to come twice within 3 seconds.
    TrayHide(String, bool),
    TrayPlace(String, Option<bool>, i8),
    TrayKill(TrayId),
    /// An icon is dropped: `pinned` means on the bar, and `before` is the icon right after that place.
    TrayDrop { id: TrayId, pinned: bool, before: Option<TrayId> },

    AppMedia(String, MediaKey),
    Media(MediaKey),
    /// Drag to this place in the current track, in thousandths.
    Seek(u16),
    Lyric(crate::lyrics::LyricDo),
    /// The pointer entered or left the seek bar.
    SeekNear(bool),
    TreePage(Option<String>),
    TreeAsk(Option<String>),
    TreeCancel,
    TreeConfirm,
    TreeCreate(String),
    AgentClick(String),
    NoticeClick(u32),
    NoticeButton(u32, usize),
    NoticeEdit(usize, String, bool),
    NoticeSelect(usize),
    /// Dismiss a notification without opening its app.
    NoticeClose(u32),
    /// Spreads out the notifications of one app, or puts them back on a stack.
    NoticeStack(String),
    NoticesRead,
    NoticesClear,
    /// Start the selection mode on the Notifications page (with no row selected).
    NoticePickStart,
    /// A row is held: start the selection mode with that row selected.
    NoticeHold(u32),
    /// Select or unselect a row in selection mode.
    NoticePick(u32),
    /// Select all, or none.
    NoticePickAll,
    /// Dismiss the selected rows.
    NoticesPickedClose,
    /// Mark the selected rows as read.
    NoticesPickedRead,
    /// Leave the selection mode.
    NoticePickEnd,
    FocusTodo(u32),
    FocusAnswer(bool),
    FocusBreaks,
    ForgetFocus,
    FocusSite(String),
    FocusApp(String, String),
    FocusResume(bool),
    StartTimer(TimerKind, u32),
    Prompt,
    StopTimer,
    TodoAdd(String),
    TodoToggle(u32),
    TodoRemove(u32),
    PinTodo(TodoPin),
    UnpinTodo,

    ZoneToggle(Zone),
    AutoClean(bool),
    Clean,
    Procs(crate::procs::Do),
    TaskMgr(crate::taskmgr::Do),

    OpenConfig,
    OpenLicenses,
    ShowAllWindows,
    ShowTaskbar,
    Autostart(bool),
    CheckUpdate,
    InstallUpdate,
    /// Ask before [`Action::Quit`] in the panel, or take the question back.
    QuitAsk(bool),
    Quit,
    DrawerBody(crate::data::MonitorId, crate::data::Rect),
    DrawerAppHover(bool),
    DrawerReturn,
    DrawerPickWindow(crate::data::WindowId),
    DrawerOpenApp,
    DrawerRestack,
    AppPageSort(u64, Sorted),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerRefuse {
    Unsupported,
    Recovery,
    Administrator,
    NotResizable,
    Gone,
    MaxPages,
}

#[derive(Clone, Debug)]
pub enum Msg {
    Event(Event),
    Do(MonitorId, Action),
}

/// Why the quota is asked for. The source decides whether it really asks, by the intervals in section 7.1 of the
/// design.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    CardOpened,
    AgentFinished,
    ResetPassed,
    Idle,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    FocusRead(crate::focus::Probe, Vec<String>),
    FocusMinimize(crate::focus::Probe, String),
    Resize(snap::Source,snap::Preset),
    /// Send [`Event::Wake`] again at this time. Replaces the last one, and `None` cancels it.
    Wake(Option<Ms>),
    Activate(WindowId),
    Minimize(WindowId),
    CloseWindow(WindowId),
    FocusWorkspace(String),
    /// Move the window in use to one of Pilune's own workspaces, counted from 0.
    SendToWorkspace(usize),
    LastWorkspace,
    Tile(crate::desks::Tile),
    /// Close every window of an app.
    CloseApp(Vec<WindowId>),
    /// Ask for `IsHungAppWindow` and the right to end by force, for the windows of the app whose menu is open.
    LoadAppTasks(String, Vec<WindowId>),
    RunAppTask(String, Vec<WindowId>, String),
    InspectAppMenu(String, Vec<WindowId>),
    /// End the processes that own the windows of this app.
    ForceKillApp(String, Vec<WindowId>),
    /// Open the dialog to pick an icon file for this app.
    PickAppIcon(String),
    StartPicture(start::Picture),
    /// Open an app by `AppEntry::id`. When it already runs, another window opens.
    Launch(String),
    /// The Start of Windows, for when `win_key` is off.
    OpenStart,
    /// Read the recent projects and files again.
    LoadStart,
    /// Load the icons of these apps. The answer is [`Event::Icons`].
    LoadIcons(Vec<String>),
    /// Search files. The answer is [`Event::Files`] with the same number. A new search replaces the old one.
    FindFiles(u32, String),
    AppVerb(String, Verb),
    OpenRepo(String, RepoIn),
    OpenFile(String),
    /// Open a settings page or tool of Windows by its index in [`crate::windows_pages::PAGES`].
    OpenWindowsPage(usize),
    /// Open a web address in the default browser.
    OpenUrl(String),
    /// Change what has to be read for the place that is open.
    Look(Look),
    /// End the process that holds the port, only when it is still the same process.
    KillPort(u16, u32),
    ContainerRun(String, bool),
    ClipCopy(u32),
    /// Copy it (or its plain text with `plain`), give the focus back and send `Ctrl+V` to the window before.
    ClipPaste { id: u32, plain: bool },
    /// Pin or unpin a text item.
    ClipPin(u32),
    ClipDrop(u32),
    /// Bring back an item that was deleted within the last 5 seconds.
    ClipUndo,
    /// Too late to undo: drop the deleted item from memory for good.
    ClipCommitDrop,
    /// Read the full content of an item for its preview. The answer is [`Event::ClipBody`].
    ClipRead(u32),
    ClipClear,
    /// Set the wallpaper of a screen. `None` is every screen.
    WallSet(Option<MonitorId>, String),
    WallRandom(Option<MonitorId>, WallTab),
    WallUndo(Option<MonitorId>),
    WallPick(Option<MonitorId>),
    /// Ask for a folder, answered with [`Event::WallFolder`].
    WallFolder,
    Hook(Tool, bool),
    GitHubLogin,
    /// Read this page of the Control Center. `None` stops it.
    WatchControl(Option<ControlPage>),
    Set(Set),
    /// The widgets on the bar, and the one whose card is open. Only their numbers are read.
    Widgets(Vec<WidgetId>, Option<WidgetId>),
    Sweep(crate::sweep::Ask),
    Sort(crate::sort::Ask),
    Widget(widget::Ask),
    Settings(settings::Ask),
    Discord(crate::discord::Ask),
    /// Discord left the bar: shell should read the pointer and answer with [`Action::VoiceMoved`].
    VoiceFloat,
    ShelfAdd(Vec<String>),
    ShelfRemove(String),
    ShelfClear,
    ShelfRefresh,
    ShelfHidden,
    PreviewFile(u64, String),
    Layout(crate::layout::Ask),
    Chat(Option<crate::ask::Request>),
    Prompt,
    Snap(snap::Ask),
    /// Open the folder of a file with the file selected.
    RevealFile(String),
    FetchLyrics(TrackKey),
    CancelLyrics,
    /// Find and load the animated album cover of the current track (`None` cancels a request that waits).
    FetchArtwork(Option<ArtKey>),
    /// Keep the PC and the screen from going to sleep.
    KeepAwake(bool),
    Sys(Sys),
    SetVolume(u8),
    WheelApp(String, Vec<WindowId>, i32),
    ChargeTime(u64),
    WheelLight(MonitorId, i32),
    NextKeyboard,
    TrayClick(TrayId, TrayClick, Rect),
    /// End the app that owns a tray icon: ask its windows to close first, and end the process when it still runs after
    /// 2 seconds.
    KillTray(TrayId),
    AppMedia(String, MediaKey),
    Media(MediaKey),
    /// Jump to this place in the current track.
    Seek(Ms),
    /// Read the password of the connected Wi-Fi network. The answer is [`Event::WifiKey`].
    WifiKey,
    /// Copy a sign-in code or password without the clipboard history. The answer is [`Event::Copied`].
    CopyText(String),
    /// A normal copy, for example the result of a calculation.
    Copy(String),
    TreeCounts(Vec<String>),
    Trees(u64, Option<String>, TreeJob),
    OpenAgent(String),
    /// Open the app that sent a notification, then dismiss it in Windows.
    OpenNotice(u32),
    InvokeNotice(Box<Notice>, usize, Vec<String>),
    /// Dismiss a notification in Windows. `None` dismisses all of them.
    CloseNotice(Option<u32>),
    RefreshQuota(Why),
    /// Start reading the details for this tile. `None` stops it.
    WatchDetail(Option<Tab>),
    Procs(crate::procs::Ask),
    TaskMgr(crate::taskmgr::Ask),
    Clean(Vec<Zone>),
    /// Play a sound when a timer ends.
    Chime,
    Save(Box<Saved>),
    EditConfig(Edit),
    OpenConfig,
    OpenLicenses,
    ShowAllWindows,
    ShowTaskbar,
    SetAutostart(bool),
    CheckUpdate,
    InstallUpdate,
    DrawerDock(crate::data::WindowId),
    DrawerPlace {
        window: crate::data::WindowId,
        monitor: crate::data::MonitorId,
        rect: crate::data::Rect,
    },
    DrawerHide(crate::data::WindowId),
    DrawerRelease { window: crate::data::WindowId, at_cursor: bool },
    DrawerReleaseAll,
    Quit,
}
