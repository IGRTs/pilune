//! Turns off the banners of Windows only for apps that the pill reports, so a message is not shown twice. The sound and
//! the list
//! of notifications in Windows stay as they are.
//!
//! This is the very switch "Show notification banners" of each app in Windows Settings (`ShowBanner`), and it works at
//! once.
//! The old value is written to `banner.json` before the change, so it is put back exactly after a normal exit and after
//! a crash.

use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyW, RegDeleteKeyValueW,
    RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::core::{HSTRING, PWSTR, w};

const SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Notifications\Settings";
/// An alarm needs its stop and snooze buttons right on the banner.
const ALWAYS_SHOWN: &str = "microsoft.windowsalarms_";

/// The apps whose banner was turned off, with the old value. `None` means there was no value before, so Windows did
/// show banners.
#[derive(serde::Serialize, serde::Deserialize)]
struct Saved(String, Option<u32>, #[serde(default)] bool);

fn valid(id: &str) -> bool {
    !id.is_empty() && id.encode_utf16().count() <= 255 && !id.contains(['\\', '\0'])
}

fn ensure_key(root: &str, id: &str) -> Option<bool> {
    use windows::Win32::System::Registry::{
        KEY_SET_VALUE, REG_CREATED_NEW_KEY, REG_OPTION_NON_VOLATILE, RegCreateKeyExW,
    };
    let path = HSTRING::from(format!(r"{root}\{id}"));
    let mut key = HKEY::default();
    let mut disposition = Default::default();
    // SAFETY: Windows returns with the handle whether it was newly made, and it is closed at once when that succeeds.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &path,
            None,
            windows::core::PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            Some(&mut disposition),
        )
        .ok()
        .ok()?;
        let _ = RegCloseKey(key);
    }
    Some(disposition == REG_CREATED_NEW_KEY)
}

fn empty(root: &str, id: &str) -> bool {
    use windows::Win32::System::Registry::RegQueryInfoKeyW;
    let mut key = HKEY::default();
    let (mut children, mut values) = (0, 0);
    // SAFETY: Both variables for the counts live until the key is closed.
    unsafe {
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(format!(r"{root}\{id}")),
            None,
            KEY_READ,
            &mut key,
        ) != ERROR_SUCCESS
        {
            return false;
        }
        let ok = RegQueryInfoKeyW(
            key,
            None,
            None,
            None,
            Some(&mut children),
            None,
            None,
            Some(&mut values),
            None,
            None,
            None,
            None,
        );
        let _ = RegCloseKey(key);
        ok == ERROR_SUCCESS && children == 0 && values == 0
    }
}

pub(crate) struct Banners {
    root: String,
    file: PathBuf,
    session: u64,
    off: Vec<Saved>,
    calls: Vec<String>,
    last_handler: i64,
    /// The lowercase name or AppUserModelID of an app that is not reported on the pill.
    skip: Vec<String>,
}

fn state_file() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Pilune")
            .join("banner.json"),
    )
}

/// Put back the banners of Windows from the saved file. Called at a full exit, on uninstall and at shutdown.
pub fn restore() {
    if let Some(file) = state_file() {
        drop(Banners::load(SETTINGS.into(), file, &[]));
    }
}

impl Banners {
    pub(crate) fn start(skip: &[String]) -> Option<Self> {
        let mut banners = Self::load(SETTINGS.into(), state_file()?, skip)?;
        banners.hide_known();
        Some(banners)
    }

    // Holds the lock briefly while the registry and the saved file change. A session that opens later takes over the
    // saved file too
    // if the old one has not ended yet. Windows releases the lock when the process dies.
    fn lock(file: &Path) -> Option<(File, u64)> {
        let mut lock = File::options().create(true).truncate(false).read(true).write(true)
            .open(file.with_extension("lock")).ok()?;
        lock.lock().ok()?;
        let mut bytes = [0; 8];
        if lock.metadata().ok()?.len() >= 8 {
            lock.read_exact(&mut bytes).ok()?;
        }
        Some((lock, u64::from_le_bytes(bytes)))
    }

