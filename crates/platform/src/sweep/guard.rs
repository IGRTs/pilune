use pilune_core::sweep::Row;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime},
};
use windows::Win32::{
    Foundation::HANDLE, Storage::FileSystem::*, System::Com::CoTaskMemFree, UI::Shell::*,
};
pub type Cancel = Arc<AtomicBool>;
pub fn stopped(c: &Cancel) -> bool {
    c.load(Ordering::Acquire)
}
fn handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}
/// While scanning, only files from this size on are opened as a test: opening each small file is many times slower than
/// reading the folder, and they add up to little.
const PROBE: u64 = 1 << 20;
const LOOK: u32 = FILE_READ_ATTRIBUTES.0;
const TAKE: u32 = FILE_READ_ATTRIBUTES.0 | DELETE.0;
/// Pin a folder: it cannot be renamed or swapped while it is held, and its contents can still be listed.
const PIN: u32 = FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0;
/// Only look into the folder, without getting in the way of any other app.
const SHARE: u32 = PIN | FILE_SHARE_DELETE.0;
/// Check whether a file is being written: it is refused when a process holds the right to write, even if that process
/// shares deletion.
const NO_WRITE: u32 = FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0;
fn open(p: &Path, access: u32, share: u32) -> Option<File> {
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags((FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS).0)
        .open(p)
        .ok()
}
fn reparse(m: &fs::Metadata) -> bool {
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
}
pub(super) fn fixed_path(p: &Path) -> bool {
    let Some((letter, _)) = path_shape(p) else { return false };
    let root = windows::core::HSTRING::from(format!("{}:\\", letter as char));
    // SAFETY: A validated local drive prefix and a terminated root string.
    unsafe { windows::Win32::Storage::FileSystem::GetDriveTypeW(&root)
        == windows::Win32::System::WindowsProgramming::DRIVE_FIXED }
}

