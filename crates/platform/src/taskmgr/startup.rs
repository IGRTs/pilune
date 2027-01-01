//! Reads the entries that start with Windows and turns them on and off, exactly in the way of `StartupApproved`,
//! with a pipe to `pilune-clean` that only carries the number of an entry in the list that was just read.

use pilune_core::{t, tf};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::mem::size_of;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pilune_core::taskmgr::{StartupItem, StartupSource};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree,
    VARIANT_FALSE, VARIANT_TRUE,
};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION,
    SECURITY_SQOS_PRESENT, SearchPathW, WIN32_FIND_DATAW,
};
use windows::Win32::Storage::Packaging::Appx::{
    GetPackagePathByFullName, GetPackagesByPackageFamily,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Pipes::{
    CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    PIPE_REJECT_REMOTE_CLIENTS, PeekNamedPipe,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
    KEY_WOW64_64KEY, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS,
    REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegEnumValueW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::System::TaskScheduler::{
    IExecAction, IRegisteredTask, ITaskFolder, ITaskService, TASK_ACTION_EXEC,
    TASK_RUNLEVEL_HIGHEST, TASK_RUNLEVEL_TYPE, TASK_TRIGGER_LOGON, TASK_TRIGGER_TYPE2,
    TaskScheduler,
};
use windows::Win32::System::Threading::{GetProcessId, WaitForSingleObject};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    FOLDERID_CommonStartup, FOLDERID_LocalAppData, FOLDERID_Startup, IShellLinkW, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
    SLGP_RAWPATH, ShellLink,
};
use windows::core::{BSTR, HSTRING, Interface, PCWSTR, PWSTR, w};

use crate::icons::{self, encode_wide_nul};
use crate::procs::read_file_description;

const ICON_PX: u32 = 32;
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED_RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const APPROVED_RUN32: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run32";
const APPROVED_FOLDER: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\StartupFolder";
const SYSTEM_APP_DATA: &str =
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\SystemAppData";

struct RegKey(HKEY);
impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: `RegKey` alone opened the registry handle, and closes it exactly once.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn fnv1a_64(parts: &[&str]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for part in parts {
        for &b in part.as_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn now_filetime() -> u64 {
    // SAFETY: `GetSystemTimeAsFileTime` returns the current FILETIME in UTC.
    let ft = unsafe { GetSystemTimeAsFileTime() };
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// Decode the binary value of `StartupApproved` (12 bytes): an even first byte (0x02, 0x06) is on, and an odd one
/// (0x03, 0x07) is off.
pub fn parse_approved(bytes: &[u8]) -> Option<bool> {
    if bytes.len() < 4 {
        return None;
    }
    Some((bytes[0] & 1) == 0)
}

/// Make the binary value of `StartupApproved` just like Task Manager (12 bytes).
pub fn encode_approved(enable: bool, filetime: u64) -> [u8; 12] {
    let mut out = [0u8; 12];
    if enable {
        out[0] = 2;
    } else {
        out[0] = 3;
        out[4..12].copy_from_slice(&filetime.to_le_bytes());
    }
    out
}

fn expand_env_win32(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let src = encode_wide_nul(s);
    // SAFETY: Asks for the buffer size and then expands the environment variables.
    let needed = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), None) };
    if needed == 0 || needed > 32_768 {
        return s.to_string();
    }
    let mut dst = vec![0u16; needed as usize];
    // SAFETY: `dst` has `needed` UTF-16 characters.
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(src.as_ptr()), Some(&mut dst)) };
    if n == 0 {
        return s.to_string();
    }
    let end = dst.iter().position(|&c| c == 0).unwrap_or(dst.len());
    String::from_utf16_lossy(&dst[..end])
}

fn search_path_win32(name: &str) -> Option<String> {
    if name.is_empty() || name.contains(['\\', '/']) {
        return None;
    }
    let wname = encode_wide_nul(name);
    let mut buf = [0u16; 1024];
    // SAFETY: Looks up the program file in the usual search order of Windows (only for reading).
    let n = unsafe {
        SearchPathW(
            PCWSTR::null(),
            PCWSTR(wname.as_ptr()),
            w!(".exe"),
            Some(&mut buf),
            None,
        )
    } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..n]))
}

/// Take the path of the program file out of a command in the `Run` key (with quotes, spaces and environment variables).
pub fn extract_exe_path(
    cmd: &str,
    expand_env: impl Fn(&str) -> String,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let raw = expand_env(cmd.trim());
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_q) = trimmed.strip_prefix('"') {
        let exe = after_q.split('"').next().unwrap_or("").trim();
        return (!exe.is_empty()).then(|| exe.to_string());
    }
    // A path without quotes but with spaces: try cutting it at each space.
    if exists(trimmed) {
        return Some(trimmed.to_string());
    }
    let mut split_points: Vec<usize> = trimmed
        .match_indices(char::is_whitespace)
        .map(|(idx, _)| idx)
        .collect();
    split_points.push(trimmed.len());
    for &idx in &split_points {
        let cand = trimmed[..idx].trim();
        if !cand.is_empty() && exists(cand) {
            return Some(cand.to_string());
        }
    }
    // The file was not found on disk: recognize where a common program ending ends.
    let lower = trimmed.to_ascii_lowercase();
    for ext in [".exe", ".bat", ".cmd", ".com", ".vbs", ".msc", ".lnk", ".ps1"] {
        if let Some(pos) = lower.find(ext) {
            let end = pos + ext.len();
            let after = trimmed.as_bytes().get(end).copied();
            if after.is_none() || after.is_some_and(|b| b.is_ascii_whitespace()) {
                return Some(trimmed[..end].trim().to_string());
            }
        }
    }
    trimmed.split_whitespace().next().map(str::to_string)
}

/// A file only counts as missing when its drive or shared folder can still be reached.
fn gone_for_good(path: &str) -> bool {
    let p = Path::new(path);
    if !p.is_absolute() || path.contains(['%', '\u{fffd}', '"']) {
        return false;
    }
    let Some(std::path::Component::Prefix(prefix)) = p.components().next() else { return false };
    use std::path::Prefix::*;
    if !matches!(prefix.kind(), Disk(_) | UNC(..) | VerbatimDisk(_) | VerbatimUNC(..)) {
        return false;
    }
    let root = p.components().take(2).collect::<PathBuf>();
    root.is_dir() && matches!(p.try_exists(), Ok(false))
}

fn missing_command(exe: &str) -> bool {
    // For a command without an ending Windows may add .exe itself.
    Path::new(exe).extension().is_some() && gone_for_good(exe)
}

/// It is only missing when Windows says so for certain: with access denied or an environment variable left it is not
/// known.
fn target_missing(path: &str, exists: std::io::Result<bool>) -> bool {
    matches!(exists, Ok(false)) && !path.contains('%')
}

fn missing_target_file(path: &str) -> bool {
    target_missing(path, Path::new(path).try_exists())
}

fn resolve_command_target(cmd: &str) -> (String, bool) {
    let Some(mut exe) = extract_exe_path(cmd, expand_env_win32, |p| Path::new(p).exists()) else {
        return (String::new(), false);
    };
    if !missing_target_file(&exe) {
        return (exe, false);
    }
    if !exe.contains(['\\', '/'])
        && let Some(found) = search_path_win32(&exe)
    {
        exe = found;
        return (exe, false);
    }
    (exe, true)
}

// ---- The registry it works on: the real one, or the separate `HKCU\Software\PiluneTest\<id>` for tests ----

#[derive(Clone, Debug)]
enum RegScope {
    Real,
    #[cfg(test)]
    Test {
        reg_prefix: String,
        user_folder: PathBuf,
        common_folder: PathBuf,
    },
}

impl RegScope {
    fn resolve_key(&self, is_hklm: bool, subkey: &str, wow32: bool) -> (HKEY, String, REG_SAM_FLAGS) {
        match self {
            RegScope::Real => {
                let root = if is_hklm { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
                let wow = if is_hklm {
                    if wow32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY }
                } else {
                    REG_SAM_FLAGS(0)
                };
                (root, subkey.to_string(), wow)
            }
            #[cfg(test)]
            RegScope::Test { reg_prefix, .. } => {
                let branch = if is_hklm {
                    if wow32 { "HKLM32" } else { "HKLM" }
                } else {
                    "HKCU"
                };
                (HKEY_CURRENT_USER, format!(r"{reg_prefix}\{branch}\{subkey}"), REG_SAM_FLAGS(0))
            }
        }
    }

    fn user_startup_folder(&self) -> Option<PathBuf> {
        match self {
            RegScope::Real => known_folder(&FOLDERID_Startup),
            #[cfg(test)]
            RegScope::Test { user_folder, .. } => Some(user_folder.clone()),
        }
    }

    fn common_startup_folder(&self) -> Option<PathBuf> {
        match self {
            RegScope::Real => known_folder(&FOLDERID_CommonStartup),
            #[cfg(test)]
            RegScope::Test { common_folder, .. } => Some(common_folder.clone()),
        }
    }

