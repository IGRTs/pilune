//! Games and their anti-cheat, whose processes Pilune never opens with more than the right to ask for their name.
//!
//! An anti-cheat may take a program that opens its game with the right to read memory for a cheat, whatever the program
//! then reads. So the path is checked first, with a handle that cannot read anything.
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use windows::Win32::{Foundation::HANDLE, System::Threading::*};

/// Parts of the folder of a game or an anti-cheat, in lower case.
const FOLDERS: &[&str] = &[
    // Launchers and stores.
    r"\riot games\", r"\hoyoplay\", r"\steamapps\common\", r"\xboxgames\", r"\epic games\", r"\gryphlink\",
    // Anti-cheats.
    r"\riot vanguard\", r"\anticheatexpert", r"\easyanticheat", r"\battleye\",
];
/// Starts of the exe names, in lower case, for games that were installed somewhere else.
const NAMES: &[&str] = &[
    "valorant", "league of legends", "genshinimpact", "yuanshen", "starrail", "zenlesszonezero", "bh3", "honkai",
    "endfield", "arknights", "nikke", "vgc.", "vgtray.", "hoyokprotect", "sguard", "ace-", "easyanticheat", "beservice",
];

/// Whether the exe at this path is a game or an anti-cheat.
pub(crate) fn off_limits(exe: &str) -> bool {
    let exe = exe.to_lowercase().replace('/', r"\");
    let name = exe.rsplit('\\').next().unwrap_or_default();
    FOLDERS.iter().any(|f| exe.contains(f)) || NAMES.iter().any(|n| name.starts_with(n))
}

/// Open a process with `rights` only when `allow` accepts its path and it is not a game. When the path cannot be read,
/// the process is left alone.
pub(crate) fn open_checked(
    rights: PROCESS_ACCESS_RIGHTS,
    pid: u32,
    allow: impl FnOnce(&str) -> bool,
) -> Option<OwnedHandle> {
    let limited = crate::dev::open_proc(PROCESS_QUERY_LIMITED_INFORMATION, pid)?;
    let exe = crate::dev::process_image(HANDLE(limited.as_raw_handle()))?;
    if off_limits(&exe) || !allow(&exe) {
        return None;
    }
    // The first handle is still open, so Windows cannot give this PID to another process in between.
    crate::dev::open_proc(rights, pid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_and_anti_cheats_are_off_limits() {
        for exe in [
            r"C:\Riot Games\VALORANT\live\ShooterGame\Binaries\Win64\VALORANT-Win64-Shipping.exe",
            r"C:\Program Files\Riot Vanguard\vgc.exe",
            r"C:\Program Files\HoYoPlay\games\Star Rail Games\StarRail.exe",
            r"C:\Program Files\Genshin Impact\Genshin Impact game\GenshinImpact.exe",
            r"D:\Zenless\ZenlessZoneZero.exe",
            r"D:\Arknights Endfield\Endfield.exe",
            r"D:\SteamLibrary\steamapps\common\Some Game\bin\game.exe",
        ] {
            assert!(off_limits(exe), "{exe}");
        }
        for exe in [
            r"C:\Program Files\nodejs\node.exe",
            r"C:\Windows\System32\cmd.exe",
            r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe",
            r"D:\code\pilune\target\debug\pilune.exe",
        ] {
            assert!(!off_limits(exe), "{exe}");
        }
    }

    #[test]
    fn only_an_allowed_process_is_opened() {
        let me = std::process::id();
        let rights = PROCESS_QUERY_INFORMATION | PROCESS_VM_READ;
        assert!(open_checked(rights, me, |_| true).is_some());
        assert!(open_checked(rights, me, |_| false).is_none());
    }
}
