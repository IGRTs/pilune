//! Turns starting with Windows on and off for the current user.
//!
//! Uses a task that runs at sign-in. Windows 11 holds the entries of the Run key back until the computer is idle, 105
//! seconds after
//! Explorer started when measured, while a task runs at once. A task of one's own needs no administrator rights. Where
//! no task can be made,
//! the Run key is still used.

use std::env;
use std::io;
use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};
use windows::Win32::Foundation::{E_INVALIDARG, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ILogonTrigger, TASK_ACTION_EXEC, TASK_CREATE_OR_UPDATE, TASK_LOGON_INTERACTIVE_TOKEN, TASK_TRIGGER_LOGON,
};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, HSTRING, Interface, PCWSTR, w};

const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APPROVED_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const VALUE_NAME: PCWSTR = w!("Pilune");

struct RegKey(HKEY);

impl Drop for RegKey {
    fn drop(&mut self) {
        // SAFETY: The registry handle was opened or made in this module and is valid.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn win32_err(err: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(err.0 as i32)
}

fn command_for(exe: &Path) -> String {
    format!("\"{}\" --guard", exe.display())
}

fn encode_wide_nul(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The name of the task, one per account. When the account cannot be read it is empty, so only the Run key is used.
pub(crate) fn task_name() -> String {
    crate::hooks::pipe::user().map(|sid| format!("Pilune Startup {sid}")).unwrap_or_default()
}

pub fn enabled() -> bool {
    enabled_in(RUN_KEY, &task_name())
}

pub(crate) fn enabled_in(run_key: &str, task: &str) -> bool {
    task_on(task) || (enabled_at(run_key) && (run_key != RUN_KEY || !blocked_by_windows()))
}

fn task_on(name: &str) -> bool {
    !name.is_empty()
        && crate::clean::com(|| {
            // SAFETY: Only looks up a task by name in the current apartment.
            unsafe { crate::clean::scheduler()?.1.GetTask(&BSTR::from(name))?.Enabled() }
        })
        .is_ok_and(|on| on.as_bool())
}

fn add_task(name: &str, exe: &Path) -> windows::core::Result<()> {
    let sid = crate::hooks::pipe::user()?;
    let path = exe.to_str().ok_or(E_INVALIDARG)?;
    crate::clean::com(|| {
        // SAFETY: The COM interfaces live in the current apartment, and the strings live through each call.
        unsafe {
            let (service, folder) = crate::clean::scheduler()?;
            let task = service.NewTask(0)?;
            let user = BSTR::from(sid.as_str());
            task.Principal()?.SetUserId(&user)?;
            task.Principal()?.SetLogonType(TASK_LOGON_INTERACTIVE_TOKEN)?;
            let trigger: ILogonTrigger = task.Triggers()?.Create(TASK_TRIGGER_LOGON)?.cast()?;
            trigger.SetUserId(&user)?;
            let settings = task.Settings()?;
            settings.SetDisallowStartIfOnBatteries(VARIANT_FALSE)?;
            settings.SetStopIfGoingOnBatteries(VARIANT_FALSE)?;
            settings.SetExecutionTimeLimit(&BSTR::from("PT0S"))?;
            settings.SetAllowHardTerminate(VARIANT_TRUE)?;
            // The default is 7, where Windows lowers both the CPU and the disk of the process.
            settings.SetPriority(4)?;
            let action: IExecAction = task.Actions()?.Create(TASK_ACTION_EXEC)?.cast()?;
            action.SetPath(&BSTR::from(format!("\"{path}\"")))?;
            action.SetArguments(&BSTR::from("--guard"))?;
            if let Some(dir) = exe.parent().and_then(Path::to_str) {
                action.SetWorkingDirectory(&BSTR::from(dir))?;
            }
            let v = VARIANT::default();
            folder.RegisterTaskDefinition(&BSTR::from(name), &task, TASK_CREATE_OR_UPDATE.0, &VARIANT::from(sid.as_str()), &v, TASK_LOGON_INTERACTIVE_TOKEN, &v)?;
            Ok(())
        }
    })
}

fn remove_task(name: &str) -> io::Result<()> {
    if name.is_empty() {
        return Ok(());
    }
    let done = crate::clean::com(|| {
        // SAFETY: Only deletes the task with this very name.
        unsafe { crate::clean::scheduler()?.1.DeleteTask(&BSTR::from(name), 0) }
    });
    match done {
        Err(e) if e.code() != ERROR_FILE_NOT_FOUND.to_hresult() => Err(e.into()),
        _ => Ok(()),
    }
}

/// Set or clear both places, so it never runs twice.
pub(crate) fn set_in(run_key: &str, task: &str, exe: &Path, on: bool) -> io::Result<()> {
    if on && !task.is_empty() && add_task(task, exe).is_ok() {
        return set_at(run_key, exe, false);
    }
    if !on {
        remove_task(task)?;
    }
    set_at(run_key, exe, on)
}

/// An older version in the Run key moves to a task. An entry that the user turned off in Windows is left alone.
pub fn upgrade() -> io::Result<()> {
    let task = task_name();
    if !enabled_at(RUN_KEY) || task.is_empty() || task_on(&task) || blocked_by_windows() {
        return Ok(());
    }
    set(true)
}

/// The user turned this entry off in Task Manager or Windows Settings: the first byte is odd.
fn blocked_by_windows() -> bool {
    let mut data = [0u8; 12];
    let mut size = data.len() as u32;
    // SAFETY: The buffer and its length match, and Windows does not write further.
    let err = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, APPROVED_KEY, VALUE_NAME, RRF_RT_REG_BINARY, None, Some(data.as_mut_ptr().cast()), Some(&mut size))
    };
    err == ERROR_SUCCESS && data[0] & 1 == 1
}

