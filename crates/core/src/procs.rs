//! The pure logic of the Processes page in the Computer card: grouping, merging child processes,
//! an order that holds for 3 seconds, locking the order while hovering, the protection rules and finding which file is
//! held.

use std::collections::{HashMap, HashSet};

use crate::data::{Ms, Pic, Unix};
use crate::msg::Effect;

/// The limit of rows drawn at once in the scrolling list.
pub const MAX_VISIBLE_ROWS: usize = 60;
/// The order only changes after at least 3 seconds, so the user has time to click.
pub const REORDER_MS: Ms = 3_000;
/// Confirming an end needs a second click within 3 seconds.
pub const KILL_CONFIRM_MS: Ms = 3_000;

/// Important system processes and Pilune itself: the End button is not shown and ending is always refused.
pub const PROTECTED_EXES: &[&str] = &[
    "csrss",
    "wininit",
    "services",
    "lsass",
    "winlogon",
    "smss",
    "dwm",
    "pilune",
    "pilune-clean",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ProcGroup {
    Apps,
    Background,
    Windows,
}

impl ProcGroup {
    pub const ALL: [ProcGroup; 3] = [ProcGroup::Apps, ProcGroup::Background, ProcGroup::Windows];

    pub fn label(self) -> &'static str {
        match self {
            ProcGroup::Apps => crate::t!("Ứng dụng", "Apps"),
            ProcGroup::Background => crate::t!("Chạy nền", "Background"),
            ProcGroup::Windows => "Windows",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcSort {
    #[default]
    Cpu,
    Ram,
    Gpu,
}

/// The unique identity of one run of a process, against mix-ups when Windows reuses a PID.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProcKey {
    pub pid: u32,
    /// The start time as FILETIME (100 ns since 1601).
    pub start: u64,
}

/// A raw row read by `platform` from `NtQuerySystemInformation(SystemProcessInformation)`.
#[derive(Clone, Debug, PartialEq)]
pub struct RawProc {
    pub pid: u32,
    pub ppid: u32,
    pub start: u64,
    pub started_unix: Unix,
    /// The display name (`FileDescription`, or the file name if there is none).
    pub name: String,
    /// The name of the executable, for example `Code.exe`.
    pub exe: String,
    /// The full path, empty if it could not be read.
    pub path: String,
    pub icon: Option<Pic>,
    /// CPU percentage (0..=100).
    pub cpu: f32,
    /// Private memory (WorkingSetPrivateSize, bytes).
    pub ram: u64,
    /// GPU percentage (0..=100).
    pub gpu: f32,
    pub threads: u32,
    /// Has a visible application window.
    pub has_window: bool,
    /// Belongs to Windows (the kernel or a file in the Windows folder).
    pub in_windows: bool,
    /// `IsProcessCritical` returned `true`.
    pub critical: bool,
    /// Efficiency mode (EcoQoS) is on.
    pub eco: bool,
}

/// A given process after checking the protection rules.
#[derive(Clone, Debug, PartialEq)]
pub struct ProcEntry {
    pub key: ProcKey,
    pub started_unix: Unix,
    pub name: String,
    pub exe: String,
    pub path: String,
    pub icon: Option<Pic>,
    pub cpu: f32,
    pub ram: u64,
    pub gpu: f32,
    pub threads: u32,
    pub critical: bool,
    pub eco: bool,
    pub can_kill: bool,
}

/// A row that stands for a group in the list (the root process with the child processes of the same app merged in).
#[derive(Clone, Debug, PartialEq)]
pub struct ProcRow {
    pub root: ProcEntry,
    pub children: Vec<ProcEntry>,
    pub group: ProcGroup,
    pub total_cpu: f32,
    pub total_ram: u64,
    pub total_gpu: f32,
    pub total_threads: u32,
    pub any_eco: bool,
}

impl ProcRow {
    pub fn key(&self) -> ProcKey {
        self.root.key
    }

    pub fn metric(&self, sort: ProcSort) -> f64 {
        match sort {
            ProcSort::Cpu => f64::from(self.total_cpu),
            ProcSort::Ram => self.total_ram as f64,
            ProcSort::Gpu => f64::from(self.total_gpu),
        }
    }

    pub fn count(&self) -> usize {
        1 + self.children.len()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum FileLockResult {
    Found(Vec<RawProc>),
    NotFound,
    TimedOut,
    Error(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum FileLockState {
    #[default]
    Idle,
    Loading(String),
    Done { path: String, lockers: Vec<ProcEntry> },
    NotFound(String),
    TimedOut(String),
    Error { path: String, message: String },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    Snapshot { self_pid: u32, list: Vec<RawProc> },
    FileLock { seq: u32, self_pid: u32, result: FileLockResult },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Sort(ProcSort),
    Query(String),
    ClearQuery,
    ToggleExpand(ProcKey),
    Select(Option<ProcKey>),
    Kill(ProcKey),
    Eco(ProcKey, bool),
    Reveal(String),
    Hover(bool),
    Drag(bool),
    Drop(Vec<String>),
    CloseLock,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    Watch(bool),
    Kill { pid: u32, start: u64 },
    Eco { pid: u32, start: u64, on: bool },
    FileLock { seq: u32, path: String },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcsState {
    pub rows: Vec<ProcRow>,
    pub sort: ProcSort,
    pub query: String,
    /// Goes up when the search text changes from outside (cleared, a file dropped) so `Live` updates the input box.
    pub query_turn: u32,
    pub expanded: HashSet<ProcKey>,
    pub selected: Option<ProcKey>,
    pub confirm_kill: Option<(ProcKey, Ms)>,
    pub hovered: bool,
    pub dragging: bool,
    pub file_lock: FileLockState,
    pub total_count: usize,
    pub loaded: bool,
    order: Vec<ProcKey>,
    last_reorder: Ms,
    lock_seq: u32,
    self_pid: u32,
}

fn norm_exe_stem(exe: &str) -> String {
    let leaf = exe.trim().rsplit(['\\', '/']).next().unwrap_or(exe).trim();
    let lower = leaf.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Checks whether an exe name is one of the critical system processes or Pilune itself.
pub fn is_protected_name(exe: &str) -> bool {
    let stem = norm_exe_stem(exe);
    !stem.is_empty() && PROTECTED_EXES.contains(&stem.as_str())
}

/// Only allows ending a process that is not critical, not PID 0/4 and not Pilune itself.
pub fn can_kill_proc(pid: u32, self_pid: u32, critical: bool, exe: &str) -> bool {
    pid != 0 && pid != 4 && pid != self_pid && !critical && !is_protected_name(exe)
}

/// Shortens the user folder to `~`, comparing character by character so a Unicode letter is never cut in half.
pub fn shorten_home(path: &str, home: Option<&str>) -> String {
    let Some(home) = home.map(|h| h.trim().trim_end_matches(['\\', '/'])).filter(|h| !h.is_empty()) else {
        return path.to_string();
    };
    let mut path_chars = path.char_indices();
    for h_ch in home.chars() {
        let Some((_, p_ch)) = path_chars.next() else {
            return path.to_string();
        };
        let sep_eq = matches!(h_ch, '\\' | '/') && matches!(p_ch, '\\' | '/');
        if !sep_eq && !h_ch.to_lowercase().eq(p_ch.to_lowercase()) {
            return path.to_string();
        }
    }
    match path_chars.next() {
        None => "~".to_string(),
        Some((idx, ch)) if ch == '\\' || ch == '/' => format!("~{}", &path[idx..]),
        Some(_) => path.to_string(),
    }
}

/// Recognises a file path pasted in the search box (removes the double quotes of "Copy as path").
pub fn looks_like_file_path(query: &str) -> Option<String> {
    let mut s = query.trim();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        s = s[1..s.len() - 1].trim();
    }
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let is_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let is_unc = s.starts_with(r"\\") && s.len() >= 5;
    let is_home = s.starts_with(r"~\") || s.starts_with("~/");
    (is_drive || is_unc || is_home).then(|| s.to_string())
}

fn expand_home(path: &str, home: &str) -> String {
    let home = home.trim().trim_end_matches(['\\', '/']);
    if home.is_empty() {
        return path.to_string();
    }
    if let Some(rest) = path.strip_prefix(r"~\").or_else(|| path.strip_prefix("~/")) {
        format!(r"{home}\{rest}")
    } else {
        path.to_string()
    }
}

fn same_app(a: &RawProc, b: &RawProc) -> bool {
    if !a.path.is_empty() && !b.path.is_empty() {
        a.path.chars().count() == b.path.chars().count()
            && a.path.chars().zip(b.path.chars()).all(|(x, y)| {
                (matches!(x, '\\' | '/') && matches!(y, '\\' | '/')) || x.to_lowercase().eq(y.to_lowercase())
            })
    } else {
        !a.exe.is_empty() && a.exe.eq_ignore_ascii_case(&b.exe)
    }
}

fn entry_from_raw(p: RawProc, self_pid: u32) -> ProcEntry {
    let can_kill = can_kill_proc(p.pid, self_pid, p.critical, &p.exe);
    ProcEntry {
        key: ProcKey { pid: p.pid, start: p.start },
        started_unix: p.started_unix,
        name: if p.name.is_empty() { p.exe.clone() } else { p.name },
        exe: p.exe,
        path: p.path,
        icon: p.icon,
        cpu: p.cpu.clamp(0.0, 100.0),
        ram: p.ram,
        gpu: p.gpu.clamp(0.0, 100.0),
        threads: p.threads,
        critical: p.critical,
        eco: p.eco,
        can_kill,
    }
}

/// Merges child processes into the parent of the same app and splits them into 3 groups.
/// Guards against reused PIDs (a parent newer than its child), parents that have exited and parent-child loops.
pub fn fold_and_group(raw: Vec<RawProc>, self_pid: u32) -> Vec<ProcRow> {
    let mut by_pid: HashMap<u32, usize> = HashMap::with_capacity(raw.len());
    for (i, p) in raw.iter().enumerate() {
        by_pid.entry(p.pid).or_insert(i);
    }

    let valid_parent = |idx: usize| -> Option<usize> {
        let child = &raw[idx];
        if child.ppid == 0 || child.ppid == child.pid {
            return None;
        }
        let &p_idx = by_pid.get(&child.ppid)?;
        let parent = &raw[p_idx];
        // A parent that started after its child means the system gave the PID to another process.
        if parent.start > 0 && child.start > 0 && parent.start > child.start {
            return None;
        }
        same_app(parent, child).then_some(p_idx)
    };

    let mut root_of: Vec<Option<usize>> = vec![None; raw.len()];
    for i in 0..raw.len() {
        if root_of[i].is_some() {
            continue;
        }
        let mut path: Vec<usize> = Vec::new();
        let mut seen: HashMap<usize, usize> = HashMap::new();
        let mut cur = i;
        let resolved = loop {
            if let Some(r) = root_of[cur] {
                break r;
            }
            if let Some(&cycle_start) = seen.get(&cur) {
                // On a parent-child loop: take the node that started first (then the smallest PID) as the fixed root.
                break path[cycle_start..]
                    .iter()
                    .copied()
                    .min_by_key(|&k| (raw[k].start, raw[k].pid))
                    .unwrap_or(cur);
            }
            seen.insert(cur, path.len());
            path.push(cur);
            match valid_parent(cur) {
                Some(next) => cur = next,
                None => break cur,
            }
        };
        for node in path {
            root_of[node] = Some(resolved);
        }
    }

    let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, r) in root_of.iter().enumerate() {
        if let Some(root_idx) = *r
            && root_idx != i
        {
            members.entry(root_idx).or_default().push(i);
        }
    }

    let flags: Vec<(bool, bool)> = raw.iter().map(|p| (p.has_window, p.in_windows)).collect();
    let mut entries: Vec<Option<ProcEntry>> = raw.into_iter().map(|p| Some(entry_from_raw(p, self_pid))).collect();

    let mut rows = Vec::new();
    for i in 0..entries.len() {
        if root_of[i] != Some(i) {
            continue;
        }
        let Some(root) = entries[i].take() else {
            continue;
        };
        let (mut has_window, root_in_windows) = flags[i];
        let mut total_cpu = root.cpu;
        let mut total_ram = root.ram;
        let mut total_gpu = root.gpu;
        let mut total_threads = root.threads;
        let mut any_eco = root.eco;

        let mut children = Vec::new();
        if let Some(child_indices) = members.remove(&i) {
            children.reserve(child_indices.len());
            for ci in child_indices {
                let (cw, _) = flags[ci];
                has_window |= cw;
                if let Some(c) = entries[ci].take() {
                    total_cpu += c.cpu;
                    total_ram = total_ram.saturating_add(c.ram);
                    total_gpu += c.gpu;
                    total_threads = total_threads.saturating_add(c.threads);
                    any_eco |= c.eco;
                    children.push(c);
                }
            }
        }

        let group = if has_window {
            ProcGroup::Apps
        } else if root_in_windows {
            ProcGroup::Windows
        } else {
            ProcGroup::Background
        };

        rows.push(ProcRow {
            root,
            children,
            group,
            total_cpu: total_cpu.clamp(0.0, 100.0),
            total_ram,
            total_gpu: total_gpu.clamp(0.0, 100.0),
            total_threads,
            any_eco,
        });
    }
    rows
}

fn entry_metric(e: &ProcEntry, sort: ProcSort) -> f64 {
    match sort {
        ProcSort::Cpu => f64::from(e.cpu),
        ProcSort::Ram => e.ram as f64,
        ProcSort::Gpu => f64::from(e.gpu),
    }
}

fn cmp_rows(a: &ProcRow, b: &ProcRow, sort: ProcSort) -> std::cmp::Ordering {
    a.group
        .cmp(&b.group)
        .then_with(|| b.metric(sort).total_cmp(&a.metric(sort)))
        .then_with(|| a.root.name.to_lowercase().cmp(&b.root.name.to_lowercase()))
        .then_with(|| a.root.key.pid.cmp(&b.root.key.pid))
}

fn sort_children(row: &mut ProcRow, sort: ProcSort) {
    row.children.sort_by(|a, b| {
        entry_metric(b, sort)
            .total_cmp(&entry_metric(a, sort))
            .then_with(|| a.key.pid.cmp(&b.key.pid))
    });
}

fn row_matches_query(row: &ProcRow, q_bare: &str) -> bool {
    if q_bare.is_empty() {
        return true;
    }
    let hit = |s: &str| crate::search::bare(s).contains(q_bare);
    hit(&row.root.name)
        || hit(&row.root.exe)
        || row.children.iter().any(|c| hit(&c.name) || hit(&c.exe))
}

impl ProcsState {
    pub fn clear_snapshot(&mut self) {
        self.rows.clear();
        self.rows.shrink_to_fit();
        self.order.clear();
        self.order.shrink_to_fit();
        self.expanded.clear();
        self.selected = None;
        self.confirm_kill = None;
        self.hovered = false;
        self.dragging = false;
        self.file_lock = FileLockState::Idle;
        self.total_count = 0;
        self.loaded = false;
        self.last_reorder = 0;
    }

    pub fn on_data(&mut self, now: Ms, data: Data) {
        match data {
            Data::Snapshot { self_pid, list } => {
                self.self_pid = self_pid;
                self.total_count = list.len();
                self.loaded = true;
                let mut fresh = fold_and_group(list, self_pid);
                for r in &mut fresh {
                    sort_children(r, self.sort);
                }

                let should_reorder =
                    self.order.is_empty() || (!self.hovered && now.saturating_sub(self.last_reorder) >= REORDER_MS);

                if should_reorder {
                    fresh.sort_by(|a, b| cmp_rows(a, b, self.sort));
                    self.order = fresh.iter().map(ProcRow::key).collect();
                    self.last_reorder = now;
                    self.rows = fresh;
                } else {
                    let mut map: HashMap<ProcKey, ProcRow> = fresh.into_iter().map(|r| (r.key(), r)).collect();
                    let mut kept = Vec::with_capacity(map.len());
                    for key in &self.order {
                        if let Some(row) = map.remove(key) {
                            kept.push(row);
                        }
                    }
                    let mut newcomers: Vec<ProcRow> = map.into_values().collect();
                    newcomers.sort_by(|a, b| cmp_rows(a, b, self.sort));
                    kept.extend(newcomers);
                    self.order = kept.iter().map(ProcRow::key).collect();
                    self.rows = kept;
                }

                // Clear the expanded / selected key if the process is no longer alive.
                let live_roots: HashSet<ProcKey> = self.rows.iter().map(ProcRow::key).collect();
                self.expanded.retain(|k| live_roots.contains(k));
                if let Some(sel) = self.selected
                    && self.find_entry(sel).is_none()
                {
                    self.selected = None;
                    self.confirm_kill = None;
                }
            }
            Data::FileLock { seq, self_pid, result } => {
                if seq != self.lock_seq {
                    return;
                }
                self.self_pid = self_pid;
                let path = match &self.file_lock {
                    FileLockState::Loading(p) => p.clone(),
                    _ => return,
                };
                self.file_lock = match result {
                    FileLockResult::Found(list) => {
                        let lockers = list.into_iter().map(|p| {
                            let mut entry = entry_from_raw(p, self_pid);
                            // Keep the key from the Restart Manager, and only allow ending when the start time could be
                            // read from the process.
                            entry.can_kill &= entry.started_unix > 0;
                            entry
                        }).collect();
                        FileLockState::Done { path, lockers }
                    }
                    FileLockResult::NotFound => FileLockState::NotFound(path),
                    FileLockResult::TimedOut => FileLockState::TimedOut(path),
                    FileLockResult::Error(message) => FileLockState::Error { path, message },
                };
            }
        }
    }

    pub fn on_do(&mut self, now: Ms, home: &str, what: Do, fx: &mut Vec<Effect>) {
        match what {
            Do::Sort(sort) => {
                self.sort = sort;
                for r in &mut self.rows {
                    sort_children(r, sort);
                }
                self.rows.sort_by(|a, b| cmp_rows(a, b, sort));
                self.order = self.rows.iter().map(ProcRow::key).collect();
                self.last_reorder = now;
            }
            Do::Query(text) => {
                self.query = text;
                if let Some(raw_path) = looks_like_file_path(&self.query) {
                    self.start_file_lock(expand_home(&raw_path, home), fx);
                } else if !matches!(self.file_lock, FileLockState::Idle) {
                    self.file_lock = FileLockState::Idle;
                    self.selected = None;
                    self.confirm_kill = None;
                }
            }
            Do::ClearQuery => {
                self.query.clear();
                self.query_turn = self.query_turn.wrapping_add(1);
                self.file_lock = FileLockState::Idle;
                self.selected = None;
                self.confirm_kill = None;
            }
            Do::ToggleExpand(key) => {
                if !self.expanded.remove(&key) {
                    self.expanded.insert(key);
                }
            }
            Do::Select(key) => {
                if self.selected == key {
                    self.selected = None;
                } else {
                    self.selected = key;
                }
                self.confirm_kill = None;
            }
            Do::Kill(key) => {
                let Some(entry) = self.find_entry(key) else {
                    return;
                };
                if !entry.can_kill {
                    return;
                }
                if self.confirm_kill.is_some_and(|(k, until)| k == key && now < until) {
                    self.confirm_kill = None;
                    fx.push(Effect::Procs(Ask::Kill { pid: key.pid, start: key.start }));
                } else {
                    self.confirm_kill = Some((key, now.saturating_add(KILL_CONFIRM_MS)));
                }
            }
            Do::Eco(key, on) => {
                let Some(entry) = self.find_entry(key) else {
                    return;
                };
                if entry.key.pid <= 4 || entry.critical {
                    return;
                }
                fx.push(Effect::Procs(Ask::Eco { pid: key.pid, start: key.start, on }));
            }
            Do::Reveal(path) => {
                if !path.is_empty() {
                    fx.push(Effect::RevealFile(path));
                }
            }
            Do::Hover(on) => {
                self.hovered = on;
            }
            Do::Drag(on) => {
                self.dragging = on;
            }
            Do::Drop(paths) => {
                self.dragging = false;
                if let Some(first) = paths.into_iter().find(|p| !p.trim().is_empty()) {
                    let path = first.trim().to_string();
                    self.query = path.clone();
                    self.query_turn = self.query_turn.wrapping_add(1);
                    self.start_file_lock(path, fx);
                }
            }
            Do::CloseLock => {
                self.file_lock = FileLockState::Idle;
                if looks_like_file_path(&self.query).is_some() {
                    self.query.clear();
                    self.query_turn = self.query_turn.wrapping_add(1);
                }
                self.selected = None;
                self.confirm_kill = None;
            }
        }
    }

    fn start_file_lock(&mut self, path: String, fx: &mut Vec<Effect>) {
        self.lock_seq = self.lock_seq.wrapping_add(1);
        self.selected = None;
        self.confirm_kill = None;
        self.file_lock = FileLockState::Loading(path.clone());
        fx.push(Effect::Procs(Ask::FileLock { seq: self.lock_seq, path }));
    }

    pub fn tick(&mut self, now: Ms) {
        if self.confirm_kill.is_some_and(|(_, until)| now >= until) {
            self.confirm_kill = None;
        }
    }

    pub fn next_wake(&self) -> Option<Ms> {
        self.confirm_kill.map(|(_, until)| until)
    }

    /// Splits the visible rows into 3 groups, with no more than [`MAX_VISIBLE_ROWS`] rows drawn in total (open children
    /// included).
    pub fn visible_groups(&self) -> [(ProcGroup, Vec<&ProcRow>); 3] {
        let q_bare = crate::search::bare(self.query.trim());
        let mut buckets: [Vec<&ProcRow>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for row in &self.rows {
            if row_matches_query(row, &q_bare) {
                let idx = match row.group {
                    ProcGroup::Apps => 0,
                    ProcGroup::Background => 1,
                    ProcGroup::Windows => 2,
                };
                buckets[idx].push(row);
            }
        }

        // Shares the limit of 60 rows between the 3 groups so that every group with data is shown.
        let mut quotas = [24usize, 20, 16];
        let mut extra = 0usize;
        let row_cost = |r: &ProcRow| 1 + if self.expanded.contains(&r.key()) { r.children.len() } else { 0 };
        let needed: [usize; 3] = std::array::from_fn(|i| buckets[i].iter().map(|r| row_cost(r)).sum());

        for i in 0..3 {
            if needed[i] < quotas[i] {
                extra += quotas[i] - needed[i];
                quotas[i] = needed[i];
            }
        }
        // What is left goes to the groups that still need it, in the order Apps -> Background -> Windows.
        for i in 0..3 {
            if extra == 0 {
                break;
            }
            let want = needed[i].saturating_sub(quotas[i]);
            let give = want.min(extra);
            quotas[i] += give;
            extra -= give;
        }

        let mut out: [Vec<&ProcRow>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for i in 0..3 {
            let mut used = 0usize;
            for &row in &buckets[i] {
                let cost = row_cost(row);
                if used > 0 && used + cost > quotas[i] {
                    break;
                }
                used += cost;
                out[i].push(row);
                if used >= quotas[i] {
                    break;
                }
            }
        }

        let [apps, bg, win] = out;
        [(ProcGroup::Apps, apps), (ProcGroup::Background, bg), (ProcGroup::Windows, win)]
    }

    pub fn is_confirming(&self, key: ProcKey) -> bool {
        self.confirm_kill.is_some_and(|(k, _)| k == key)
    }

    pub fn find_entry(&self, key: ProcKey) -> Option<&ProcEntry> {
        if let FileLockState::Done { lockers, .. } = &self.file_lock {
            return lockers.iter().find(|e| e.key == key);
        }
        for r in &self.rows {
            if r.root.key == key {
                return Some(&r.root);
            }
            if let Some(c) = r.children.iter().find(|c| c.key == key) {
                return Some(c);
            }
        }
        None
    }

    /// Whether there is an inner state for `Esc` to leave before closing the whole card.
    pub fn back(&mut self) -> bool {
        if !matches!(self.file_lock, FileLockState::Idle) {
            self.file_lock = FileLockState::Idle;
            if looks_like_file_path(&self.query).is_some() {
                self.query.clear();
                self.query_turn = self.query_turn.wrapping_add(1);
            }
            self.selected = None;
            self.confirm_kill = None;
            return true;
        }
        if !self.query.is_empty() {
            self.query.clear();
            self.query_turn = self.query_turn.wrapping_add(1);
            return true;
        }
        if self.selected.take().is_some() {
            self.confirm_kill = None;
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::config::Config;
    use crate::data::Saved;
    use crate::msg::{Action, Card, Event, Msg, Place, Tab};

    fn raw(pid: u32, ppid: u32, start: u64, exe: &str) -> RawProc {
        RawProc {
            pid,
            ppid,
            start,
            started_unix: 1_700_000_000,
            name: exe.strip_suffix(".exe").unwrap_or(exe).to_string(),
            exe: exe.to_string(),
            path: format!(r"C:\Apps\{exe}"),
            icon: None,
            cpu: 1.0,
            ram: 50 * 1024 * 1024,
            gpu: 0.0,
            threads: 4,
            has_window: false,
            in_windows: false,
            critical: false,
            eco: false,
        }
    }

    #[test]
    fn groups_and_folds_children_of_same_app_with_reuse_dead_parent_and_cycle() {
        // 1. A parent and child of the same app are merged; a child with a window pulls the whole group up to Apps.
        let mut parent = raw(100, 50, 1000, "Code.exe");
        parent.name = "Visual Studio Code".into();
        parent.cpu = 3.0;
        parent.ram = 200;
        let mut child1 = raw(101, 100, 1100, "Code.exe");
        child1.has_window = true;
        child1.cpu = 5.0;
        child1.ram = 300;
        child1.eco = true;
        let mut grand = raw(102, 101, 1200, "Code.exe");
        grand.cpu = 2.0;
        grand.ram = 100;

        // 2. A child process of another app (node.exe with ppid = 100) is NOT merged into Code.exe.
        let other_app = raw(103, 100, 1300, "node.exe");

        // 3. A reused PID: process 200 has start = 5000 > the start of 201 (2000), so 200 is NOT the parent of 201.
        let reused_pid = raw(200, 1, 5000, "chrome.exe");
        let older_orphan = raw(201, 200, 2000, "chrome.exe");

        // 4. A dead parent (ppid = 999 does not exist): 300 becomes a root, 301 is still merged into 300.
        let dead_parent_child = raw(300, 999, 1500, "edge.exe");
        let dead_parent_grand = raw(301, 300, 1600, "edge.exe");

        // 5. A parent-child loop (400 <-> 401 <-> 402): no hang, gathered under 1 stable root (the smallest PID by
        //    start).
        let cyc_a = raw(400, 402, 2000, "loop.exe");
        let cyc_b = raw(401, 400, 2000, "loop.exe");
        let cyc_c = raw(402, 401, 2000, "loop.exe");

        // 6. Windows processes.
        let mut win_proc = raw(500, 4, 100, "svchost.exe");
        win_proc.in_windows = true;
        win_proc.path = r"C:\Windows\System32\svchost.exe".into();

        let rows = fold_and_group(
            vec![
                parent,
                child1,
                grand,
                other_app,
                reused_pid,
                older_orphan,
                dead_parent_child,
                dead_parent_grand,
                cyc_a,
                cyc_b,
                cyc_c,
                win_proc,
            ],
            9999,
        );

        let by_pid = |p: u32| rows.iter().find(|r| r.root.key.pid == p).unwrap_or_else(|| panic!("thiếu root pid {p}"));

        // Code.exe merges 100 + 101 + 102 into 1 row in Apps.
        let code = by_pid(100);
        assert_eq!(code.group, ProcGroup::Apps);
        assert_eq!(code.children.len(), 2);
        assert_eq!(code.total_ram, 600);
        assert!((code.total_cpu - 10.0).abs() < 0.01);
        assert!(code.any_eco);

        // node.exe is by itself in Background.
        let node = by_pid(103);
        assert_eq!(node.group, ProcGroup::Background);
        assert!(node.children.is_empty());

        // A reused PID: 200 and 201 must be 2 separate roots.
        assert!(by_pid(200).children.is_empty());
        assert!(by_pid(201).children.is_empty());

        // A dead parent: 300 is the root and takes in 301.
        let edge = by_pid(300);
        assert_eq!(edge.children.len(), 1);
        assert_eq!(edge.children[0].key.pid, 301);

        // A loop: everything gathered under 400 with 2 children.
        let cyc = by_pid(400);
        assert_eq!(cyc.children.len(), 2);

        // svchost belongs to the Windows group.
        assert_eq!(by_pid(500).group, ProcGroup::Windows);
        assert_eq!(rows.len(), 7);
    }

    #[test]
    fn kill_protection_blocks_critical_system_and_self() {
        let self_pid = 7777;
        assert!(!can_kill_proc(0, self_pid, false, "System Idle Process"));
        assert!(!can_kill_proc(4, self_pid, false, "System"));
        assert!(!can_kill_proc(self_pid, self_pid, false, "mytest.exe"));
        assert!(!can_kill_proc(500, self_pid, true, "normal.exe"));
        for bad in [
            "csrss.exe",
            "CSRSS.EXE",
            "wininit",
            "services.exe",
            "lsass.exe",
            "winlogon.exe",
            "smss.exe",
            "dwm.exe",
            "pilune.exe",
            "pilune-clean.exe",
        ] {
            assert!(!can_kill_proc(600, self_pid, false, bad), "phải cấm tắt {bad}");
        }
        assert!(can_kill_proc(600, self_pid, false, "notepad.exe"));
        assert!(can_kill_proc(601, self_pid, false, "Code.exe"));
    }

    #[test]
    fn order_holds_for_3s_and_freezes_while_hovered() {
        let mut st = ProcsState::default();
        let make = |a_cpu: f32, b_cpu: f32, extra: Option<u32>| {
            let mut a = raw(10, 1, 100, "a.exe");
            a.cpu = a_cpu;
            let mut b = raw(20, 1, 100, "b.exe");
            b.cpu = b_cpu;
            let mut list = vec![a, b];
            if let Some(pid) = extra {
                let mut c = raw(pid, 1, 200, "c.exe");
                c.cpu = 99.0;
                list.push(c);
            }
            Data::Snapshot { self_pid: 9999, list }
        };
        let ids = |st: &ProcsState| st.rows.iter().map(|r| r.root.key.pid).collect::<Vec<_>>();

        // The first time it sorts at once: B (50%) before A (10%).
        st.on_data(1_000, make(10.0, 50.0, None));
        assert_eq!(ids(&st), [20, 10]);

        // After 1 and 2 seconds: A goes up to 80%, the numbers change but the order stays [20, 10].
        st.on_data(2_000, make(80.0, 5.0, None));
        assert_eq!(ids(&st), [20, 10]);
        assert!((st.rows[1].total_cpu - 80.0).abs() < 0.01);

        // A new process C (99%) appears while the order is held: added at the end, without pushing the rows being
        // looked at.
        st.on_data(3_000, make(80.0, 5.0, Some(30)));
        assert_eq!(ids(&st), [20, 10, 30]);

        // 3 seconds have passed but the pointer is inside the list: the order still holds!
        let mut fx = vec![];
        st.on_do(3_500, "", Do::Hover(true), &mut fx);
        st.on_data(4_500, make(80.0, 5.0, Some(30)));
        assert_eq!(ids(&st), [20, 10, 30]);

        // The pointer leaves the list, the next read after 3 seconds -> the order is right (C 99%, A 80%, B 5%).
        st.on_do(4_600, "", Do::Hover(false), &mut fx);
        st.on_data(5_000, make(80.0, 5.0, Some(30)));
        assert_eq!(ids(&st), [30, 10, 20]);

        // Changing the sort column by hand -> sorts at once, without the 3 seconds.
        st.on_do(5_100, "", Do::Sort(ProcSort::Ram), &mut fx);
        assert_eq!(st.sort, ProcSort::Ram);
    }

    #[test]
    fn kill_requires_two_clicks_within_3s_and_blocks_protected() {
        let mut st = ProcsState::default();
        let ok = raw(10, 1, 100, "app.exe");
        let mut crit = raw(20, 1, 100, "csrss.exe");
        crit.critical = true;
        st.on_data(1_000, Data::Snapshot { self_pid: 9999, list: vec![ok, crit] });

        let mut fx = vec![];
        // A protected process never sends Ask::Kill.
        st.on_do(1_100, "", Do::Kill(ProcKey { pid: 20, start: 100 }), &mut fx);
        st.on_do(1_200, "", Do::Kill(ProcKey { pid: 20, start: 100 }), &mut fx);
        assert!(fx.is_empty());

        // First click -> waits for confirmation, nothing ended yet.
        let key = ProcKey { pid: 10, start: 100 };
        st.on_do(1_500, "", Do::Kill(key), &mut fx);
        assert!(fx.is_empty());
        assert!(st.is_confirming(key));
        assert_eq!(st.next_wake(), Some(4_500));

        // After 3 seconds -> the confirmation expires.
        st.tick(4_500);
        assert!(!st.is_confirming(key));

        // Two clicks within 3 seconds -> sends Ask::Kill.
        st.on_do(5_000, "", Do::Kill(key), &mut fx);
        assert!(fx.is_empty());
        st.on_do(7_000, "", Do::Kill(key), &mut fx);
        assert_eq!(fx, [Effect::Procs(Ask::Kill { pid: 10, start: 100 })]);
        assert!(!st.is_confirming(key));
    }

    #[test]
    fn shorten_home_and_file_path_detection_handle_unicode_safely() {
        assert_eq!(
            shorten_home(r"C:\Users\Minh Hào\AppData\Local\app.exe", Some(r"c:\users\minh hào")),
            r"~\AppData\Local\app.exe"
        );
        assert_eq!(shorten_home(r"C:\Users\Minh Hào", Some(r"C:\Users\Minh Hào\")), "~");
        assert_eq!(shorten_home(r"C:\Users\Minh Hào2\a.exe", Some(r"C:\Users\Minh Hào")), r"C:\Users\Minh Hào2\a.exe");
        assert_eq!(shorten_home(r"C:\Windows\System32\cmd.exe", Some(r"C:\Users\Minh Hào")), r"C:\Windows\System32\cmd.exe");

        assert_eq!(looks_like_file_path(r#" "C:\test\báo cáo.docx" "#), Some(r"C:\test\báo cáo.docx".into()));
        assert_eq!(looks_like_file_path(r"\\nas\share\file.txt"), Some(r"\\nas\share\file.txt".into()));
        assert_eq!(looks_like_file_path("chrome"), None);
        assert_eq!(looks_like_file_path("tiếng việt"), None);
    }

    #[test]
    fn visible_groups_cap_rows_around_60_and_keep_all_groups() {
        let mut st = ProcsState::default();
        let mut list = Vec::new();
        for i in 0..10u32 {
            let mut p = raw(100 + i, 1, 10, &format!("app{i}.exe"));
            p.has_window = true;
            list.push(p);
        }
        for i in 0..50u32 {
            list.push(raw(200 + i, 1, 10, &format!("bg{i}.exe")));
        }
        for i in 0..50u32 {
            let mut p = raw(300 + i, 1, 10, &format!("win{i}.exe"));
            p.in_windows = true;
            list.push(p);
        }
        st.on_data(1_000, Data::Snapshot { self_pid: 9999, list });
        let groups = st.visible_groups();
        let total: usize = groups.iter().map(|(_, rows)| rows.len()).sum();
        assert!(total <= MAX_VISIBLE_ROWS, "vẽ quá giới hạn: {total}");
        assert_eq!(groups[0].1.len(), 10);
        assert!(!groups[1].1.is_empty());
        assert!(!groups[2].1.is_empty());
    }

    #[test]
    fn unverified_locker_blocks_kill_even_if_in_rows() {
        let mut st = ProcsState::default();
        let mut fx = Vec::new();
        let mut p = raw(55, 1, 900, "sqlite.exe");
        let key = ProcKey { pid: 55, start: 900 };
        st.on_data(1, Data::Snapshot { self_pid: 9999, list: vec![p.clone()] });
        st.on_do(2, "", Do::Drop(vec![r"D:\work\data.db".into()]), &mut fx);
        p.started_unix = 0;
        st.on_data(3, Data::FileLock { seq: 1, self_pid: 9999, result: FileLockResult::Found(vec![p]) });
        assert!(!st.find_entry(key).unwrap().can_kill);
        fx.clear();
        st.on_do(4, "", Do::Kill(key), &mut fx);
        st.on_do(5, "", Do::Kill(key), &mut fx);
        assert!(fx.is_empty());
    }

    #[test]
    fn query_and_file_drop_trigger_file_lock_and_ignore_stale_results() {
        let mut st = ProcsState::default();
        let mut fx = vec![];
        st.on_do(1_000, r"C:\Users\Minh", Do::Query(r"~\docs\bao-cao.docx".into()), &mut fx);
        assert_eq!(
            fx,
            [Effect::Procs(Ask::FileLock { seq: 1, path: r"C:\Users\Minh\docs\bao-cao.docx".into() })]
        );
        assert_eq!(st.file_lock, FileLockState::Loading(r"C:\Users\Minh\docs\bao-cao.docx".into()));

        fx.clear();
        st.on_do(1_100, "", Do::Drop(vec![r"D:\work\data.db".into()]), &mut fx);
        assert_eq!(fx, [Effect::Procs(Ask::FileLock { seq: 2, path: r"D:\work\data.db".into() })]);

        // An old result (seq = 1) is ignored.
        st.on_data(1_200, Data::FileLock { seq: 1, self_pid: 9999, result: FileLockResult::NotFound });
        assert_eq!(st.file_lock, FileLockState::Loading(r"D:\work\data.db".into()));

        // A new result (seq = 2) is accepted.
        st.on_data(
            1_300,
            Data::FileLock { seq: 2, self_pid: 9999, result: FileLockResult::Found(vec![raw(55, 1, 900, "sqlite.exe")]) },
        );
        match &st.file_lock {
            FileLockState::Done { path, lockers } => {
                assert_eq!(path, r"D:\work\data.db");
                assert_eq!(lockers.len(), 1);
                assert_eq!(lockers[0].key.pid, 55);
            }
            other => panic!("trạng thái sai: {other:?}"),
        }
    }

    #[test]
    fn app_tab_lifecycle_starts_stops_and_clears_memory() {
        let mut app = App::new(Config::default(), Saved::default());
        let fx = app.on(1_000, Msg::Do(0, Action::Open(Place::Card(Card::Machine(Tab::Procs)))));
        assert!(fx.contains(&Effect::Procs(Ask::Watch(true))));
        assert!(!fx.iter().any(|e| matches!(e, Effect::WatchDetail(Some(_)))));

        app.on(
            1_500,
            Msg::Event(Event::Procs(Data::Snapshot {
                self_pid: 9999,
                list: vec![raw(10, 1, 100, "demo.exe")],
            })),
        );
        assert_eq!(app.procs.rows.len(), 1);

        // The computer is locked -> reading pauses.
        let fx = app.on(2_000, Msg::Event(Event::Away(true)));
        assert!(fx.contains(&Effect::Procs(Ask::Watch(false))));
        let fx = app.on(3_000, Msg::Event(Event::Away(false)));
        assert!(fx.contains(&Effect::Procs(Ask::Watch(true))));

        // The tab closes -> stops completely and frees the list from memory.
        let fx = app.on(4_000, Msg::Do(0, Action::Dismiss));
        assert!(fx.contains(&Effect::Procs(Ask::Watch(false))));
        assert!(app.procs.rows.is_empty());
        assert!(!app.procs.loaded);
    }
}
