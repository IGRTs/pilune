//! The Settings window: which page is open, and changing each key of the configuration file.
//!
//! Changes go through [`Edit`]: they are written to the file, and the new configuration comes back as
//! [`crate::msg::Event::Config`]. So editing by hand and editing in this window give the same result.

use crate::app::{App, Open};
use crate::color::Color;
pub use crate::config::BarZone as Zone;
use crate::config::{Edit, Value};
use crate::data::{MonitorId, Ms, Tool, WallAsk, WallTab};
use crate::look::{self, CATALOG_PREFIX, CUSTOM_PREFIX, CatalogEntry, Corners, CustomTheme, GlassTune, Material, WALLPAPER_ID};
use crate::msg::{Action, Effect, Menu, Place, Sorted};
use crate::pill::FEEDBACK_MS;
use crate::widget::{self, Group, Info, WidgetId, find_tile, intern, zones};

pub mod nav;
pub mod rows;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tab {
    Hello,
    #[default]
    Bar,
    Apps,
    Widgets,
    Status,
    Pill,
    Tiles,
    Music,
    Look,
    Glass,
    Text,
    Walls,
    Alerts,
    Focus,
    Start,
    Switch,
    Keys,
    Capture,
    Terminal,
    Clock,
    Calendar,
    Mail,
    Weather,
    Memory,
    Sort,
    Downloads,
    Ai,
    Chat,
    Developer,
    Plugins,
    Language,
    Startup,
    Displays,
    Privacy,
    Backup,
    About,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShortcutRecording {
    modifiers: Vec<u16>,
    main: Option<(u16, String)>,
    invalid: bool,
}

impl ShortcutRecording {
    fn modifier(vk: u16) -> Option<&'static str> {
        match vk {
            0x5B | 0x5C => Some("Win"),
            0x11 | 0xA2 | 0xA3 => Some("Ctrl"),
            0x12 | 0xA4 | 0xA5 => Some("Alt"),
            0x10 | 0xA0 | 0xA1 => Some("Shift"),
            _ => None,
        }
    }

    pub fn label(&self) -> String {
        if let Some((_, chord)) = &self.main { return chord.clone(); }
        if self.invalid { return crate::t!("Thử tổ hợp phím khác", "Try another shortcut").into(); }
        ["Win", "Ctrl", "Alt", "Shift"].into_iter()
            .filter(|&name| self.modifiers.iter().any(|&vk| Self::modifier(vk) == Some(name)))
            .collect::<Vec<_>>().join("+")
    }

    pub fn key(&mut self, vk: u16, down: bool) -> Option<String> {
        // Freeze the chord until its main key comes up, even if a modifier comes up first.
        if let Some((key, chord)) = &self.main {
            return (!down && *key == vk).then(|| chord.clone());
        }
        if Self::modifier(vk).is_some() {
            self.invalid = false;
            self.modifiers.retain(|&held| held != vk);
            if down { self.modifiers.push(vk); }
        } else if down {
            self.invalid = false;
            let name = match vk {
                0x30..=0x39 | 0x41..=0x5A => char::from(vk as u8).to_string(),
                0x70..=0x87 => format!("F{}", vk - 0x6F),
                0x2C => "PrintScreen".into(),
                0x2D => "Insert".into(),
                0x2E => "Delete".into(),
                0x24 => "Home".into(),
                0x23 => "End".into(),
                0x20 => "Space".into(),
                _ => { self.invalid = true; return None; }
            };
            let mut chord = self.label();
            if !chord.is_empty() { chord.push('+'); }
            chord.push_str(&name);
            if crate::snap::parse_shortcut(&chord).is_some() {
                self.main = Some((vk, chord));
            } else {
                self.invalid = true;
            }
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub glaze: Option<Option<crate::glaze::Import>>,
    pub release_notes: bool,
    pub recording: Option<ShortcutRecording>,
    pub page_undo: Option<crate::config::page::PageReset>,
    pub advanced: bool,
    pub reset: Option<bool>,
    pub display: usize,
    pub monitor: MonitorId,
    pub tab: Tab,
    /// The first run: the Overview page also has a Done button.
    pub hello: bool,
    /// The last change of page went back, so the new page enters from the left.
    pub back: bool,
    /// The group filter and the search text in the widget store.
    pub group: Option<Group>,
    pub query: String,
    /// The cluster selected in the model of the bar.
    pub picked: Option<WidgetId>,
    /// The plugin whose details are shown.
    pub plugin: Option<WidgetId>,
    pub show_key: bool,
    pub plugin_form: PluginForm,
    /// Keeps only the sequence number of the clipboard, never a key the user did not agree to.
    pub key_watch: Option<u32>,
    pub key_offer: Option<u32>,
    /// The box being typed in, its text, and how often a box was opened, so it knows when to take new text.
    pub editing: Option<Slot>,
    pub text: String,
    pub turn: u32,
    pub mail: mail::Wizard,
    pub discord: discord::Wizard,
    /// When the small pill that previews the motion shrinks back to its resting size.
    pub motion_pulse_until: Option<Ms>,
    pub wheel_preview: Option<u8>,
    pub background_opacity: Option<u8>,
    pub app_position: Option<u8>,
    pub icon_spacing: Option<u8>,
    pub bar_size: Option<(bool, u8)>,
    pub side_width: Option<u8>,
    pub bar_style: Option<(bool, u8)>,
    pub bar_radius: Option<u8>,
    pub bar_side: Option<u8>,
    /// The row with the two gap sliders is open.
    pub spacing: bool,
    pub switch_slider: Option<(bool, u8)>,
    pub window: Option<(f32, f32)>,
    /// The text in the "Find a setting" box at the top of the left column.
    pub find: String,
    /// The row of settings that a search result just jumped to, which lights up once.
    pub highlight: Option<String>,
    pub highlight_until: Option<Ms>,
    /// The result of exporting or importing a `.pilune` configuration file (`true` for an error).
    pub io_note: Option<(String, bool)>,
    pub diagnostics_note: Option<&'static str>,
    /// The Bar and Pill pages: the arranging part is open (`false` is "Style").
    pub arrange: bool,
    /// Right column lists apps to add as pill pages.
    pub app_pick: bool,
    pub delete_page: bool,
    /// The tile that was just added, or picked on the real pill, so the model of the pill scrolls to it.
    pub pill_reveal: Option<(WidgetId, u32)>,
    /// The list of CLI models on the Ask AI page.
    pub cli_models_open: bool,
    pub cli_models_loading: bool,
    pub cli_models: Vec<String>,
    pub cli_models_hits: Vec<usize>,
    pub cli_models_query: String,
    pub cli_models_err: Option<String>,
    pub cli_model_err: Option<&'static str>,
    pub cli_setup: Option<(crate::config::Provider, crate::ask::Setup)>,
    pub cli_setup_ask: bool,
    /// The Theme library (loaded only when it opens, and dropped as soon as it closes).
    pub catalog_open: bool,
    pub mcp: Option<Result<crate::mcp::Store, &'static str>>,
    pub mcp_import: Option<Vec<crate::mcp::ImportRow>>,
    pub mcp_import_open: bool,
    pub mcp_request: Option<u64>,
    pub mcp_err: Option<&'static str>,
    pub mcp_draft: McpDraft,
    pub mcp_remove_ask: Option<String>,
    pub mcp_pending_profile: Option<String>,

    pub catalog: Option<Vec<CatalogEntry>>,
    pub catalog_hits: Vec<usize>,
    pub catalog_query: String,
    pub catalog_roll: crate::roll::Roll,
    /// The list of background materials is open.
    pub material_menu: bool,
    /// The list of languages is open.
    pub language_menu: bool,
    /// The list of fonts, while it is open.
    pub fonts: Option<FontMenu>,
    /// The list of actions for clicks on an empty space is open (`Some(false)` double click, `Some(true)` middle
    /// click).
    pub blank_menu: Option<bool>,
    pub pad_menu: Option<&'static str>,
    pub pad_preview: Option<&'static str>,
    /// The result of copying or pasting a theme share code (`true` is an error).
    pub share_note: Option<(String, bool)>,
    /// The theme of the user that waits for a second click within 4 seconds to be deleted.
    pub delete_theme_confirm: Option<(String, Ms)>,
    /// The picture library on the Wallpaper page, and the screen that gets the picture (`None` is all of them).
    pub wall: WallTab,
    pub wall_on: Option<MonitorId>,
}

/// The draft stays on this page only. A key that was not checked does not get into the configuration.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PluginForm {
    pub draft: std::collections::BTreeMap<String, String>,
    pub checking: Option<Ms>,
    pub result: Option<Result<String, String>>,
}

/// The draft for adding an MCP server. Secret values are not printed to the log.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct McpDraft {
    pub add_open: bool,
    pub name: String,
    pub endpoint: String,
    pub secret_names: Vec<String>,
    pub secrets: std::collections::BTreeMap<String, crate::data::Secret>,
    pub name_err: Option<&'static str>,
    pub endpoint_err: Option<&'static str>,
    pub secret_err: Option<(usize, &'static str)>,
}

impl std::fmt::Debug for McpDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpDraft")
            .field("add_open", &self.add_open)
            .field("secret_names", &self.secret_names)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct PluginCheck {
    pub use_session: bool,
    pub id: WidgetId,
    pub turn: Ms,
    pub public: std::collections::BTreeMap<String, String>,
    pub secrets: std::collections::BTreeMap<String, String>,
}

// The draft has both public fields and keys. No values are printed in diagnostics.
impl std::fmt::Debug for PluginForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginForm").field("checking", &self.checking).finish_non_exhaustive()
    }
}

impl std::fmt::Debug for PluginCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginCheck").field("id", &self.id).field("turn", &self.turn).finish_non_exhaustive()
    }
}

impl Settings {
    /// The pictures the Wallpaper page needs.
    pub fn wall_ask(&self) -> WallAsk {
        WallAsk { tab: self.wall, big: true }
    }

    pub fn stage_field(&mut self, key: &str, text: &str) {
        let Some(id) = self.plugin else { return };
        let value = crate::plugin::clean_input(id, key, text);
        self.plugin_form.draft.insert(key.into(), value);
        self.plugin_form.result = None;
        self.text.clear();
        self.editing = None;
    }
}

/// The color box that is picking a color from the screen with the magnifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeColorSlot {
    Accent,
    Top,
    Deep,
}

/// The theme before the change, for "Undo" within 10 seconds.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeSnapshot {
    pub theme: String,
    pub material: Material,
    pub glass: bool,
    pub background_top: String,
    pub background_bottom: String,
    pub corners: Corners,
    pub thin_border: bool,
    pub glass_opacity: u8,
    pub glass_tint: u8,
    pub glass_strength: u8,
    pub accent: String,
}

/// The state of the theme Undo button (it goes away by itself after 10 seconds).
#[derive(Clone, Debug, PartialEq)]
pub struct ThemeUndo {
    pub prev: ThemeSnapshot,
    pub until: Ms,
}

/// The time for the theme Undo button: 10 seconds.
pub const THEME_UNDO_MS: Ms = 10_000;
/// The time for the second click that deletes a theme of the user: 4 seconds.
const THEME_DELETE_MS: Ms = 4_000;

pub fn key_matches(hint: &str, text: &str) -> bool {
    let Some(prefix) = hint.strip_suffix('…').or_else(|| hint.strip_suffix("...")) else { return false };
    (3..=32).contains(&prefix.len()) && prefix.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        && text.starts_with(prefix) && (16..=2560).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_graphic())
}

pub mod mail;
pub mod discord;

/// A box to type in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Slot {
    FocusSite,
    FocusApp,
    PageName,
    Engine(Option<usize>),
    /// A section and a key of the configuration file.
    Text(String, String),
    /// Add a line to a list.
    Append(String, String),
    /// Add a server to watch: its name and then its address, with a space between them.
    Site,
    /// Add a calendar: its name and then its ICS address. The address is a secret.
    Calendar,
    /// Find a city for the place of the weather.
    City,
    /// Pick a city for the World clock.
    Zone,
    /// A secret key of a plugin.
    Secret(WidgetId, String),
    /// Save the current theme as a new theme of the user.
    ThemeSaveName,
    /// Rename a theme of the user by its `id`.
    ThemeRename(String),
    /// Type or paste a `pilune-1:…` share code by hand.
    ThemePasteCode,
}

/// The open list of fonts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontMenu {
    /// What is installed in Windows. `None` while it is being read.
    pub installed: Option<Vec<String>>,
    pub query: String,
}

impl FontMenu {
    /// The fonts that match the text, with the two that come with Pilune first.
    pub fn hits(&self) -> Vec<&str> {
        const OWN: [&str; 2] = ["Figtree", "Geist"];
        let wanted = self.query.trim().to_lowercase();
        let installed = self.installed.iter().flatten().map(String::as_str);
        OWN.into_iter()
            .chain(installed.filter(|f| !OWN.iter().any(|own| own.eq_ignore_ascii_case(f))))
            .filter(|f| f.to_lowercase().contains(&wanted))
            .collect()
    }
}

/// A cluster that is being dragged, on the bar itself or in Settings. The order in `config` changes with every step and
/// is written only when it is dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct Sorting {
    pub id: WidgetId,
    /// The screen whose bar is being dragged on. `None` is a drag in Settings.
    pub bar: Option<MonitorId>,
    /// Out of the row: letting go removes the cluster.
    pub away: bool,
    /// The order before the drag.
    before: [Vec<String>; 4],
}

/// A part of a cluster that the user can show on the bar or not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Machine(crate::msg::Tab),
    Disk,
    Quota(Tool),
}

impl Part {
    fn key(self) -> &'static str {
        match self {
            Part::Machine(crate::msg::Tab::Gpu) => "gpu",
            Part::Machine(crate::msg::Tab::Ram) => "ram",
            Part::Machine(_) => "cpu",
            Part::Disk => "disk",
            Part::Quota(tool) => tool.key(),
        }
    }
}

/// Which side of the pill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// What can be set on the strip behind the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackdropPart {
    Blur,
    Opacity,
    Saturation,
}

impl BackdropPart {
    pub const ALL: [Self; 3] = [Self::Blur, Self::Opacity, Self::Saturation];

