//! Workspace exclusions based on Win32 window styles and application roles.
use pilune_core::{
    data::WindowId,
    desks::{AppRules, Fate},
};
use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::*};

fn helper(styles: u32, app: &str, caption: &str) -> bool {
    styles & (WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) != 0
        || styles & WS_EX_TOPMOST.0 != 0 && caption.to_lowercase().contains("picture-in-picture")
        || matches!(app, "excel" | "winword" | "powerpnt" | "outlook") && caption.trim().is_empty()
}

pub(crate) fn fate(id: WindowId, pid: u32, rules: &AppRules) -> Fate {
    let ignored = Fate {
        ignored: true,
        ..Default::default()
    };
    let Some((path, _)) = crate::apps::query_exe_and_start(pid) else {
        return ignored;
    };
    let app = std::path::Path::new(&path)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let mut buf = [0; 512];
    let h = HWND(id as _);
    // SAFETY: Read-only queries on an enumerated HWND with a bounded buffer.
    let (styles, len) = unsafe {
        (
            GetWindowLongPtrW(h, GWL_EXSTYLE) as u32,
            GetWindowTextW(h, &mut buf),
        )
    };
    let caption = String::from_utf16_lossy(&buf[..len as usize]);
    if helper(styles, &app, &caption) {
        ignored
    } else {
        rules.fate(&app, &caption)
    }
}

#[test]
fn transient_windows_stay_out() {
    assert!(helper(WS_EX_NOACTIVATE.0, "test", "abc"));
    assert!(helper(WS_EX_TOPMOST.0, "browser", "Picture-in-Picture"));
    assert!(helper(0, "excel", ""));
    assert!(!helper(0, "excel", "Book1"));
}
