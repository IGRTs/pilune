//! Decodes the `WM_COPYDATA` packets of the system tray (adding, changing and removing icons, and questions about their
//! place).

use pilune_core::data::Rect;
use windows::Win32::UI::Shell::{
    NIF_GUID, NIF_ICON, NIF_MESSAGE, NIF_STATE, NIF_TIP, NIS_HIDDEN, NOTIFY_ICON_DATA_FLAGS,
};
use windows::core::GUID;

/// The signature at the start of the internal packets that `shell32.dll` sends to `Shell_TrayWnd`.
const TRAY_SIGNATURE: u32 = 0x3475_3423;

/// The GUIDs of the Windows system icons that Pilune's status group already has (sound, network, battery).
pub const GUID_VOLUME: u128 = 0x7820ae73_23e3_4229_82c1_e41cb67d5b9c;
pub const GUID_NETWORK: u128 = 0x7820ae74_23e3_4229_82c1_e41cb67d5b9c;
pub const GUID_POWER: u128 = 0x7820ae75_23e3_4229_82c1_e41cb67d5b9c;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Add,
    Modify,
    Delete,
    SetFocus,
    SetVersion,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum IconKey {
    Guid(u128),
    Window { hwnd: isize, uid: u32 },
}

#[derive(Clone, Debug)]
pub struct IconMsg {
    pub op: Op,
    pub key: IconKey,
    pub hwnd: isize,
    pub uid: u32,
    pub callback: Option<u32>,
    pub icon: Option<isize>,
    pub tip: Option<String>,
    pub hidden: Option<bool>,
    pub version: Option<u32>,
}

/// The two parts that `Shell_NotifyIconGetRect` asks for one after the other: the size `(w, h)` and then the upper left
/// corner `(x, y)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RectPart {
    Pos,
    Size,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RectQuery {
    pub part: RectPart,
    pub key: IconKey,
}

fn read<const N: usize>(b: &[u8], i: usize) -> Option<[u8; N]> {
    b.get(i..i.checked_add(N)?)?.try_into().ok()
}

fn word(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(read(b, i)?))
}

fn read_guid(b: &[u8], offset: usize) -> Option<u128> {
    let g = GUID::from_values(
        word(b, offset)?,
        u16::from_le_bytes(read(b, offset + 4)?),
        u16::from_le_bytes(read(b, offset + 6)?),
        read(b, offset + 8)?,
    );
    Some(g.to_u128())
}

/// Turn a GUID into the standard lowercase text, so a packet matches the key saved in the configuration.
pub fn format_guid(g: u128) -> String {
    let v = GUID::from_u128(g);
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        v.data1,
        v.data2,
        v.data3,
        v.data4[0],
        v.data4[1],
        v.data4[2],
        v.data4[3],
        v.data4[4],
        v.data4[5],
        v.data4[6],
        v.data4[7],
    )
}

/// Read a GUID as `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}` or without the braces.
pub fn parse_guid(s: &str) -> Option<u128> {
    let trimmed = s.trim();
    let inner = trimmed.strip_prefix('{').and_then(|x| x.strip_suffix('}')).unwrap_or(trimmed);
    let mut parts = inner.split('-');
    let p1 = parts.next()?;
    let p2 = parts.next()?;
    let p3 = parts.next()?;
    let p4 = parts.next()?;
    let p5 = parts.next()?;
    if parts.next().is_some()
        || p1.len() != 8
        || p2.len() != 4
        || p3.len() != 4
        || p4.len() != 4
        || p5.len() != 12
    {
        return None;
    }
    let d1 = u32::from_str_radix(p1, 16).ok()?;
    let d2 = u16::from_str_radix(p2, 16).ok()?;
    let d3 = u16::from_str_radix(p3, 16).ok()?;
    let d4_hi = u16::from_str_radix(p4, 16).ok()?;
    let d4_lo = u64::from_str_radix(p5, 16).ok()?;
    let lo = d4_lo.to_be_bytes();
    let hi = d4_hi.to_be_bytes();
    let g = GUID::from_values(d1, d2, d3, [hi[0], hi[1], lo[2], lo[3], lo[4], lo[5], lo[6], lo[7]]);
    Some(g.to_u128())
}