    fn is_real(&self) -> bool {
        matches!(self, RegScope::Real)
    }
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    // SAFETY: Gets the standard Startup folder from Windows and frees it with `CoTaskMemFree`.
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        s.map(PathBuf::from)
    }
}

fn open_key_read(root: HKEY, subkey: &str, extra_sam: REG_SAM_FLAGS) -> Option<RegKey> {
    let wsub = encode_wide_nul(subkey);
    let mut h = HKEY::default();
    // SAFETY: Opens an existing key for reading, with the extra flag of its source.
    let err = unsafe { RegOpenKeyExW(root, PCWSTR(wsub.as_ptr()), None, KEY_READ | extra_sam, &mut h) };
    (err == ERROR_SUCCESS).then_some(RegKey(h))
}

fn create_key_write(root: HKEY, subkey: &str, extra_sam: REG_SAM_FLAGS) -> Result<RegKey, String> {
    let wsub = encode_wide_nul(subkey);
    let mut h = HKEY::default();
    // SAFETY: Opens or makes the `StartupApproved` key with the right to write values.
    let err = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(wsub.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_READ | extra_sam,
            None,
            &mut h,
            None,
        )
    };
    if err == ERROR_SUCCESS {
        Ok(RegKey(h))
    } else {
        Err(tf!("Không mở được khoá cài đặt khởi động (mã {})", "Cannot open startup key (code {})", err.0))
    }
}

/// Every text value of a key that belongs to the user.
pub(crate) fn user_strings(subkey: &str) -> Vec<(String, String)> {
    open_key_read(HKEY_CURRENT_USER, subkey, REG_SAM_FLAGS(0)).map_or_else(Vec::new, |key| enum_reg_strings(&key))
}

fn enum_reg_strings(key: &RegKey) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut name_buf = vec![0u16; 16_384];
    let mut data_buf = vec![0u8; 4096];
    loop {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut val_type = 0u32;
        // SAFETY: The buffers have the sizes `name_len` and `data_len`.
        let err = unsafe {
            RegEnumValueW(
                key.0,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        if err == ERROR_NO_MORE_ITEMS {
            break;
        }
        if err == ERROR_MORE_DATA {
            data_buf.resize((data_len as usize).max(data_buf.len() * 2), 0);
            continue;
        }
        idx += 1;
        if err != ERROR_SUCCESS {
            break;
        }
        if val_type != REG_SZ.0 && val_type != REG_EXPAND_SZ.0 {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if name.is_empty() {
            continue;
        }
        let u16_count = (data_len as usize) / 2;
        let mut wide = Vec::with_capacity(u16_count);
        for &chunk in data_buf[..u16_count * 2].as_chunks::<2>().0 {
            let w = u16::from_le_bytes(chunk);
            if w == 0 {
                break;
            }
            wide.push(w);
        }
        let val = String::from_utf16_lossy(&wide);
        out.push((name, val));
    }
    out
}

fn read_approved_map(scope: &RegScope, is_hklm: bool, subkey: &str) -> HashMap<String, bool> {
    let mut map = HashMap::new();
    // `StartupApproved\Run`, `Run32` and `StartupFolder` are all in the standard 64-bit branch of HKLM/HKCU.
    let (root, path, sam) = scope.resolve_key(is_hklm, subkey, false);
    let Some(key) = open_key_read(root, &path, sam) else {
        return map;
    };
    let mut idx = 0u32;
    let mut name_buf = vec![0u16; 512];
    let mut data_buf = vec![0u8; 64];
    loop {
        let mut name_len = name_buf.len() as u32;
        let mut data_len = data_buf.len() as u32;
        let mut val_type = 0u32;
        // SAFETY: The buffer is large enough for `StartupApproved` (12 bytes of `REG_BINARY`).
        let err = unsafe {
            RegEnumValueW(
                key.0,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut val_type),
                Some(data_buf.as_mut_ptr()),
                Some(&mut data_len),
            )
        };
        // Oversized values can be skipped. A deleted key fails at every index.
        if err != ERROR_SUCCESS && err != ERROR_MORE_DATA {
            break;
        }
        idx += 1;
        if err == ERROR_MORE_DATA || val_type != REG_BINARY.0 {
            continue;
        }
        let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
        if let Some(enabled) = parse_approved(&data_buf[..data_len as usize]) {
            map.insert(name.to_ascii_lowercase(), enabled);
        }
    }
    map
}

fn write_approved(scope: &RegScope, is_hklm: bool, subkey: &str, value_name: &str, enable: bool) -> Result<(), String> {
    let (root, path, sam) = scope.resolve_key(is_hklm, subkey, false);
    let key = create_key_write(root, &path, sam)?;
    let wname = encode_wide_nul(value_name);
    let bytes = encode_approved(enable, now_filetime());
    // SAFETY: Writes 12 bytes of `REG_BINARY` as Windows expects for `StartupApproved`.
    let err = unsafe { RegSetValueExW(key.0, PCWSTR(wname.as_ptr()), None, REG_BINARY, Some(&bytes)) };
    if err == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(tf!("Không ghi được trạng thái khởi động (mã {})", "Cannot save startup state (code {})", err.0))
    }
}

fn enum_subkeys(key: &RegKey) -> Vec<String> {
    let mut out = Vec::new();
    let mut idx = 0u32;
    let mut buf = vec![0u16; 512];
    loop {
        let mut len = buf.len() as u32;
        // SAFETY: Lists the names of the subkeys into a local buffer.
        let err = unsafe {
            RegEnumKeyExW(
                key.0,
                idx,
                Some(PWSTR(buf.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
        };
        if err != ERROR_SUCCESS {
            break;
        }
        idx += 1;
        out.push(String::from_utf16_lossy(&buf[..len as usize]));
    }
    out
}

fn read_dword(key: &RegKey, value_name: &str) -> Option<u32> {
    let wname = encode_wide_nul(value_name);
    let mut ty = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut len = size_of::<u32>() as u32;
    // SAFETY: Reads a `REG_DWORD` into the variable `val` on the stack.
    let err = unsafe {
        RegQueryValueExW(
            key.0,
            PCWSTR(wname.as_ptr()),
            None,
            Some(&mut ty),
            Some((&raw mut val).cast()),
            Some(&mut len),
        )
    };
    (err == ERROR_SUCCESS && ty == REG_DWORD && len == 4).then_some(val)
}

fn write_dword(key: &RegKey, value_name: &str, value: u32) -> Result<(), String> {
    let wname = encode_wide_nul(value_name);
    let bytes = value.to_le_bytes();
    // SAFETY: Writes a `REG_DWORD` of 4 bytes to a key that is open for writing.
    let err = unsafe { RegSetValueExW(key.0, PCWSTR(wname.as_ptr()), None, REG_DWORD, Some(&bytes)) };
    if err == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(tf!("Không ghi được trạng thái ứng dụng Store (mã {})", "Cannot save Store app state (code {})", err.0))
    }
}

fn read_link_command(lnk_path: &Path) -> Option<(String, String)> {
    // SAFETY: Only reads the target path of a `.lnk` file through `IShellLinkW::GetPath`, without calling `Resolve`.
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let init_ok = hr.is_ok();
        let res = (|| {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let persist: IPersistFile = link.cast().ok()?;
            let wpath = encode_wide_nul(&lnk_path.to_string_lossy());
            persist.Load(PCWSTR(wpath.as_ptr()), STGM_READ).ok()?;
            let mut buf = vec![0u16; 32_768];
            let mut fd = WIN32_FIND_DATAW::default();
            if link.GetPath(&mut buf, &mut fd, SLGP_RAWPATH.0 as u32).is_err()
                && link.GetPath(&mut buf, &mut fd, 0).is_err()
            {
                return None;
            }
            let end = buf.iter().position(|&c| c == 0)?;
            let raw = String::from_utf16(&buf[..end]).ok()?;
            if raw.is_empty() {
                return None;
            }
            buf[0] = 0;
            link.GetArguments(&mut buf).ok()?;
            let end = buf.iter().position(|&c| c == 0)?;
            let args = String::from_utf16(&buf[..end]).ok()?;
            Some((expand_env_win32(&raw), format!("\"{raw}\" {args}")))
        })();
        if init_ok {
            CoUninitialize();
        }
        res
    }
}

// ---- Sources 1 & 2: the Run keys of the user and of the computer (64-bit and 32-bit) ----

fn collect_run(
    scope: &RegScope,
    is_hklm: bool,
    wow32: bool,
    source: StartupSource,
    id_prefix: &str,
    approved_subkey: &str,
    out: &mut Vec<StartupItem>,
) {
    let (root, path, sam) = scope.resolve_key(is_hklm, RUN_SUBKEY, wow32);
    let Some(key) = open_key_read(root, &path, sam) else {
        return;
    };
    let approved = read_approved_map(scope, is_hklm, approved_subkey);
    for (val_name, cmd) in enum_reg_strings(&key) {
        let enabled = approved
            .get(&val_name.to_ascii_lowercase())
            .copied()
            .unwrap_or(true);
        let (exe_path, missing) = resolve_command_target(&cmd);
        let name = if !missing && !exe_path.is_empty() {
            read_file_description(&exe_path).unwrap_or_else(|| val_name.clone())
        } else {
            val_name.clone()
        };
        let icon = if !missing && !exe_path.is_empty() {
            icons::icon_for_app(&exe_path, Some(&exe_path), None, ICON_PX)
        } else {
            None
        };
        let id = format!("{id_prefix}:{val_name}");
        let row_id = fnv1a_64(&[&id]);
        out.push(StartupItem {
            id,
            row_id,
            name,
            source,
            deletable: missing && missing_command(&exe_path),
            path: exe_path,
            icon,
            enabled,
            missing,
            needs_admin: is_hklm,
            policy_locked: false,
        });
    }
}

// ---- Source 3: the Startup folders of the user and of the computer ----

fn collect_folder(
    scope: &RegScope,
    is_common: bool,
    folder: &Path,
    out: &mut Vec<StartupItem>,
) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let approved = read_approved_map(scope, is_common, APPROVED_FOLDER);
    let source = if is_common {
        StartupSource::CommonFolder
    } else {
        StartupSource::UserFolder
    };
    let id_prefix = if is_common { "hklm:folder" } else { "hkcu:folder" };

    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if fname.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let enabled = approved
            .get(&fname.to_ascii_lowercase())
            .copied()
            .unwrap_or(true);
        let is_lnk = p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));

        let (target_path, missing, deletable) = if is_lnk {
            match read_link_command(&p) {
                Some((target, _)) => {
                    let missing = missing_target_file(&target);
                    let deletable = missing && gone_for_good(&target);
                    (target, missing, deletable)
                }
                None => (p.to_string_lossy().into_owned(), false, false),
            }
        } else {
            (p.to_string_lossy().into_owned(), false, false)
        };

        let stem = p
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(fname)
            .to_string();
        let name = if !missing && !target_path.is_empty() {
            read_file_description(&target_path).unwrap_or(stem)
        } else {
            stem
        };
        let icon = if !missing && !target_path.is_empty() {
            icons::icon_for_app(&target_path, Some(&target_path), None, ICON_PX)
        } else {
            None
        };
        let id = format!("{id_prefix}:{fname}");
        let row_id = fnv1a_64(&[&id]);
        out.push(StartupItem {
            id,
            row_id,
            name,
            source,
            deletable,
            path: target_path,
            icon,
            enabled,
            missing,
            needs_admin: is_common,
            policy_locked: false,
        });
    }
}