    fn owned(&self) -> Option<File> {
        let (lock, current) = Self::lock(&self.file)?;
        (self.session == current).then_some(lock)
    }

    fn load(root: String, file: PathBuf, skip: &[String]) -> Option<Self> {
        let (mut lock, previous) = Self::lock(&file)?;
        // Only a file that does not exist means a new session. A broken file is kept, so it can still be restored.
        let off = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok()?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(_) => return None,
        };
        let calls = std::fs::read(file.with_extension("calls.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let session = previous.wrapping_add(1);
        lock.rewind().ok()?;
        lock.write_all(&session.to_le_bytes()).ok()?;
        Some(Self {
            session,
            root,
            file,
            off,
            calls,
            last_handler: 0,
            skip: skip.iter().map(|s| s.to_lowercase()).collect(),
        })
    }

    // The WAL has already woken the notification thread. Only new registrations are read, also when there is no toast
    // yet.
    pub(crate) fn handlers(&mut self, db: &rusqlite::Connection) -> rusqlite::Result<()> {
        let mut stmt = db.prepare(
            "SELECT RecordId, PrimaryId FROM NotificationHandler
            WHERE RecordId > ?1 AND HandlerType IN ('app:desktop','app:immersive','app:system')
            AND PrimaryId IS NOT NULL ORDER BY RecordId",
        )?;
        let rows = stmt.query_map([self.last_handler], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut apps = Vec::new();
        for row in rows {
            let (seq, id) = row?;
            self.last_handler = seq;
            let name = self.display_name(&id);
            apps.push((id, name));
        }
        if !apps.is_empty() {
            self.hide(apps.iter().map(|(id, name)| (id.as_str(), name.as_str())));
        }
        Ok(())
    }

    pub(crate) fn keep_calls(&mut self, id: &str) {
        if valid(id) && !self.calls.iter().any(|s| s.eq_ignore_ascii_case(id)) {
            let Some(_lock) = self.owned() else { return };
            self.calls.push(id.into());
            save(&self.file.with_extension("calls.json"), &self.calls);
            self.hide_locked(std::iter::once((id, "")));
        }
    }

    /// Every app that has ever sent a notification.
    fn hide_known(&mut self) {
        let ids = subkeys(&self.root);
        let apps: Vec<_> = ids.iter().map(|id| (id.as_str(), self.display_name(id))).collect();
        self.hide(apps.iter().map(|(id, name)| (*id, name.as_str())));
    }

    fn display_name(&self, id: &str) -> String {
        if self.skip.is_empty() || !valid(id) {
            return String::new();
        }
        windows::ApplicationModel::AppInfo::GetFromAppUserModelId(&HSTRING::from(id))
            .and_then(|a| a.DisplayInfo())
            .and_then(|d| d.DisplayName())
            .map(|v| v.to_string_lossy())
            .unwrap_or_default()
    }

    /// The list of ignored apps holds names, so the name has to be known to filter correctly. An app that joins the
    /// list gets its banner back.
    pub(crate) fn hide<'a>(&mut self, apps: impl Iterator<Item = (&'a str, &'a str)>) {
        let Some(_lock) = self.owned() else { return };
        self.hide_locked(apps);
    }

    fn hide_locked<'a>(&mut self, apps: impl Iterator<Item = (&'a str, &'a str)>) {
        let mut fresh = Vec::new();
        for (id, name) in apps {
            if !valid(id) {
                continue;
            }
            let low = id.to_lowercase();
            let at = self.off.iter().position(|app| app.0.eq_ignore_ascii_case(id));
            if self.calls.iter().any(|s| s.eq_ignore_ascii_case(id))
                || low.starts_with(ALWAYS_SHOWN)
                || self.skip.iter().any(|s| *s == low || *s == name.to_lowercase())
            {
                if let Some(at) = at && self.put_back(&self.off[at]) {
                    self.off.swap_remove(at);
                    self.save();
                }
                continue;
            }
            if id.is_empty() || at.is_some() {
                continue;
            }
            let Ok(old) = read(&self.root, id) else { continue };
            // When the user turned it off themselves it is not noted, so it is not turned on when things are put back.
            if old != Some(0) {
                let Some(created) = ensure_key(&self.root, id) else {
                    continue;
                };
                self.off.push(Saved(id.into(), old, created));
                fresh.push(id.to_string());
            }
        }
        // As long as the old value could not be saved, nothing is changed.
        if !fresh.is_empty() {
            if self.save() {
                for id in fresh {
                    write(&self.root, &id, Some(0));
                }
            } else {
                for app in self.off.split_off(self.off.len() - fresh.len()) {
                    self.put_back(&app);
                }
                self.last_handler = 0;
            }
        }
    }