    pub const fn most(self) -> u8 {
        if matches!(self, Self::Saturation) { 200 } else { 100 }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    PreviewGlaze,
    FinishGlaze(bool),
    ReleaseNotes(bool),
    RecordShortcut,
    ShortcutKey { vk: u16, down: bool },
    CancelShortcut,
    McpRetry,
    McpImport,
    McpAddOpen,
    McpAddCancel,
    McpAddSecret,
    McpAddSave,
    McpRemoveServer(String),
    McpRemoveServerConfirm(String),
    McpToggle(String),
    McpProfilePick(String),
    McpProfileNew,
    McpProfileRename,
    McpProfileDelete,
    McpImportAdd(crate::mcp::McpCli, String),
    Reset(Option<bool>),
    ResetPage,
    UndoPage,
    UndoChange(crate::config::page::Change),
    Advanced,
    ConfirmReset,
    Display(usize),
    /// Open the window at this page, or change the page when it is already open.
    Open(Tab),
    Close,
    Group(Option<Group>),
    Plugin(Option<WidgetId>),
    Put(String, String, Value),
    /// Remove a line from a list.
    Remove(String, String, String),
    RemoveSite(String),
    RemoveCalendar(String),
    Mail(mail::Do),
    Discord(discord::Do),
    /// Put it on the bar, or take it off with `None`.
    Place(WidgetId, Option<Side>),
    /// Move a cluster to one of the four places.
    Zone(WidgetId, Zone),
    /// Show or hide a part of a cluster on the bar. The last part that is left cannot be hidden.
    Part(WidgetId, Part),
    /// A step in dragging the cluster with this `id`. The mark can be another cluster, or the empty space of
    /// [`zone_mark`].
    Sort { id: u64, step: Sorted, bar: bool },
    /// Add a tile to the end of the main panel of the pill, or remove it.
    Tile(WidgetId, bool),
    PillPage(usize),
    AddPage(bool),
    /// Add a pill page that holds this app (`app:<id>`).
    AddAppPage(String),
    /// Open the app list in the pill Arrange editor.
    AppPages,
    DeletePage(bool),
    /// A step in dragging the tile with this `id` in the main panel, on the real pill or in Settings.
    TileSort { id: u64, step: Sorted },
    /// Open the Pill page with this tile selected.
    Tiles(Option<WidgetId>),
    /// Switch between "Style" (`false`) and arranging (`true`) on the Bar or Pill page.
    Arrange(bool),
    /// Open the widget store of the bar.
    Widgets,
    /// The text in the widget search box.
    Query(String),
    /// Select a cluster in the model of the bar, or a tile on the Pill page.
    Pick(Option<WidgetId>),
    Edit(Option<Slot>),
    /// The text in the box changed.
    Typing(String),
    /// Enter in the box being typed in.
    Typed(String),
    /// Save the text that is in the box.
    Save,
    /// `Esc`: stop typing, leave the details, and only then close the window.
    Escape,
    Minimize,
    /// Fill the screen, or go back.
    Maximize,
    Tool(Tool, bool),
    PluginFolder,
    PluginReload,
    Account(WidgetId, Account),
    ToggleKey,
    CheckPlugin,
    UseSession,
    KeyPage,
    UseKey,
    SkipKey,
    /// Delete the stored key of a plugin.
    Forget(WidgetId, String),
    /// Play the small pill that previews the motion on the Appearance page again.
    PreviewMotion,
    PreviewWheel(i32),
    StatusIcon(&'static str),
    BackgroundOpacity(u8),
    AppPosition(u8),
    IconSpacing(u8),
    BarSize(bool, u8),
    SideWidth(u8),
    BarStyle(bool, u8),
    BarRadius(u8),
    BarSide(u8),
    ToggleSpacing,
    SwitchSlider(bool, u8),
    FinishSize,
    /// The text in the "Find a setting" box in the left column.
    Find(String),
    /// A click on a search result: jump to its page and light up the row once.
    Jump { tab: Tab, row: String },
    CopyDiagnostics,
    /// Export the configuration to a `.pilune` file.
    ExportConfig,
    /// Import the configuration from a `.pilune` file.
    ImportConfig,
    /// Delete the whole cache of animated album covers.
    ClearArtworkCache,
    /// Pick a built-in theme, one from the library (`store:<id>`) or one of the user (`custom:<id>`).
    PickTheme(String),
    /// Undo to the theme before, within 10 seconds.
    UndoTheme,
    /// Open or close the list of background materials.
    ToggleMaterialMenu,
    /// Open or close the list of languages.
    ToggleLanguageMenu,
    /// Open or close the list of fonts.
    ToggleFontMenu,
    /// Filter the open list of fonts.
    FontQuery(String),
    /// Open or close the list of actions for clicks on an empty space (`false` double click, `true` middle click).
    ToggleBlankMenu(bool),
    PadMenu(&'static str),
    PadPreview(Option<&'static str>),
    WindowsTouchpad,
    /// Change the action for clicks on an empty space (`false` double click, `true` middle click) and close the list.
    SetBlank(bool, crate::config::BlankAction),
    SetBrightness(crate::look::Brightness),
    /// Change the background material (independent of the theme).
    SetMaterial(Material),
    /// Set the three Frosted glass sliders (`0..=100`).
    SetGlass { blur: Option<u8>, opacity: Option<u8>, tint: Option<u8> },
    /// How strong one part of the strip behind the bar is.
    Backdrop(BackdropPart, u8),
    /// How strong the colour of the wallpaper is, 0–200.
    WallpaperStrength(u8),
    /// Set the three Frosted glass sliders back to their defaults.
    ResetGlass,
    /// Change how round the corners of frames are.
    SetCorners(Corners),
    /// Turn the thin 1 px outline around floating frames on or off.
    SetThinBorder(bool),
    /// Open the tool that picks a color from the screen for the accent / top background / bottom background.
    PickThemeColor(ThemeColorSlot),
    /// Take the color that was just picked from the screen (`None` after Esc).
    ApplyPickedColor(ThemeColorSlot, Option<Color>),
    /// Clear the top/bottom background colors of the user, to go back to those of the theme.
    ResetThemeColors,
    /// Open or close the Theme library (closing it gives its memory back at once).
    CatalogOpen(bool),
    WallTab(WallTab),
    WallOn(Option<MonitorId>),
    /// An `Action::Wall*` for the selected screen.
    Wall(Box<Action>),
    /// Search the Theme library by name or author.
    CatalogQuery(String),
    /// Scroll the virtual list of the Theme library.
    CatalogRoll(crate::roll::Do),
    /// Duplicate a theme of the user.
    DuplicateTheme(String),
    /// Delete a theme of the user (click twice).
    DeleteTheme(String),
    /// Copy the `pilune-1:…` share code to the clipboard.
    CopyThemeCode,
    /// Read a share code from the clipboard and use it.
    PasteThemeCode,
    /// Use a share code (from the clipboard or the text box).
    ApplyShareCode(String),
    /// Open the list of models of the current CLI source.
    CliModelsLoad,
    /// Filter the open list of models.
    CliModelsQuery(String),
    /// Open the question whether to install the CLI and sign in.
    CliSetupAsk,
    CliSetupCancel,
    /// It was confirmed: install it when it is missing (or install Node.js), then sign in when needed.
    CliSetupRun,
    /// Sign in to a CLI that is installed but not signed in.
    CliSignIn,
    /// Check the CLI again.
    CliSetupCheck,
}

/// The result of background work for Settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Data {
    /// With the source that was asked, so a late result is not shown for another source.
    CliModels(crate::config::Provider, Result<Vec<String>, String>),
    CliSetup(crate::config::Provider, CliSetupJob, crate::ask::Setup),
    /// The fonts installed in Windows.
    Fonts(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Account {
    Login,
    Cancel,
    Logout,
}

/// Work for `platform`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    PreviewGlaze,
    Mcp(u64, McpJob),
    Reset(bool),
    Mail(u64, mail::Job),
    CancelMail(u64),
    DiscordSignIn(u64, String, bool),
    CancelDiscordSignIn(u64),
    DiscordForget(String),
    /// Put it into the Credential Manager. Empty deletes it.
    Secret(String, String, String),
    CheckPlugin(Box<PluginCheck>),
    Account(WidgetId, Account),
    KeyPage,
    UseKey,
    Folder,
    Reload,
    Minimize,
    /// Fill the screen, or go back.
    Maximize,
    CopyDiagnostics,
    ExportConfig,
    ImportConfig,
    ClearArtworkCache,
    /// Write `%APPDATA%\Pilune\themes.toml` on a background thread.
    SaveThemes(String),
    /// Open the screen color picker that is already there, for a color box of the theme.
    PickColor(ThemeColorSlot),
    /// Read the text on the clipboard to paste a theme share code.
    PasteThemeCode,
    /// Read the names of the fonts installed in Windows.
    ListFonts,
    /// Run `--list-models` (or use the fixed list) for a CLI source.
    ListCliModels(crate::config::Provider),
    /// Install or check Cursor CLI / Command Code.
    CliSetup(crate::config::Provider, CliSetupJob),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CliSetupJob {
    Check,
    Install,
    /// Install Node.js and then the tool.
    InstallNode,
    SignIn,
}

fn close_cli_models(s: &mut Settings) {
    s.cli_models_open = false;
    s.cli_models_loading = false;
    s.cli_models.clear();
    s.cli_models_hits.clear();
    s.cli_models_query.clear();
    s.cli_models_err = None;
}

fn close_cli_setup(s: &mut Settings) {
    s.cli_setup_ask = false;
}

fn cli_setup_running(s: &Settings) -> bool {
    s.cli_setup.as_ref().is_some_and(|(_, st)| {
        matches!(
            st,
            crate::ask::Setup::Checking | crate::ask::Setup::Installing | crate::ask::Setup::SigningIn
        )
    })
}

fn cli_setup_maybe_check(app: &mut App, provider: crate::config::Provider, fx: &mut Vec<Effect>) {
    use crate::config::Provider;
    if !app.config.chat.enabled || !matches!(provider, Provider::Cursor | Provider::CommandCode) {
        return;
    }
    let Some(s) = &mut app.settings else { return };
    if cli_setup_running(s) && s.cli_setup.is_some_and(|(p, _)| p == provider) {
        return;
    }
    close_cli_setup(s);
    s.cli_setup = Some((provider, crate::ask::Setup::Checking));
    fx.push(Effect::Settings(Ask::CliSetup(provider, CliSetupJob::Check)));
}

fn cli_models_hits(models: &[String], query: &str) -> Vec<usize> {
    let q = query.trim().to_ascii_lowercase();
    models
        .iter()
        .enumerate()
        .filter(|(_, m)| q.is_empty() || m.to_ascii_lowercase().contains(&q))
        .map(|(i, _)| i)
        .take(8)
        .collect()
}

pub(crate) fn event(app: &mut App, data: Data) -> Vec<Effect> {
    let now = app.config.chat.provider;
    let Some(s) = &mut app.settings else { return vec![] };
    let mut fx = vec![];
    match data {
        Data::Fonts(list) => {
            if let Some(menu) = &mut s.fonts {
                menu.installed = Some(list);
                // So the list comes with the font in use in sight.
                s.turn = s.turn.wrapping_add(1);
            }
        }
        Data::CliModels(source, _) if source != now || !s.cli_models_loading => {}
        Data::CliModels(_, res) => {
            s.cli_models_loading = false;
            match res {
                Ok(list) => {
                    s.cli_models = list.into_iter().take(400).collect();
                    s.cli_models_err = None;
                    s.cli_models_hits = cli_models_hits(&s.cli_models, &s.cli_models_query);
                }
                Err(e) => {
                    s.cli_models.clear();
                    s.cli_models_hits.clear();
                    s.cli_models_err = Some(e);
                }
            }
        }
        Data::CliSetup(source, job, setup) => {
            use crate::ask::Setup;
            let install = matches!(job, CliSetupJob::Install | CliSetupJob::InstallNode);
            let waiting = match job {
                CliSetupJob::Check => Setup::Checking,
                CliSetupJob::SignIn => Setup::SigningIn,
                _ => Setup::Installing,
            };
            // A late result that nobody waits for any more.
            if s.cli_setup != Some((source, waiting)) {
                return fx;
            }
            if install && setup == Setup::SignedOut {
                s.cli_setup = Some((source, Setup::SigningIn));
                fx.push(Effect::Settings(Ask::CliSetup(source, CliSetupJob::SignIn)));
            } else {
                s.cli_setup = Some((source, setup));
            }
        }
    }
    fx
}

/// Background work for the MCP store on the Ask AI page.
#[derive(Clone, PartialEq, Eq)]
pub enum McpJob {
    Load,
    Import,
    Change {
        change: crate::mcp::McpChange,
        secrets: Vec<(String, crate::data::Secret)>,
    },
}

impl std::fmt::Debug for McpJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Load => f.write_str("Load"),
            Self::Import => f.write_str("Import"),
            Self::Change { change, .. } => f.debug_tuple("Change").field(change).finish(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum McpData {
    Mcp(Result<crate::mcp::Store, &'static str>),
    McpImport(Vec<crate::mcp::ImportRow>),
}

fn mcp_request(s: &mut Settings, job: McpJob, fx: &mut Vec<Effect>) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    s.mcp_request = Some(id);
    fx.push(Effect::Settings(Ask::Mcp(id, job)));
}

pub(crate) fn mcp_result(app: &mut App, id: u64, data: McpData, fx: &mut Vec<Effect>) {
    let Some(s) = &mut app.settings else { return };
    if s.tab != Tab::Chat || s.mcp_request != Some(id) { return; }
    s.mcp_request = None;
    s.mcp_err = None;
    match data {
        McpData::Mcp(res) => {
            let pending = s.mcp_pending_profile.take();
            match res {
                Ok(store) => {
                    s.mcp = Some(Ok(store));
                    if let Some(name) = pending {
                        put(fx, "chat", "mcp_profile", Value::Text(name));
                    }
                }
                // What was read before is still right: this change must not be written.
                Err(e) if matches!(s.mcp, Some(Ok(_))) => s.mcp_err = Some(e),
                Err(e) => s.mcp = Some(Err(e)),
            }
        }
        McpData::McpImport(rows) => {
            s.mcp_import = Some(rows);
        }
    }
}

fn close_mcp_draft(s: &mut Settings) {
    s.mcp_draft = McpDraft::default();
    s.mcp_import_open = false;
    s.mcp_import = None;
    s.mcp_remove_ask = None;
}

fn mcp_store_ok(s: &Settings) -> bool {
    matches!(s.mcp, Some(Ok(_)))
}

/// Try the change on the copy shown here first, to tell about an error at once without touching anything. The
/// background thread does it again on the real file.
fn mcp_push(
    fx: &mut Vec<Effect>,
    change: crate::mcp::McpChange,
    secrets: Vec<(String, crate::data::Secret)>,
    s: &mut Settings,
) -> bool {
    s.mcp_err = None;
    let Some(Ok(store)) = &s.mcp else { return false };
    if s.mcp_request.is_some() {
        return false;
    }
    if !matches!(change, crate::mcp::McpChange::Import { .. })
        && let Err(e) = crate::mcp::apply_change(store.clone(), &change)
    {
        s.mcp_err = Some(e);
        return false;
    }
    mcp_request(s, McpJob::Change { change, secrets }, fx);
    true
}

/// The marks at the end of the left side (next to the pill) and of the right side, for when that side has no clusters
/// left.
pub const LEFT_END: u64 = 0;
pub const RIGHT_END: u64 = 1;
/// The empty places at the screen edges.
pub const LEFT_EDGE: u64 = 2;
pub const RIGHT_EDGE: u64 = 3;

/// The drop mark of a place that has nothing in it.
pub fn zone_mark(zone: Zone) -> u64 {
    match zone {
        Zone::LeftEdge => LEFT_EDGE,
        Zone::Left => LEFT_END,
        Zone::Right => RIGHT_END,
        Zone::RightEdge => RIGHT_EDGE,
    }
}

pub fn zone_name(zone: Zone) -> &'static str {
    match zone {
        Zone::LeftEdge => crate::t!("Mép trái", "Far left"),
        Zone::Left => crate::t!("Trái pill", "Left of pill"),
        Zone::Right => crate::t!("Phải pill", "Right of pill"),
        Zone::RightEdge => crate::t!("Mép phải", "Far right"),
    }
}
/// The name of the status cluster in `[bar]`. When it is in neither `left` nor `right`, it is in the right corner by
/// default.
pub const STATUS_ID: WidgetId = "status";
/// The date, the time and the weather while the pill shows something else. When no list has it, it stands right beside the
/// pill.
pub const CLOCK_ID: WidgetId = "date_time";

pub const MAX_SIDE_GAP: u8 = 64;

/// The row that opens to the gap sliders. A search that lands on it opens it.
pub fn spacing_name() -> &'static str {
    crate::t!("Độ rộng giãn cách", "Spacing")
}

pub const STATUS_ICONS: crate::lang::Table<(&'static str, &'static str)> = crate::lang::table!(label, [
    ("input", label("Bộ gõ", "Input")), ("wifi", "Wi-Fi"), ("sound", label("Loa", "Sound")), ("battery", label("Pin", "Battery")),
    ("battery_percent", label("Phần trăm pin", "Battery percent")), ("date", label("Ngày", "Date")), ("time", label("Giờ", "Time")), ("tray", label("Mũi tên khay", "Tray arrow")),
]);

/// The number of a cluster, used to drag it to another place.
pub fn code(id: &str) -> u64 {
    id.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)) | 2
}

/// The section with the secrets of the calendars, used as the plugin name when they are stored.
pub const CALENDARS: &str = "calendar";
/// The owner in the Credential Manager for the app passwords of the mailboxes.
pub const MAIL: &str = "mail";
pub const DISCORD: &str = "discord";

impl App {
    /// Which side of the pill this cluster is on.
    pub fn side_of(&self, id: &str) -> Option<Side> {
        self.config.bar.zone_of(id).map(|zone| match zone {
            Zone::LeftEdge | Zone::Left => Side::Left,
            Zone::Right | Zone::RightEdge => Side::Right,
        })
    }

    /// Where a cluster stands. The status cluster is at the right edge unless it was moved.
    pub fn zone_of(&self, id: &str) -> Option<Zone> {
        self.config.bar.zone_of(id).or_else(|| (id == STATUS_ID).then_some(Zone::RightEdge))
    }

    pub fn bar_style(&self, gap: bool) -> u8 {
        let saved = if gap { self.config.bar.gap } else { self.config.bar.shadow };
        self.settings.as_ref().and_then(|s| s.bar_style).filter(|v| v.0 == gap)
            .map_or(saved, |v| v.1).min(if gap { 24 } else { 100 })
    }

    pub fn bar_side_gap(&self) -> f32 {
        let draft = self.settings.as_ref().and_then(|s| s.bar_side);
        f32::from(draft.unwrap_or(self.config.bar.side_gap).min(MAX_SIDE_GAP))
    }

    /// Corner radius of the clusters, at most half their height.
    pub fn bar_radius(&self) -> f32 {
        let saved = self.config.bar.radius;
        let radius = self.settings.as_ref().and_then(|s| s.bar_radius).unwrap_or(saved);
        f32::from(radius).min(self.bar_height() * 0.5)
    }

    pub fn app_alignment(&self) -> Option<crate::config::AppAlignment> {
        self.settings.as_ref().and_then(|s| s.app_position).map(crate::config::AppAlignment::At).or(self.config.bar.app_alignment)
    }

    pub fn background_opacity(&self) -> u8 {
        self.settings.as_ref().and_then(|s| s.background_opacity).unwrap_or(self.config.bar.background_opacity)
    }

    // Keep each app target at least 28 px wide without rewriting the saved gap when icons shrink.
    pub fn min_icon_spacing(&self) -> u8 {
        28u8.saturating_sub(self.bar_icon() as u8).max(crate::config::MIN_ICON_SPACING)
    }

    pub fn icon_spacing(&self) -> u8 {
        self.settings.as_ref().and_then(|s| s.icon_spacing).unwrap_or(self.config.bar.icon_spacing)
            .clamp(self.min_icon_spacing(), crate::config::MAX_ICON_SPACING)
    }

    pub fn bar_size(&self, height: bool) -> u8 {
        let bar = &self.config.bar;
        let saved = if height { bar.height } else { bar.icon_size };
        self.settings.as_ref().and_then(|s| s.bar_size)
            .filter(|&(h, _)| h == height).map_or(saved, |(_, v)| v)
    }

    pub fn side_width(&self) -> u8 {
        self.settings.as_ref().and_then(|s| s.side_width).unwrap_or(self.config.bar.width)
    }

    pub fn bar_height(&self) -> f32 {
        f32::from(self.bar_size(true)) - if self.config.pill.shape == crate::config::Shape::Notch { 2. } else { 0. }
    }

    pub fn bar_icon(&self) -> f32 {
        f32::from(self.bar_size(false)).min(self.bar_height() - 6.)
    }

    /// Record only direct control edits, never side effects of an account,
    /// theme, import, or another multi-field operation.
    pub(crate) fn settings_action(&mut self, mon: MonitorId, what: Do, fx: &mut Vec<Effect>) {
        let record = self.settings.is_some() && matches!(what, Do::Put(..) | Do::FinishSize);
        let start = fx.len();
        self.settings_do(mon, what, fx);
        if record {
            for effect in &mut fx[start..] {
                if let Effect::EditConfig(Edit::Put(section, key, value)) = effect
                    && let Some(change) = crate::config::page::Change::new(section, key, value)
                {
                    self.recent_settings.retain(|old| old.field != change.field);
                    self.recent_settings.insert(0, change.clone());
                    self.recent_settings.truncate(5);
                    *effect = Effect::EditConfig(Edit::Change(change, false));
                }
            }
        }
    }

    pub(crate) fn settings_do(&mut self, mon: MonitorId, what: Do, fx: &mut Vec<Effect>) {
        if !matches!(what, Do::ShortcutKey { .. }) && let Some(s) = &mut self.settings {
            let recording = s.recording.take();
            if recording.is_some() && matches!(what, Do::Escape) { return; }
        }
        if matches!(what, Do::Open(_) | Do::Close | Do::Jump { .. } | Do::Find(_))
            && let Some(s) = &mut self.settings {
            if !matches!(what, Do::Find(_)) {
                close_mcp_draft(s);
            }
            s.pad_menu = None;
            s.pad_preview = None;
            s.reset=None;
            s.cancel_mail(fx);
            s.mail = mail::Wizard::default();
            s.cancel_discord(fx);
            s.discord = discord::Wizard::default();
        }
        match what {
            Do::PreviewGlaze => fx.push(Effect::Settings(Ask::PreviewGlaze)),
            Do::FinishGlaze(apply) => {
                if let Some(Some(plan)) = self.settings.as_mut().and_then(|s| s.glaze.take()) && apply {
                    fx.push(Effect::EditConfig(Edit::Glaze(plan)));
                }
            }
            Do::ReleaseNotes(open) => {
                self.release_hint = false;
                if open {
                    self.settings_do(mon, Do::Open(Tab::About), fx);
                    if let Some(s) = &mut self.settings { s.release_notes = true; }
                }
            }
            Do::Open(tab) => {
                // With a click to another page inside the window, it is already in front.
                self.settings_up = self.settings.is_none() || self.open.is_some();
                self.set_open(None, fx);
                let old = self.settings.take();
                let hello = old.as_ref().is_some_and(|s| s.hello);
                let window = old.as_ref().and_then(|s| s.window);
                let turn = old.as_ref().map_or(0, |s| s.turn.wrapping_add(1));
                self.settings = Some(Settings {
                    monitor: old.as_ref().map_or(mon, |s| s.monitor),
                    back: old.as_ref().is_some_and(|s| tab < s.tab),
                    page_undo: old.filter(|s| s.tab == tab).and_then(|s| s.page_undo),
                    tab,
                    arrange: matches!(tab, Tab::Tiles | Tab::Widgets),
                    hello,
                    window,
                    turn,
                    ..Settings::default()
                });
                if tab == Tab::Chat {
                    self.settings_do(mon, Do::McpRetry, fx);
                }
                if tab == Tab::Sort {
                    self.sort.sync_rule_ids();
                    if self.sort.entries.is_empty() && !self.sort.busy {
                        self.sort_scan(fx);
                    }
                    self.sort_count(fx);
                }
                if tab == Tab::Chat {
                    cli_setup_maybe_check(self, self.config.chat.provider, fx);
                }
            }
            Do::RecordShortcut => {
                if let Some(s) = &mut self.settings && s.tab == Tab::Capture {
                    s.editing = None;
                    s.recording = Some(ShortcutRecording::default());
                }
            }
            Do::CancelShortcut => {}
            Do::ShortcutKey { vk, down } => {
                let Some(s) = &mut self.settings else { return };
                let Some(keys) = &mut s.recording else { return };
                if vk == 0x1B {
                    s.recording = None;
                } else if let Some(chord) = keys.key(vk, down) {
                    s.recording = None;
                    self.settings_do(mon, Do::Put("screenshot".into(), "shortcut".into(), Value::Text(chord)), fx);
                }
            }
            Do::Close => self.settings = None,
            Do::Group(g) => {
                if let Some(s) = &mut self.settings {
                    s.group = g;
                }
            }
            Do::Plugin(id) => {
                // Opened from the widget store or from a menu of the bar, it has to go to the Plugins page first.
                if id.is_some() && (self.open.is_some() || self.settings.as_ref().is_none_or(|s| s.tab != Tab::Plugins)) {
                    self.settings_do(mon, Do::Open(Tab::Plugins), fx);
                }
                if let Some(s) = &mut self.settings {
                    s.back = id.is_none();
                    s.plugin = id;
                    s.plugin_form = PluginForm::default();
                    s.text.clear();
                    s.key_watch = None;
                    s.key_offer = None;
                    s.show_key = false;
                    s.editing = None;
                }
            }
            Do::Put(section, key, value) => {
                if section == "touchpad" && let Some(s) = &mut self.settings {
                    s.pad_menu = None;
                }
                // Change the colors in the configuration right here, so the user and the tests see it at once without
                // waiting for the disk.
                if section == "chat" && key == "provider" && let Some(s) = &mut self.settings {
                    close_mcp_draft(s);
                    s.editing = None;
                    s.text.clear();
                }
                if section == "color"
                    && key == "accent"
                    && let Value::Text(ref t) = value
                {
                    self.config.color.accent = t.clone();
                    self.tint();
                } else if section == "appearance" {
                    match (key.as_str(), &value) {
                        ("background_top", Value::Text(t)) => {
                            self.config.appearance.background_top = t.clone();
                            self.tint();
                        }
                        ("background_bottom", Value::Text(t)) => {
                            self.config.appearance.background_bottom = t.clone();
                            self.tint();
                        }
                        ("glass", Value::Bool(b)) => {
                            self.config.appearance.glass = *b;
                            self.config.appearance.material =
                                if *b { Material::FrostedGlass } else { Material::Wallpaper };
                            self.tint();
                        }
                        // The saved settings carry the new language, so the shell sees the change.
                        ("language", _) => {
                            if let Some(s) = &mut self.settings {
                                s.language_menu = false;
                            }
                        }
                        _ => {}
                    }
                }
                if section == "chat"
                    && (key == "provider"
                        || matches!(
                            key.as_str(),
                            "claude_model" | "codex_model" | "cursor_model" | "command_code_model"
                        ))
                    && let Some(s) = &mut self.settings
                {
                    s.cli_model_err = None;
                    close_cli_models(s);
                }
                // The new configuration has not come yet, so the source just picked is taken from this value.
                let picked = match &value {
                    Value::Text(t) if section == "chat" && key == "provider" => match t.as_str() {
                        "cursor" => Some(crate::config::Provider::Cursor),
                        "command_code" => Some(crate::config::Provider::CommandCode),
                        _ => None,
                    },
                    _ => None,
                };
                let value = if section == "chat"
                    && matches!(
                        key.as_str(),
                        "claude_model" | "codex_model" | "cursor_model" | "command_code_model"
                    )
                    && let Value::Text(t) = value
                {
                    let t = t.trim().to_string();
                    if !t.is_empty()
                        && let Err(e) = crate::ask::valid_cli_model_name(&t)
                    {
                        if let Some(s) = &mut self.settings {
                            s.cli_model_err = Some(e);
                            s.editing = Some(Slot::Text(section, key));
                            s.text = t;
                        }
                        return;
                    }
                    Value::Text(t)
                } else {
                    value
                };
                // The place of the bar is meant for every display. One that was put elsewhere on its own would stay there.
                if section == "bar" && key == "position" && !self.config.bar.screen_edges.is_empty() {
                    put(fx, "bar", "screen_edges", Value::List(vec![]));
                }
                put(fx, &section, &key, value);
                if let Some(provider) = picked {
                    cli_setup_maybe_check(self, provider, fx);
                }
            }
            Do::UndoChange(change) => {
                if let Some(i) = self.recent_settings.iter().position(|item| *item == change) {
                    self.recent_settings.remove(i);
                    fx.push(Effect::EditConfig(Edit::Change(change, true)));
                }
            }
            Do::Remove(section, key, item) => {
                if section == "start" && key == "search_engines" && crate::config::engine(&item).is_some_and(|e| e.2 == self.config.start.web_search) {
                    put(fx, "start", "web_search", Value::Text(crate::config::ENGINES[0].2.into()));
                }
                let mut list = self.list(&section, &key);
                list.retain(|x| *x != item);
                put(fx, &section, &key, Value::List(list));
            }
            Do::RemoveSite(url) => {
                let left = self.config.sites.server.iter().filter(|s| s.url != url).cloned().collect();
                fx.push(Effect::EditConfig(Edit::Sites(left)));
            }
            Do::RemoveCalendar(name) => {
                let mut list = self.config.calendar.sources.clone();
                list.retain(|x| *x != name);
                fx.push(Effect::Settings(Ask::Secret(CALENDARS.into(), name, String::new())));
                put(fx, "calendar", "sources", Value::List(list));
            }
            Do::Mail(action) => {
                if action == mail::Do::Accounts
                    || (action == mail::Do::Add && (self.open.is_some() || self.settings.as_ref().is_none_or(|s| s.tab != Tab::Mail))) {
                    self.settings_do(mon, Do::Open(Tab::Mail), fx);
                }
                if let Some(s) = &mut self.settings {
                    s.mail_do(&self.config.mail, action, fx);
                }
            }
            Do::Discord(action) => {
                if let Some(s) = &mut self.settings {
                    s.discord_do(&self.config.discord, &mut self.config.bar, action, fx);
                }
            }
            Do::Place(id, side) => {
                if matches!(self.open, Some(Open { place: Place::Menu(Menu::Cluster(_)), .. })) {
                    self.set_open(None, fx);
                }
                let c = &mut self.config.bar;
                c.take(id);
                match side {
                    // A new cluster goes to the outer end, not between the clusters the eye is used to.
                    Some(Side::Left) => c.left.insert(0, id.into()),
                    Some(Side::Right) => c.right.push(id.into()),
                    None => {}
                }
                self.put_bar(fx);
            }
            Do::Zone(id, zone) => {
                if matches!(self.open, Some(Open { place: Place::Menu(Menu::Cluster(_)), .. })) {
                    self.set_open(None, fx);
                }
                let c = &mut self.config.bar;
                c.take(id);
                // New ones come next to the free space of the side, so the others stay where they are.
                match zone {
                    Zone::RightEdge if id == STATUS_ID => {}
                    Zone::LeftEdge | Zone::Right => c.zone_mut(zone).push(id.into()),
                    Zone::Left => c.left.insert(0, id.into()),
                    Zone::RightEdge => c.right_edge.insert(0, id.into()),
                }
                self.put_bar(fx);
            }
            Do::WallTab(tab) => {
                if let Some(s) = &mut self.settings { s.wall = tab; }
            }
            Do::WallOn(on) => {
                if let Some(s) = &mut self.settings { s.wall_on = on; }
            }
            Do::Wall(action) => {
                let on = self.settings.as_ref().and_then(|s| s.wall_on).filter(|&i| i < self.monitors.len());
                self.wall_do(on, *action, fx);
            }
            Do::Display(i) => {
                if let Some(s) = &mut self.settings { s.display = i; }
            }
            Do::StatusIcon("notices") => {
                self.config.pill.notice_icon = false;
                put(fx, "pill", "notice_icon", Value::Bool(false));
                self.set_open(None, fx);
            }
            Do::StatusIcon(id) => {
                let bar = &mut self.config.bar;
                if bar.shows(id) {
                    bar.hidden_status.push(id.into());
                } else {
                    bar.hidden_status.retain(|v| v != id);
                }
                put(fx, "bar", "hidden_status", Value::List(bar.hidden_status.clone()));
                if matches!(self.open, Some(Open { place: Place::Menu(Menu::StatusIcon(_)), .. })) {
                    self.set_open(None, fx);
                }
            }
            Do::Part(id, part) => {
                let mut on: Vec<Part> = self.bar_parts(id).into_iter().filter(|p| p.1).map(|p| p.0).collect();
                match on.iter().position(|p| *p == part) {
                    Some(i) => _ = on.remove(i),
                    None => on.push(part),
                }
                if on.is_empty() {
                    return;
                }
                let list: Vec<String> = on.iter().map(|p| p.key().into()).collect();
                match part {
                    Part::Machine(_) | Part::Disk => self.config.machine.show = list.clone(),
                    Part::Quota(_) => self.config.quota.show = list.clone(),
                }
                put(fx, id, "show", Value::List(list));
            }
            Do::Sort { id, step, bar } => self.sort_cluster(id, step, bar.then_some(mon), fx),
            Do::Query(text) => {
                if let Some(s) = &mut self.settings {
                    s.query = text;
                }
            }
            Do::Tile(id, on) => self.put_tile(id, on, fx),
            Do::TileSort { id, step } => self.sort_tile(id, step, fx),
            Do::PillPage(page) => self.select_page(page),
            Do::AddPage(lyrics) => self.add_page(lyrics, fx),
            Do::AddAppPage(id) => self.drawer_add_app_page(&id, fx),
            Do::AppPages => {
                if let Some(s) = &mut self.settings {
                    s.arrange = true;
                    s.app_pick = !s.app_pick;
                    s.picked = None;
                }
            }
            Do::DeletePage(confirm) => self.delete_page(confirm, fx),
            Do::Tiles(id) => {
                if let Some(page) = id.and_then(|id| self.tile_page(id)) {
                    self.select_page(page);
                }
                self.settings_do(mon, Do::Open(Tab::Tiles), fx);
                if let Some(s) = &mut self.settings {
                    s.arrange = true;
                    s.picked = id;
                    if let Some(id) = id {
                        let turn = s.pill_reveal.map_or(1, |(_, t)| t.wrapping_add(1));
                        s.pill_reveal = Some((id, turn));
                    }
                }
            }
            Do::Widgets => {
                self.settings_do(mon, Do::Open(Tab::Widgets), fx);
                if let Some(s) = &mut self.settings {
                    s.arrange = true;
                }
            }
            Do::Arrange(on) => {
                if let Some(s) = &mut self.settings {
                    s.tab = match (s.tab,on) {
                        (Tab::Pill,true) => Tab::Tiles,
                        (Tab::Tiles,false) => Tab::Pill,
                        (Tab::Bar,true) => Tab::Widgets,
                        (Tab::Widgets,false) => Tab::Bar,
                        (tab,_) => tab,
                    };
                    s.page_undo = None;
                    s.back = !on && s.arrange;
                    s.arrange = on;
                    s.pill_reveal = None;
                    s.editing = None;
                }
            }
            Do::Pick(id) => {
                if let Some(s) = &mut self.settings {
                    s.picked = id;
                    s.editing = None;
                }
            }
            Do::CheckPlugin | Do::UseSession => {
                let use_session = matches!(what, Do::UseSession);
                if self.settings.as_ref().is_some_and(|s| s.plugin.is_some() && s.editing.is_some()) {
                    self.settings_do(mon, Do::Save, fx);
                }
                let Some(s) = &mut self.settings else { return };
                let Some(p) = self.widgets.plugins.iter().find(|p| s.plugin == Some(p.id)) else { return };
                let form = &mut s.plugin_form;
                if form.checking.is_some() {
                    return;
                }
                // The same plugin can be closed and opened again before the clock is updated.
                use std::sync::atomic::{AtomicU64, Ordering};
                static NEXT_CHECK: AtomicU64 = AtomicU64::new(1);
                let turn = NEXT_CHECK.fetch_add(1, Ordering::Relaxed);
                let mut check = PluginCheck { use_session, id: p.id, turn, public: Default::default(), secrets: Default::default() };
                for f in &p.fields {
                    if let Some(v) = form.draft.get(&f.key) && (!use_session || !f.secret) {
                        let to = if f.secret { &mut check.secrets } else { &mut check.public };
                        to.insert(f.key.clone(), v.clone());
                    }
                }
                s.key_offer = None;
                s.key_watch = None;
                form.result = None;
                form.checking = Some(check.turn);
                fx.push(Effect::Settings(Ask::CheckPlugin(Box::new(check))));
            }
            Do::Edit(slot) => {
                if slot.is_some() && self.settings.as_ref().is_some_and(|s| s.plugin.is_some() && s.editing.is_some()) {
                    self.settings_do(mon, Do::Save, fx);
                }
                let text = slot.as_ref().map(|s| self.text_of(s)).unwrap_or_default();
                if slot == Some(Slot::Zone) {
                    use crate::widget::{Ask, time};
                    fx.push(Effect::Widget(Ask::Time(time::Ask::Zones)));
                }
                if let Some(s) = &mut self.settings {
                    let text = match &slot {
                        Some(Slot::Text(section, key)) if section.starts_with("plugin.") => s.plugin_form.draft.get(key).cloned().unwrap_or(text),
                        Some(Slot::Secret(_, key)) => s.plugin_form.draft.get(key).cloned().unwrap_or_default(),
                        _ => text,
                    };
                    s.mail.reveal_list = false;
                    (s.editing, s.text) = (slot, text);
                    s.turn += 1;
                }
            }
            Do::Typing(text) => {
                if let Some(s) = &mut self.settings {
                    s.text = text;
                    s.plugin_form.result = None;
                }
            }
            Do::Save => {
                let text = self.settings.as_ref().map(|s| s.text.clone()).unwrap_or_default();
                self.settings_do(mon, Do::Typed(text), fx);
            }
            Do::Escape => {
                if self.settings.as_ref().is_some_and(|s| s.tab == Tab::Sort) && self.sort.editor.is_some() {
                    self.sort.editor = None;
                    return;
                }
                match &mut self.settings {
                    Some(s) if s.mail.step != mail::Step::List => s.mail_back(&self.config.mail, fx),
                    Some(s) if s.discord.open => s.discord_back(fx),
                    Some(s) if s.delete_page => s.delete_page = false,
                    Some(s) if s.editing.is_some() => {
                        s.text.clear();
                        s.editing = None;
                    }
                    Some(s) if s.mcp_draft.add_open || s.mcp_import_open || s.mcp_remove_ask.is_some() => {
                        close_mcp_draft(s);
                        s.text.clear();
                    }
                    Some(s) if s.material_menu => s.material_menu = false,
                    Some(s) if s.language_menu => s.language_menu = false,
                    Some(s) if s.pad_menu.is_some() => s.pad_menu = None,
                    Some(s) if s.fonts.is_some() => s.fonts = None,
                    Some(s) if s.blank_menu.is_some() => s.blank_menu = None,
                    Some(s) if s.cli_models_open => close_cli_models(s),
                    Some(s) if s.cli_setup_ask => close_cli_setup(s),
                    Some(s) if s.catalog_open => {
                        s.catalog_open = false;
                        s.catalog = None;
                        s.catalog_hits.clear();
                        s.catalog_query.clear();
                        s.catalog_roll = Default::default();
                        s.back = true;
                    }
                    Some(s) if !s.find.is_empty() => {
                        s.find.clear();
                        s.turn = s.turn.wrapping_add(1);
                    }
                    Some(s) if s.plugin.is_some() => self.settings_do(mon, Do::Plugin(None), fx),
                    Some(s) if !s.query.is_empty() => {
                        s.query.clear();
                        s.turn = s.turn.wrapping_add(1);
                    }
                    Some(s) if s.picked.is_some() => s.picked = None,
                    _ => self.settings = None,
                }
            }
            Do::Minimize => fx.push(Effect::Settings(Ask::Minimize)),
            Do::Maximize => fx.push(Effect::Settings(Ask::Maximize)),
            Do::Typed(text) => {
                if let Some(s) = &mut self.settings
                    && matches!(&s.editing, Some(Slot::Text(section, key)) if section == "chat" && key == "codex_model")
                    && !text.trim().is_empty() && crate::ask::valid_cli_model_name(&text).is_err()
                {
                    s.text = text;
                    return;
                }
                let slot = self.settings.as_mut().and_then(|s| s.editing.take());
                if let Some(slot) = slot {
                    self.typed(slot, text.trim(), fx);
                }
            }
            Do::McpRetry => {
                let Some(s) = &mut self.settings else { return };
                if s.mcp_request.is_none() {
                    mcp_request(s, McpJob::Load, fx);
                }
            }
            Do::McpImport => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                s.mcp_import_open = true;
                mcp_request(s, McpJob::Import, fx);
            }
            Do::McpAddOpen => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                s.mcp_draft.add_open = true;
            }
            Do::McpAddCancel => {
                if let Some(s) = &mut self.settings {
                    close_mcp_draft(s);
                    s.editing = None;
                    s.text.clear();
                }
            }
            Do::McpAddSecret => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) {
                    return;
                }
                s.mcp_draft.secret_names.push(String::new());
            }
            Do::McpAddSave => {
                use crate::mcp::{McpChange, Server, valid_url, valid_name, valid_secret_name};
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                let d = &mut s.mcp_draft;
                d.name_err = None;
                d.endpoint_err = None;
                d.secret_err = None;
                let name = d.name.trim();
                let endpoint = d.endpoint.trim();
                if !valid_name(name) {
                    d.name_err = Some(crate::t!("Tên không dùng được", "Name cannot be used"));
                    return;
                }
                if let Some(store) = s.mcp.as_ref().and_then(|r| r.as_ref().ok())
                    && store.servers.iter().any(|x| x.name.eq_ignore_ascii_case(name))
                {
                    d.name_err = Some(crate::t!("Tên đã có", "Name is already taken"));
                    return;
                }
                if !valid_url(endpoint) {
                    d.endpoint_err = Some(crate::t!("Dùng địa chỉ HTTPS không chứa khoá.", "Use an HTTPS URL without keys."));
                    return;
                }
                let mut secrets = Vec::new();
                let mut creds = Vec::new();
                for (i, key) in d.secret_names.iter().enumerate() {
                    let key = key.trim();
                    if !valid_secret_name(key) {
                        d.secret_err = Some((i, crate::t!("Tên không dùng được", "Name cannot be used")));
                        return;
                    }
                    let slot = format!("s:{i}");
                    let Some(val) = d.secrets.get(&slot) else {
                        d.secret_err = Some((i, crate::t!("Thiếu giá trị", "Value is missing")));
                        return;
                    };
                    if val.0.is_empty() || val.0.chars().any(char::is_control) {
                        d.secret_err = Some((i, crate::t!("Thiếu giá trị", "Value is missing")));
                        return;
                    }
                    secrets.push(key.to_string());
                    creds.push((key.to_string(), val.clone()));
                }
                let server = Server { name: name.into(), url: endpoint.into(), secrets };
                let profile = self.config.chat.mcp_profile.clone();
                let used = !profile.trim().is_empty();
                if mcp_push(fx, McpChange::Add { server, profile }, creds, s) {
                    close_mcp_draft(s);
                    s.editing = None;
                    s.text.clear();
                    if used {
                        self.chat.reset(fx);
                    }
                }
            }
            Do::McpRemoveServer(name) => {
                if let Some(s) = &mut self.settings
                    && mcp_store_ok(s) {
                        s.mcp_remove_ask = Some(name);
                    }
            }
            Do::McpRemoveServerConfirm(name) => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                s.mcp_remove_ask = None;
                let profile = self.config.chat.mcp_profile.clone();
                let touched = s
                    .mcp
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|store| {
                        store.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(profile.trim()))
                    })
                    .is_some_and(|p| p.servers.iter().any(|n| n.eq_ignore_ascii_case(&name)));
                if mcp_push(fx, crate::mcp::McpChange::Remove(name), vec![], s) && touched {
                    self.chat.reset(fx);
                }
            }
            Do::McpToggle(server) => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                let profile = self.config.chat.mcp_profile.trim().to_string();
                if profile.is_empty() {
                    return;
                }
                let on = s
                    .mcp
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|store| store.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(&profile)))
                    .is_some_and(|p| p.servers.iter().any(|n| n.eq_ignore_ascii_case(&server)));
                if mcp_push(fx, crate::mcp::McpChange::Toggle { profile, server, on: !on }, vec![], s) {
                    self.chat.reset(fx);
                }
            }
            Do::McpProfilePick(name) => {
                if let Some(s) = &mut self.settings {
                    if s.mcp_request.is_some() { return; }
                    close_mcp_draft(s);
                    s.editing = None;
                    s.text.clear();
                }
                put(fx, "chat", "mcp_profile", Value::Text(name));
            }
            Do::McpProfileNew => {
                if let Some(s) = &mut self.settings
                    && mcp_store_ok(s) {

                        s.editing = Some(Slot::Text("mcp".into(), "profile_new".into()));
                        s.text.clear();
                        s.turn = s.turn.wrapping_add(1);
                    }
            }
            Do::McpProfileRename => {
                if let Some(s) = &mut self.settings
                    && mcp_store_ok(s) && !self.config.chat.mcp_profile.trim().is_empty() {

                        s.editing = Some(Slot::Text("mcp".into(), "profile_rename".into()));
                        s.text = self.config.chat.mcp_profile.clone();
                        s.turn = s.turn.wrapping_add(1);
                    }
            }
            Do::McpProfileDelete => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                let name = self.config.chat.mcp_profile.clone();
                if name.trim().is_empty() {
                    return;
                }
                if mcp_push(fx, crate::mcp::McpChange::DeleteProfile(name), vec![], s) {
                    s.mcp_pending_profile = Some(String::new());
                }
            }
            Do::McpImportAdd(source, name) => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) || s.mcp_request.is_some() {
                    return;
                }
                let profile = self.config.chat.mcp_profile.clone();
                let used = !profile.trim().is_empty();
                let Some(expected) = s.mcp_import.as_ref().and_then(|items| items.iter()
                    .find(|item| item.source == source && item.name == name)?.server.clone()) else { return };
                if mcp_push(fx, crate::mcp::McpChange::Import { source, expected, profile }, vec![], s) && used {
                    self.chat.reset(fx);
                }
            }
            Do::Tool(tool, on) => fx.push(Effect::Hook(tool, on)),
            Do::KeyPage => fx.push(Effect::Settings(Ask::KeyPage)),
            Do::UseKey => fx.push(Effect::Settings(Ask::UseKey)),
            Do::SkipKey => {
                if let Some(s) = &mut self.settings {
                    s.key_offer = None;
                }
            }
            Do::Account(id, action) => {
                if self.settings.as_ref().is_some_and(|s| s.plugin.is_some() && s.editing.is_some()) {
                    self.settings_do(mon, Do::Save, fx);
                }
                if let Some(s) = &mut self.settings {
                    s.plugin_form.result = None;
                    if let Some(p) = self.widgets.plugins.iter().find(|p| p.id == id) {
                        s.plugin_form.draft.retain(|k, _| p.fields.iter().any(|f| &f.key == k && !f.secret));
                    }
                    s.show_key = false;
                    s.key_offer = None;
                    s.key_watch = None;
                    s.editing = None;
                    s.text.clear();
                }
                fx.push(Effect::Settings(Ask::Account(id, action)));
            }
            Do::ToggleKey => {
                if self.settings.as_ref().is_some_and(|s| s.plugin.is_some() && s.editing.is_some()) {
                    self.settings_do(mon, Do::Save, fx);
                }
                if let Some(s) = &mut self.settings {
                    s.show_key = !s.show_key;
                    s.key_offer = None;
                    s.key_watch = None;
                    s.editing = None;
                    s.text.clear();
                }
            }
            Do::PluginFolder => fx.push(Effect::Settings(Ask::Folder)),
            Do::PluginReload => fx.push(Effect::Settings(Ask::Reload)),
            Do::Forget(id, key) => {
                if let Some(s) = &mut self.settings {
                    s.plugin_form.draft.remove(&key);
                    s.plugin_form.result = None;
                }
                fx.push(Effect::Settings(Ask::Secret(id.into(), key, String::new())));
            }
            Do::SideWidth(width) => {
                if let Some(s) = &mut self.settings { s.side_width = Some(width.clamp(40, 64)); }
            }
            Do::BarSize(height, size) => {
                if let Some(s) = &mut self.settings {
                    s.bar_size = Some((height, size));
                }
            }
            Do::BarStyle(gap, value) => {
                if let Some(s) = &mut self.settings {
                    s.bar_style = Some((gap, value));
                }
            }
            Do::ToggleSpacing => {
                if let Some(s) = &mut self.settings {
                    s.spacing = !s.spacing;
                }
            }
            Do::BarSide(value) => {
                if let Some(s) = &mut self.settings {
                    s.bar_side = Some(value);
                }
            }
            Do::BarRadius(value) => {
                if let Some(s) = &mut self.settings {
                    s.bar_radius = Some(value);
                }
            }
            Do::SwitchSlider(dim, value) => {
                if let Some(s) = &mut self.settings {
                    s.switch_slider = Some((dim, value));
                }
            }
            Do::BackgroundOpacity(value) => {
                if let Some(s) = &mut self.settings {
                    s.background_opacity = Some(value.min(100));
                }
            }
            Do::AppPosition(value) => {
                if let Some(s) = &mut self.settings {
                    s.app_position = Some(value.min(100));
                }
            }
            Do::IconSpacing(value) => {
                let min = self.min_icon_spacing();
                if let Some(s) = &mut self.settings {
                    s.icon_spacing = Some(value.clamp(min, crate::config::MAX_ICON_SPACING));
                }
            }
            Do::FinishSize => {
                if let Some(value) = self.settings.as_mut().and_then(|s| s.bar_side.take()) {
                    put(fx, "bar", "side_gap", Value::Int(value.into()));
                }
                if let Some(value) = self.settings.as_mut().and_then(|s| s.bar_radius.take()) {
                    put(fx, "bar", "radius", Value::Int(value.into()));
                }
                if let Some((dim, value)) = self.settings.as_mut().and_then(|s| s.switch_slider.take()) {
                    put(fx, "start", if dim { "alt_tab_dim" } else { "alt_tab_size" }, Value::Int(value.into()));
                }
                if let Some(value) = self.settings.as_mut().and_then(|s| s.icon_spacing.take()) {
                    put(fx, "bar", "icon_spacing", Value::Int(value.into()));
                }
                if let Some(value) = self.settings.as_mut().and_then(|s| s.background_opacity.take()) {
                    put(fx, "bar", "background_opacity", Value::Int(value.into()));
                }
                if let Some(value) = self.settings.as_mut().and_then(|s| s.app_position.take()) {
                    put(fx, "bar", "app_alignment", Value::Int(value.into()));
                }
                if let Some((gap, value)) = self.settings.as_mut().and_then(|s| s.bar_style.take()) {
                    put(fx, "bar", if gap { "gap" } else { "shadow" }, Value::Int(value.into()));
                }
                if let Some(width) = self.settings.as_mut().and_then(|s| s.side_width.take()) {
                    put(fx, "bar", "width", Value::Int(width.into()));
                }
                if let Some((height, size)) = self.settings.as_mut().and_then(|s| s.bar_size.take()) {
                    put(fx, "bar", if height { "height" } else { "icon_size" }, Value::Int(size.into()));
                }
            }
            Do::PreviewWheel(steps) => {
                if self.config.bar.wheel && let Some(s) = &mut self.settings {
                    let v = i32::from(s.wheel_preview.unwrap_or(50));
                    s.wheel_preview = Some(v.saturating_add(steps.saturating_mul(2)).clamp(0, 100) as u8);
                }
            }
            Do::PreviewMotion => self.trigger_motion_preview(self.now),
            Do::Find(text) => {
                if let Some(s) = &mut self.settings {
                    s.find = text;
                }
            }
            Do::Jump { tab, row } => {
                if matches!(tab, Tab::Sort | Tab::Chat) {
                    self.settings_do(mon, Do::Open(tab), fx);
                }
                if let Some(s) = &mut self.settings {
                    s.back = tab < s.tab;
                    if tab != s.tab {
                        s.page_undo = None;
                    }
                    s.catalog_open = false;
                    s.reset = None;
                    s.tab = tab;
                    s.advanced = rows::ROWS.iter().any(|entry| entry.tab == tab && (entry.title)() == row && entry.advanced);
                    if tab == Tab::Walls && row == (rows::row(72).title)() { s.wall = WallTab::Mine; }
                    s.picked = if tab == Tab::Widgets && row == (rows::row(25).title)() {
                        Some("machine")
                    } else if tab == Tab::Widgets && row == (rows::row(26).title)() {
                        Some("quota")
                    } else { None };
                    s.mail = Default::default();
                    s.arrange = matches!(tab, Tab::Tiles | Tab::Widgets);
                    s.pill_reveal = None;
                    s.find.clear();
                    s.plugin = None;
                    s.plugin_form = PluginForm::default();
                    s.text.clear();
                    s.editing = None;
                    s.material_menu = false;
                    s.language_menu = false;
                    s.fonts = None;
                    s.blank_menu = None;
                    s.spacing = row == spacing_name();
                    s.highlight = Some(row);
                    s.highlight_until = Some(self.now.saturating_add(1_200));
                    s.turn = s.turn.wrapping_add(1);
                }
            }
            Do::CliModelsLoad => {
                use crate::config::Provider;
                let Some(s) = &mut self.settings else { return };
                let provider = self.config.chat.provider;
                if matches!(provider, Provider::ApiKey | Provider::Codex) {
                    return;
                }
                s.cli_models_open = true;
                s.cli_models_query.clear();
                s.cli_models_err = None;
                s.cli_model_err = None;
                s.cli_models_hits.clear();
                s.turn = s.turn.wrapping_add(1);
                if provider == Provider::ClaudeCode {
                    s.cli_models_loading = false;
                    s.cli_models =
                        crate::ask::CLAUDE_CODE_MODELS.iter().map(|m| (*m).into()).collect();
                    s.cli_models_hits = cli_models_hits(&s.cli_models, "");
                } else {
                    s.cli_models.clear();
                    s.cli_models_loading = true;
                    fx.push(Effect::Settings(Ask::ListCliModels(provider)));
                }
            }
            Do::CliModelsQuery(q) => {
                if let Some(s) = &mut self.settings {
                    s.cli_models_query = q;
                    s.cli_models_hits = cli_models_hits(&s.cli_models, &s.cli_models_query);
                    s.turn = s.turn.wrapping_add(1);
                }
            }
            Do::CliSetupAsk => {
                use crate::ask::Setup;
                let Some(s) = &mut self.settings else { return };
                let provider = self.config.chat.provider;
                if matches!(
                    s.cli_setup,
                    Some((p, Setup::Missing)) if p == provider
                ) && !cli_setup_running(s)
                {
                    s.cli_setup_ask = true;
                }
            }
            Do::CliSetupCancel => {
                if let Some(s) = &mut self.settings {
                    close_cli_setup(s);
                }
            }
            Do::CliSetupRun => {
                use crate::{ask::Setup, config::Provider};
                let provider = self.config.chat.provider;
                if !matches!(provider, Provider::Cursor | Provider::CommandCode) {
                    return;
                }
                let Some(s) = &mut self.settings else { return };
                if cli_setup_running(s) {
                    return;
                }
                let Some((p, st)) = s.cli_setup else { return };
                if p != provider {
                    return;
                }
                match st {
                    Setup::NeedsNode => {
                        s.cli_setup = Some((provider, Setup::Installing));
                        fx.push(Effect::Settings(Ask::CliSetup(provider, CliSetupJob::InstallNode)));
                    }
                    Setup::Missing if s.cli_setup_ask => {
                        close_cli_setup(s);
                        s.cli_setup = Some((provider, Setup::Installing));
                        fx.push(Effect::Settings(Ask::CliSetup(provider, CliSetupJob::Install)));
                    }
                    _ => {}
                }
            }
            Do::CliSignIn => {
                use crate::{ask::Setup, config::Provider};
                let provider = self.config.chat.provider;
                if !matches!(provider, Provider::Cursor | Provider::CommandCode) {
                    return;
                }
                let Some(s) = &mut self.settings else { return };
                if cli_setup_running(s) {
                    return;
                }
                if matches!(s.cli_setup, Some((p, Setup::SignedOut)) if p == provider) {
                    close_cli_setup(s);
                    s.cli_setup = Some((provider, Setup::SigningIn));
                    fx.push(Effect::Settings(Ask::CliSetup(provider, CliSetupJob::SignIn)));
                }
            }
            Do::CliSetupCheck => {
                use crate::config::Provider;
                let provider = self.config.chat.provider;
                if !matches!(provider, Provider::Cursor | Provider::CommandCode) {
                    return;
                }
                let Some(s) = &mut self.settings else { return };
                if cli_setup_running(s) {
                    return;
                }
                close_cli_setup(s);
                s.cli_setup = Some((provider, crate::ask::Setup::Checking));
                fx.push(Effect::Settings(Ask::CliSetup(provider, CliSetupJob::Check)));
            }
            Do::ExportConfig => fx.push(Effect::Settings(Ask::ExportConfig)),
            Do::CopyDiagnostics => {
                if let Some(s) = &mut self.settings && s.tab == Tab::About {
                    s.diagnostics_note = Some(crate::t!("Đang đọc thông tin máy…", "Reading system details…"));
                    fx.push(Effect::Settings(Ask::CopyDiagnostics));
                }
            }
            Do::ResetPage | Do::UndoPage => {
                if let Some(s) = &mut self.settings {
                    if matches!(what, Do::UndoPage) {
                        if let Some(backup) = s.page_undo.take() {
                            fx.push(Effect::EditConfig(Edit::Page(s.tab, backup, true)));
                        }
                    } else if !crate::config::page::changed(s.tab, &self.config).is_empty() {
                        let backup = crate::config::page::PageReset::default();
                        s.page_undo = Some(backup.clone());
                        fx.push(Effect::EditConfig(Edit::Page(s.tab, backup, false)));
                    }
                }
            }
            Do::Advanced => {
                if let Some(s) = &mut self.settings {
                    s.advanced = !s.advanced;
                }
            }
            Do::Reset(choice) => {
                if let Some(s)=&mut self.settings && s.tab==Tab::Backup {s.reset=choice;}
            }
            Do::ConfirmReset => {
                if let Some(s)=&mut self.settings && s.tab==Tab::Backup && let Some(keys)=s.reset.take(){
                    fx.push(Effect::Settings(Ask::Reset(keys)));
                }
            }
            Do::ImportConfig => fx.push(Effect::Settings(Ask::ImportConfig)),
            Do::ClearArtworkCache => {
                self.artwork.clear();
                fx.push(Effect::Settings(Ask::ClearArtworkCache));
                self.state.pill.show_said(self.now, crate::t!("Đã xoá bộ nhớ đệm bìa động", "Animated cover cache cleared").into(), FEEDBACK_MS);
            }
            Do::PickTheme(id) => self.pick_theme(id, fx),
            Do::UndoTheme => self.undo_theme(fx),
            Do::ToggleMaterialMenu => {
                if let Some(s) = &mut self.settings {
                    s.material_menu = !s.material_menu;
                    if s.material_menu {
                        s.language_menu = false;
                        s.blank_menu = None;
                    }
                }
            }
            Do::ToggleLanguageMenu => {
                if let Some(s) = &mut self.settings {
                    s.language_menu = !s.language_menu;
                    if s.language_menu {
                        s.material_menu = false;
                        s.blank_menu = None;
                    }
                }
            }
            Do::WindowsTouchpad => {
                if let Some(i) = crate::windows_pages::PAGES.iter().position(|p| p.id == "win:touchpad") {
                    fx.push(Effect::OpenWindowsPage(i));
                }
            }
            Do::PadPreview(key) => {
                if let Some(s) = &mut self.settings { s.pad_preview = key; }
            }
            Do::PadMenu(key) => {
                if let Some(s) = &mut self.settings {
                    s.pad_menu = (s.pad_menu != Some(key)).then_some(key);
                }
            }
            Do::ToggleFontMenu => {
                if let Some(s) = &mut self.settings {
                    s.fonts = if s.fonts.is_some() { None } else { Some(FontMenu::default()) };
                    s.turn = s.turn.wrapping_add(1);
                    if s.fonts.is_some() {
                        fx.push(Effect::Settings(Ask::ListFonts));
                    }
                }
            }
            Do::FontQuery(query) => {
                if let Some(s) = &mut self.settings
                    && let Some(menu) = &mut s.fonts
                {
                    menu.query = query;
                    s.turn = s.turn.wrapping_add(1);
                }
            }
            Do::ToggleBlankMenu(middle) => {
                if let Some(s) = &mut self.settings {
                    s.blank_menu = if s.blank_menu == Some(middle) { None } else { Some(middle) };
                    if s.blank_menu.is_some() {
                        s.material_menu = false;
                        s.language_menu = false;
                    }
                }
            }
            Do::SetBlank(middle, action) => {
                if let Some(s) = &mut self.settings {
                    s.blank_menu = None;
                }
                if middle {
                    self.config.bar.middle_click = action;
                    put(fx, "bar", "middle_click", Value::Text(action.key().into()));
                } else {
                    self.config.bar.double_click = action;
                    put(fx, "bar", "double_click", Value::Text(action.key().into()));
                }
            }
            Do::SetBrightness(mode) => {
                self.config.appearance.brightness = mode;
                put(fx, "appearance", "brightness", Value::Text(mode.key().into()));
                self.tint();
            }
            Do::SetMaterial(mat) => {
                if let Some(s) = &mut self.settings {
                    s.material_menu = false;
                }
                let glass_on = mat.is_glass();
                self.config.appearance.material = mat;
                self.config.appearance.glass = glass_on;
                put(fx, "appearance", "material", Value::Text(mat.key().into()));
                put(fx, "appearance", "glass", Value::Bool(glass_on));
                self.tint();
            }
            Do::Backdrop(part, value) => {
                let value = value.min(part.most());
                let bar = &mut self.config.bar;
                let (at, key) = match part {
                    BackdropPart::Blur => (&mut bar.backdrop_blur, "backdrop_blur"),
                    BackdropPart::Opacity => (&mut bar.backdrop_opacity, "backdrop_opacity"),
                    BackdropPart::Saturation => (&mut bar.backdrop_saturation, "backdrop_saturation"),
                };
                *at = value;
                put(fx, "bar", key, Value::Int(value.into()));
            }
            Do::WallpaperStrength(value) => {
                let value = value.min(200);
                self.config.appearance.wallpaper_strength = value;
                put(fx, "appearance", "wallpaper_strength", Value::Int(value.into()));
                self.tint();
            }
            Do::SetGlass { blur, opacity, tint } => {
                if let Some(v) = blur {
                    let v = v.min(100);
                    self.config.appearance.glass_blur = v;
                    put(fx, "appearance", "glass_blur", Value::Int(i64::from(v)));
                }
                if let Some(v) = opacity {
                    let v = v.min(100);
                    self.config.appearance.glass_tint = v;
                    put(fx, "appearance", "glass_tint", Value::Int(i64::from(v)));
                }
                if let Some(v) = tint {
                    let v = v.min(100);
                    self.config.appearance.glass_saturation = v;
                    put(fx, "appearance", "glass_saturation", Value::Int(i64::from(v)));
                }
                self.tint();
            }
            Do::ResetGlass => {
                let d = GlassTune::default();
                self.config.appearance.glass_blur = d.blur;
                self.config.appearance.glass_tint = d.opacity;
                self.config.appearance.glass_saturation = d.tint;
                put(fx, "appearance", "glass_blur", Value::Int(i64::from(d.blur)));
                put(fx, "appearance", "glass_tint", Value::Int(i64::from(d.opacity)));
                put(fx, "appearance", "glass_saturation", Value::Int(i64::from(d.tint)));
                self.tint();
            }
            Do::SetCorners(c) => {
                self.config.appearance.corners = c;
                put(fx, "appearance", "corners", Value::Text(c.key().into()));
                self.tint();
            }
            Do::SetThinBorder(on) => {
                self.config.appearance.thin_border = on;
                put(fx, "appearance", "thin_border", Value::Bool(on));
                self.tint();
            }
            Do::PickThemeColor(slot) => fx.push(Effect::Settings(Ask::PickColor(slot))),
            Do::ApplyPickedColor(slot, color) => {
                let Some(color) = color else { return };
                let hex = look::hex_string(color);
                match slot {
                    ThemeColorSlot::Accent => {
                        self.config.color.accent = hex.clone();
                        put(fx, "color", "accent", Value::Text(hex));
                    }
                    ThemeColorSlot::Top => {
                        self.config.appearance.background_top = hex.clone();
                        put(fx, "appearance", "background_top", Value::Text(hex));
                    }
                    ThemeColorSlot::Deep => {
                        self.config.appearance.background_bottom = hex.clone();
                        put(fx, "appearance", "background_bottom", Value::Text(hex));
                    }
                }
                self.tint();
            }
            Do::ResetThemeColors => {
                self.config.appearance.background_top.clear();
                self.config.appearance.background_bottom.clear();
                put(fx, "appearance", "background_top", Value::Text(String::new()));
                put(fx, "appearance", "background_bottom", Value::Text(String::new()));
                self.tint();
            }
            Do::CatalogOpen(open) => {
                if let Some(s) = &mut self.settings {
                    s.back = !open && s.catalog_open;
                    s.catalog_open = open;
                    s.material_menu = false;
                    s.catalog_roll = Default::default();
                    if open {
                        let list = look::load_catalog();
                        s.catalog_hits = (0..list.len()).collect();
                        s.catalog = Some(list);
                        s.catalog_query.clear();
                        s.turn = s.turn.wrapping_add(1);
                    } else {
                        // Closing the library drops the Vec to give its memory back at once.
                        s.catalog = None;
                        s.catalog_hits.clear();
                        s.catalog_query.clear();
                    }
                }
            }
            Do::CatalogQuery(q) => {
                if let Some(s) = &mut self.settings {
                    s.catalog_query = q;
                    s.catalog_roll = Default::default();
                    if let Some(list) = &s.catalog {
                        s.catalog_hits = list
                            .iter()
                            .enumerate()
                            .filter(|(_, e)| look::matches_catalog(e, &s.catalog_query))
                            .map(|(i, _)| i)
                            .collect();
                    }
                }
            }
            Do::CatalogRoll(what) => {
                if let Some(s) = &mut self.settings { s.catalog_roll.on(what); }
            }
            Do::DuplicateTheme(id) => {
                if let Some(orig) = self.custom_themes.iter().find(|t| t.id == id).cloned() {
                    let name = crate::tf!("{} (bản sao)", "{} (copy)", orig.name);
                    let new_id = look::unique_custom_id(&name, &self.custom_themes);
                    self.custom_themes.push(CustomTheme { id: new_id, name, ..orig });
                    fx.push(Effect::Settings(Ask::SaveThemes(look::format_custom_themes(&self.custom_themes))));
                }
            }
            Do::DeleteTheme(id) => {
                let confirmed = self
                    .settings
                    .as_ref()
                    .and_then(|s| s.delete_theme_confirm.as_ref())
                    .is_some_and(|(cur, until)| cur == &id && self.now < *until);
                if !confirmed {
                    if let Some(s) = &mut self.settings {
                        s.delete_theme_confirm = Some((id, self.now.saturating_add(THEME_DELETE_MS)));
                    }
                    return;
                }
                if let Some(s) = &mut self.settings {
                    s.delete_theme_confirm = None;
                }
                let before = self.custom_themes.len();
                self.custom_themes.retain(|t| t.id != id);
                if self.custom_themes.len() != before {
                    if self.config.appearance.theme == format!("{CUSTOM_PREFIX}{id}") {
                        self.config.appearance.theme = WALLPAPER_ID.into();
                        put(fx, "appearance", "theme", Value::Text(WALLPAPER_ID.into()));
                        self.tint();
                    }
                    fx.push(Effect::Settings(Ask::SaveThemes(look::format_custom_themes(&self.custom_themes))));
                }
            }
            Do::CopyThemeCode => {
                let code = look::encode_share(&self.look().to_share());
                fx.push(Effect::Copy(code.clone()));
                if let Some(s) = &mut self.settings {
                    s.share_note = Some((crate::tf!("Đã chép mã: {code}", "Copied code: {code}"), false));
                }
            }
            Do::PasteThemeCode => fx.push(Effect::Settings(Ask::PasteThemeCode)),
            Do::ApplyShareCode(raw) => match look::decode_share(&raw) {
                Ok(sh) => {
                    self.snapshot_theme_undo();
                    let g = &mut self.config.appearance;
                    g.theme = WALLPAPER_ID.into();
                    g.background_top = sh.top.map(look::hex_string).unwrap_or_default();
                    g.background_bottom = sh.deep.map(look::hex_string).unwrap_or_default();
                    g.material = sh.material;
                    g.glass = sh.material.is_glass();
                    g.corners = sh.corners;
                    g.thin_border = sh.thin_border;
                    g.glass_blur = sh.glass.blur;
                    g.glass_tint = sh.glass.opacity;
                    g.glass_saturation = sh.glass.tint;
                    self.config.color.accent = sh.accent.map(look::hex_string).unwrap_or_default();
                    self.flush_theme_config(fx);
                    self.tint();
                    if let Some(s) = &mut self.settings {
                        s.share_note = Some((crate::t!("Đã áp dụng chủ đề từ mã chia sẻ.", "Shared theme applied").into(), false));
                    }
                }
                Err(reason) => {
                    if let Some(s) = &mut self.settings {
                        s.share_note = Some((reason, true));
                    }
                }
            },
        }
    }

    fn theme_snapshot(&self) -> ThemeSnapshot {
        let g = &self.config.appearance;
        ThemeSnapshot {
            theme: g.theme.clone(),
            material: g.material,
            glass: g.glass,
            background_top: g.background_top.clone(),
            background_bottom: g.background_bottom.clone(),
            corners: g.corners,
            thin_border: g.thin_border,
            glass_opacity: g.glass_blur,
            glass_tint: g.glass_tint,
            glass_strength: g.glass_saturation,
            accent: self.config.color.accent.clone(),
        }
    }

    fn snapshot_theme_undo(&mut self) {
        self.theme_undo = Some(ThemeUndo {
            prev: self.theme_snapshot(),
            until: self.now.saturating_add(THEME_UNDO_MS),
        });
    }

    fn flush_theme_config(&self, fx: &mut Vec<Effect>) {
        let g = &self.config.appearance;
        put(fx, "appearance", "theme", Value::Text(g.theme.clone()));
        put(fx, "appearance", "material", Value::Text(g.material.key().into()));
        put(fx, "appearance", "glass", Value::Bool(g.glass));
        put(fx, "appearance", "background_top", Value::Text(g.background_top.clone()));
        put(fx, "appearance", "background_bottom", Value::Text(g.background_bottom.clone()));
        put(fx, "appearance", "corners", Value::Text(g.corners.key().into()));
        put(fx, "appearance", "thin_border", Value::Bool(g.thin_border));
        put(fx, "appearance", "glass_blur", Value::Int(i64::from(g.glass_blur)));
        put(fx, "appearance", "glass_tint", Value::Int(i64::from(g.glass_tint)));
        put(fx, "appearance", "glass_saturation", Value::Int(i64::from(g.glass_saturation)));
        put(fx, "color", "accent", Value::Text(self.config.color.accent.clone()));
    }

    fn pick_theme(&mut self, id: String, fx: &mut Vec<Effect>) {
        let valid = id == WALLPAPER_ID
            || look::preset(&id).is_some()
            || id.strip_prefix(CATALOG_PREFIX).and_then(look::find_catalog).is_some()
            || id
                .strip_prefix(CUSTOM_PREFIX)
                .is_some_and(|rest| self.custom_themes.iter().any(|c| c.id == rest));
        if !valid {
            return;
        }
        self.snapshot_theme_undo();
        if let Some(rest) = id.strip_prefix(CUSTOM_PREFIX)
            && let Some(c) = self.custom_themes.iter().find(|t| t.id == rest).cloned()
        {
            self.config.appearance.corners = c.corners;
            self.config.appearance.thin_border = c.thin_border;
            put(fx, "appearance", "corners", Value::Text(c.corners.key().into()));
            put(fx, "appearance", "thin_border", Value::Bool(c.thin_border));
        }
        self.config.appearance.theme = id.clone();
        self.config.appearance.background_top.clear();
        self.config.appearance.background_bottom.clear();
        if id == WALLPAPER_ID && !self.config.color.accent.is_empty() {
            // An accent picked for another theme would hide the one of the wallpaper.
            self.config.color.accent.clear();
            put(fx, "color", "accent", Value::Text(String::new()));
        }
        put(fx, "appearance", "theme", Value::Text(id));
        put(fx, "appearance", "background_top", Value::Text(String::new()));
        put(fx, "appearance", "background_bottom", Value::Text(String::new()));
        self.tint();
    }

    fn undo_theme(&mut self, fx: &mut Vec<Effect>) {
        let Some(undo) = self.theme_undo.take() else { return };
        if self.now >= undo.until {
            return;
        }
        let p = undo.prev;
        let g = &mut self.config.appearance;
        g.theme = p.theme;
        g.material = p.material;
        g.glass = p.glass;
        g.background_top = p.background_top;
        g.background_bottom = p.background_bottom;
        g.corners = p.corners;
        g.thin_border = p.thin_border;
        g.glass_blur = p.glass_opacity;
        g.glass_tint = p.glass_tint;
        g.glass_saturation = p.glass_strength;
        self.config.color.accent = p.accent;
        self.flush_theme_config(fx);
        self.tint();
    }

    pub(crate) fn trigger_motion_preview(&mut self, now: Ms) {
        if let Some(s) = &mut self.settings
            && matches!(s.tab, Tab::Text | Tab::Look)
        {
            let hold = (360.0 * self.config.appearance.motion_speed.factor()).round() as u64;
            s.motion_pulse_until = Some(now.saturating_add(hold));
        }
    }

    /// The current text of a box. A secret key is never read back to be shown.
    fn text_of(&self, slot: &Slot) -> String {
        match slot {
            Slot::PageName => self.page_name().to_owned(),
            Slot::ThemeSaveName => {
                let n = self.custom_themes.len() + 1;
                crate::tf!("Chủ đề của tôi {n}", "My theme {n}")
            }
            Slot::Engine(index) => index.and_then(|i| self.config.start.search_engines.get(i)).cloned().unwrap_or_default(),
            Slot::ThemeRename(id) => self
                .custom_themes
                .iter()
                .find(|t| &t.id == id)
                .map(|t| t.name.clone())
                .unwrap_or_default(),
            Slot::ThemePasteCode => String::new(),
            Slot::Text(section, key) => {
                let c = &self.config;
                match (section.as_str(), key.as_str()) {
                    ("clock", "pattern") => c.clock.pattern.clone(),
                    ("color", "accent") => c.color.accent.clone(),
                    ("bar", "backdrop_color") => c.bar.backdrop_color.clone(),
                    ("appearance", "background_top") => c.appearance.background_top.clone(),
                    ("appearance", "background_bottom") => c.appearance.background_bottom.clone(),
                    ("start", "web_search") => c.start.web_search.clone(),
                    ("terminal", "shortcut") => c.terminal.shortcut.clone(),
                    ("terminal", "font") => c.terminal.font.clone(),
                    ("wallpaper", "folder") => c.wallpaper.folder.clone(),
                    ("chat", "shortcut") => c.chat.shortcut.clone(),
                    ("chat", "folder") => c.chat.folder.clone(),
                    ("chat", "mcp_profile") => c.chat.mcp_profile.clone(),
                    ("mcp", "name") => self.settings.as_ref().map(|s| s.mcp_draft.name.clone()).unwrap_or_default(),
                    ("mcp", "endpoint") => self.settings.as_ref().map(|s| s.mcp_draft.endpoint.clone()).unwrap_or_default(),
                    ("mcp", "profile_new") => String::new(),
                    ("mcp", "profile_rename") => c.chat.mcp_profile.clone(),
                    ("mcp", key) if key.starts_with("kn:") => key[3..]
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| self.settings.as_ref()?.mcp_draft.secret_names.get(i).cloned())
                        .unwrap_or_default(),

                    ("chat", "model") => c.chat.model.clone(),
                    ("chat", "claude_model") => c.chat.claude_model.clone(),
                    ("chat", "codex_model") => c.chat.codex_model.clone(),
                    ("chat", "cursor_model") => c.chat.cursor_model.clone(),
                    ("chat", "command_code_model") => c.chat.command_code_model.clone(),
                    ("chat", "address") => c.chat.address.clone(),
                    ("screenshot", "shortcut") => c.screenshot.shortcut.clone(),
                    ("screenshot", "folder") => c.screenshot.folder.clone(),
                    ("downloads", "folder") => c.downloads.folder.clone(),
                    _ => {
                        let id = section.strip_prefix("plugin.").unwrap_or_default();
                        let field = |p: &crate::widget::Plugin| {
                            p.fields.iter().find(|f| f.key == *key && !f.secret).map(|f| f.value.clone())
                        };
                        self.widgets.plugins.iter().find(|p| p.id == id).and_then(field).unwrap_or_default()
                    }
                }
            }
            _ => String::new(),
        }
    }

    fn put_bar(&mut self, fx: &mut Vec<Effect>) {
        let c = &self.config.bar;
        for (key, list) in ["left_edge", "left", "right", "right_edge"].into_iter().zip(c.zones()) {
            put(fx, "bar", key, Value::List(list.clone()));
        }
    }

    fn sort_cluster(&mut self, carried: u64, step: Sorted, bar: Option<MonitorId>, fx: &mut Vec<Effect>) {
        if step == Sorted::Start {
            let c = &self.config.bar;
            let id = c
                .zones()
                .into_iter()
                .flatten()
                .find(|x| code(x) == carried)
                .map(|x| intern(x))
                .or_else(|| [STATUS_ID, CLOCK_ID].into_iter().find(|id| carried == code(id)));
            let Some(id) = id else { return };
            self.sorting =
                Some(Sorting { id, bar, away: false, before: c.zones().map(Clone::clone) });
            self.dock = None;
            self.set_open(None, fx);
            return;
        }
        let Some(sorting) = &mut self.sorting else { return };
        let (id, c) = (sorting.id, &mut self.config.bar);
        let name = |app: &Self| app.cluster_name(id).to_string();
        match step {
            Sorted::Start | Sorted::Over(_) => {}
            Sorted::Near(slot, after) => {
                if std::mem::take(&mut sorting.away) {
                    self.state.pill.clear_said();
                }
                c.take(id);
                if id == STATUS_ID && slot == RIGHT_EDGE {
                    // The corner is where it stands when no list has it.
                    return;
                }
                if let Some(zone) = Zone::ALL.into_iter().find(|z| zone_mark(*z) == slot) {
                    return c.zone_mut(zone).push(id.into());
                }
                if slot == code(CLOCK_ID) && !c.has(CLOCK_ID) {
                    // The clock beside the pill. Next to it is the first place of that side.
                    if id != CLOCK_ID { c.right.insert(0, id.into()); }
                    return;
                }
                if slot == code(STATUS_ID) && !c.has(STATUS_ID) {
                    // Before or after the status cluster in its corner.
                    if after {
                        c.right_edge.push(STATUS_ID.into());
                    }
                    return c.right_edge.push(id.into());
                }
                for zone in Zone::ALL {
                    let list = c.zone_mut(zone);
                    if let Some(i) = list.iter().position(|x| code(x) == slot) {
                        return list.insert(i + usize::from(after), id.into());
                    }
                }
                c.right.push(id.into());
            }
            Sorted::Away => {
                // The status cluster cannot be dragged off the bar: it goes back to its place for now, so letting go
                // outside leaves it there.
                if id == STATUS_ID {
                    [c.left_edge, c.left, c.right, c.right_edge] = sorting.before.clone();
                    sorting.away = false;
                    return;
                }
                sorting.away = true;
                c.take(id);
                let hint = if id == DISCORD {
                    crate::t!("Thả tay để cho nổi", "Release to let it float").into()
                } else if id == CLOCK_ID {
                    crate::t!("Thả tay để về cạnh pill", "Release to put it back beside the pill").into()
                } else {
                    crate::tf!("Thả tay để bỏ {}", "Release to remove {}", name(self))
                };
                self.state.pill.show_said(self.now, hint, 10 * FEEDBACK_MS);
            }
            Sorted::Cancel => {
                [c.left_edge, c.left, c.right, c.right_edge] = std::mem::take(&mut sorting.before);
                self.sorting = None;
                self.state.pill.clear_said();
            }
            Sorted::Drop => {
                if c.right_edge.last().is_some_and(|x| x == STATUS_ID) {
                    c.right_edge.pop();
                }
                let moved = sorting.before.each_ref() != c.zones();
                let away = sorting.away;
                if id == DISCORD && away {
                    [c.left_edge, c.left, c.right, c.right_edge] = sorting.before.clone();
                    self.sorting = None;
                    self.state.pill.clear_said();
                    fx.push(Effect::VoiceFloat);
                    return;
                }
                self.sorting = None;
                if moved {
                    self.put_bar(fx);
                }
                if away && id != CLOCK_ID {
                    let said = crate::tf!("Đã bỏ {} khỏi thanh", "Removed {} from the bar", name(self));
                    self.state.pill.show_said(self.now, said, FEEDBACK_MS);
                }
            }
        }
    }

    /// The current list of a key whose lines can be added and removed in the Settings window.
    fn list(&self, section: &str, key: &str) -> Vec<String> {
        let c = &self.config;
        match (section, key) {
            ("pill", "ignored_apps") => c.pill.ignored_apps.clone(),
            ("start", "search_engines") => c.start.search_engines.clone(),
            ("start", "project_folders") => c.start.project_folders.clone(),
            ("cleanup", "ignored") => c.cleanup.ignored.clone(),
            ("ram", "excluded") => c.ram.excluded.clone(),
            ("dev_ports", "extra") => c.dev_ports.extra.clone(),
            ("coding_time", "apps") => c.coding_time.apps.clone(),
            ("news", "sources") => c.news.sources.clone(),
            ("quick_commands", "commands") => c.quick_commands.commands.clone(),
            ("world_clock", "places") => c.world_clock.places.clone(),
            _ => vec![],
        }
    }

    fn typed(&mut self, slot: Slot, text: &str, fx: &mut Vec<Effect>) {
        // "Name address": the address is the last word.
        let pair = || text.rsplit_once(char::is_whitespace).map(|(a, b)| (a.trim().to_string(), b.to_string()));
        match slot {
            Slot::PageName => self.rename_page(text, fx),
            Slot::Text(section, key) if section.starts_with("plugin.") => {
                if let Some(s) = &mut self.settings {
                    s.stage_field(&key, text);
                }
            }
            Slot::Text(section, key) if section == "mcp" => {
                let Some(s) = &mut self.settings else { return };
                if !mcp_store_ok(s) {
                    return;
                }
                match key.as_str() {
                    "name" => s.mcp_draft.name = text.into(),
                    "endpoint" => s.mcp_draft.endpoint = text.into(),
                    key if key.starts_with("kn:") => {
                        if let Ok(i) = key[3..].parse::<usize>()
                            && let Some(slot) = s.mcp_draft.secret_names.get_mut(i)
                        {
                            *slot = text.into();
                        }
                    }
                    "profile_new" => {
                        let name = text.trim();

                        if mcp_push(fx, crate::mcp::McpChange::NewProfile(name.into()), vec![], s) {
                            s.mcp_pending_profile = Some(name.into());
                        }
                    }
                    "profile_rename" => {
                        let new = text.trim();
                        let old = self.config.chat.mcp_profile.trim().to_owned();

                        if mcp_push(fx, crate::mcp::McpChange::Rename { old, new: new.into() }, vec![], s) {
                            s.mcp_pending_profile = Some(new.into());
                        }
                    }
                    _ => {}
                }
                s.editing = None;
            }
            Slot::Text(section, key) => {
                self.settings_do(0, Do::Put(section, key, Value::Text(text.into())), fx);
            }
            Slot::Append(section, key) => {
                let mut list = self.list(&section, &key);
                if text.is_empty() || list.iter().any(|x| x == text) {
                    return;
                }
                list.push(text.into());
                put(fx, &section, &key, Value::List(list));
            }
            Slot::Engine(index) => {
                use crate::config::{engine, ENGINES};
                let Some((prefix, _, url)) = engine(text) else { return };
                let mut list = self.config.start.search_engines.clone();
                if ENGINES.iter().any(|e| e.0.eq_ignore_ascii_case(prefix))
                    || list.iter().enumerate().any(|(i, line)| Some(i) != index &&
                        engine(line).is_some_and(|e| e.0.eq_ignore_ascii_case(prefix))) { return; }
                if let Some(i) = index {
                    let Some(old) = list.get_mut(i) else { return };
                    if engine(old).is_some_and(|e| e.2 == self.config.start.web_search) {
                        put(fx, "start", "web_search", Value::Text(url.into()));
                    }
                    *old = text.into();
                } else { list.push(text.into()); }
                put(fx, "start", "search_engines", Value::List(list));
            }
            Slot::FocusApp => {}
            Slot::FocusSite => {
                if let Some(site) = crate::focus::domain(text)
                    && !self.saved.focus.as_ref().is_some_and(|f| f.sites.contains(&site))
                {
                    self.on_action(self.now, 0, crate::msg::Action::FocusSite(site), fx);
                }
            }
            Slot::Site => {
                let (name, url) = pair().unwrap_or_else(|| (host(text).to_string(), text.into()));
                if !is_web(&url) || self.config.sites.server.iter().any(|s| s.url == url) {
                    return;
                }
                let mut all = self.config.sites.server.clone();
                all.push(crate::config::SiteConfig { name, url });
                fx.push(Effect::EditConfig(Edit::Sites(all)));
            }
            Slot::Calendar => {
                let mut list = self.config.calendar.sources.clone();
                // Without a name a free one is chosen, so a calendar that was added before is not overwritten.
                let free = || {
                    let named = (2..).map(|i| crate::tf!("Lịch {i}", "Calendar {i}"));
                    std::iter::once(crate::t!("Lịch", "Calendar").to_string()).chain(named).find(|n| !list.contains(n)).unwrap_or_default()
                };
                let (name, url) = pair().unwrap_or_else(|| (free(), text.into()));
                let url = url.replacen("webcal://", "https://", 1);
                if !is_web(&url) {
                    return;
                }
                if !list.contains(&name) {
                    list.push(name.clone());
                }
                // Store the address first, so it can be read when the new configuration comes.
                fx.push(Effect::Settings(Ask::Secret(CALENDARS.into(), name, url)));
                put(fx, "calendar", "sources", Value::List(list));
            }
            Slot::City => {
                if !text.is_empty() {
                    self.widget_do(
                        self.now,
                        crate::widget::Do::Online(crate::widget::online::Do::CitySearch(text.into())),
                        fx,
                    );
                }
            }
            Slot::Zone => {
                let mut list = self.config.world_clock.places.clone();
                // Nothing matches: the box stays to type again, and no line is added that never shows a time.
                match zones::search(text, &list).first().filter(|_| !text.is_empty()) {
                    Some(city) => {
                        list.push(city.name.into());
                        put(fx, "world_clock", "places", Value::List(list));
                    }
                    None => {
                        if let Some(s) = &mut self.settings {
                            s.editing = Some(Slot::Zone);
                        }
                    }
                }
            }
            Slot::Secret("chat", key) => {
                if let Some(s) = &mut self.settings {
                    s.text.clear();
                }
                if !text.is_empty() {
                    fx.push(Effect::Settings(Ask::Secret("chat".into(), key, text.into())));
                }
            }
            Slot::Secret("mcp", key) => {
                if let Some(s) = &mut self.settings {
                    if !text.is_empty() {
                        s.mcp_draft.secrets.insert(key, crate::data::Secret(text.into()));
                    } else {
                        s.mcp_draft.secrets.remove(&key);
                    }
                    s.text.clear();
                }
            }
            Slot::Secret(id, key) => {
                if let Some(s) = &mut self.settings && s.plugin == Some(id) {
                    if !text.is_empty() {
                        s.stage_field(&key, text);
                    } else {
                        s.plugin_form.draft.remove(&key);
                    }
                }
            }
            Slot::ThemeSaveName => {
                let name = text.trim();
                if name.is_empty() {
                    return;
                }
                let look_now = self.look();
                let id = look::unique_custom_id(name, &self.custom_themes);
                let saved = CustomTheme {
                    id: id.clone(),
                    name: name.into(),
                    top: look_now.top,
                    deep: look_now.deep,
                    accent: look_now.accent_override.or(look_now.accent),
                    corners: look_now.corners,
                    thin_border: look_now.thin_border,
                };
                self.snapshot_theme_undo();
                self.custom_themes.push(saved);
                let full_id = format!("{CUSTOM_PREFIX}{id}");
                self.config.appearance.theme = full_id.clone();
                self.config.appearance.background_top.clear();
                self.config.appearance.background_bottom.clear();
                put(fx, "appearance", "theme", Value::Text(full_id));
                put(fx, "appearance", "background_top", Value::Text(String::new()));
                put(fx, "appearance", "background_bottom", Value::Text(String::new()));
                fx.push(Effect::Settings(Ask::SaveThemes(look::format_custom_themes(&self.custom_themes))));
                self.tint();
            }
            Slot::ThemeRename(id) => {
                let name = text.trim();
                if name.is_empty() {
                    return;
                }
                if let Some(t) = self.custom_themes.iter_mut().find(|t| t.id == id) {
                    t.name = name.into();
                    fx.push(Effect::Settings(Ask::SaveThemes(look::format_custom_themes(&self.custom_themes))));
                }
            }
            Slot::ThemePasteCode => {
                self.settings_do(0, Do::ApplyShareCode(text.into()), fx);
            }
        }
    }

    /// The name to show for a cluster, built in or from a plugin.
    pub fn cluster_name<'a>(&'a self, id: &'a str) -> &'a str {
        if id == STATUS_ID {
            return crate::t!("Trạng thái", "Status");
        }
        if id == CLOCK_ID {
            return crate::t!("Ngày giờ và thời tiết", "Date, time and weather");
        }
        let plugin = || self.widgets.plugins.iter().find(|p| p.id == id).map(|p| p.name.as_str());
        find_tile(id).map(|i| i.name).or_else(plugin).unwrap_or(id)
    }

    /// The parts of the cluster `id` that can be chosen, and which of them are on the bar. At least one is always
    /// shown.
    pub fn bar_parts(&self, id: &str) -> Vec<(Part, bool)> {
        use crate::data::QuotaState;
        use crate::msg::Tab;
        let (all, chosen, usual): (Vec<Part>, &[String], usize) = match id {
            "machine" => {
                let gpu = self.sample.gpu.is_some();
                let mut all: Vec<Part> = [Tab::Cpu, Tab::Gpu, Tab::Ram]
                    .into_iter()
                    .filter(|t| *t != Tab::Gpu || gpu)
                    .map(Part::Machine)
                    .collect();
                all.push(Part::Disk);
                (all, &self.config.machine.show, 1)
            }
            "quota" => {
                let ready = self.quotas.iter().filter(|q| q.state != QuotaState::NotSignedIn && !q.windows.is_empty());
                (ready.map(|q| Part::Quota(q.tool)).collect(), &self.config.quota.show, 2)
            }
            _ => return vec![],
        };
        let on = |p: &Part| chosen.iter().any(|k| k == p.key());
        let any = all.iter().any(on);
        all.iter().enumerate().map(|(i, p)| (*p, if any { on(p) } else { i < usual })).collect()
    }

    /// The clusters in the four places of the bar, in the order they are shown.
    pub fn bar_order(&self) -> [Vec<WidgetId>; 4] {
        self.config.bar.zones().map(|v| v.iter().map(|x| intern(x)).collect())
    }
}