// ---- Source 4: Store apps (StartupTask in SystemAppData) ----

fn package_install_dir(pfn: &str) -> Option<PathBuf> {
    let wpfn = encode_wide_nul(pfn);
    let mut count = 0u32;
    let mut buf_len = 0u32;
    // SAFETY: Asks for the size of the list of packages by PackageFamilyName.
    let _ = unsafe {
        GetPackagesByPackageFamily(PCWSTR(wpfn.as_ptr()), &mut count, None, &mut buf_len, None)
    };
    if count == 0 || buf_len == 0 {
        return None;
    }
    let mut full_ptrs = vec![PWSTR::null(); count as usize];
    let mut names_buf = vec![0u16; buf_len as usize];
    // SAFETY: `full_ptrs` and `names_buf` have the sizes `count` and `buf_len`.
    let err = unsafe {
        GetPackagesByPackageFamily(
            PCWSTR(wpfn.as_ptr()),
            &mut count,
            Some(full_ptrs.as_mut_ptr()),
            &mut buf_len,
            Some(PWSTR(names_buf.as_mut_ptr())),
        )
    };
    if err != ERROR_SUCCESS || count == 0 || full_ptrs[0].is_null() {
        return None;
    }
    let mut path_len = 0u32;
    // SAFETY: Asks for the length of the installation path of the package.
    let _ = unsafe { GetPackagePathByFullName(PCWSTR(full_ptrs[0].0), &mut path_len, None) };
    if path_len == 0 || path_len > 32_768 {
        return None;
    }
    let mut path_buf = vec![0u16; path_len as usize];
    // SAFETY: `path_buf` has `path_len` UTF-16 characters.
    let err = unsafe {
        GetPackagePathByFullName(
            PCWSTR(full_ptrs[0].0),
            &mut path_len,
            Some(PWSTR(path_buf.as_mut_ptr())),
        )
    };
    if err != ERROR_SUCCESS {
        return None;
    }
    let end = path_buf.iter().position(|&c| c == 0).unwrap_or(path_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&path_buf[..end])))
}

fn xml_attr<'a>(tag: &'a str, attr: &str) -> Option<&'a str> {
    let needle = format!("{attr}=\"");
    let pos = tag.find(&needle)?;
    let rest = &tag[pos + needle.len()..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

fn xml_elem<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    Some(xml[start..end].trim())
}

fn parse_appx_meta(install_dir: &Path, pfn: &str) -> (String, Option<String>, Option<String>) {
    let fallback_name = pfn.split('_').next().unwrap_or(pfn).to_string();
    let manifest_path = install_dir.join("AppxManifest.xml");
    let Ok(xml) = std::fs::read_to_string(&manifest_path) else {
        return (fallback_name, None, None);
    };
    let display = xml_elem(&xml, "DisplayName")
        .filter(|s| !s.is_empty() && !s.starts_with("ms-resource:"))
        .map(str::to_string)
        .unwrap_or(fallback_name);

    let mut app_id = None;
    let mut exe_rel = None;
    if let Some(pos) = xml.find("<Application ")
        && let Some(end) = xml[pos..].find('>')
    {
        let tag = &xml[pos..pos + end];
        app_id = xml_attr(tag, "Id").map(str::to_string);
        exe_rel = xml_attr(tag, "Executable").map(str::to_string);
    }
    let exe_full = exe_rel.map(|rel| install_dir.join(rel).to_string_lossy().into_owned());
    let aumid = app_id.map(|id| format!("{pfn}!{id}"));
    (display, aumid, exe_full)
}

fn collect_store_apps(scope: &RegScope, out: &mut Vec<StartupItem>) {
    let (root, path, sam) = scope.resolve_key(false, SYSTEM_APP_DATA, false);
    let Some(base) = open_key_read(root, &path, sam) else {
        return;
    };
    for pfn in enum_subkeys(&base) {
        let pfn_path = format!(r"{path}\{pfn}");
        let Some(pfn_key) = open_key_read(root, &pfn_path, sam) else {
            continue;
        };
        for task_id in enum_subkeys(&pfn_key) {
            let task_path = format!(r"{pfn_path}\{task_id}");
            let Some(task_key) = open_key_read(root, &task_path, sam) else {
                continue;
            };
            let Some(state) = read_dword(&task_key, "State") else {
                continue;
            };
            // Windows StartupTaskState: 0=Disabled, 1=DisabledByUser, 2=Enabled, 3=DisabledByPolicy, 4=EnabledByPolicy, 5=EnabledByUser.
            let enabled = matches!(state, 2 | 4 | 5);
            let policy_locked = matches!(state, 3 | 4);

            let (name, icon, exe_path, missing) = if scope.is_real() {
                if let Some(dir) = package_install_dir(&pfn) {
                    let (disp, aumid, exe) = parse_appx_meta(&dir, &pfn);
                    let gone = exe.as_deref().is_some_and(missing_target_file);
                    let ic = aumid
                        .as_deref()
                        .and_then(|a| icons::icon_for_app(a, exe.as_deref(), None, ICON_PX))
                        .or_else(|| {
                            exe.as_deref()
                                .filter(|p| Path::new(p).exists())
                                .and_then(|p| icons::icon_for_app(p, Some(p), None, ICON_PX))
                        });
                    (disp, ic, exe.unwrap_or_default(), gone)
                } else {
                    (pfn.split('_').next().unwrap_or(&pfn).to_string(), None, String::new(), false)
                }
            } else {
                let fallback = pfn.split('_').next().unwrap_or(&pfn).to_string();
                (fallback, None, String::new(), false)
            };

            let id = format!("store:{pfn}:{task_id}");
            let row_id = fnv1a_64(&[&id]);
            out.push(StartupItem {
                id,
                row_id,
                name,
                source: StartupSource::StoreApp,
                path: exe_path,
                icon,
                enabled,
                missing,
                needs_admin: false,
                deletable: false,
                policy_locked,
            });
        }
    }
}

fn toggle_store_app(scope: &RegScope, pfn: &str, task_id: &str, enable: bool) -> Result<(), String> {
    let sub = format!(r"{SYSTEM_APP_DATA}\{pfn}\{task_id}");
    let (root, path, sam) = scope.resolve_key(false, &sub, false);
    let key = create_key_write(root, &path, sam)?;
    if let Some(state) = read_dword(&key, "State")
        && matches!(state, 3 | 4)
    {
        return Err(t!("Mục này bị khoá theo chính sách hệ thống", "Locked by system policy").into());
    }
    write_dword(&key, "State", if enable { 2 } else { 1 })?;
    if enable {
        let _ = write_dword(&key, "UserEnabledStartupOnce", 1);
    }
    Ok(())
}

