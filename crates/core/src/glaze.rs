//! Reads the settings of GlazeWM and turns them into Pilune's.
//!
//! The file belongs to another program and may be of another version, so everything unknown is passed over. What the user
//! asked for but Pilune does not have is listed, so nothing goes missing unnoticed.

use yaml_rust2::{Yaml, YamlLoader};

use crate::binds::Bind;
use crate::config::{Config, Value};
use crate::desks::{COUNT, KEYS, Tile};
use crate::msg::Hot;
use crate::snap::{Shortcut, parse_shortcut};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Import {
    /// Section, key and value for the settings file.
    pub puts: Vec<(&'static str, &'static str, Value)>,
    /// What Pilune cannot do, as it is written in the file.
    pub skipped: Vec<String>,
}

/// `old` keeps its own keys and rules where the file says nothing about them.
pub fn import(text: &str, old: &Config) -> Result<Import, String> {
    if text.len() > 256 * 1024 || text.lines().any(|l| l.trim_start().starts_with(['&', '*'])) {
        return Err(String::new());
    }
    let docs = YamlLoader::load_from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
    let doc = docs.first().filter(|d| d.as_hash().is_some()).ok_or_else(|| crate::t!("File trống", "The file is empty"))?;
    let mut to = Import::default();
    to.put("dock", "workspaces", Value::Bool(true));
    to.put("dock", "workspace_keys", Value::Text("alt".into()));
    to.put("tiling", "enabled", Value::Bool(true));
    to.general(&doc["general"]);
    to.gaps(&doc["gaps"]);

    to.behavior(&doc["window_behavior"]);
    let one = doc["general"]["multi_monitor_workspaces"].as_bool() == Some(false);
    let names = to.workspaces(&doc["workspaces"], one);
    to.rules(&doc["window_rules"], &names, old);
    to.keys(&doc["keybindings"], &names, old);
    for mode in list(&doc["binding_modes"]) {
        match mode["name"].as_str() {
            None | Some("resize") => {}
            Some(name) => to.skipped.push(format!("binding_modes: {name}")),
        }
    }
    Ok(to)
}

impl Import {
    fn put(&mut self, section: &'static str, key: &'static str, value: Value) {
        self.puts.push((section, key, value));
    }

    fn general(&mut self, g: &Yaml) {
        if let Some(on) = g["focus_follows_cursor"].as_bool() {
            self.put("tiling", "focus_follows_mouse", Value::Bool(on));
        }
        if let Some(on) = g["toggle_workspace_on_refocus"].as_bool() {
            self.put("dock", "workspace_toggle", Value::Bool(on));
        }
        if let Some(on) = g["multi_monitor_workspaces"].as_bool() {
            self.put("dock", "workspace_primary_only", Value::Bool(!on));
        }
        let jump = &g["cursor_jump"];
        if let Some(on) = jump["enabled"].as_bool() {
            let to = match jump["trigger"].as_str() {
                _ if !on => "off",
                Some("window_focus") => "window",
                _ => "display",
            };
            self.put("tiling", "cursor_jump", Value::Text(to.into()));
        }
        // They start other programs next to GlazeWM, mostly a bar, which Pilune is itself.
        for key in ["startup_commands", "shutdown_commands", "config_reload_commands"] {
            self.skipped.extend(strings(&g[key]).map(|c| format!("{key}: {c}")));
        }
    }

    fn gaps(&mut self, g: &Yaml) {
        let mut put = |key, from: &Yaml| {
            if let Some(px) = pixels(from) {
                self.put("tiling", key, Value::Int(px));
            }
        };
        put("gap", &g["inner_gap"]);
        // One value for all sides, or one for each.
        let outer = &g["outer_gap"];
        let side = |name: &str| if outer.as_hash().is_some() { &outer[name] } else { outer };
        put("edge", side("left"));
        // A lot more at the top leaves room for another bar. Pilune's own takes its room by itself.
        let bar = pixels(side("top")).zip(pixels(side("left"))).is_some_and(|(top, left)| top >= left + 24);
        put("edge_top", side(if bar { "left" } else { "top" }));
        let one = &g["single_window_outer_gap"];
        if !one.is_badvalue() && !one.is_null() {
            let none = |y: &Yaml| pixels(y) == Some(0);
            let bare = one.as_hash().map_or_else(|| none(one), |h| h.values().all(none));
            self.put("tiling", "smart_edges", Value::Bool(bare));
        }
    }