    /// It is only put back while it is 0: anything else means the user just changed it in Windows Settings.
    fn put_back(&self, Saved(id, old, created): &Saved) -> bool {
        if !valid(id) {
            return true;
        }
        let Ok(current) = read(&self.root, id) else { return false };
        if current == Some(0) && !write(&self.root, id, *old) {
            return false;
        }
        if *created && empty(&self.root, id) {
            let path = HSTRING::from(format!(r"{}\{id}", self.root));
            // SAFETY: The key is our own and was checked to be empty, and nothing is deleted recursively.
            let _ = unsafe { windows::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, &path) };
        }
        true
    }

    pub(crate) fn restore(&mut self) {
        let Some(_lock) = self.owned() else { return };
        let mut off = std::mem::take(&mut self.off);
        restore_saved(&self.file, &mut off, |app| self.put_back(app));
        self.off = off;
    }

    fn save(&self) -> bool {
        save(&self.file, &self.off)
    }
}

impl Drop for Banners {
    fn drop(&mut self) {
        self.restore();
    }
}

fn restore_saved(file: &Path, off: &mut Vec<Saved>, put_back: impl Fn(&Saved) -> bool) {
    off.retain(|app| !put_back(app));
    if off.is_empty() {
        let _ = std::fs::remove_file(file);
    } else {
        save(file, off);
    }
}

fn save(file: &Path, off: &impl serde::Serialize) -> bool {
    let temp = file.with_extension("tmp");
    serde_json::to_vec(off).is_ok_and(|b| {
        std::fs::write(&temp, b)
            .and_then(|()| std::fs::rename(&temp, file))
            .is_ok()
    })
}

