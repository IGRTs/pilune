//! Reads the batteries that the BatteryHub app keeps in `%LOCALAPPDATA%\WirelessBattery\status.json`. It writes the file
//! again after every round, so the time of the file tells whether it still runs.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::{Duration, SystemTime};

use pilune_core::msg::Event;
use pilune_core::widget::Data as WidgetData;
use pilune_core::widget::battery_hub::{Hub, parse};
use pilune_core::widget::machine::Data;

use super::{Ctx, Source};
use crate::worker::PollHandle;

/// 7 beats × 2 seconds, the closest to 15 seconds. Only the time of the file is read, unless it has changed.
const EVERY_TICKS: u32 = 7;
/// BatteryHub can be set to read slowly, so it only counts as closed after this long.
const SILENT: Duration = Duration::from_secs(20 * 60);

struct HubSource {
    _poll: PollHandle,
}

impl Source for HubSource {}

pub(super) fn start(ctx: &Ctx) -> Box<dyn Source> {
    let emit = ctx.emit.clone();
    let path = ctx.local.with_file_name("WirelessBattery").join("status.json");
    let (mut seen, mut told) = (None, None);
    let poll = ctx.worker.on_bar(EVERY_TICKS, move || {
        let Some(hub) = look(&path, &mut seen, SystemTime::now()) else { return };
        if told.as_ref() != Some(&hub) {
            emit(Event::Widget(WidgetData::Machine(Data::Hub(hub.clone()))));
            told = Some(hub);
        }
    });
    Box::new(HubSource { _poll: poll })
}

/// `None` when there is nothing new. `seen` is the time of the file that was read last.
fn look(path: &Path, seen: &mut Option<SystemTime>, now: SystemTime) -> Option<Hub> {
    let Ok(at) = path.metadata().and_then(|m| m.modified()) else {
        *seen = None;
        return Some(Hub::Closed);
    };
    if now.duration_since(at).is_ok_and(|age| age > SILENT) {
        *seen = None;
        return Some(Hub::Closed);
    }
    if *seen == Some(at) {
        return None;
    }
    let mut json = Vec::new();
    File::open(path).ok()?.take(256 << 10).read_to_end(&mut json).ok()?;
    // Half written: the next round reads it again.
    let list = parse(&json)?;
    *seen = Some(at);
    Some(Hub::Open(list))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_file_and_notices_when_battery_hub_is_closed() {
        let dir = std::env::temp_dir().join(format!("pilune-hub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("status.json");
        let (mut seen, now) = (None, SystemTime::now());
        assert_eq!(look(&path, &mut seen, now), Some(Hub::Closed));
        std::fs::write(&path, "{\"devices\": [").unwrap();
        assert_eq!(look(&path, &mut seen, now), None, "half written");
        std::fs::write(&path, r#"{"devices": [{"key": "a", "name": "Mouse", "kind": "mouse", "percent": 40}]}"#).unwrap();
        assert!(matches!(look(&path, &mut seen, now), Some(Hub::Open(l)) if l.len() == 1 && l[0].battery.percent == Some(40)));
        assert_eq!(look(&path, &mut seen, now), None, "nothing new");
        assert_eq!(look(&path, &mut seen, now + SILENT * 2), Some(Hub::Closed));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
