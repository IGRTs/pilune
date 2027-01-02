//! The batteries that the BatteryHub app reads from wireless mice, headsets and keyboards. It keeps them in a small file
//! on this PC, which `platform` reads. Every device is a ring on the bar with its icon in the middle.

use super::machine::{self, DeviceBattery};
use super::{Bit, Block, Face, Glyph, Line, Tone, Track};
use crate::app::App;
use crate::data::DeviceKind;

/// More rings than this would push other clusters off the bar. The card shows all devices.
const RINGS: usize = 6;
/// From this many percent down the ring is red. Above it a ring has no colour.
const ALMOST_EMPTY: u8 = 5;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub battery: DeviceBattery,
    /// How it is connected, in the words of BatteryHub.
    pub via: String,
    pub connected: bool,
    pub asleep: bool,
}

/// What is known about BatteryHub.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Hub {
    #[default]
    Reading,
    /// It is not installed or has not written its file for a while.
    Closed,
    Open(Vec<Device>),
}

/// Reads `status.json` of BatteryHub. Fields that are missing count as unknown, so a newer version still works.
pub fn parse(json: &[u8]) -> Option<Vec<Device>> {
    let v: serde_json::Value = serde_json::from_slice(json).ok()?;
    let text = |d: &serde_json::Value, key: &str| d[key].as_str().unwrap_or_default().chars().take(80).collect::<String>();
    let is = |d: &serde_json::Value, key: &str| d[key].as_bool() == Some(true);
    let mut out: Vec<Device> = Vec::new();
    for d in v["devices"].as_array()?.iter().take(32) {
        let (id, name) = (text(d, "key"), text(d, "name"));
        if id.is_empty() || name.is_empty() || out.iter().any(|o| o.battery.id == id) {
            continue;
        }
        let kind = match d["kind"].as_str().unwrap_or_default() {
            "mouse" => DeviceKind::Mouse,
            "keyboard" => DeviceKind::Keyboard,
            "headset" | "headphones" | "earbuds" => DeviceKind::Headphones,
            "controller" | "gamepad" => DeviceKind::Gamepad,
            "phone" => DeviceKind::Phone,
            "speaker" => DeviceKind::Speaker,
            _ => DeviceKind::Other,
        };
        let percent = d["percent"].as_i64().and_then(|p| u8::try_from(p).ok()).filter(|p| *p <= 100);
        out.push(Device {
            battery: DeviceBattery { id, name, kind, percent, level: None, charging: is(d, "charging") },
            via: text(d, "via"),
            connected: d["connected"].as_bool() != Some(false),
            asleep: is(d, "asleep"),
        });
    }
    // BatteryHub may list them in another order each time, but a ring has to keep its place.
    out.sort_by(|a, b| a.battery.id.cmp(&b.battery.id));
    Some(out)
}

fn tone(d: &Device) -> Tone {
    match d.battery.percent {
        None => Tone::Muted,
        Some(0..=ALMOST_EMPTY) if !d.battery.charging => Tone::Bad,
        Some(_) => Tone::Plain,
    }
}

fn level(d: &Device) -> String {
    d.battery.percent.map_or_else(|| crate::t!("không báo pin", "no reading").into(), |p| format!("{p}%"))
}