fn read(root: &str, id: &str) -> Result<Option<u32>, WIN32_ERROR> {
    let path = HSTRING::from(format!(r"{root}\{id}"));
    let (mut value, mut size) = (0u32, 4u32);
    // SAFETY: The memory is exactly 4 bytes, lives through the call and only takes a DWORD.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &path,
            w!("ShowBanner"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    match err {
        ERROR_SUCCESS => Ok(Some(value)),
        ERROR_FILE_NOT_FOUND => Ok(None),
        _ => Err(err),
    }
}

fn write(root: &str, id: &str, value: Option<u32>) -> bool {
    let path = HSTRING::from(format!(r"{root}\{id}"));
    // SAFETY: The string lives through the call. A key that was opened is closed within this function.
    unsafe {
        let Some(value) = value else {
            return RegDeleteKeyValueW(HKEY_CURRENT_USER, &path, w!("ShowBanner")) == ERROR_SUCCESS;
        };
        let mut key = HKEY::default();
        if RegCreateKeyW(HKEY_CURRENT_USER, &path, &mut key) != ERROR_SUCCESS {
            return false;
        }
        let result = RegSetValueExW(key, w!("ShowBanner"), None, REG_DWORD, Some(&value.to_le_bytes()));
        let _ = RegCloseKey(key);
        result == ERROR_SUCCESS
    }
}

fn subkeys(root: &str) -> Vec<String> {
    let mut key = HKEY::default();
    let mut all = Vec::new();
    // SAFETY: `name` is longer than the limit of 255 characters for a key name, and `len` is always set back to the
    // real capacity.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(root), None, KEY_READ, &mut key) != ERROR_SUCCESS {
            return all;
        }
        let mut name = [0u16; 256];
        for i in 0.. {
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS
            {
                break;
            }
            all.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        let _ = RegCloseKey(key);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    struct Box_(String, PathBuf);
    impl Box_ {
        fn new(tag: &str) -> Self {
            let id = format!("{tag}-{}", std::process::id());
            Self(
                format!(r"Software\PiluneTest\{id}"),
                std::env::temp_dir().join(format!("pilune-{id}.json")),
            )
        }
        fn open(&self, skip: &[&str]) -> Banners {
            let skip: Vec<_> = skip.iter().map(|s| s.to_string()).collect();
            Banners::load(self.0.clone(), self.1.clone(), &skip).unwrap()
        }
        fn get(&self, id: &str) -> Option<u32> {
            read(&self.0, id).unwrap()
        }
    }
    impl Drop for Box_ {
        fn drop(&mut self) {
            // SAFETY: Only deletes the test's own key below `Software\PiluneTest`.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(self.0.as_str())) };
            let _ = std::fs::remove_file(&self.1);
            let _ = std::fs::remove_file(self.1.with_extension("lock"));
        }
    }

    #[test]
    fn failed_banner_restore_remains_in_the_journal() {
        let dir = std::env::temp_dir().join(format!("pilune-banner-retry-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("banner.json");
        let mut off = vec![Saved("ok".into(), Some(1), false), Saved("retry".into(), None, false)];
        assert!(save(&path, &off));
        restore_saved(&path, &mut off, |app| app.0 == "ok");
        let retained = std::fs::read(&path).ok();
        restore_saved(&path, &mut off, |_| true);
        std::fs::remove_dir(dir).unwrap();
        let saved: Vec<Saved> = serde_json::from_slice(&retained.unwrap()).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].0, "retry");
    }

    #[test]
    fn damaged_journal_is_preserved() {
        let b = Box_::new("damaged");
        std::fs::write(&b.1, b"[[\"app\",1]").unwrap();
        assert!(Banners::load(b.0.clone(), b.1.clone(), &[]).is_none());
        assert_eq!(b.get("new"), None);
        assert_eq!(std::fs::read(&b.1).unwrap(), b"[[\"app\",1]");
    }

    #[test]
    fn newest_session_owns_restore() {
        let b = Box_::new("overlap");
        write(&b.0, "app", Some(1));
        let mut first = b.open(&[]);
        first.hide_known();
        let mut next = b.open(&[]);
        next.hide_known();
        next.hide([("new", "")].into_iter());
        first.hide([("stale", "")].into_iter());
        assert_eq!(b.get("stale"), None);
        drop(first);
        assert_eq!(b.get("app"), Some(0));
        assert!(b.1.exists());
        drop(next);
        assert_eq!(b.get("app"), Some(1));
        assert_eq!(b.get("new"), None);
    }

    #[test]
    fn preserve_unrelated_value_on_new_key() {
        let b = Box_::new("value");
        let mut on = b.open(&[]);
        on.hide([("app","")].into_iter());
        let path = HSTRING::from(format!(r"{}\app",b.0));
        let mut key = HKEY::default();
        // SAFETY: The test's own key, with one value left besides ShowBanner.
        unsafe {
            assert_eq!(RegCreateKeyW(HKEY_CURRENT_USER,&path,&mut key),ERROR_SUCCESS);
            assert_eq!(RegSetValueExW(key,w!("other"),None,REG_DWORD,Some(&1u32.to_le_bytes())),ERROR_SUCCESS);
            let _ = RegCloseKey(key);
        }
        drop(on);
        assert!(subkeys(&b.0).iter().any(|name|name=="app"));
        assert_eq!(b.get("app"),None);
    }

    #[test]
    fn new_handlers_before_first_toast() {
        let b = Box_::new("registration");
        let mut on = b.open(&[]);
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE NotificationHandler(RecordId INTEGER PRIMARY KEY, PrimaryId, HandlerType);
            INSERT INTO NotificationHandler VALUES(1,'chat','app:desktop'),(2,'other','badge')",
        )
        .unwrap();
        on.handlers(&db).unwrap();
        db.execute_batch("INSERT INTO NotificationHandler VALUES(3,'chat2','app:immersive')")
            .unwrap();
        on.handlers(&db).unwrap();
        assert_eq!(
            (b.get("chat"), b.get("other"), b.get("chat2")),
            (Some(0), None, Some(0))
        );
    }

    #[test]
    fn restores_legacy_and_only_deletes_empty_new_keys() {
        let b = Box_::new("empty");
        write(&b.0, "old", Some(0));
        std::fs::write(&b.1, r#"[["old",1]]"#).unwrap();
        let mut on = b.open(&[]);
        on.hide([("empty", ""), ("parent", ""), ("calls", "")].into_iter());
        write(&b.0, r"parent\child", Some(1));
        on.keep_calls("calls");
        drop(on);
        assert_eq!(b.get("old"), Some(1));
        assert_eq!(b.get(r"parent\child"), Some(1));
        assert!(!subkeys(&b.0).iter().any(|s| s == "empty"));
        let mut again = b.open(&[]);
        again.hide([("calls", "")].into_iter());
        assert_eq!(b.get("calls"), None);
        let _ = std::fs::remove_file(b.1.with_extension("calls.json"));
    }

    #[test]
    fn hides_known_apps_and_puts_every_value_back() {
        let b = Box_::new("banner-restore");
        for (id, v) in [("on", 1), ("user-off", 0), ("changed", 1), ("absent", 5)] {
            write(&b.0, id, Some(v));
        }
        write(&b.0, "absent", None);
        let mut on = b.open(&[]);
        on.hide_known();
        assert!(
            ["on", "user-off", "changed", "absent"]
                .iter()
                .all(|id| b.get(id) == Some(0))
        );
        // The user turns it on again in Windows Settings in the middle of it.
        write(&b.0, "changed", Some(7));
        drop(on);
        assert_eq!(
            ["on", "user-off", "changed", "absent"].map(|id| b.get(id)),
            [Some(1), Some(0), Some(7), None]
        );
        assert!(!b.1.exists());
    }

    #[test]
    fn crash_keeps_the_first_values() {
        let b = Box_::new("banner-crash");
        write(&b.0, "app", Some(1));
        let mut first = b.open(&[]);
        first.hide_known();
        std::mem::forget(first);
        let mut again = b.open(&[]);
        again.hide_known();
        assert_eq!(b.get("app"), Some(0));
        again.restore();
        assert_eq!(b.get("app"), Some(1));
    }

    #[test]
    fn muted_apps_and_alarms_keep_their_banner() {
        let b = Box_::new("banner-skip");
        let mut on = b.open(&["Zalo", "id.slack"]);
        // At the start only the id is known, not the name yet.
        on.hide(
            [
                ("com.zalo", ""),
                ("ID.Slack", "Slack"),
                ("Microsoft.WindowsAlarms_8wekyb3d8bbwe!App", "Đồng hồ"),
            ]
            .into_iter(),
        );
        assert_eq!((b.get("com.zalo"), b.get("ID.Slack")), (Some(0), None));
        assert_eq!(b.get("Microsoft.WindowsAlarms_8wekyb3d8bbwe!App"), None);
        on.hide([("com.zalo", "Zalo")].into_iter());
        assert_eq!(b.get("com.zalo"), None);
    }
}