pub(crate) fn enabled_at(subkey: &str) -> bool {
    let subkey = HSTRING::from(subkey);
    let mut size = 0u32;
    // SAFETY: Asks for the size of the REG_SZ value in the given Run key.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if err != ERROR_SUCCESS || size <= 2 {
        return false;
    }
    let mut buf = vec![0u16; (size as usize).div_ceil(2)];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buf has exactly the size in bytes that was told to RegGetValueW.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &subkey,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if err != ERROR_SUCCESS {
        return false;
    }
    let units = (bytes as usize / 2).min(buf.len());
    let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
    !String::from_utf16_lossy(&buf[..end]).trim().is_empty()
}

pub fn set(on: bool) -> io::Result<()> {
    if on {
        let exe = env::current_exe()?;
        set_in(RUN_KEY, &task_name(), &exe, true)
    } else {
        set_in(RUN_KEY, &task_name(), Path::new(""), false)
    }
}

pub(crate) fn set_at(subkey: &str, exe: &Path, on: bool) -> io::Result<()> {
    let subkey = HSTRING::from(subkey);
    if on {
        let data = encode_wide_nul(&command_for(exe));
        let mut raw = HKEY::default();
        // SAFETY: Opens or makes the Run key in HKCU with the right to write values.
        let err = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &subkey,
                None,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut raw,
                None,
            )
        };
        if err != ERROR_SUCCESS {
            return Err(win32_err(err));
        }
        let key = RegKey(raw);
        // SAFETY: key is valid, and data is a UTF-16LE string that ends with NUL.
        let err = unsafe { RegSetValueExW(key.0, VALUE_NAME, None, REG_SZ, Some(&data)) };
        if err != ERROR_SUCCESS {
            return Err(win32_err(err));
        }
        Ok(())
    } else {
        let mut raw = HKEY::default();
        // SAFETY: Opens the Run key in HKCU to delete the Pilune value if there is one.
        let err =
            unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, &subkey, None, KEY_SET_VALUE, &mut raw) };
        if err == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        if err != ERROR_SUCCESS {
            return Err(win32_err(err));
        }
        let key = RegKey(raw);
        // SAFETY: key is valid, and the Pilune value is deleted if it exists.
        let err = unsafe { RegDeleteValueW(key.0, VALUE_NAME) };
        if err == ERROR_SUCCESS || err == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(win32_err(err))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_quotes_path_with_spaces() {
        let with_space = Path::new(r"C:\Program Files\Pilune App\pilune.exe");
        assert_eq!(
            command_for(with_space),
            r#""C:\Program Files\Pilune App\pilune.exe" --guard"#
        );

        let plain = Path::new(r"C:\Pilune\pilune.exe");
        assert_eq!(command_for(plain), r#""C:\Pilune\pilune.exe" --guard"#);
    }

    /// The task of the test has its own name and points to a file that does not exist, and the test deletes it right
    /// after.
    #[test]
    fn signs_in_through_a_task_and_leaves_nothing_behind() {
        let id = std::process::id();
        let (task, run) = (format!("Pilune thu {id}"), format!("Software\\Pilune-thu-tu-chay-{id}"));
        let exe = Path::new(r"C:\khong co\pilune.exe");
        set_at(&run, exe, true).unwrap();
        set_in(&run, &task, exe, true).unwrap();
        // Read back exactly what decides whether it runs at once: no waiting, no lower priority, no stop on battery.
        let xml = crate::clean::com(|| {
            // SAFETY: Only reads the task that was just made.
            unsafe { crate::clean::scheduler()?.1.GetTask(&BSTR::from(task.as_str()))?.Xml() }
        });
        let (on, still_in_run) = (task_on(&task), enabled_at(&run));
        set_in(&run, &task, exe, false).unwrap();
        let after = enabled_in(&run, &task);
        // SAFETY: The test key of this very test.
        unsafe { let _ = windows::Win32::System::Registry::RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(run)); }
        assert!(on && !still_in_run && !after);
        let xml = String::from_utf16_lossy(&xml.unwrap());
        for want in ["<LogonTrigger>", "<Priority>4</Priority>", "<ExecutionTimeLimit>PT0S<", "<Arguments>--guard<", "<StopIfGoingOnBatteries>false<"] {
            assert!(xml.contains(want), "{want}");
        }
        assert!(!xml.contains("<Delay>") && !xml.contains("HighestAvailable"));
    }

    #[test]
    fn encode_wide_nul_adds_utf16_terminator() {
        let bytes = encode_wide_nul("Ađ");
        assert_eq!(bytes, [b'A', 0, 0x11, 0x01, 0, 0]);
    }
}