/// The widgets that match the search text: by name first, then by description and group.
pub fn search(query: &str) -> Vec<&'static Info> {
    let mut hits: Vec<(f32, &Info)> = widget::ALL
        .iter()
        .enumerate()
        .filter_map(|(index, i)| {
            let score = |item: &Info, english| {
                fits(query, item.name, &format!("{} {}", item.about, item.group.localized(english)))
            };
            let vi = score(&widget::ALL.vi[index], false);
            let en = score(&widget::ALL.en[index], true);
            let translated = (crate::lang::active() > 1)
                .then(|| fits(query, i.name, &format!("{} {}", i.about, i.group.name()))).flatten();
            Some((vi.into_iter().chain(en).chain(translated).max_by(f32::total_cmp)?, i))
        })
        .collect();
    hits.sort_by(|a, b| b.0.total_cmp(&a.0));
    hits.into_iter().map(|h| h.1).collect()
}

/// How well something called `name` with the description `about` matches the search text.
pub fn fits(query: &str, name: &str, about: &str) -> Option<f32> {
    use crate::search::{bare, matches, ways};
    let (name, about) = (bare(name), bare(about));
    let best = ways(query.trim()).iter().map(|q| matches(&name, &about, q)).fold(0.0, f32::max);
    (best > 0.0).then_some(best)
}