// ---- Source 5: scheduled tasks that run at sign-in and are not from Microsoft ----

struct RawLogonTask {
    task_path: String,
    name: String,
    exe_path: String,
    command: Option<String>,
    missing: bool,
    enabled: bool,
    needs_admin: bool,
}

fn connect_scheduler() -> Option<ITaskService> {
    // SAFETY: Connects to the local Task Scheduler service through COM.
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).ok()?;
        let v = VARIANT::default();
        service.Connect(&v, &v, &v, &v).ok()?;
        Some(service)
    }
}

fn bstr_string(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

fn walk_logon_tasks(folder: &ITaskFolder, out: &mut Vec<RawLogonTask>) {
    // SAFETY: Goes through the folders and tasks of Task Scheduler in the same COM apartment, only for reading.
    unsafe {
        let folder_path = folder.Path().map(|b| bstr_string(&b)).unwrap_or_default();
        let low_folder = folder_path.to_ascii_lowercase();
        if low_folder == r"\microsoft" || low_folder.starts_with(r"\microsoft\") {
            return;
        }
        if let Ok(tasks) = folder.GetTasks(0)
            && let Ok(count) = tasks.Count()
        {
            for i in 1..=count {
                let Ok(task) = tasks.get_Item(&VARIANT::from(i)) else {
                    continue;
                };
                if let Some(parsed) = inspect_logon_task(&task) {
                    out.push(parsed);
                }
            }
        }
        if let Ok(subs) = folder.GetFolders(0)
            && let Ok(count) = subs.Count()
        {
            for i in 1..=count {
                if let Ok(sub) = subs.get_Item(&VARIANT::from(i)) {
                    walk_logon_tasks(&sub, out);
                }
            }
        }
    }
}

fn inspect_logon_task(task: &IRegisteredTask) -> Option<RawLogonTask> {
    // SAFETY: Reads properties of an `IRegisteredTask`, only for reading.
    unsafe {
        let task_path = bstr_string(&task.Path().ok()?);
        let low_path = task_path.to_ascii_lowercase();
        if low_path.starts_with(r"\microsoft\") {
            return None;
        }
        let def = task.Definition().ok()?;
        if let Ok(reg) = def.RegistrationInfo() {
            let mut author = BSTR::new();
            if reg.Author(&mut author).is_ok()
                && bstr_string(&author).to_ascii_lowercase().contains("microsoft")
            {
                return None;
            }
        }
        let triggers = def.Triggers().ok()?;
        let mut tcount = 0i32;
        triggers.Count(&mut tcount).ok()?;
        let mut has_logon = false;
        for i in 1..=tcount {
            if let Ok(tr) = triggers.get_Item(i) {
                let mut ty = TASK_TRIGGER_TYPE2::default();
                if tr.Type(&mut ty).is_ok() && ty == TASK_TRIGGER_LOGON {
                    has_logon = true;
                    break;
                }
            }
        }
        if !has_logon {
            return None;
        }

        let mut exe_raw = String::new();
        let mut command = None;
        if let Ok(actions) = def.Actions() {
            let mut acount = 0i32;
            if actions.Count(&mut acount).is_ok() {
                for i in 1..=acount {
                    if let Ok(act) = actions.get_Item(i) {
                        let mut ty = Default::default();
                        if act.Type(&mut ty).is_ok()
                            && ty == TASK_ACTION_EXEC
                            && let Ok(exec) = act.cast::<IExecAction>()
                        {
                            let mut p = BSTR::new();
                            if exec.Path(&mut p).is_ok() {
                                exe_raw = bstr_string(&p);
                                let mut args = BSTR::new();
                                if acount == 1 && exec.Arguments(&mut args).is_ok() {
                                    command = Some(format!("\"{exe_raw}\" {}", bstr_string(&args)));
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }

        let (exe_path, missing) = if exe_raw.is_empty() {
            (String::new(), false)
        } else {
            resolve_command_target(&format!("\"{}\"", exe_raw.trim_matches('"')))
        };
        let enabled = task.Enabled().ok()? != VARIANT_FALSE;
        let name = bstr_string(&task.Name().ok()?);
        let mut needs_admin = false;
        if let Ok(principal) = def.Principal() {
            let mut rl = TASK_RUNLEVEL_TYPE::default();
            if principal.RunLevel(&mut rl).is_ok() && rl == TASK_RUNLEVEL_HIGHEST {
                needs_admin = true;
            }
            let mut uid = BSTR::new();
            if principal.UserId(&mut uid).is_ok() {
                let u = bstr_string(&uid).to_ascii_uppercase();
                if u.contains("SYSTEM") || u.contains("S-1-5-18") || u.contains("ADMINISTRATOR") {
                    needs_admin = true;
                }
            }
        }
        Some(RawLogonTask { task_path, name, exe_path, command, missing, enabled, needs_admin })
    }
}

fn enumerate_logon_tasks() -> Vec<RawLogonTask> {
    let Some(service) = connect_scheduler() else {
        return Vec::new();
    };
    // SAFETY: `service` was just connected successfully in the current COM apartment.
    let Ok(root) = (unsafe { service.GetFolder(&BSTR::from("\\")) }) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk_logon_tasks(&root, &mut out);
    out
}

fn collect_scheduled_tasks(out: &mut Vec<StartupItem>) {
    for t in enumerate_logon_tasks() {
        let icon = if !t.missing && !t.exe_path.is_empty() {
            icons::icon_for_app(&t.exe_path, Some(&t.exe_path), None, ICON_PX)
        } else {
            None
        };
        let id = format!("task:{}", t.task_path);
        let row_id = fnv1a_64(&[&id]);
        out.push(StartupItem {
            id,
            row_id,
            name: t.name,
            source: StartupSource::ScheduledTask,
            deletable: t.missing && t.command.is_some() && missing_command(&t.exe_path),
            path: t.exe_path,
            icon,
            enabled: t.enabled,
            missing: t.missing,
            needs_admin: t.needs_admin,
            policy_locked: false,
        });
    }
}

fn set_scheduled_task_enabled(task_path: &str, enable: bool) -> Result<(), windows::core::Error> {
    let service = connect_scheduler().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_FAIL))?;
    // SAFETY: Opens the task directly by its path in the checked store, and then sets `Enabled`.
    unsafe {
        let root = service.GetFolder(&BSTR::from("\\"))?;
        let task = root.GetTask(&BSTR::from(task_path))?;
        task.SetEnabled(if enable { VARIANT_TRUE } else { VARIANT_FALSE })
    }
}

// ---- The entries that need administrator rights (only numbered inside `pilune-clean`) ----

#[derive(Clone, Debug, PartialEq, Eq)]
enum AdminTargetKind {
    MachineRun,
    MachineRun32,
    CommonFolder,
    ScheduledTask,
}

#[derive(Clone, Debug)]
struct AdminTarget {
    kind: AdminTargetKind,
    /// The name of a registry value, the name of a file in CommonStartup, or the path of a non-Microsoft task.
    key_name: String,
    id: String,
    fingerprint: u64,
}

fn enumerate_admin_targets(scope: &RegScope) -> Vec<AdminTarget> {
    let mut out = Vec::new();
    // 1. HKLM Run 64-bit
    {
        let (root, path, sam) = scope.resolve_key(true, RUN_SUBKEY, false);
        if let Some(key) = open_key_read(root, &path, sam) {
            for (val_name, _) in enum_reg_strings(&key) {
                let id = format!("hklm:run:{val_name}");
                let fp = fnv1a_64(&[&id]);
                out.push(AdminTarget {
                    kind: AdminTargetKind::MachineRun,
                    key_name: val_name,
                    id,
                    fingerprint: fp,
                });
            }
        }
    }
    // 2. HKLM Run 32-bit
    {
        let (root, path, sam) = scope.resolve_key(true, RUN_SUBKEY, true);
        if let Some(key) = open_key_read(root, &path, sam) {
            for (val_name, _) in enum_reg_strings(&key) {
                let id = format!("hklm:run32:{val_name}");
                let fp = fnv1a_64(&[&id]);
                out.push(AdminTarget {
                    kind: AdminTargetKind::MachineRun32,
                    key_name: val_name,
                    id,
                    fingerprint: fp,
                });
            }
        }
    }
    // 3. Common Startup Folder
    if let Some(dir) = scope.common_startup_folder()
        && let Ok(entries) = std::fs::read_dir(dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let Some(fname) = p.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if fname.eq_ignore_ascii_case("desktop.ini") {
                continue;
            }
            let id = format!("hklm:folder:{fname}");
            let fp = fnv1a_64(&[&id]);
            out.push(AdminTarget {
                kind: AdminTargetKind::CommonFolder,
                key_name: fname.to_string(),
                id,
                fingerprint: fp,
            });
        }
    }
    // 4. Non-Microsoft logon scheduled tasks (only on the real computer)
    if scope.is_real() {
        for t in enumerate_logon_tasks() {
            let id = format!("task:{}", t.task_path);
            let fp = fnv1a_64(&[&id]);
            out.push(AdminTarget {
                kind: AdminTargetKind::ScheduledTask,
                key_name: t.task_path,
                id,
                fingerprint: fp,
            });
        }
    }
    out.sort_by_key(|a| a.id.to_ascii_lowercase());
    out
}

fn apply_admin_target(scope: &RegScope, target: &AdminTarget, enable: bool) -> Result<(), String> {
    match target.kind {
        AdminTargetKind::MachineRun => {
            write_approved(scope, true, APPROVED_RUN, &target.key_name, enable)
        }
        AdminTargetKind::MachineRun32 => {
            write_approved(scope, true, APPROVED_RUN32, &target.key_name, enable)
        }
        AdminTargetKind::CommonFolder => {
            write_approved(scope, true, APPROVED_FOLDER, &target.key_name, enable)
        }
        AdminTargetKind::ScheduledTask => set_scheduled_task_enabled(&target.key_name, enable)
            .map_err(|_| t!("Không bật tắt được tác vụ đã lên lịch", "Cannot toggle scheduled task").to_string()),
    }
}

// ---- The pipe to `pilune-clean --startup <id> <pid>` (like `sweep/admin.rs`) ----

fn pipe_path(id: &str) -> Option<String> {
    (id.len() == 32 && id.bytes().all(|x| x.is_ascii_hexdigit()))
        .then(|| format!(r"\\.\pipe\Pilune-Startup-{id}"))
}

fn raw_handle(f: &File) -> HANDLE {
    HANDLE(f.as_raw_handle())
}

fn pipe_avail(f: &File) -> Option<u32> {
    let mut n = 0u32;
    // SAFETY: The pipe handle is alive, and only the number of waiting bytes is asked for.
    unsafe { PeekNamedPipe(raw_handle(f), None, 0, None, Some(&mut n), None) }.ok()?;
    Some(n)
}

fn pipe_peer(f: &File, client: bool, expected: u32) -> bool {
    let mut pid = 0u32;
    // SAFETY: The PID comes straight from the kernel for the current connection.
    let ok = unsafe {
        if client {
            GetNamedPipeClientProcessId(raw_handle(f), &mut pid)
        } else {
            GetNamedPipeServerProcessId(raw_handle(f), &mut pid)
        }
    };
    ok.is_ok() && pid == expected && pid != 0
}

fn pipe_server(id: &str) -> Option<File> {
    let name = HSTRING::from(pipe_path(id)?);
    // SAFETY: The DACL only gives rights to the owner and Administrators, and it is a local pipe with a single session.
    unsafe {
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            w!("D:P(A;;GA;;;OW)(A;;GA;;;BA)"),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .ok()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            ..Default::default()
        };
        let h = CreateNamedPipeW(
            &name,
            PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            Some(&sa),
        );
        let _ = LocalFree(Some(HLOCAL(sd.0)));
        if h.is_invalid() {
            return None;
        }
        Some(File::from_raw_handle(h.0))
    }
}

fn wait_bytes(f: &File, need: u32, timeout: Duration) -> Option<()> {
    let start = Instant::now();
    while pipe_avail(f)? < need {
        if start.elapsed() >= timeout {
            return None;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Some(())
}

fn read_fingerprints_over_pipe(f: &mut File, timeout: Duration) -> Option<Vec<u64>> {
    wait_bytes(f, 4, timeout)?;
    let mut b4 = [0u8; 4];
    f.read_exact(&mut b4).ok()?;
    let count = u32::from_le_bytes(b4) as usize;
    if count > 4_096 {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        wait_bytes(f, 8, timeout)?;
        let mut b8 = [0u8; 8];
        f.read_exact(&mut b8).ok()?;
        out.push(u64::from_le_bytes(b8));
    }
    Some(out)
}

fn client_request(f: &mut File, fps: &[u64], want_fp: u64, flag: u8) -> Result<(), String> {
    let idx = fps
        .iter()
        .position(|&fp| fp == want_fp)
        .ok_or_else(|| t!("Mục khởi động đã thay đổi, hãy làm mới danh sách", "Startup entry changed. Refresh the list").to_string())?;
    let mut req = [0u8; 5];
    req[0..4].copy_from_slice(&(idx as u32).to_le_bytes());
    req[4] = flag;
    f.write_all(&req)
        .map_err(|_| t!("Không gửi được mã số mục khởi động", "Cannot send startup ID").to_string())?;
    wait_bytes(f, 1, Duration::from_secs(10))
        .ok_or_else(|| t!("Quá thời gian chờ tiến trình quyền quản trị", "Administrator helper timed out").to_string())?;
    let mut ok_byte = [0u8; 1];
    f.read_exact(&mut ok_byte)
        .map_err(|_| t!("Không đọc được kết quả bật tắt", "Could not read result").to_string())?;
    if ok_byte[0] == 1 {
        Ok(())
    } else {
        Err(t!("Không bật tắt được mục khởi động này", "Cannot toggle startup entry").into())
    }
}

fn toggle_via_admin_pipe(id: &str, enable: bool) -> Result<(), String> {
    let (mut f, fps) = admin_session()?;
    client_request(&mut f, &fps, fnv1a_64(&[id]), u8::from(enable))
}

fn admin_session() -> Result<(File, Vec<u64>), String> {
    let guid = {
        // SAFETY: Makes a new GUID for the name of a pipe that is used once.
        unsafe { windows::Win32::System::Com::CoCreateGuid() }
            .map_err(|_| t!("Không tạo được phiên xin quyền", "Cannot start elevation").to_string())?
    };
    let pipe_id = format!("{:032x}", guid.to_u128());
    let mut f = pipe_server(&pipe_id)
        .ok_or_else(|| t!("Không mở được kênh trao đổi với pilune-clean", "Cannot open pilune-clean channel").to_string())?;
    let helper = crate::clean::helper()
        .map_err(|_| t!("Không tìm thấy pilune-clean.exe", "pilune-clean.exe missing").to_string())?;
    let process = crate::clean::launch(&helper, &format!("--startup {pipe_id} {}", std::process::id()))
        .map_err(|_| t!("Người dùng đã huỷ hoặc không xin được quyền quản trị", "Administrator access cancelled or denied").to_string())?;
    let start = Instant::now();
    // SAFETY: The process handle is held until the PID connected to the pipe was checked.
    let connected = unsafe {
        let pid = GetProcessId(process);
        while start.elapsed() < Duration::from_secs(15)
            && !pipe_peer(&f, true, pid)
            && WaitForSingleObject(process, 40) == windows::Win32::Foundation::WAIT_TIMEOUT
        {}
        let ok = pipe_peer(&f, true, pid);
        let _ = CloseHandle(process);
        ok
    };
    if !connected {
        return Err(t!("Không kết nối được với pilune-clean", "Cannot reach pilune-clean").into());
    }
    let fps = read_fingerprints_over_pipe(&mut f, Duration::from_secs(10))
        .ok_or_else(|| t!("Không nhận được danh sách khởi động", "No startup list from helper").to_string())?;
    Ok((f, fps))
}

fn serve_admin_with(name: &str, pid: &str, scope: &RegScope) -> Option<()> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags((SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION).0)
        .open(pipe_path(name)?)
        .ok()?;
    if !pipe_peer(&f, false, pid.parse().ok()?) {
        return None;
    }
    let _com = crate::icons::ComGuard::init();
    let targets = enumerate_admin_targets(scope);
    let mut header = Vec::with_capacity(4 + targets.len() * 8);
    header.extend_from_slice(&(targets.len() as u32).to_le_bytes());
    for t in &targets {
        header.extend_from_slice(&t.fingerprint.to_le_bytes());
    }
    f.write_all(&header).ok()?;

    // Only takes indexes and flags. Each deleting session goes through the list once at most.
    for _ in 0..targets.len() {
        if wait_bytes(&f, 5, Duration::from_secs(10)).is_none() {
            break;
        }
        let mut req = [0u8; 5];
        f.read_exact(&mut req).ok()?;
        let idx = u32::from_le_bytes([req[0], req[1], req[2], req[3]]) as usize;
        let flag = req[4];
        let Some(target) = targets.get(idx).filter(|_| flag <= 2) else {
            let _ = f.write_all(&[0]);
            return None;
        };
        let ok = if flag == 2 {
            delete_in_scope(scope, &target.id).is_ok()
        } else {
            apply_admin_target(scope, target, flag == 1).is_ok()
        };
        f.write_all(&[u8::from(ok)]).ok()?;
        if flag != 2 {
            return ok.then_some(());
        }
    }
    Some(())
}

fn backup_dir(scope: &RegScope) -> Option<PathBuf> {
    match scope {
        RegScope::Real => Some(known_folder(&FOLDERID_LocalAppData)?.join("Pilune")),
        #[cfg(test)]
        RegScope::Test { user_folder, .. } => Some(user_folder.parent()?.join("backup")),
    }
}

fn backup(scope: &RegScope, id: &str, name: &str, command: &str) -> std::io::Result<PathBuf> {
    let dir = backup_dir(scope).ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(&dir)?;
    let mut log = OpenOptions::new().create(true).append(true).open(dir.join("removed-startup.txt"))?;
    let clean = |s: &str| s.replace(['\r', '\n', '\t'], " ");
    log.write_all(format!("{}\t{}\t{}\n", clean(id), clean(name), clean(command)).as_bytes())?;
    log.sync_data()?;
    Ok(dir)
}

fn delete_run(scope: &RegScope, id: &str, name: &str, machine: bool, wow32: bool) -> Option<()> {
    let (root, path, sam) = scope.resolve_key(machine, RUN_SUBKEY, wow32);
    let key = open_key_read(root, &path, sam | KEY_SET_VALUE)?;
    let read = || enum_reg_strings(&key).into_iter().find(|(n, _)| n == name).map(|(_, cmd)| cmd);
    let cmd = read()?;
    let (exe, missing) = resolve_command_target(&cmd);
    if !missing || !missing_command(&exe) {
        return None;
    }
    let approved = if wow32 { APPROVED_RUN32 } else { APPROVED_RUN };
    let (root, path, sam) = scope.resolve_key(machine, approved, false);
    let mut h = HKEY::default();
    // SAFETY: Only opens the state key that goes with it, and does not make one when it is missing.
    let status = unsafe { RegOpenKeyExW(root, &HSTRING::from(path), None, sam | KEY_SET_VALUE, &mut h) };
    let state = match status {
        ERROR_SUCCESS => Some(RegKey(h)),
        windows::Win32::Foundation::ERROR_FILE_NOT_FOUND => None,
        _ => return None,
    };
    backup(scope, id, name, &cmd).ok()?;
    if read()? != cmd || !gone_for_good(&exe) {
        return None;
    }
    let value = HSTRING::from(name);
    // SAFETY: The name comes from the very Run key that was just read again, and both handles are still valid.
    unsafe {
        RegDeleteValueW(key.0, &value).ok().ok()?;
        if let Some(state) = state {
            let result = RegDeleteValueW(state.0, &value);
            if result != ERROR_SUCCESS && result != windows::Win32::Foundation::ERROR_FILE_NOT_FOUND {
                return None;
            }
        }
    }
    Some(())
}

fn archive_link(scope: &RegScope, id: &str, folder: PathBuf, name: &str) -> Option<()> {
    if Path::new(name).file_name()?.to_str()? != name || !name.to_ascii_lowercase().ends_with(".lnk") {
        return None;
    }
    let link = folder.join(name);
    if !link.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let (target, command) = read_link_command(&link)?;
    if !gone_for_good(&target) {
        return None;
    }
    let dir = backup(scope, id, name, &command).ok()?.join("removed-startup");
    std::fs::create_dir_all(&dir).ok()?;
    let dest = dir.join(format!("{}-{name}", now_filetime()));
    if read_link_command(&link)?.1 != command || !gone_for_good(&target) {
        return None;
    }
    // SAFETY: Both full paths live during the call. MoveFileW does not overwrite an old copy.
    unsafe { windows::Win32::Storage::FileSystem::MoveFileW(&HSTRING::from(link.as_path()), &HSTRING::from(dest.as_path())) }.ok()
}

fn delete_in_scope(scope: &RegScope, id: &str) -> windows::core::Result<()> {
    let invalid = || windows::core::Error::from(windows::Win32::Foundation::E_FAIL);
    if let Some(path) = id.strip_prefix("task:").filter(|_| scope.is_real()) {
        let service = connect_scheduler().ok_or_else(invalid)?;
        let (parent, name) = path.rsplit_once('\\').ok_or_else(invalid)?;
        let parent = if parent.is_empty() { "\\" } else { parent };
        // SAFETY: Only deletes the sign-in task that was just checked again, in this very Task Scheduler folder.
        unsafe {
            let folder = service.GetFolder(&BSTR::from(parent))?;
            let name = BSTR::from(name);
            let task = folder.GetTask(&name)?;
            let info = inspect_logon_task(&task).ok_or_else(invalid)?;
            let command = info.command.ok_or_else(invalid)?;
            if info.task_path != path || !info.missing || !missing_command(&info.exe_path) {
                return Err(invalid());
            }
            backup(scope, id, &info.name, &command).map_err(|_| invalid())?;
            let current = inspect_logon_task(&folder.GetTask(&name)?).ok_or_else(invalid)?;
            if current.command.as_ref() != Some(&command) || !gone_for_good(&current.exe_path) {
                return Err(invalid());
            }
            return folder.DeleteTask(&name, 0);
        }
    }
    let mut parts = id.splitn(3, ':');
    let source = parts.next();
    let kind = parts.next();
    let name = parts.next().ok_or_else(invalid)?;
    match (source, kind) {
        (Some("hkcu"), Some("run")) => delete_run(scope, id, name, false, false),
        (Some("hklm"), Some("run")) => delete_run(scope, id, name, true, false),
        (Some("hklm"), Some("run32")) => delete_run(scope, id, name, true, true),
        (Some("hkcu"), Some("folder")) => scope.user_startup_folder().and_then(|p| archive_link(scope, id, p, name)),
        (Some("hklm"), Some("folder")) => scope.common_startup_folder().and_then(|p| archive_link(scope, id, p, name)),
        _ => None,
    }.ok_or_else(invalid)
}

/// Each batch only opens one administrator session, even when the rights are refused for several tasks.
pub(super) fn delete_items(ids: &[String]) -> usize {
    let mut admin = Vec::new();
    let mut failed = 0;
    // If rights are needed for an entry of the computer, ask for them before any entry changes.
    let (local, others): (Vec<_>, Vec<_>) = ids.iter().partition(|id| id.starts_with("hkcu:"));
    let machine = others.iter().any(|id| id.starts_with("hklm:"));
    for id in others {
        if machine {
            admin.push(id);
        } else if let Err(err) = delete_in_scope(&RegScope::Real, id) {
            if id.starts_with("task:") && err.code() == windows::Win32::Foundation::E_ACCESSDENIED {
                admin.push(id);
            } else {
                failed += 1;
            }
        }
    }
    if !admin.is_empty() {
        let Ok((mut pipe, fps)) = admin_session() else {
            return failed + admin.len() + local.len();
        };
        for id in admin {
            if client_request(&mut pipe, &fps, fnv1a_64(&[id]), 2).is_err() {
                failed += 1;
            }
        }
    }
    for id in local {
        if delete_in_scope(&RegScope::Real, id).is_err() {
            failed += 1;
        }
    }
    failed
}

// ---- API công khai ----

fn list_in_scope(scope: &RegScope) -> Vec<StartupItem> {
    let mut out = Vec::new();
    collect_run(scope, false, false, StartupSource::UserRun, "hkcu:run", APPROVED_RUN, &mut out);
    collect_run(scope, true, false, StartupSource::MachineRun, "hklm:run", APPROVED_RUN, &mut out);
    collect_run(scope, true, true, StartupSource::MachineRun32, "hklm:run32", APPROVED_RUN32, &mut out);
    if let Some(dir) = scope.user_startup_folder() {
        collect_folder(scope, false, &dir, &mut out);
    }
    if let Some(dir) = scope.common_startup_folder() {
        collect_folder(scope, true, &dir, &mut out);
    }
    collect_store_apps(scope, &mut out);
    if scope.is_real() {
        collect_scheduled_tasks(&mut out);
    }
    out
}

fn toggle_in_scope(scope: &RegScope, id: &str, enable: bool) -> Result<(), String> {
    if let Some(val_name) = id.strip_prefix("hkcu:run:") {
        return write_approved(scope, false, APPROVED_RUN, val_name, enable);
    }
    if let Some(fname) = id.strip_prefix("hkcu:folder:") {
        return write_approved(scope, false, APPROVED_FOLDER, fname, enable);
    }
    if let Some(rest) = id.strip_prefix("store:") {
        let (pfn, task_id) = rest
            .split_once(':')
            .ok_or_else(|| t!("Mã ứng dụng Store không hợp lệ", "Invalid Store app ID").to_string())?;
        return toggle_store_app(scope, pfn, task_id, enable);
    }
    if let Some(task_path) = id.strip_prefix("task:") {
        if !scope.is_real() {
            return Err("Không thử tác vụ lịch trên vùng test".into());
        }
        // Try to turn it on or off directly first. If Windows refuses, `pilune-clean` does it.
        let _com = crate::icons::ComGuard::init();
        if set_scheduled_task_enabled(task_path, enable).is_ok() {
            return Ok(());
        }
        return toggle_via_admin_pipe(id, enable);
    }
    if id.starts_with("hklm:run:")
        || id.starts_with("hklm:run32:")
        || id.starts_with("hklm:folder:")
    {
        if scope.is_real() {
            return toggle_via_admin_pipe(id, enable);
        }
        // In a separate test under HKCU\Software\PiluneTest: apply_admin_target may be tested directly.
        let targets = enumerate_admin_targets(scope);
        let t = targets
            .iter()
            .find(|x| x.id == id)
            .ok_or_else(|| "Không tìm thấy mục trong danh sách test".to_string())?;
        return apply_admin_target(scope, t, enable);
    }
    Err(t!("Mã mục khởi động không hợp lệ", "Invalid startup ID").into())
}

/// List every startup entry of the computer (only for reading).
pub fn list_all() -> Vec<StartupItem> {
    list_in_scope(&RegScope::Real)
}

/// Turn a startup entry on or off by its stable `id`. An entry of the computer goes to `pilune-clean` through the pipe,
/// as a number.
pub fn toggle_item(id: &str, enable: bool) -> Result<(), String> {
    toggle_in_scope(&RegScope::Real, id, enable)
}

/// The entry point inside the process `pilune-clean --startup <id> <pid>`, which has administrator rights.
/// It reads the list of the computer's entries again by itself, and only takes an index (u32) + a flag for
/// off/on/delete (u8), and never the path of a key.
pub fn serve_admin(name: &str, pid: &str) -> Option<()> {
    serve_admin_with(name, pid, &RegScope::Real)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::RegDeleteTreeW;

    struct TestSandbox {
        reg_prefix: String,
        dir: PathBuf,
        scope: RegScope,
    }

    impl TestSandbox {
        fn new(tag: &str) -> Self {
            let uniq = format!(
                "{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos()
            );
            let reg_prefix = format!(r"Software\PiluneTest\{uniq}");
            let dir = std::env::temp_dir().join(format!("pilune-startup-test-{uniq}"));
            let user_folder = dir.join("user-startup");
            let common_folder = dir.join("common-startup");
            std::fs::create_dir_all(&user_folder).unwrap();
            std::fs::create_dir_all(&common_folder).unwrap();
            let scope = RegScope::Test {
                reg_prefix: reg_prefix.clone(),
                user_folder,
                common_folder,
            };
            Self { reg_prefix, dir, scope }
        }

        fn put_sz(&self, is_hklm: bool, wow32: bool, subkey: &str, name: &str, value: &str) {
            let (root, path, sam) = self.scope.resolve_key(is_hklm, subkey, wow32);
            let k = create_key_write(root, &path, sam).unwrap();
            let wname = encode_wide_nul(name);
            let wval = encode_wide_nul(value);
            let bytes: Vec<u8> = wval.iter().flat_map(|u| u.to_le_bytes()).collect();
            // SAFETY: Writes a `REG_SZ` value to a test key under `HKCU\Software\PiluneTest`.
            let err = unsafe { RegSetValueExW(k.0, PCWSTR(wname.as_ptr()), None, REG_SZ, Some(&bytes)) };
            assert_eq!(err, ERROR_SUCCESS);
        }

        fn put_store_state(&self, pfn: &str, task_id: &str, state: u32) {
            let sub = format!(r"{SYSTEM_APP_DATA}\{pfn}\{task_id}");
            let (root, path, sam) = self.scope.resolve_key(false, &sub, false);
            let k = create_key_write(root, &path, sam).unwrap();
            write_dword(&k, "State", state).unwrap();
        }
    }

    impl Drop for TestSandbox {
        fn drop(&mut self) {
            let wsub = encode_wide_nul(&self.reg_prefix);
            // SAFETY: Only deletes the very temporary test key under `HKCU\Software\PiluneTest`.
            unsafe {
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(wsub.as_ptr()));
            }
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn startup_approved_binary_encoding_matches_windows_task_manager() {
        let on = encode_approved(true, 133_500_000_000_000_000);
        assert_eq!(on, [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(parse_approved(&on), Some(true));

        let off = encode_approved(false, 133_500_000_000_000_000);
        assert_eq!(off[0], 3);
        assert_eq!(u64::from_le_bytes(off[4..12].try_into().unwrap()), 133_500_000_000_000_000);
        assert_eq!(parse_approved(&off), Some(false));

        // Windows also writes 0x06 (on) and 0x07 (off) for some HKLM entries.
        assert_eq!(parse_approved(&[6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), Some(true));
        assert_eq!(parse_approved(&[7, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]), Some(false));
        assert_eq!(parse_approved(&[2, 0]), None);
    }

    #[test]
    fn other_pc_unresolved_link_or_store_target_is_not_missing() {
        assert!(!missing_target_file(r"%PILUNE_UNKNOWN_ROOT_61A9%\tool.exe"));
    }

    #[test]
    fn other_pc_access_denied_is_not_a_missing_startup_file() {
        let path = r"D:\Ứng dụng\tool.exe";
        assert!(!target_missing(path, Err(std::io::ErrorKind::PermissionDenied.into())));
        assert!(!target_missing(path, Ok(true)));
        assert!(target_missing(path, Ok(false)));
    }

    #[test]
    fn other_pc_unexpanded_startup_path_is_not_proof_of_a_missing_file() {
        let (_, missing) = resolve_command_target(r#""%PILUNE_UNKNOWN_ROOT_61A9%\Ứng dụng\tool.exe" --start"#);
        assert!(!missing);
    }

    #[test]
    fn extracts_exe_paths_with_quotes_spaces_and_env_vars() {
        let expand = |s: &str| s.replace("%SystemRoot%", r"C:\Windows");
        let existing = |p: &str| {
            p.eq_ignore_ascii_case(r"C:\Program Files\My App\tool.exe")
                || p.eq_ignore_ascii_case(r"C:\Windows\System32\cmd.exe")
        };
        assert_eq!(
            extract_exe_path(r#""C:\Program Files\My App\tool.exe" --minimized"#, expand, existing),
            Some(r"C:\Program Files\My App\tool.exe".into())
        );
        assert_eq!(
            extract_exe_path(r"C:\Program Files\My App\tool.exe /auto", expand, existing),
            Some(r"C:\Program Files\My App\tool.exe".into())
        );
        assert_eq!(
            extract_exe_path(r"%SystemRoot%\System32\cmd.exe /c echo ok", expand, existing),
            Some(r"C:\Windows\System32\cmd.exe".into())
        );
        assert_eq!(
            extract_exe_path(r#""C:\Gone\missing.exe" --flag"#, expand, existing),
            Some(r"C:\Gone\missing.exe".into())
        );
    }

    #[test]
    fn reads_and_toggles_all_sources_under_hkcu_pilune_test_safely() {
        let sb = TestSandbox::new("all");
        let real_exe = r"C:\Windows\System32\cmd.exe";
        let gone_exe = r"C:\PiluneTestDoesNotExist\ghost.exe";

        sb.put_sz(false, false, RUN_SUBKEY, "UserApp", &format!(r#""{real_exe}" /min"#));
        sb.put_sz(true, false, RUN_SUBKEY, "MachineApp", real_exe);
        sb.put_sz(true, true, RUN_SUBKEY, "Legacy32", &format!(r#""{gone_exe}" --bg"#));
        sb.put_store_state("DemoStoreApp_12345", "StartTask", 2);
        sb.put_store_state("LockedStore_12345", "PolicyTask", 3);

        // Files in the user's Startup folder (also desktop.ini, to be certain that it is skipped).
        if let RegScope::Test { ref user_folder, ref common_folder, .. } = sb.scope {
            std::fs::write(user_folder.join("desktop.ini"), "[.ShellClassInfo]").unwrap();
            std::fs::write(user_folder.join("helper.cmd"), "@echo off").unwrap();
            std::fs::write(common_folder.join("shared.cmd"), "@echo off").unwrap();
        }

        let items = list_in_scope(&sb.scope);
        let find = |id: &str| items.iter().find(|x| x.id == id).unwrap_or_else(|| panic!("thiếu {id}"));

        let u = find("hkcu:run:UserApp");
        assert!(u.enabled && !u.missing && !u.needs_admin);
        let m = find("hklm:run:MachineApp");
        assert!(m.enabled && !m.missing && m.needs_admin);
        let m32 = find("hklm:run32:Legacy32");
        assert!(m32.enabled && m32.missing && m32.needs_admin);
        let uf = find("hkcu:folder:helper.cmd");
        assert!(uf.enabled && !uf.missing && !uf.needs_admin);
        assert!(!items.iter().any(|x| x.id.contains("desktop.ini")));
        let cf = find("hklm:folder:shared.cmd");
        assert!(cf.enabled && !cf.missing && cf.needs_admin);
        let st = find("store:DemoStoreApp_12345:StartTask");
        assert!(st.enabled && !st.policy_locked);
        let locked = find("store:LockedStore_12345:PolicyTask");
        assert!(!locked.enabled && locked.policy_locked);

        // Turn off UserRun -> 12 bytes of StartupApproved are written (b0 == 3), and reading again gives enabled=false.
        toggle_in_scope(&sb.scope, "hkcu:run:UserApp", false).unwrap();
        assert!(!list_in_scope(&sb.scope).iter().find(|x| x.id == "hkcu:run:UserApp").unwrap().enabled);
        // Turn it on again -> b0 == 2 is written.
        toggle_in_scope(&sb.scope, "hkcu:run:UserApp", true).unwrap();
        assert!(list_in_scope(&sb.scope).iter().find(|x| x.id == "hkcu:run:UserApp").unwrap().enabled);

        // Turn off StoreApp -> State=1 is written, and an entry locked by a policy has to return an error.
        toggle_in_scope(&sb.scope, "store:DemoStoreApp_12345:StartTask", false).unwrap();
        assert!(!list_in_scope(&sb.scope).iter().find(|x| x.id == "store:DemoStoreApp_12345:StartTask").unwrap().enabled);
        assert!(toggle_in_scope(&sb.scope, "store:LockedStore_12345:PolicyTask", true).is_err());

        // Turn off a 32-bit HKLM entry in the sandbox -> StartupApproved\Run32 is written.
        toggle_in_scope(&sb.scope, "hklm:run32:Legacy32", false).unwrap();
        assert!(!list_in_scope(&sb.scope).iter().find(|x| x.id == "hklm:run32:Legacy32").unwrap().enabled);
    }

    #[test]
    #[ignore]
    fn measure_shell_handles_link() {
        use crate::catalog::measure_shell::repeat;
        let _com = crate::icons::ComGuard::init();
        let path = std::env::temp_dir().join(format!("pilune-test-{}.lnk", std::process::id()));
        assert!(!path.exists());
        make_link(&path, &std::env::current_exe().unwrap());
        repeat("startup", || read_link_command(&path).unwrap());
        repeat("thuộc tính", || crate::apps::resolve_lnk_to_app_id(&path).unwrap());
        std::fs::remove_file(path).unwrap();
    }

    fn make_link(path: &Path, target: &Path) {
        // SAFETY: Only makes a shortcut for made-up data in the temporary folder of the test.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(target)).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            persist.Save(&HSTRING::from(path), true).unwrap();
        }
    }

    #[test]
    fn deletion_rechecks_run_and_links_and_requires_backup() {
        let _com = crate::icons::ComGuard::init();
        let sb = TestSandbox::new("delete");
        let scope = &sb.scope;
        let target = sb.dir.join("old tool.exe");
        let command = format!("\"{}\" --open", target.display());
        let folder = scope.user_startup_folder().unwrap();
        let link = folder.join("old.lnk");
        make_link(&link, &target);
        std::fs::write(folder.join("bad.lnk"), b"bad").unwrap();
        sb.put_sz(false, false, RUN_SUBKEY, "Old", &command);
        write_approved(scope, false, APPROVED_RUN, "Old", false).unwrap();
        let items = list_in_scope(scope);
        assert_eq!(items.iter().filter(|s| s.deletable).count(), 2);
        assert!(!gone_for_good(r"relative\app.exe"));
        assert!(!gone_for_good(r"C:relative.exe"));
        assert!(delete_in_scope(scope, "hkcu:folder:bad.lnk").is_err());
        assert!(delete_in_scope(scope, "hkcu:folder:../old.lnk").is_err());
        assert!(delete_in_scope(scope, "store:Locked:Task").is_err());
        std::fs::write(&target, b"back").unwrap();
        for id in ["hkcu:run:Old", "hkcu:folder:old.lnk"] {
            assert!(delete_in_scope(scope, id).is_err());
        }
        std::fs::remove_file(&target).unwrap();
        let backup = backup_dir(scope).unwrap();
        std::fs::write(&backup, b"blocked").unwrap();
        assert!(delete_in_scope(scope, "hkcu:run:Old").is_err());
        std::fs::remove_file(&backup).unwrap();
        delete_in_scope(scope, "hkcu:run:Old").unwrap();
        delete_in_scope(scope, "hkcu:folder:old.lnk").unwrap();
        assert!(!link.exists());
        assert_eq!(std::fs::read_dir(backup.join("removed-startup")).unwrap().count(), 1);
        let log = std::fs::read_to_string(backup.join("removed-startup.txt")).unwrap();
        assert_eq!(log.lines().count(), 2);
        assert!(log.contains(&command));
        assert!(read_approved_map(scope, false, APPROVED_RUN).is_empty());
        assert_eq!(list_in_scope(scope).len(), 1);
    }

    #[test]
    fn admin_pipe_toggles_by_index_only_and_rejects_bad_peer_or_oob() {
        if let Ok(pipe_id) = std::env::var("PILUNE_STARTUP_TEST_PIPE") {
            let pid_s = std::env::var("PILUNE_STARTUP_TEST_PID").unwrap();
            let reg_prefix = std::env::var("PILUNE_STARTUP_TEST_REG").unwrap();
            let common_dir = PathBuf::from(std::env::var("PILUNE_STARTUP_TEST_COMMON").unwrap());
            let scope = RegScope::Test {
                reg_prefix,
                user_folder: common_dir.clone(),
                common_folder: common_dir,
            };
            serve_admin_with(&pipe_id, &pid_s, &scope).expect("serve_admin_with phải thành công");
            return;
        }

        // Refuse a pipe name that is not 32 hex characters (against path traversal).
        assert!(pipe_path("../bad").is_none());
        assert!(pipe_path("short").is_none());

        let sb = TestSandbox::new("pipe");
        sb.put_sz(true, false, RUN_SUBKEY, "AdminTool", r"C:\Windows\System32\cmd.exe");
        sb.put_sz(true, true, RUN_SUBKEY, "AdminTool32", r"C:\Windows\System32\cmd.exe");
        let common_dir = sb.scope.common_startup_folder().unwrap();
        let _com = crate::icons::ComGuard::init();
        let missing = sb.dir.join("missing.exe");
        make_link(&common_dir.join("broken.lnk"), &missing);
        sb.put_sz(true, false, RUN_SUBKEY, "Gone", missing.to_str().unwrap());
        sb.put_sz(true, true, RUN_SUBKEY, "Gone32", missing.to_str().unwrap());
        write_approved(&sb.scope, true, APPROVED_RUN32, "Gone32", false).unwrap();

        let guid = {
            // SAFETY: Makes a GUID only for the pipe test.
            unsafe { windows::Win32::System::Com::CoCreateGuid() }.unwrap()
        };
        let id = format!("{:032x}", guid.to_u128());
        let mut server = pipe_server(&id).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "taskmgr::startup::tests::admin_pipe_toggles_by_index_only_and_rejects_bad_peer_or_oob"])
            .env("PILUNE_STARTUP_TEST_PIPE", &id)
            .env("PILUNE_STARTUP_TEST_PID", std::process::id().to_string())
            .env("PILUNE_STARTUP_TEST_REG", &sb.reg_prefix)
            .env("PILUNE_STARTUP_TEST_COMMON", common_dir.to_string_lossy().as_ref())
            .spawn()
            .unwrap();

        let start = Instant::now();
        while !pipe_peer(&server, true, child.id()) {
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(20));
        }
        // A wrong PID has to be refused.
        assert!(!pipe_peer(&server, true, std::process::id()));

        let want_fp = fnv1a_64(&["hklm:run32:AdminTool32"]);
        let fps = read_fingerprints_over_pipe(&mut server, Duration::from_secs(5)).unwrap();
        assert!(client_request(&mut server, &fps, want_fp, 2).is_err());
        for id in ["hklm:run:Gone", "hklm:run32:Gone32", "hklm:folder:broken.lnk"] {
            client_request(&mut server, &fps, fnv1a_64(&[id]), 2).unwrap();
        }
        client_request(&mut server, &fps, want_fp, 0).unwrap();
        assert!(child.wait().unwrap().success());

        // Check that only AdminTool32 is turned off through StartupApproved\Run32, and AdminTool stays on.
        let items = list_in_scope(&sb.scope);
        assert_eq!(items.len(), 2);
        assert!(!read_approved_map(&sb.scope, true, APPROVED_RUN32).contains_key("gone32"));
        assert!(!items.iter().find(|x| x.id == "hklm:run32:AdminTool32").unwrap().enabled);
        assert!(items.iter().find(|x| x.id == "hklm:run:AdminTool").unwrap().enabled);
    }

    #[test]
    fn reads_real_startup_items_readonly_without_modifying_anything() {
        let _com = crate::icons::ComGuard::init();
        let items = list_all();
        // Only the number of each kind is printed, and never the name of an app or a private path.
        let run_u = items.iter().filter(|i| i.source == StartupSource::UserRun).count();
        let run_m = items
            .iter()
            .filter(|i| matches!(i.source, StartupSource::MachineRun | StartupSource::MachineRun32))
            .count();
        let folder = items
            .iter()
            .filter(|i| matches!(i.source, StartupSource::UserFolder | StartupSource::CommonFolder))
            .count();
        let store = items.iter().filter(|i| i.source == StartupSource::StoreApp).count();
        let tasks = items.iter().filter(|i| i.source == StartupSource::ScheduledTask).count();
        println!(
            "STARTUP: total={} run_user={run_u} run_machine={run_m} folder={folder} store={store} tasks={tasks}",
            items.len()
        );
    }
}