    fn behavior(&mut self, b: &Yaml) {
        if let Some(state) = b["initial_state"].as_str() {
            self.put("tiling", "new_windows", Value::Text(if state == "floating" { "float" } else { "tile" }.into()));
        }
        let states = &b["state_defaults"];
        if let Some(on) = states["floating"]["centered"].as_bool() {
            self.put("tiling", "center_floating", Value::Bool(on));
        }
        if let Some(on) = states["fullscreen"]["maximized"].as_bool() {
            self.put("tiling", "full_screen", Value::Text(if on { "maximize" } else { "cover" }.into()));
        }
    }

    /// With workspaces on one display only, there is nothing to tie them to. Returns the names in order. Pilune counts its workspaces, so the first one becomes number 1.
    fn workspaces(&mut self, all: &Yaml, one_display: bool) -> Vec<String> {
        let (mut names, mut keep, mut displays, mut known) = (vec![], vec![], vec![], vec![]);
        for (i, w) in list(all).iter().enumerate() {
            let Some(name) = word(&w["name"]) else { continue };
            if i >= COUNT {
                self.skipped.push(format!("workspaces: {name}"));
                continue;
            }
            let n = i + 1;
            let label = w["display_name"].as_str().unwrap_or(&name);
            if label != n.to_string() {
                names.push(format!("{n}: {label}"));
            }
            if w["keep_alive"].as_bool() == Some(true) {
                keep.push(n.to_string());
            }
            if let Some(display) = w["bind_to_monitor"].as_i64().filter(|_| !one_display) {
                displays.push(format!("{n}: {}", display.saturating_add(1)));
            }
            known.push(name);
        }
        if !known.is_empty() {
            self.put("dock", "workspace_names", Value::List(names));
            self.put("dock", "workspace_keep", Value::List(keep));
            self.put("dock", "workspace_displays", Value::List(displays));
        }
        known
    }

    fn rules(&mut self, all: &Yaml, names: &[String], old: &Config) {
        let t = &old.tiling;
        let (mut float, mut ignore, mut desks) = (t.float_apps.clone(), t.ignore_apps.clone(), t.workspace_apps.clone());
        for rule in list(all) {
            let commands: Vec<String> = strings(&rule["commands"]).map(|c| numbered(c, names)).collect();
            for to in list(&rule["match"]) {
                let app = app(to);
                for command in &commands {
                    let words: Vec<&str> = command.split_whitespace().collect();
                    let (into, line) = match (&app, words.as_slice()) {
                        (Some(app), ["ignore"]) => (&mut ignore, app.clone()),
                        (Some(app), ["set-floating", ..]) => (&mut float, app.clone()),
                        (Some(app), ["move", "--workspace", n]) if number(n) => (&mut desks, format!("{app}: {n}")),
                        _ => {
                            self.skipped.push(format!("window_rules: {command}, {}", brief(to)));
                            continue;
                        }
                    };
                    if !into.contains(&line) {
                        into.push(line);
                    }
                }
            }
        }
        self.put("tiling", "float_apps", Value::List(float));
        self.put("tiling", "ignore_apps", Value::List(ignore));
        self.put("tiling", "workspace_apps", Value::List(desks));
    }

    fn keys(&mut self, all: &Yaml, names: &[String], old: &Config) {
        let mut own: Vec<(Shortcut, String)> = vec![];
        let mut seen = vec![];
        for binding in list(all) {
            let commands: Vec<String> = strings(&binding["commands"]).map(|c| numbered(c, names)).collect();
            let commands = commands.join("; ");
            for text in strings(&binding["bindings"]) {
                let text = plain(text);
                let line = format!("{text}: {commands}");
                match Bind::parse(&line) {
                    // The first one wins in GlazeWM too.
                    Some(bind) if bind.acts.iter().any(|a| matches!(a, crate::binds::Act::Run { .. })) => {
                        self.skipped.push(text);
                    }
                    Some(bind) if seen.contains(&bind.key) => {}
                    Some(bind) => {
                        seen.push(bind.key);
                        let same = matches!(bind.acts.as_slice(), [crate::binds::Act::Hot(h)] if built_in(bind.key) == Some(*h));
                        if !same {
                            own.push((bind.key, line));
                        }
                    }
                    None => self.skipped.push(line),
                }
            }
        }
        // Keys set in Pilune before stay, unless the file has something else for them.
        let kept = old.tiling.keys.iter().filter(|l| {
            let key = l.split_once(':').and_then(|l| parse_shortcut(l.0));
            key.is_none_or(|k| !seen.contains(&k))
        });
        let mut lines: Vec<String> = own.into_iter().map(|o| o.1).chain(kept.cloned()).collect();
        if lines.len() > crate::binds::MAX {
            self.skipped.extend(lines.split_off(crate::binds::MAX));
        }
        self.put("tiling", "keys", Value::List(lines));
    }
}