fn path_shape(p: &Path) -> Option<(u8, usize)> {
    use std::path::{Component, Prefix};
    let mut comps = p.components();
    let drive = match comps.next()? {
        Component::Prefix(x) => match x.kind() {
            Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d.to_ascii_uppercase(),
            _ => return None,
        },
        _ => return None,
    };
    if !matches!(comps.next(), Some(Component::RootDir)) {
        return None;
    }
    let mut depth = 0usize;
    for c in comps {
        match c {
            Component::Normal(_) => depth += 1,
            Component::CurDir => (),
            _ => return None,
        }
    }
    (depth > 0).then_some((drive, depth))
}
/// Check each part from the root of the drive before the path is made standard, so it does not go through a junction or
/// symlink.
pub(super) fn no_reparse_in_path(p: &Path) -> bool {
    use std::path::Component;
    if !p.is_absolute()
        || p.parent().is_none()
        || p.to_string_lossy().starts_with(r"\\") && !p.to_string_lossy().starts_with(r"\\?\")
        || !fixed_path(p)
    {
        return false;
    }
    let mut cur = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => cur.push(c),
            Component::CurDir => (),
            Component::ParentDir => return false,
            Component::Normal(_) => {
                cur.push(c);
                let Ok(m) = fs::symlink_metadata(&cur) else {
                    return false;
                };
                if reparse(&m) {
                    return false;
                }
            }
        }
    }
    true
}
fn real(f: &File) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    // SAFETY: the handle is alive, and Windows gets the real size of the memory to write to.
    let n =
        unsafe { GetFinalPathNameByHandleW(handle(f), &mut buf, FILE_NAME_NORMALIZED) } as usize;
    if n == 0 {
        return None;
    }
    if n >= buf.len() {
        let mut long = vec![0; n + 1];
        // SAFETY: The same handle, with the room that the first call asked for.
        let len = unsafe { GetFinalPathNameByHandleW(handle(f), &mut long, FILE_NAME_NORMALIZED) }
            as usize;
        return (len > 0 && len < long.len()).then(|| OsString::from_wide(&long[..len]).into());
    }
    Some(OsString::from_wide(&buf[..n]).into())
}
fn id(f: &File) -> Option<(u32, u32, u32)> {
    let mut i = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the output struct has the right type, and the handle is open.
    unsafe { GetFileInformationByHandle(handle(f), &mut i) }.ok()?;
    Some((i.dwVolumeSerialNumber, i.nFileIndexHigh, i.nFileIndexLow))
}
pub(super) fn protected() -> Option<Vec<PathBuf>> {
    let mut paths = vec![];
    for k in [
        FOLDERID_Profile,
        FOLDERID_Desktop,
        FOLDERID_Documents,
        FOLDERID_Downloads,
        FOLDERID_Windows,
        FOLDERID_ProgramFiles,
        FOLDERID_ProgramFilesX86,
        FOLDERID_LocalAppData,
        FOLDERID_RoamingAppData,
    ] {
        // SAFETY: Windows allocates the string, which is copied before the memory is given back.
        let p = unsafe {
            let a = SHGetKnownFolderPath(&k, KF_FLAG_DONT_VERIFY, None).ok()?;
            let p = a.to_string();
            CoTaskMemFree(Some(a.0.cast()));
            PathBuf::from(p.ok()?)
        };
        paths.push(p.clone());
        if let Ok(real_p) = fs::canonicalize(&p) {
            paths.push(real_p);
        }
    }
    Some(paths.iter().map(|p| fold(p)).collect())
}
pub(super) fn fold(p: &Path) -> PathBuf {
    PathBuf::from(
        p.to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_lowercase(),
    )
}
/// Whether an app is using any file in the folder. The program file of a running app can still be opened for deleting
/// but not for writing, so both have to be tried. While scanning (`all` is false) only program files and
/// large files in the first three levels are tried, so the tree is not walked twice. Before deleting everything is
/// tried.
fn in_use(p: &Path, all: bool, c: &Cancel, depth: usize) -> bool {
    if !all && depth > 2 {
        return false;
    }
    let Ok(entries) = fs::read_dir(p) else {
        return true;
    };
    depth > 32
        || entries.flatten().any(|e| {
            let (path, Ok(m)) = (e.path(), e.metadata()) else {
                return true;
            };
            if stopped(c) {
                return true;
            }
            if reparse(&m) {
                return false;
            }
            if m.is_dir() {
                return in_use(&path, all, c, depth + 1);
            }
            let code = path.extension().is_some_and(|x| {
                ["exe", "dll", "pyd", "node"]
                    .iter()
                    .any(|y| x.eq_ignore_ascii_case(y))
            });
            let access = if code { TAKE | FILE_WRITE_DATA.0 } else { TAKE };
            (all || code || m.len() >= PROBE) && open(&path, access, NO_WRITE).is_none()
        })
}
#[derive(Clone)]
pub struct Root {
    pub path: PathBuf,
    pub(super) guard_exe: Option<&'static str>,
    temp: bool,
    identity: (u32, u32, u32),
    before: SystemTime,
    skip: Vec<PathBuf>,
}
impl Root {
    pub fn new(p: &Path, temp: bool, skip: &[String]) -> Option<Self> {
        Self::checked(p, temp, skip, &protected()?)
    }
    pub(super) fn checked(p: &Path, temp: bool, skip: &[String], protected: &[PathBuf]) -> Option<Self> {
        if !no_reparse_in_path(p) {
            return None;
        }
        let shape = path_shape(p)?;
        let path = fs::canonicalize(p).ok()?;
        if path_shape(&path) != Some(shape) {
            return None;
        }
        let key = fold(&path);
        if !matches!(key.components().next()?,std::path::Component::Prefix(x) if matches!(x.kind(),std::path::Prefix::Disk(_)))
            || key.parent().is_none()
        {
            return None;
        }

        for x in protected {
            if x.starts_with(&key) {
                return None;
            }
        }
        let mut skip_paths = vec![];
        for x in skip {
            let p = Path::new(x);
            if !p.is_absolute() {
                return None;
            }
            skip_paths.push(fold(p));
            if let Ok(p) = fs::canonicalize(p) {
                skip_paths.push(fold(&p))
            }
        }
        if skip_paths
            .iter()
            .any(|x| key.starts_with(x) || fold(p).starts_with(x))
        {
            return None;
        }

        let f = open(&path, LOOK, SHARE)?;
        let meta = f.metadata().ok()?;
        if !meta.is_dir() || reparse(&meta) || real(&f)? != path {
            return None;
        }
        Some(Self {
            path,
            guard_exe: None,
            temp,
            identity: id(&f)?,
            before: SystemTime::now() - Duration::from_secs(if temp { 86400 } else { 0 }),
            skip: skip_paths,
        })
    }
    pub(super) fn with_exe(mut self, exe: &'static str) -> Self {
        self.guard_exe = Some(exe);
        self
    }
    #[cfg(test)]
    pub fn set_before(&mut self, t: SystemTime) {
        self.before = t
    }
    pub fn walk(&self, delete: bool, c: &Cancel, r: &mut Row) {
        if !no_reparse_in_path(&self.path) {
            return;
        }
        let Some(f) = open(&self.path, LOOK, if delete { PIN } else { SHARE }) else {
            return;
        };
        if f.metadata().map_or(true, |m| !m.is_dir() || reparse(&m))
            || id(&f) != Some(self.identity)
            || real(&f).as_ref() != Some(&self.path)
        {
            return;
        }
        let bytes = self.visit(&self.path, delete, c, r, 0);
        let drive = fold(&self.path)
            .to_string_lossy()
            .chars()
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        *r.drives.entry(format!("{drive}:")).or_default() += bytes;
    }
    fn visit(&self, p: &Path, delete: bool, c: &Cancel, r: &mut Row, depth: usize) -> u64 {
        if depth > 128 {
            return 0;
        }
        let start = r.bytes;
        let mut direct = 0;
        let Ok(entries) = fs::read_dir(p) else {
            return 0;
        };
        for entry in entries.flatten() {
            if stopped(c) {
                break;
            }
            let path = entry.path();
            let Ok(mut m) = entry.metadata() else { continue };
            if reparse(&m) || self.skip.iter().any(|x| fold(&path).starts_with(x)) {
                r.kept += m.len();
                continue;
            }
            // Some apps unpack into Temp and run from there all day: while a single file is in use the whole folder is
            // left alone.
            if self.temp && depth == 0 && m.is_dir() && in_use(&path, delete, c, 0) {
                continue;
            }
            let mut held = None;
            if delete || m.is_file() && m.len() >= PROBE {
                let want_dir = m.is_dir();
                // A file is opened alone for deleting (share = 0), so a file that another process is writing or reading
                // is not deleted.
                let share = if delete {
                    if want_dir { PIN } else { 0 }
                } else {
                    NO_WRITE
                };
                let Some(f) = open(&path, TAKE, share) else {
                    r.kept += m.len();
                    continue;
                };
                let Ok(now) = f.metadata() else { continue };
                if now.is_dir() != want_dir {
                    r.kept += now.len();
                    continue;
                }
                m = now;
                if reparse(&m) || !path.starts_with(&self.path) || real(&f).as_ref() != Some(&path)
                {
                    r.kept += m.len();
                    continue;
                }
                held = Some(f);
            }
            if m.is_dir() {
                self.visit(&path, delete, c, r, depth + 1);
                if m.created().map_or(true, |t| t > self.before) {
                    continue;
                }
            } else if ![m.created(), m.modified()]
                .iter()
                .all(|v| v.as_ref().is_ok_and(|t| *t <= self.before))
            {
                continue;
            }
            if stopped(c) {
                break;
            }
            if delete && let Some(f) = &held {
                let info = FILE_DISPOSITION_INFO_EX {
                    Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                        FILE_DISPOSITION_FLAG_DELETE.0
                            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
                    ),
                };
                // SAFETY: The very handle that was checked above, without looking up the path again, and Windows
                // refuses a folder that is not empty.
                if unsafe {
                    SetFileInformationByHandle(
                        handle(f),
                        FileDispositionInfoEx,
                        (&raw const info).cast(),
                        size_of_val(&info) as u32,
                    )
                }
                .is_err()
                {
                    r.kept += m.len();
                    continue;
                }
            }
            if !m.is_dir() {
                r.bytes += m.len();
                direct += m.len();
                r.files += 1
            }
        }
        let total = r.bytes - start;
        let size = if depth == 0 { direct } else { total };
        if size > 0 && depth <= 1 {
            let shown = p.to_string_lossy();
            r.top
                .push((size, shown.trim_start_matches(r"\\?\").into()));
            r.top.sort_unstable_by_key(|a| std::cmp::Reverse(a.0));
            r.top.truncate(5)
        }
        total
    }
}