pub fn is_ignored_guid(g: u128) -> bool {
    matches!(g, GUID_VOLUME | GUID_NETWORK | GUID_POWER)
}

pub fn is_ignored_exe(exe: &str) -> bool {
    matches!(exe, "sndvolsso.dll" | "pnidui.dll" | "batmeter.dll")
}

/// Decode a `WM_COPYDATA` packet with `dwData == 1` (`Shell_NotifyIconW`).
/// The offsets count from the start of `lpData` and include the 8 bytes of the header (measured on Windows 11 x64 in
/// round 0).
pub fn parse_icon(data: &[u8]) -> Option<IconMsg> {
    let size = word(data, 8)? as usize;
    if size < 152 {
        return None;
    }
    let b = data.get(..8usize.checked_add(size)?)?;
    if word(b, 0)? != TRAY_SIGNATURE {
        return None;
    }
    let op = match word(b, 4)? {
        0 => Op::Add,
        1 => Op::Modify,
        2 => Op::Delete,
        3 => Op::SetFocus,
        4 => Op::SetVersion,
        _ => return None,
    };
    let hwnd = word(b, 12)? as i32 as isize;
    let uid = word(b, 16)?;
    let flags = word(b, 20)?;
    let has = |flag: NOTIFY_ICON_DATA_FLAGS| flags & flag.0 != 0;
    let key = if has(NIF_GUID) {
        IconKey::Guid(read_guid(b, 944)?)
    } else {
        IconKey::Window { hwnd, uid }
    };
    let callback = if has(NIF_MESSAGE) { Some(word(b, 24)?) } else { None };
    let icon = if has(NIF_ICON) { Some(word(b, 28)? as i32 as isize) } else { None };
    let tip = if has(NIF_TIP) {
        let units: Vec<u16> = b
            .get(32..if size == 152 { 160 } else { 288 })?
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&p| u16::from_le_bytes(p))
            .take_while(|&c| c != 0)
            .collect();
        Some(String::from_utf16_lossy(&units))
    } else {
        None
    };
    let hidden = if has(NIF_STATE) && word(b, 292)? & NIS_HIDDEN.0 != 0 {
        Some(word(b, 288)? & NIS_HIDDEN.0 != 0)
    } else {
        None
    };
    let version = if op == Op::SetVersion { Some(word(b, 808)?) } else { None };
    Some(IconMsg { op, key, hwnd, uid, callback, icon, tip, hidden, version })
}

/// Decode a `WM_COPYDATA` packet with `dwData == 3` (`Shell_NotifyIconGetRect`).
/// Measured on Windows 11 x64: 40 bytes with the signature, the part (1 = position, 2 = size),
/// `cbSize = 32`, 4 bytes of padding, `hwnd` in 32 bits, `uid`, and `guidItem` with 16 bytes.
pub fn parse_rect_query(data: &[u8]) -> Option<RectQuery> {
    let size = word(data, 8)? as usize;
    if size < 32 {
        return None;
    }
    let b = data.get(..8usize.checked_add(size)?)?;
    if word(b, 0)? != TRAY_SIGNATURE {
        return None;
    }
    let part = match word(b, 4)? {
        1 => RectPart::Pos,
        2 => RectPart::Size,
        _ => return None,
    };
    let hwnd = word(b, 16)? as i32 as isize;
    let uid = word(b, 20)?;
    let guid = read_guid(b, 24)?;
    let key = if guid != 0 { IconKey::Guid(guid) } else { IconKey::Window { hwnd, uid } };
    Some(RectQuery { part, key })
}

/// Pack a pair of signed 16-bit coordinates into the value that `WM_COPYDATA` returns for `Shell_NotifyIconGetRect`.
pub fn pack_rect_part(rect: Rect, part: RectPart) -> isize {
    let (lo, hi) = match part {
        RectPart::Pos => (rect.x, rect.y),
        RectPart::Size => (rect.w, rect.h),
    };
    let x = (lo.clamp(i16::MIN as i32, i16::MAX as i32) as i16) as u16 as usize;
    let y = (hi.clamp(i16::MIN as i32, i16::MAX as i32) as i16) as u16 as usize;
    (x | (y << 16)) as isize
}