pub(super) fn face(app: &App) -> Face {
    let devices = match &app.widgets.machine.hub {
        Hub::Open(list) if !list.is_empty() => list,
        Hub::Reading => return Face { chip: vec![], card: vec![Block::Note(crate::t!("Đang đọc pin thiết bị…", "Reading batteries…").into())] },
        Hub::Open(_) => return Face { chip: vec![], card: vec![Block::Note(crate::t!("Chưa có thiết bị nào báo pin.", "No devices reporting battery levels.").into())] },
        Hub::Closed => return Face { chip: vec![], card: vec![Block::Note(crate::t!("Mở BatteryHub để xem pin thiết bị.", "Open BatteryHub to see device batteries.").into())] },
    };
    let chip = devices.iter().filter(|d| d.connected).take(RINGS).map(|d| Bit::Gauge {
        id: d.battery.id.clone(),
        icon: machine::device_icon(d.battery.kind),
        value: f32::from(d.battery.percent.unwrap_or(0)) / 100.0,
        tone: tone(d),
        dim: d.asleep || d.battery.percent.is_none(),
        tip: format!("{} · {}", d.battery.name, level(d)),
    }).collect();
    let lines = devices.iter().map(|d| {
        let state = if !d.connected {
            crate::t!("Chưa kết nối", "Offline")
        } else if d.battery.charging {
            crate::t!("Đang sạc", "Charging")
        } else if d.asleep {
            crate::t!("đang ngủ", "asleep")
        } else {
            &d.via
        };
        let track = d.battery.percent.map_or(Track::None, |p| Track::Under(f32::from(p) / 100.0));
        Line::new(&d.battery.name, level(d))
            .under(state)
            .mark(Glyph::Icon(machine::device_icon(d.battery.kind)))
            .badge(d.battery.charging.then_some(machine::CHARGING))
            .tone(if d.connected { tone(d) } else { Tone::Muted })
            .track(track)
    }).collect();
    Face { chip, card: vec![Block::Lines(lines)] }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"{"version": 1, "updated": "2027-01-01T06:51:35Z", "source": "snapshot", "devices": [
        {"key": "point:1", "name": "Mouse", "kind": "mouse", "via": "USB receiver", "percent": 22, "charging": false, "asleep": false, "connected": true, "low": false},
        {"key": "head:2", "name": "Headset", "kind": "headset", "via": "2.4 GHz receiver", "percent": 54, "charging": true, "asleep": false, "connected": true, "low": false},
        {"key": "key:3", "name": "Board", "kind": "keyboard", "percent": -1, "connected": true},
        {"key": "pad:4", "name": "Pad", "kind": "controller", "percent": 8, "connected": false},
        {"key": "head:2", "name": "Twice", "percent": 1}, {"name": "No key", "percent": 1}]}"#;

    #[test]
    fn reads_the_file_of_battery_hub() {
        let list = parse(FILE.as_bytes()).unwrap();
        let got: Vec<_> = list.iter().map(|d| (d.battery.id.as_str(), d.battery.kind, d.battery.percent, d.battery.charging, d.connected)).collect();
        assert_eq!(got, [
            ("head:2", DeviceKind::Headphones, Some(54), true, true),
            ("key:3", DeviceKind::Keyboard, None, false, true),
            ("pad:4", DeviceKind::Gamepad, Some(8), false, false),
            ("point:1", DeviceKind::Mouse, Some(22), false, true),
        ]);
        for bad in ["", "{", "{}", r#"{"devices": 3}"#] {
            assert_eq!(parse(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn a_ring_for_every_connected_device_and_all_of_them_in_the_card() {
        let mut app = App::new(Default::default(), Default::default());
        assert!(face(&app).chip.is_empty());
        app.widgets.machine.hub = Hub::Open(parse(FILE.as_bytes()).unwrap());
        let f = app.face("battery_hub").unwrap();
        let rings: Vec<_> = f.chip.iter().map(|b| match b {
            Bit::Gauge { icon, value, tone, dim, .. } => (*icon, *value, *tone, *dim),
            other => panic!("{other:?}"),
        }).collect();
        assert_eq!(rings, [
            ("f-headphones", 0.54, Tone::Plain, false),
            ("f-keyboard", 0.0, Tone::Muted, true),
            ("f-mouse", 0.22, Tone::Plain, false),
        ]);
        assert!(matches!(&f.card[..], [Block::Lines(l)] if l.len() == 4));
        for (percent, charging, want) in [(6, false, Tone::Plain), (5, false, Tone::Bad), (0, false, Tone::Bad), (5, true, Tone::Plain)] {
            let mut d = parse(FILE.as_bytes()).unwrap().remove(0);
            (d.battery.percent, d.battery.charging) = (Some(percent), charging);
            assert_eq!(tone(&d), want, "{percent}% {charging}");
        }
        app.widgets.machine.hub = Hub::Closed;
        let f = face(&app);
        assert!(f.chip.is_empty() && matches!(&f.card[..], [Block::Note(_)]));
    }
}