/// What this key does in Pilune anyway, with Alt as the key for workspaces.
fn built_in(key: Shortcut) -> Option<Hot> {
    if !key.alt || key.ctrl || key.win {
        return None;
    }
    if let Some(n) = key.vk.checked_sub(0x31).filter(|&n| usize::from(n) < COUNT) {
        return Some(if key.shift { Hot::ToWorkspace(n.into()) } else { Hot::Workspace(n.into()) });
    }
    if key.vk == u16::from(b'D') && !key.shift {
        return Some(Hot::LastWorkspace);
    }
    KEYS.iter().find(|k| (k.0, k.1) == (key.vk, key.shift)).map(|k| k.2).filter(|&t| t != Tile::Terminal).map(Hot::Tile)
}

fn list(y: &Yaml) -> &[Yaml] {
    y.as_vec().map_or(&[], Vec::as_slice)
}

fn strings(y: &Yaml) -> impl Iterator<Item = &str> {
    list(y).iter().filter_map(Yaml::as_str)
}

/// A name that may be written as a number.
fn word(y: &Yaml) -> Option<String> {
    y.as_str().map(str::to_owned).or_else(|| y.as_i64().map(|n| n.to_string()))
}

fn pixels(y: &Yaml) -> Option<i64> {
    let text = word(y)?;
    let px = text.trim().strip_suffix("px").unwrap_or(&text).trim().parse::<i64>().ok()?;
    Some(px.clamp(0, 200))
}

/// `95%`, `0.95` or 0.95, in percent.
fn number(word: &str) -> bool {
    word.parse::<usize>().is_ok_and(|n| (1..=COUNT).contains(&n))
}

/// Put the number of a workspace in place of its name.
fn numbered(command: &str, names: &[String]) -> String {
    let Some((before, name)) = command.split_once("--workspace ") else { return command.trim().to_owned() };
    let at = names.iter().position(|n| n == name.trim());
    at.map_or_else(|| command.trim().to_owned(), |i| format!("{before}--workspace {}", i + 1))
}

/// The keys as Pilune writes them. It does not tell the left one of two from the right one.
fn plain(keys: &str) -> String {
    let one = |key: &str| {
        let key = key.trim().to_lowercase();
        match key.as_str() {
            "lalt" | "lmenu" => "alt",
            "lctrl" => "ctrl",
            "lshift" => "shift",
            "lwin" => "win",
            "print_screen" => "printscreen",
            "oem_semicolon" => ";",
            "oem_plus" => "=",
            "oem_comma" => ",",
            "oem_minus" => "-",
            "oem_period" => ".",
            "oem_question" => "/",
            "oem_tilde" => "`",
            "oem_open_brackets" => "[",
            "oem_pipe" => "\\",
            "oem_close_brackets" => "]",
            "oem_quotes" => "'",
            k if k.len() == 2 && k.starts_with('d') && k.ends_with(|c: char| c.is_ascii_digit()) => &k[1..],
            k => k,
        }
        .to_owned()
    };
    keys.split('+').map(one).collect::<Vec<_>>().join("+")
}

/// The program, and part of the title if the rule has one. `None` when the rule asks for more than that.
fn app(rule: &Yaml) -> Option<String> {
    let fields = rule.as_hash()?;
    let only = fields.keys().all(|k| matches!(k.as_str(), Some("window_process" | "window_title")));
    let process = &rule["window_process"];
    let name = process["equals"].as_str().filter(|n| only && !n.contains(':'))?;
    let title = &rule["window_title"];
    if title.is_badvalue() {
        return Some(name.into());
    }
    title["includes"].as_str().map(|t| format!("{name}: {t}"))
}

/// A rule in one line, for the list of what was left out.
fn brief(rule: &Yaml) -> String {
    let part = |(field, is): (&Yaml, &Yaml)| {
        let (how, what) = is.as_hash()?.iter().next()?;
        Some(format!("{} {} {}", field.as_str()?.trim_start_matches("window_"), how.as_str()?, what.as_str()?))
    };
    rule.as_hash().into_iter().flatten().filter_map(part).collect::<Vec<_>>().join(", ")
}

#[test]
fn preview_omits_programs_even_in_a_command_sequence() {
    let plan = import("keybindings:\n  - {bindings: ['alt+e'], commands: ['close', 'shell-exec cmd']}", &Config::default()).unwrap();
    assert_eq!(plan.skipped, ["alt+e"]);
    assert!(plan.puts.iter().all(|(_, _, v)| !format!("{v:?}").contains("cmd")));
}