fn put(fx: &mut Vec<Effect>, section: &str, key: &str, value: Value) {
    fx.push(Effect::EditConfig(Edit::Put(section.into(), key.into(), value)));
}

fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |x| x.1);
    rest.split(['/', '?', ':']).next().unwrap_or(rest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::data::Saved;
    use crate::msg::{Action, Msg};

    fn run(app: &mut App, what: Do) -> Vec<Effect> {
        app.on(app.now + 1, Msg::Do(0, Action::Settings(what))).into_iter().filter(|e| !matches!(e, Effect::Wake(_) | Effect::Widgets(..))).collect()
    }

    fn app() -> App {
        let mut config = Config::default();
        config.bar.left = ["wallpaper", "project", "machine", "quota"].map(String::from).into();
        config.bar.right = ["apps", "github"].map(String::from).into();
        let mut app = App::new(config, Saved::default());
        // Start the bar sources before collecting effects from settings actions.
        app.on(0, Msg::Event(crate::msg::Event::Wake));
        app
    }

    #[test]
    fn screenshot_recording_commits_once_on_main_release_and_cancels() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Capture));
        let key = |vk, down| Do::ShortcutKey { vk, down };
        for modifiers_first in [true, false] {
            run(&mut app, Do::RecordShortcut);
            for vk in [0x5B, 0xA0, 0x53, 0x53] {
                assert!(run(&mut app, key(vk, true)).is_empty());
            }
            if modifiers_first { run(&mut app, key(0x5B, false)); }
            assert_eq!(app.settings.as_ref().unwrap().recording.as_ref().unwrap().label(), "Win+Shift+S");
            let fx = run(&mut app, key(0x53, false));
            let [Effect::EditConfig(edit)] = fx.as_slice() else { panic!("{fx:?}") };
            let saved = crate::config::edit("", edit).unwrap();
            assert_eq!(crate::config::parse(&saved).unwrap().screenshot.shortcut, "Win+Shift+S");
            assert!(run(&mut app, key(0xA0, false)).is_empty());
        }
        run(&mut app, Do::RecordShortcut);
        for (vk, down) in [(0x53, true), (0x53, false), (0x5B, true), (0x20, true), (0x20, false), (0x5B, false)] {
            assert!(run(&mut app, key(vk, down)).is_empty());
        }
        run(&mut app, key(0x71, true));
        assert!(run(&mut app, key(0x1B, true)).is_empty());
        assert!(run(&mut app, key(0x71, false)).is_empty());
        assert!(app.settings.as_ref().unwrap().recording.is_none());
        run(&mut app, Do::RecordShortcut);
        let fx = run(&mut app, Do::Put("screenshot".into(), "shortcut".into(), Value::Text(String::new())));
        let [Effect::EditConfig(edit)] = fx.as_slice() else { panic!("{fx:?}") };
        let saved = crate::config::edit("[screenshot]\nshortcut='F2'", edit).unwrap();
        assert!(crate::config::parse(&saved).unwrap().screenshot.shortcut.is_empty());
        assert!(app.settings.unwrap().recording.is_none());
    }

    #[test]
    fn mcp_failed_save_keeps_selection() {
        let mut app = app();
        let fx = run(&mut app, Do::Open(Tab::Chat));
        let id = app.settings.as_ref().unwrap().mcp_request.unwrap();
        assert!(fx.contains(&Effect::Settings(Ask::Mcp(id, McpJob::Load))));
        let mut fx = vec![];
        mcp_result(&mut app, id, McpData::Mcp(Err("bad")), &mut fx);
        assert!(run(&mut app, Do::McpAddSave).iter().all(|e| !matches!(e, Effect::Settings(Ask::Mcp(..)))));
        run(&mut app, Do::McpRetry);
        let retry = app.settings.as_ref().unwrap().mcp_request.unwrap();
        mcp_result(&mut app, id, McpData::Mcp(Ok(Default::default())), &mut fx);
        assert_eq!(app.settings.as_ref().unwrap().mcp_request, Some(retry));
        mcp_result(&mut app, retry, McpData::Mcp(Ok(Default::default())), &mut fx);
        run(&mut app, Do::McpProfileNew);
        let pending = run(&mut app, Do::Typed("Work".into()));
        assert!(pending.iter().any(|e| matches!(e, Effect::Settings(Ask::Mcp(_, McpJob::Change { .. })))));
        assert!(!pending.iter().any(|e| matches!(e, Effect::EditConfig(_))));
        let change = app.settings.as_ref().unwrap().mcp_request.unwrap();
        mcp_result(&mut app, change, McpData::Mcp(Err("failed")), &mut fx);
        assert!(fx.is_empty());
        assert!(app.config.chat.mcp_profile.is_empty());
    }

    #[test]
    fn ask_ai_invalid_model_stays_in_the_editor() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Chat));
        run(&mut app, Do::Edit(Some(Slot::Text("chat".into(), "codex_model".into()))));
        let fx = run(&mut app, Do::Typed("bad&dir".into()));
        assert!(app.settings.as_ref().unwrap().editing.is_some());
        assert!(!fx.iter().any(|e| matches!(e, Effect::EditConfig(_))));
    }

    #[test]
    fn recent_controls_survive_navigation_and_undo_only_the_selected_row() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Clock));
        let mut src = String::new();
        for (section, key) in [
            ("clock", "seconds"), ("clock", "weekday"), ("clock", "two_lines"),
            ("clock", "twelve_hour"), ("calendar", "lunar"), ("calendar", "chime"),
        ] {
            let fx = run(&mut app, Do::Put(section.into(), key.into(), Value::Bool(true)));
            let [Effect::EditConfig(edit)] = fx.as_slice() else { panic!("{fx:?}") };
            src = crate::config::edit(&src, edit).unwrap();
        }
        run(&mut app, Do::Close);
        run(&mut app, Do::Open(Tab::Hello));
        assert_eq!(app.recent_settings.len(), 5);
        let recent = app.recent_settings[1].clone();
        assert_eq!(recent.field, ("calendar", "lunar"));
        let fx = run(&mut app, Do::UndoChange(recent.clone()));
        let [Effect::EditConfig(edit)] = fx.as_slice() else { panic!("{fx:?}") };
        let restored = crate::config::edit(&src, edit).unwrap();
        assert!(restored.contains("chime = true") && !restored.contains("lunar"));
        assert!(run(&mut app, Do::UndoChange(recent)).is_empty());
    }

    #[test]
    fn reset_requires_separate_confirmation(){
        let mut a=app();
        run(&mut a,Do::Open(Tab::Backup));
        assert!(run(&mut a,Do::ConfirmReset).is_empty());
        for keys in [false,true]{
            run(&mut a,Do::Reset(Some(keys)));
            assert_eq!(run(&mut a,Do::ConfirmReset),[Effect::Settings(Ask::Reset(keys))]);
            assert!(run(&mut a,Do::ConfirmReset).is_empty());
        }
    }

    #[test]
    fn plugin_debug_does_not_print_draft_or_submitted_keys() {
        let mut form = PluginForm::default();
        form.draft.insert("key".into(), "fake-sensitive".into());
        let check = PluginCheck {
            use_session: false,
            id: "demo",
            turn: 1,
            public: Default::default(),
            secrets: form.draft.clone(),
        };
        assert!(!format!("{form:?}").contains("fake-sensitive"));
        assert!(!format!("{:?}", Ask::CheckPlugin(Box::new(check))).contains("fake-sensitive"));
    }

    #[test]
    fn chat_key_is_saved_separately_from_plugin_drafts() {
        let mut app = app();
        let url = "https://example.org/chat".to_owned();
        run(&mut app, Do::Open(Tab::Ai));
        run(&mut app, Do::Edit(Some(Slot::Secret("chat", url.clone()))));
        run(&mut app, Do::Typing("fake".into()));
        let fx = run(&mut app, Do::Save);
        assert!(fx.contains(&Effect::Settings(Ask::Secret("chat".into(), url, "fake".into()))));
        assert!(app.settings.unwrap().plugin_form.draft.is_empty());
    }

    #[test]
    fn clipboard_keys_need_an_explicit_prefix() {
        assert!(key_matches("lin_api_…", "lin_api_0123456789abcdef"));
        assert!(key_matches("sk-…", "sk-abcdefghijklmno"));
        assert!(!key_matches("…", "sk-abcdefghijklmno"));
        assert!(!key_matches("sk-…", "sk-short"));
        assert!(!key_matches("sk-…", "sk-abcd efghijklmnop"));
        assert!(!key_matches("sk-…", "lin_api_0123456789abcdef"));
    }

    #[test]
    fn a_new_widget_goes_to_the_outer_end_and_comes_off_again() {
        let mut app = app();
        run(&mut app, Do::Place(intern("weather"), Some(Side::Left)));
        assert_eq!(app.config.bar.left, ["weather", "wallpaper", "project", "machine", "quota"]);
        run(&mut app, Do::Place(intern("weather"), Some(Side::Right)));
        assert_eq!(app.config.bar.left, ["wallpaper", "project", "machine", "quota"]);
        assert_eq!(app.config.bar.right, ["apps", "github", "weather"]);
        let fx = run(&mut app, Do::Place(intern("weather"), None));
        assert_eq!(app.side_of("weather"), None);
        assert_eq!(fx.len(), 4, "ghi cả bốn chỗ");
    }

    #[test]
    fn dragging_reorders_live_and_saves_only_on_drop() {
        let mut app = app();
        let step = |app: &mut App, id: &str, step| run(app, Do::Sort { id: code(id), step, bar: true });
        let (left, right) = (app.config.bar.left.clone(), app.config.bar.right.clone());

        step(&mut app, "github", Sorted::Start);
        assert_eq!(step(&mut app, "github", Sorted::Near(code("machine"), false)), [], "chưa thả thì chưa ghi file");
        assert_eq!(app.config.bar.left, ["wallpaper", "project", "github", "machine", "quota"]);
        step(&mut app, "github", Sorted::Near(code("machine"), true));
        assert_eq!(app.config.bar.left, ["wallpaper", "project", "machine", "github", "quota"]);
        assert_eq!(app.config.bar.right, ["apps"]);
        // Esc brings back exactly what was there and writes nothing.
        assert_eq!(step(&mut app, "github", Sorted::Cancel), []);
        assert_eq!((&app.config.bar.left, &app.config.bar.right), (&left, &right));
        assert_eq!(app.sorting, None);

        // Dragged to the other side, to the mark at the end of each side.
        step(&mut app, "project", Sorted::Start);
        step(&mut app, "project", Sorted::Near(RIGHT_END, false));
        assert_eq!(app.config.bar.right, ["apps", "github", "project"]);
        step(&mut app, "project", Sorted::Near(LEFT_END, true));
        assert_eq!(app.config.bar.left, ["wallpaper", "machine", "quota", "project"]);
        assert_eq!(step(&mut app, "project", Sorted::Drop).len(), 4, "ghi cả bốn chỗ");

        // Picked up and put back in its place is not written, and an unknown id is ignored.
        step(&mut app, "project", Sorted::Start);
        assert_eq!(step(&mut app, "project", Sorted::Drop), []);
        step(&mut app, "missing", Sorted::Start);
        assert_eq!(app.sorting, None);
    }

    #[test]
    fn moving_a_widget_across_all_places_keeps_a_single_copy() {
        let mut app = app();
        for zone in Zone::ALL {
            let edits = run(&mut app, Do::Zone("machine", zone));
            assert_eq!(edits.len(), 4);
            assert_eq!(app.zone_of("machine"), Some(zone));
            assert_eq!(app.on_bar().filter(|id| *id == "machine").count(), 1);
        }
        run(&mut app, Do::Zone(STATUS_ID, Zone::LeftEdge));
        assert_eq!(app.zone_of(STATUS_ID), Some(Zone::LeftEdge));
        run(&mut app, Do::Zone(STATUS_ID, Zone::RightEdge));
        assert!(!app.config.bar.has(STATUS_ID));
    }

    #[test]
    fn dragging_a_cluster_off_the_bar_removes_it() {
        let mut app = app();
        let step = |app: &mut App, step| run(app, Do::Sort { id: code("github"), step, bar: true });
        step(&mut app, Sorted::Start);
        step(&mut app, Sorted::Away);
        assert!(app.sorting.as_ref().unwrap().away);
        assert_eq!(app.pill, crate::app::Pill::Said("Thả tay để bỏ GitHub".into()));
        // Brought back, it is still there.
        step(&mut app, Sorted::Near(code("apps"), true));
        assert_eq!(app.config.bar.right, ["apps", "github"]);
        step(&mut app, Sorted::Away);
        assert_eq!(step(&mut app, Sorted::Drop).len(), 4);
        assert_eq!(app.side_of("github"), None);
        assert_eq!(app.pill, crate::app::Pill::Said("Đã bỏ GitHub khỏi thanh".into()));
    }

    #[test]
    fn parts_of_a_cluster_are_chosen_one_by_one_and_never_all_hidden() {
        use crate::msg::Tab as Card;
        let mut app = app();
        let (cpu, gpu, ram, disk) = (
            Part::Machine(Card::Cpu),
            Part::Machine(Card::Gpu),
            Part::Machine(Card::Ram),
            Part::Disk,
        );
        app.sample.gpu = Some(5);
        assert_eq!(app.bar_parts("machine"), [(cpu, true), (gpu, false), (ram, false), (disk, false)]);
        let id = intern("machine");
        let fx = run(&mut app, Do::Part(id, ram));
        let list = |v: &[&str]| Value::List(v.iter().map(|s| s.to_string()).collect());
        assert_eq!(fx, [Effect::EditConfig(Edit::Put("machine".into(), "show".into(), list(&["cpu", "ram"])))]);
        run(&mut app, Do::Part(id, cpu));
        assert_eq!(app.bar_parts("machine"), [(cpu, false), (gpu, false), (ram, true), (disk, false)]);
        assert_eq!(run(&mut app, Do::Part(id, ram)), [], "phần cuối cùng thì giữ lại");

        let fx = run(&mut app, Do::Part(id, disk));
        assert_eq!(fx, [Effect::EditConfig(Edit::Put("machine".into(), "show".into(), list(&["ram", "disk"])))]);
        assert!(app.bar_parts("machine").into_iter().any(|(p, on)| p == Part::Disk && on));

        // A PC without a separate GPU while the configuration asks for the GPU only: there is still something to show.
        app.config.machine.show = vec!["gpu".into()];
        app.sample.gpu = None;
        assert_eq!(app.bar_parts("machine"), [(cpu, true), (ram, false), (disk, false)]);
    }

    #[test]
    fn widgets_are_found_by_name_then_by_what_they_do() {
        let ids = |q: &str| search(q).iter().map(|i| i.id).collect::<Vec<_>>();
        assert_eq!(ids("pin")[..2], ["battery", "device_batteries"]);
        assert!(ids("bàn phím").contains(&"device_batteries"));
        assert!(ids("json").contains(&"dev_tools"));
        assert!(ids("qqqq").is_empty());
    }

    #[test]
    fn escape_clears_the_search_before_closing() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Bar));
        run(&mut app, Do::Query("lịch".into()));
        run(&mut app, Do::Pick(Some(intern("github"))));
        run(&mut app, Do::Escape);
        assert_eq!(app.settings.as_ref().unwrap().query, "");
        run(&mut app, Do::Escape);
        assert_eq!(app.settings.as_ref().unwrap().picked, None);
        run(&mut app, Do::Escape);
        assert!(app.settings.is_none());
    }

    #[test]
    fn a_calendar_address_is_a_secret_and_never_reaches_the_config() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Clock));
        run(&mut app, Do::Edit(Some(Slot::Calendar)));
        let fx = run(&mut app, Do::Typed("Lịch riêng webcal://x.example/abc.ics".into()));
        assert_eq!(
            fx,
            [
                Effect::Settings(Ask::Secret("calendar".into(), "Lịch riêng".into(), "https://x.example/abc.ics".into())),
                Effect::EditConfig(Edit::Put("calendar".into(), "sources".into(), Value::List(vec!["Lịch riêng".into()]))),
            ]
        );
        assert_eq!(app.settings.as_ref().unwrap().editing, None);
    }

    #[test]
    fn a_calendar_without_a_name_never_replaces_another() {
        let mut app = app();
        app.config.calendar.sources = vec!["Lịch".into(), "Lịch 2".into()];
        run(&mut app, Do::Open(Tab::Clock));
        run(&mut app, Do::Edit(Some(Slot::Calendar)));
        let fx = run(&mut app, Do::Typed("https://x.example/moi.ics".into()));
        assert_eq!(fx[0], Effect::Settings(Ask::Secret("calendar".into(), "Lịch 3".into(), "https://x.example/moi.ics".into())));
    }

    #[test]
    fn custom_engine_add_edit_and_remove_default() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Start));
        let original = "vd Ví dụ https://example.org/?q={}";
        let edited = "vd Mới https://example.net/?q={}";
        for (index, line) in [(None, original), (Some(0), edited)] {
            run(&mut app, Do::Edit(Some(Slot::Engine(index))));
            let fx = run(&mut app, Do::Typed(line.into()));
            let Some(Effect::EditConfig(Edit::Put(_, _, Value::List(list)))) = fx.last() else { panic!() };
            assert_eq!(list, &[line]);
            app.config.start.search_engines = list.clone();
            let url = crate::config::engine(line).unwrap().2;
            if index.is_some() {
                assert!(fx.contains(&Effect::EditConfig(Edit::Put("start".into(), "web_search".into(), Value::Text(url.into())))));
            }
            app.config.start.web_search = url.into();
        }
        let fx = run(&mut app, Do::Remove("start".into(), "search_engines".into(), edited.into()));
        assert!(matches!(fx.last(), Some(Effect::EditConfig(Edit::Put(_, _, Value::List(v)))) if v.is_empty()));
        assert_eq!(fx.len(), 2);
    }

    #[test]
    fn typed_rows_are_checked_before_they_are_kept() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Ai));
        for bad in ["", "api", "ftp://x"] {
            run(&mut app, Do::Edit(Some(Slot::Site)));
            assert!(run(&mut app, Do::Typed(bad.into())).is_empty(), "{bad}");
        }
        run(&mut app, Do::Edit(Some(Slot::Site)));
        let fx = run(&mut app, Do::Typed("https://api.example.com/health".into()));
        let [Effect::EditConfig(Edit::Sites(list))] = fx.as_slice() else { panic!("{fx:?}") };
        assert_eq!((list[0].name.as_str(), list.len()), ("api.example.com", 1));
    }

    #[test]
    fn bar_status_can_hide_every_icon_and_restore_one() {
        let mut app = app();
        for (id, _) in STATUS_ICONS {
            let fx = run(&mut app, Do::StatusIcon(id));
            assert!(!app.config.bar.shows(id));
            assert!(fx.iter().any(|e| matches!(e, Effect::EditConfig(_))));
        }
        assert_eq!(app.config.bar.hidden_status.len(), 8);
        run(&mut app, Do::StatusIcon("time"));
        assert!(app.config.bar.shows("time"));
        assert!(!app.config.bar.shows("date"));
    }

    #[test]
    fn switch_sliders_commit_only_on_release() {
        let mut app = app();
        let mut fx = vec![];
        app.settings_do(0, Do::Open(Tab::Start), &mut fx);
        for (dim, key, value) in [(false, "alt_tab_size", 125), (true, "alt_tab_dim", 30)] {
            fx.clear();
            app.settings_do(0, Do::SwitchSlider(dim, value), &mut fx);
            assert_eq!(app.settings.as_ref().unwrap().switch_slider, Some((dim, value)));
            assert!(!fx.iter().any(|f| matches!(f, Effect::EditConfig(_))));
            app.settings_do(0, Do::FinishSize, &mut fx);
            assert!(fx.contains(&Effect::EditConfig(Edit::Put("start".into(), key.into(), Value::Int(value.into())))));
            assert!(app.settings.as_ref().unwrap().switch_slider.is_none());
        }
    }

    #[test]
    fn icon_spacing_tracks_the_visible_gap_without_overwriting_preferences() {
        let mut app = app();
        app.config.bar.icon_spacing = 6;
        let mut fx = vec![];
        app.settings_do(0, Do::Open(Tab::Bar), &mut fx);
        for (size, gap) in [(22, 6), (16, 12), (19, 9), (22, 6)] {
            app.settings_do(0, Do::BarSize(false, size), &mut fx);
            assert_eq!(app.icon_spacing(), gap);
            assert_eq!(app.config.bar.icon_spacing, 6);
        }
        app.settings_do(0, Do::BarSize(false, 16), &mut fx);
        app.settings_do(0, Do::IconSpacing(6), &mut fx);
        assert_eq!(app.icon_spacing(), 12);
        assert!(!fx.iter().any(|f| matches!(f, Effect::EditConfig(_))));
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "icon_spacing".into(), Value::Int(12)))));
    }

    #[test]
    fn the_clock_beside_the_pill_can_be_dragged_and_put_back() {
        let mut app = app();
        let step = |app: &mut App, step| run(app, Do::Sort { id: code(CLOCK_ID), step, bar: true });
        let before = app.config.bar.clone();
        step(&mut app, Sorted::Start);
        step(&mut app, Sorted::Near(code("machine"), true));
        step(&mut app, Sorted::Drop);
        let left = &app.config.bar.left;
        let at = |id: &str| left.iter().position(|x| x == id).unwrap();
        assert_eq!(at(CLOCK_ID), at("machine") + 1);
        // Dragged off the bar it goes back beside the pill.
        step(&mut app, Sorted::Start);
        step(&mut app, Sorted::Away);
        step(&mut app, Sorted::Drop);
        assert_eq!(app.config.bar.zones(), before.zones());
        // A cluster dropped on it becomes the first one of that side.
        let first = |app: &mut App, step| run(app, Do::Sort { id: code("machine"), step, bar: true });
        first(&mut app, Sorted::Start);
        first(&mut app, Sorted::Near(code(CLOCK_ID), false));
        first(&mut app, Sorted::Drop);
        assert_eq!(app.config.bar.right[0], "machine");
    }

    #[test]
    fn bar_size_commits_only_on_release() {
        let mut app = app();
        let mut fx = vec![];
        app.settings_do(0, Do::Open(Tab::Bar), &mut fx);
        app.settings_do(0, Do::SideWidth(63), &mut fx);
        assert_eq!(app.side_width(), 63);
        assert_eq!(app.bar_height(), 34.);
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "width".into(), Value::Int(63)))));
        fx.clear();
        app.settings_do(0, Do::BarSize(true, 50), &mut fx);
        assert_eq!(app.bar_height(), 50.);
        assert_eq!(app.config.bar.height, 34);
        assert!(!fx.iter().any(|f| matches!(f, Effect::EditConfig(_))));
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "height".into(), Value::Int(50)))));
        app.settings_do(0, Do::BarSize(false, 16), &mut fx);
        assert_eq!(app.bar_icon(), 16.);
        app.settings_do(0, Do::IconSpacing(18), &mut fx);
        assert_eq!(app.icon_spacing(), 18);
        assert_eq!(app.config.bar.icon_spacing, 9);
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "icon_spacing".into(), Value::Int(18)))));
        app.settings_do(0, Do::BackgroundOpacity(0), &mut fx);
        assert_eq!(app.background_opacity(), 0);
        assert_eq!(app.config.bar.background_opacity, 100);
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "background_opacity".into(), Value::Int(0)))));
        app.settings_do(0, Do::AppPosition(35), &mut fx);
        assert_eq!(app.app_alignment(), Some(crate::config::AppAlignment::At(35)));
        assert_eq!(app.config.bar.app_alignment, None);
        app.settings_do(0, Do::FinishSize, &mut fx);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("bar".into(), "app_alignment".into(), Value::Int(35)))));
    }

    #[test]
    fn first_run_mark_lasts_until_the_window_closes() {
        let mut app = app();
        assert!(!Tab::ALL.contains(&Tab::Hello), "--check dùng Tab::ALL nên không mở Tổng quan");
        app.settings = Some(Settings { tab: Tab::Hello, hello: true, ..Settings::default() });

        run(&mut app, Do::Open(Tab::Bar));
        let s = app.settings.as_ref().unwrap();
        assert_eq!(s.tab, Tab::Bar);
        assert!(s.hello && !s.arrange, "trang Thanh mở phần Kiểu dáng trước");

        run(&mut app, Do::Close);
        run(&mut app, Do::Open(Tab::Hello));
        assert!(!app.settings.as_ref().unwrap().hello);

        run(&mut app, Do::Widgets);
        let s = app.settings.as_ref().unwrap();
        assert!(s.tab == Tab::Widgets && s.arrange);
    }

    #[test]
    fn world_clock_city_is_picked_from_the_list() {
        let mut app = app();
        app.config.world_clock.places = vec!["Tokyo".into()];
        run(&mut app, Do::Open(Tab::Clock));
        let fx = run(&mut app, Do::Edit(Some(Slot::Zone)));
        assert_eq!(fx, [Effect::Widget(crate::widget::Ask::Time(crate::widget::time::Ask::Zones))]);
        // The name of a country works too, and the real name of the city is written.
        let fx = run(&mut app, Do::Typed("đức".into()));
        let list = |items: &[&str]| Value::List(items.iter().map(|s| s.to_string()).collect());
        assert_eq!(fx, [Effect::EditConfig(Edit::Put("world_clock".into(), "places".into(), list(&["Tokyo", "Berlin"])))]);
        assert_eq!(app.settings.as_ref().unwrap().editing, None);

        // With something that does not exist, or nothing typed yet, the box stays open and nothing is added.
        for text in ["qqqq", ""] {
            run(&mut app, Do::Edit(Some(Slot::Zone)));
            assert_eq!(run(&mut app, Do::Typed(text.into())), []);
            assert_eq!(app.settings.as_ref().unwrap().editing, Some(Slot::Zone));
        }
    }

    #[test]
    fn weather_city_slot_searches_city() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Hello));
        run(&mut app, Do::Edit(Some(Slot::City)));
        let fx = run(&mut app, Do::Typed("Hà Nội".into()));
        assert_eq!(
            fx,
            [Effect::Widget(crate::widget::Ask::Online(crate::widget::online::Ask::SearchCity("Hà Nội".into())))]
        );
    }

    #[test]
    fn mail_preserves_input_and_ignores_cancelled_results() {
        use super::mail::{Do as M, Job, Provider, Step};
        let mut app = app();
        app.config.mail.google_client_id = Some(String::new());
        let mut send = |action| run(&mut app, Do::Mail(action));
        send(M::Add);
        send(M::Choose(Provider::Gmail));
        send(M::Email("an@gmail.com".into()));
        send(M::Password(crate::data::Secret("abcd efgh ijkl mnop".into())));
        let fx = send(M::Submit);
        let [Effect::Settings(Ask::Mail(id, Job::Imap { password, .. }))] = &fx[..] else { panic!() };
        assert_eq!(password.0, "abcdefghijklmnop");
        send(M::Done(*id, Err(mail::Failure::Message("lỗi"))));
        let m = &app.settings.as_ref().unwrap().mail;
        assert_eq!(m.password.0, "abcd efgh ijkl mnop");
        assert_eq!(m.error, Some("lỗi"));
        let fx = run(&mut app, Do::Mail(M::Submit));
        let [Effect::Settings(Ask::Mail(id, _))] = &fx[..] else { panic!() };
        assert!(run(&mut app, Do::Escape).contains(&Effect::Settings(Ask::CancelMail(*id))));
        run(&mut app, Do::Mail(M::Done(*id, Ok(()))));
        assert_eq!(app.settings.as_ref().unwrap().mail.step, Step::Form(Provider::Gmail));
        run(&mut app, Do::Escape);
        assert_eq!(app.settings.as_ref().unwrap().mail.step, Step::Choose);
        run(&mut app, Do::Mail(M::Choose(Provider::Other)));
        run(&mut app, Do::Mail(M::Email("a@example.org".into())));
        run(&mut app, Do::Mail(M::Password(crate::data::Secret("  test  ".into()))));
        let fx = run(&mut app, Do::Mail(M::Submit));
        assert!(matches!(&fx[..], [Effect::Settings(Ask::Mail(_, Job::Imap {password, server: None, ..}))] if password.0 == "  test  "));
    }

    #[test]
    fn changing_motion_in_look_tab_pulses_preview_and_clears_after_deadline() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Look));
        assert_eq!(app.settings.as_ref().unwrap().motion_pulse_until, None);

        let mut cfg = app.config.clone();
        cfg.appearance.motion = crate::config::MotionFeel::Smooth;
        let fx = app.on(100, Msg::Event(crate::msg::Event::Config(Box::new(cfg))));
        let until = app.settings.as_ref().unwrap().motion_pulse_until.expect("phải kích hoạt ô xem thử");
        assert!(until > 100);
        assert!(fx.iter().any(|e| matches!(e, Effect::Wake(Some(t)) if *t <= until)));

        app.on(until, Msg::Event(crate::msg::Event::Wake));
        assert_eq!(app.settings.as_ref().unwrap().motion_pulse_until, None);

        app.on(until + 50, Msg::Do(0, Action::Settings(Do::PreviewMotion)));
        assert!(app.settings.as_ref().unwrap().motion_pulse_until.is_some());
    }

    #[test]
    fn status_cluster_drags_between_corner_left_right_and_never_leaves_bar() {
        let mut app = app();
        // With the Control Center open -> dragging the status cluster has to close it first.
        app.open = Some(Open {
            monitor: 0,
            place: Place::Card(crate::msg::Card::Control(crate::msg::ControlPage::Main)),
            held: true,
        });
        let step = |app: &mut App, step| run(app, Do::Sort { id: code(STATUS_ID), step, bar: true });

        assert_eq!(app.side_of(STATUS_ID), None);
        step(&mut app, Sorted::Start);
        assert!(app.open.is_none(), "kéo cụm trạng thái phải đóng Control Center trước");
        assert_eq!(app.sorting.as_ref().map(|s| s.id), Some(STATUS_ID));

        step(&mut app, Sorted::Near(code("machine"), false));
        assert_eq!(app.side_of(STATUS_ID), Some(Side::Left));
        assert!(app.config.bar.left.contains(&STATUS_ID.to_string()));
        assert_eq!(step(&mut app, Sorted::Drop).len(), 4);

        // Dragged off the bar and dropped -> it has to go back to its place and not disappear from the bar.
        let before_trai = app.config.bar.left.clone();
        step(&mut app, Sorted::Start);
        step(&mut app, Sorted::Near(code("apps"), true));
        step(&mut app, Sorted::Away);
        assert!(!app.sorting.as_ref().unwrap().away);
        assert!(step(&mut app, Sorted::Drop).is_empty());
        assert_eq!(app.config.bar.left, before_trai);

        // Dropped in the right corner (`RIGHT_EDGE`) -> removed from both lists, to be in the right corner by default.
        step(&mut app, Sorted::Start);
        step(&mut app, Sorted::Near(RIGHT_EDGE, false));
        assert_eq!(app.side_of(STATUS_ID), None);
        assert_eq!(step(&mut app, Sorted::Drop).len(), 4);
        assert!(!app.config.bar.left.iter().any(|x| x == STATUS_ID));
        assert!(!app.config.bar.right.iter().any(|x| x == STATUS_ID));
    }

    #[test]
    fn reopening_current_page_keeps_undo_until_leaving() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Music));
        app.config.music.lyrics = !crate::config::Config::default().music.lyrics;
        run(&mut app, Do::ResetPage);
        let backup = app.settings.as_ref().unwrap().page_undo.clone().unwrap();
        run(&mut app, Do::Advanced);
        run(&mut app, Do::Open(Tab::Music));
        assert_eq!(app.settings.as_ref().unwrap().page_undo.as_ref(), Some(&backup));
        run(&mut app, Do::Open(Tab::Bar));
        assert!(app.settings.as_ref().unwrap().page_undo.is_none());
    }

    #[test]
    fn find_jump_highlights_row_and_clears_on_wake_and_escape() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Bar));
        run(&mut app, Do::Find("kính".into()));
        assert_eq!(app.settings.as_ref().unwrap().find, "kính");

        // The first Esc clears the search box before it closes the Settings window.
        run(&mut app, Do::Escape);
        assert_eq!(app.settings.as_ref().unwrap().find, "");
        assert!(app.settings.is_some());

        // A click on a search result -> jumps to its page, clears the search text, lights up once and goes dark by
        // itself.
        run(&mut app, Do::Find("am luong".into()));
        let fx = app.on(500, Msg::Do(0, Action::Settings(Do::Jump {
            tab: Tab::Start,
            row: "Phím âm lượng hiện trên pill".into(),
        })));
        let s = app.settings.as_ref().unwrap();
        assert_eq!(s.tab, Tab::Start);
        assert_eq!(s.find, "");
        assert_eq!(s.highlight.as_deref(), Some("Phím âm lượng hiện trên pill"));
        let until = s.highlight_until.expect("phải đặt hạn tắt sáng");
        assert!(until > 500);
        assert!(fx.iter().any(|e| matches!(e, Effect::Wake(Some(t)) if *t <= until)));

        app.on(until, Msg::Event(crate::msg::Event::Wake));
        assert_eq!(app.settings.as_ref().unwrap().highlight, None);
        assert_eq!(app.settings.as_ref().unwrap().highlight_until, None);
    }

    #[test]
    fn pill_page_opens_on_style_and_tiles_opens_arrange() {
        let mut app = app();
        run(&mut app, Do::Open(Tab::Pill));
        assert!(!app.settings.as_ref().unwrap().arrange);

        run(&mut app, Do::Arrange(true));
        assert!(app.settings.as_ref().unwrap().arrange);
        assert!(!app.settings.as_ref().unwrap().back);

        run(&mut app, Do::Arrange(false));
        assert!(!app.settings.as_ref().unwrap().arrange);
        assert!(app.settings.as_ref().unwrap().back);

        // From the search box to a row of the Pill page -> opens "Style" and lights up that row.
        run(&mut app, Do::Open(Tab::Bar));
        run(&mut app, Do::Jump { tab: Tab::Pill, row: "Lời bài hát".into() });
        let s = app.settings.as_ref().unwrap();
        assert_eq!(s.tab, Tab::Pill);
        assert!(!s.arrange);
        assert_eq!(s.highlight.as_deref(), Some("Lời bài hát"));

        // Do::Tiles opens "Arrange tiles", selects the tile and asks to scroll to it.
        run(&mut app, Do::Tiles(Some("todos")));
        let s = app.settings.as_ref().unwrap();
        assert_eq!(s.tab, Tab::Tiles);
        assert!(s.arrange);
        assert_eq!(s.picked, Some("todos"));
        assert_eq!(s.pill_reveal.map(|(id, _)| id), Some("todos"));
    }

    #[test]
    fn theme_pick_undo_custom_crud_catalog_ram_and_share_code() {
        let mut app = app();
        app.themes = vec![
            crate::color::theme(&crate::data::Bitmap { w: 4, h: 4, px: [210, 80, 20, 255].repeat(16) }, None),
            crate::color::theme(&crate::data::Bitmap { w: 4, h: 4, px: [20, 100, 210, 255].repeat(16) }, None),
        ];
        run(&mut app, Do::Open(Tab::Look));

        // 1. Each built-in set is used at once on every screen, and can be undone within 10 seconds.
        let orig_t0 = app.themes[0].clone();
        let fx = app.on(1_000, Msg::Do(0, Action::Settings(Do::PickTheme("deep-tide".into()))));
        assert_eq!(app.config.appearance.theme, "deep-tide");
        assert_eq!(app.themes[0].accent, Color::rgb(0x3dd6c6));
        assert!(app.theme_undo.is_some());
        assert!(fx.iter().any(|e| matches!(e, Effect::Wake(Some(t)) if *t <= 11_000)));

        app.on(5_000, Msg::Do(0, Action::Settings(Do::UndoTheme)));
        assert_eq!(app.config.appearance.theme, WALLPAPER_ID);
        assert_eq!(app.themes[0], orig_t0);
        assert!(app.theme_undo.is_none());

        // The wallpaper theme takes its accent from the wallpaper again, other themes keep the picked one.
        let accent = |v: &str| Msg::Do(0, Action::Settings(Do::Put("color".into(), "accent".into(), Value::Text(v.into()))));
        app.on(5_100, accent("#8fd98a"));
        app.on(5_200, Msg::Do(0, Action::Settings(Do::PickTheme("pure_black".into()))));
        assert_eq!(app.config.color.accent, "#8fd98a");
        assert_eq!(app.own_accent(0).unwrap().0, Color::rgb(0x8ab4ff));
        let fx = app.on(5_300, Msg::Do(0, Action::Settings(Do::PickTheme(WALLPAPER_ID.into()))));
        assert!(fx.contains(&Effect::EditConfig(Edit::Put("color".into(), "accent".into(), Value::Text(String::new())))));
        assert_eq!(app.themes[0].accent, orig_t0.accent);
        app.on(5_400, Msg::Do(0, Action::Settings(Do::UndoTheme)));
        assert_eq!((app.config.appearance.theme.as_str(), app.config.color.accent.as_str()), ("pure_black", "#8fd98a"));
        app.on(5_500, Msg::Do(0, Action::Settings(Do::PickTheme(WALLPAPER_ID.into()))));
        app.on(5_600, accent("#8fd98a"));
        assert_eq!(app.own_accent(0).unwrap().0, orig_t0.accent);
        app.on(5_700, accent(""));
        app.theme_undo = None;

        // After 10 seconds the undo button goes away by itself.
        app.on(10_000, Msg::Do(0, Action::Settings(Do::PickTheme("vampire".into()))));
        app.on(20_000, Msg::Event(crate::msg::Event::Wake));
        assert!(app.theme_undo.is_none());

        // 2. Save as a theme of the user, rename, duplicate, delete with two clicks.
        app.on(21_000, Msg::Do(0, Action::Settings(Do::Edit(Some(Slot::ThemeSaveName)))));
        let fx = app.on(21_100, Msg::Do(0, Action::Settings(Do::Typed("Đêm riêng".into()))));
        assert_eq!(app.custom_themes.len(), 1);
        assert_eq!(app.custom_themes[0].name, "Đêm riêng");
        assert!(fx.iter().any(|e| matches!(e, Effect::Settings(Ask::SaveThemes(_)))));
        let cid = app.custom_themes[0].id.clone();

        app.on(21_200, Msg::Do(0, Action::Settings(Do::Edit(Some(Slot::ThemeRename(cid.clone()))))));
        app.on(21_300, Msg::Do(0, Action::Settings(Do::Typed("Đêm tím".into()))));
        assert_eq!(app.custom_themes[0].name, "Đêm tím");

        app.on(21_400, Msg::Do(0, Action::Settings(Do::DuplicateTheme(cid.clone()))));
        assert_eq!(app.custom_themes.len(), 2);

        // The first click only asks, the second one really deletes and goes back to From the wallpaper.
        app.on(21_500, Msg::Do(0, Action::Settings(Do::DeleteTheme(cid.clone()))));
        assert_eq!(app.custom_themes.len(), 2);
        app.on(22_000, Msg::Do(0, Action::Settings(Do::DeleteTheme(cid))));
        assert_eq!(app.custom_themes.len(), 1);
        assert_eq!(app.config.appearance.theme, WALLPAPER_ID);

        // 3. Opening the Theme library loads it, it can be filtered by name/author, and closing it gives the memory
        //    back at once.
        assert!(app.settings.as_ref().unwrap().catalog.is_none());
        app.on(23_000, Msg::Do(0, Action::Settings(Do::CatalogOpen(true))));
        let loaded = app.settings.as_ref().unwrap().catalog.as_ref().unwrap().len();
        assert!(loaded >= 1200 && loaded == look::catalog_count());
        app.on(23_100, Msg::Do(0, Action::Settings(Do::CatalogQuery("Catppuccin".into()))));
        assert!(!app.settings.as_ref().unwrap().catalog_hits.is_empty());
        let first_idx = app.settings.as_ref().unwrap().catalog_hits[0];
        let cat_id = app.settings.as_ref().unwrap().catalog.as_ref().unwrap()[first_idx].id.clone();
        app.on(23_200, Msg::Do(0, Action::Settings(Do::PickTheme(format!("{CATALOG_PREFIX}{cat_id}")))));
        assert_eq!(app.config.appearance.theme, format!("{CATALOG_PREFIX}{cat_id}"));
        app.on(23_300, Msg::Do(0, Action::Settings(Do::CatalogOpen(false))));
        assert!(app.settings.as_ref().unwrap().catalog.is_none());

        // 4. Sharing: copy the code, a wrong code changes nothing, a right code brings everything back.
        app.on(24_000, Msg::Do(0, Action::Settings(Do::SetMaterial(Material::FrostedGlass))));
        app.on(24_100, Msg::Do(0, Action::Settings(Do::SetGlass { blur: Some(75), opacity: Some(55), tint: Some(80) })));
        for (part, sent, kept) in [(BackdropPart::Blur, 200, 100), (BackdropPart::Opacity, 20, 20), (BackdropPart::Saturation, 180, 180)] {
            app.on(24_150, Msg::Do(0, Action::Settings(Do::Backdrop(part, sent))));
            let bar = &app.config.bar;
            assert_eq!([bar.backdrop_blur, bar.backdrop_opacity, bar.backdrop_saturation][part as usize], kept);
        }
        let fx = app.on(24_200, Msg::Do(0, Action::Settings(Do::CopyThemeCode)));
        let code = fx.iter().find_map(|e| if let Effect::Copy(c) = e { Some(c.clone()) } else { None }).unwrap();
        assert!(code.starts_with(look::SHARE_PREFIX));

        let before = app.config.appearance.clone();
        app.on(24_300, Msg::Do(0, Action::Settings(Do::ApplyShareCode("pilune-9:bad".into()))));
        assert_eq!(app.config.appearance, before);
        assert!(app.settings.as_ref().unwrap().share_note.as_ref().unwrap().1);

        app.on(24_400, Msg::Do(0, Action::Settings(Do::PickTheme("pure_black".into()))));
        app.on(24_500, Msg::Do(0, Action::Settings(Do::ApplyShareCode(code))));
        assert_eq!(app.config.appearance.material, Material::FrostedGlass);
        assert_eq!((app.config.appearance.glass_blur, app.config.appearance.glass_tint, app.config.appearance.glass_saturation), (75, 55, 80));
    }

    #[test]
    fn blank_action_dropdown_toggles_selects_and_escapes() {
        use crate::config::BlankAction;
        let mut app = app();
        app.on(0, Msg::Do(0, Action::Settings(Do::Open(Tab::Look))));
        assert_eq!(app.settings.as_ref().unwrap().blank_menu, None);

        // Open the double click list, switch to the middle click one and the first closes by itself. Esc closes it for
        // good.
        app.on(10, Msg::Do(0, Action::Settings(Do::ToggleBlankMenu(false))));
        assert_eq!(app.settings.as_ref().unwrap().blank_menu, Some(false));
        app.on(20, Msg::Do(0, Action::Settings(Do::ToggleBlankMenu(true))));
        assert_eq!(app.settings.as_ref().unwrap().blank_menu, Some(true));
        app.on(30, Msg::Do(0, Action::Settings(Do::Escape)));
        assert_eq!(app.settings.as_ref().unwrap().blank_menu, None);
        assert!(app.settings.is_some());

        // Picking an action changes the configuration at once, writes the file and closes the list.
        app.on(40, Msg::Do(0, Action::Settings(Do::ToggleBlankMenu(false))));
        let fx = app.on(50, Msg::Do(0, Action::Settings(Do::SetBlank(false, BlankAction::Desktop))));
        assert_eq!(app.settings.as_ref().unwrap().blank_menu, None);
        assert_eq!(app.config.bar.double_click, BlankAction::Desktop);
        assert!(fx.contains(&Effect::EditConfig(Edit::Put(
            "bar".into(),
            "double_click".into(),
            Value::Text("desktop".into()),
        ))));
    }

    #[test]
    fn language_dropdown_toggles_selects_and_escapes() {
        use crate::config::Language;
        let mut app = app();
        app.on(0, Msg::Do(0, Action::Settings(Do::Open(Tab::Language))));
        assert!(!app.settings.as_ref().unwrap().language_menu);

        app.on(10, Msg::Do(0, Action::Settings(Do::ToggleLanguageMenu)));
        assert!(app.settings.as_ref().unwrap().language_menu);
        app.on(20, Msg::Do(0, Action::Settings(Do::Escape)));
        assert!(!app.settings.as_ref().unwrap().language_menu);
        assert!(app.settings.is_some());

        app.on(30, Msg::Do(0, Action::Settings(Do::ToggleLanguageMenu)));
        let fx = app.on(40, Msg::Do(0, Action::Settings(Do::Put("appearance".into(), "language".into(), Value::Text("tr".into())))));
        assert!(!app.settings.as_ref().unwrap().language_menu);
        assert!(fx.iter().any(|e| matches!(e, Effect::EditConfig(_))));
        // The shell switches the texts when the saved settings differ from these.
        assert_eq!(app.config.appearance.language, Language::default());
        let mut saved = app.config.clone();
        saved.appearance.language = Language::Other(2);
        app.on(50, Msg::Event(crate::msg::Event::Config(Box::new(saved))));
        assert_eq!(app.config.appearance.language, Language::Other(2));
    }

    #[test]
    fn cli_setup_confirm_and_effects() {
        use crate::{ask::Setup, config::Provider, msg::{Effect, Event, Msg}};

        let mut app = app();
        app.config.chat.provider = Provider::Cursor;
        let fx = run(&mut app, Do::Open(Tab::Chat));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Settings(Ask::CliSetup(..)))));
        app.config.chat.enabled = true;
        assert!(run(&mut app, Do::CliSetupRun).is_empty());
        if let Some(s) = &mut app.settings {
            s.cli_setup = Some((Provider::Cursor, Setup::Missing));
        }
        assert!(run(&mut app, Do::CliSetupRun).is_empty());
        run(&mut app, Do::CliSetupAsk);
        let fx = run(&mut app, Do::CliSetupRun);
        assert!(fx.contains(&Effect::Settings(Ask::CliSetup(Provider::Cursor, CliSetupJob::Install))));
        assert!(run(&mut app, Do::CliSetupRun).is_empty());

        let fx = app.on(
            1,
            Msg::Event(Event::Settings(Data::CliSetup(Provider::CommandCode, CliSetupJob::Install, Setup::Missing))),
        );
        assert!(fx.is_empty());
        assert_ne!(
            app.settings.as_ref().and_then(|s| s.cli_setup.as_ref().map(|(p, _)| *p)),
            Some(Provider::CommandCode)
        );

        if let Some(s) = &mut app.settings {
            s.cli_setup = Some((Provider::Cursor, Setup::Installing));
        }
        let fx = app.on(
            2,
            Msg::Event(Event::Settings(Data::CliSetup(Provider::Cursor, CliSetupJob::Check, Setup::SignedOut))),
        );
        assert!(fx.is_empty(), "kết quả kiểm tra cũ không được làm bắt đầu đăng nhập");
        let fx = app.on(
            2,
            Msg::Event(Event::Settings(Data::CliSetup(Provider::Cursor, CliSetupJob::Install, Setup::SignedOut))),
        );
        assert_eq!(
            app.settings.as_ref().and_then(|s| s.cli_setup.map(|(_, st)| st)),
            Some(Setup::SigningIn)
        );
        assert!(fx.contains(&Effect::Settings(Ask::CliSetup(Provider::Cursor, CliSetupJob::SignIn))));

        // Another source was just picked: the new one has to be asked, even while the configuration is old and the old
        // source still runs.
        let fx = run(&mut app, Do::Put("chat".into(), "provider".into(), Value::Text("command_code".into())));
        assert!(fx.contains(&Effect::Settings(Ask::CliSetup(Provider::CommandCode, CliSetupJob::Check))));
        app.config.chat.provider = Provider::CommandCode;
        app.on(3, Msg::Event(Event::Settings(Data::CliSetup(Provider::CommandCode, CliSetupJob::Check, Setup::NeedsNode))));
        let fx = run(&mut app, Do::CliSetupRun);
        assert!(fx.contains(&Effect::Settings(Ask::CliSetup(Provider::CommandCode, CliSetupJob::InstallNode))));
    }

    #[test]
    fn the_place_of_the_bar_is_for_every_display() {
        let mut app = App::new(Config::default(), Saved::default());
        let writes = |fx: Vec<Effect>| fx.into_iter().filter_map(|e| match e {
            Effect::EditConfig(Edit::Put(section, key, value)) => Some((format!("{section}.{key}"), value)),
            _ => None,
        }).collect::<Vec<_>>();
        let top = || Do::Put("bar".into(), "position".into(), Value::Text("top".into()));
        let place = ("bar.position".to_string(), Value::Text("top".into()));
        assert_eq!(writes(run(&mut app, top())), std::slice::from_ref(&place));
        app.config.bar.screen_edges = vec!["one:bottom".into()];
        assert_eq!(writes(run(&mut app, top())), [("bar.screen_edges".to_string(), Value::List(vec![])), place]);
    }

    #[test]
    fn the_list_of_fonts_opens_filters_and_keeps_the_choice() {
        let mut app = App::new(Config::default(), Default::default());
        app.settings = Some(Settings { tab: Tab::Text, ..Settings::default() });
        let fx = app.on(1, Msg::Do(0, Action::Settings(Do::ToggleFontMenu)));
        assert!(fx.contains(&Effect::Settings(Ask::ListFonts)));
        let installed = ["Arial", "Geist", "Segoe UI"].map(String::from).to_vec();
        app.on(2, Msg::Event(crate::msg::Event::Settings(Data::Fonts(installed))));
        let hits = |app: &App| app.settings.as_ref().unwrap().fonts.as_ref().unwrap().hits().join(",");
        assert_eq!(hits(&app), "Figtree,Geist,Arial,Segoe UI");
        app.on(3, Msg::Do(0, Action::Settings(Do::FontQuery(" SEG".into()))));
        assert_eq!(hits(&app), "Segoe UI");
        app.on(4, Msg::Do(0, Action::Settings(Do::ToggleFontMenu)));
        assert!(app.settings.as_ref().unwrap().fonts.is_none());
        // Late, when the list is closed again.
        app.on(5, Msg::Event(crate::msg::Event::Settings(Data::Fonts(vec![]))));
        assert!(app.settings.as_ref().unwrap().fonts.is_none());
        for (written, name) in [("geist", "Geist"), ("figtree", "Figtree"), ("Segoe UI", "Segoe UI"), ("", "Figtree")] {
            let config = crate::config::parse(&format!("[appearance]\nfont = \"{written}\"")).unwrap();
            assert_eq!(config.appearance.font.name(), name);
        }
    }
}
