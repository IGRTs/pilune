//! API keys and private calendar addresses, kept in the Windows Credential Manager. Only this Windows account can read
//! them, and
//! they are never in the configuration file or a log.

use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

fn target(owner: &str, key: &str) -> HSTRING {
    format!("Pilune/{owner}/{key}").into()
}

/// Keep `value`. An empty one deletes it.
pub fn set(owner: &str, key: &str, value: &str) -> windows::core::Result<()> {
    let name = target(owner, key);
    if value.is_empty() {
        // SAFETY: `name` ends with NUL and lives through the call.
        return match unsafe { CredDeleteW(&name, CRED_TYPE_GENERIC, None) } {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
            other => other,
        };
    }
    let mut blob = value.as_bytes().to_vec();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(name.as_ptr().cast_mut()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: Every pointer in `cred` lives until the function returns, and Windows only reads.
    unsafe { CredWriteW(&cred, 0) }
}

pub fn get(owner: &str, key: &str) -> Option<String> {
    let name = target(owner, key);
    let mut found = std::ptr::null_mut();
    // SAFETY: Windows allocates the memory for `found`, which is given back with CredFree after copying.
    unsafe {
        CredReadW(&name, CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let cred = &*found;
        let bytes = if cred.CredentialBlob.is_null() {
            &[][..]
        } else {
            std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize)
        };
        let value = String::from_utf8(bytes.to_vec()).ok();
        CredFree(found.cast());
        value
    }
}

/// When several threads write and delete at once, Credential Manager sometimes returns a list with entries missing, so
/// every test that touches it has to hold this lock.
/// Only Pilune's generic keys, without reading their content.
pub fn clear_pilune() -> windows::core::Result<()> {
    clear_prefix("Pilune/")
}

fn clear_prefix(prefix: &str) -> windows::core::Result<()> {
    use windows::Win32::Security::Credentials::CredEnumerateW;
    let filter = HSTRING::from(format!("{prefix}*"));
    let mut count = 0;
    let mut list = std::ptr::null_mut();
    // SAFETY: Windows allocates an array of count items and the names, which last until CredFree.
    unsafe {
        if let Err(e) = CredEnumerateW(&filter, None, &mut count, &mut list) {
            return if e.code() == ERROR_NOT_FOUND.to_hresult() {
                Ok(())
            } else {
                Err(e)
            };
        }
        let mut result = Ok(());
        for i in 0..count {
            let item = &**list.add(i as usize);
            if item.Type == CRED_TYPE_GENERIC
                && item
                    .TargetName
                    .to_string()
                    .is_ok_and(|s| s.starts_with(prefix))
                && let Err(e) = CredDeleteW(item.TargetName, CRED_TYPE_GENERIC, None)
            {
                result = Err(e);
            }
        }
        CredFree(list.cast());
        result
    }
}

#[cfg(test)]
pub(crate) static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_only_test_prefix() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let owner = format!("test-reset-{}", std::process::id());
        set(&owner, "one", "demo").unwrap();
        clear_prefix(&format!("Pilune/{owner}/")).unwrap();
        assert!(get(&owner, "one").is_none());
    }

    #[test]
    fn keeps_replaces_and_removes() {
        let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let owner = format!("test-{}", std::process::id());
        assert_eq!(get(&owner, "key"), None);
        set(&owner, "key", "một").unwrap();
        assert_eq!(get(&owner, "key").as_deref(), Some("một"));
        set(&owner, "key", "two").unwrap();
        assert_eq!(get(&owner, "key").as_deref(), Some("two"));
        set(&owner, "key", "").unwrap();
        assert_eq!(get(&owner, "key"), None);
        set(&owner, "key", "").unwrap();
    }
}
