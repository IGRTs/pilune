use pilune_core::{control::{Hotspot, Sharing}, data::Secret};
use windows::{
    Networking::{
        Connectivity::{NetworkInformation as Network, WwanDataClass as Data},
        NetworkOperators::{NetworkOperatorTetheringManager as Manager, TetheringCapability as Cap,
            TetheringOperationalState as State, TetheringOperationStatus as Status},
    },
    Security::Authorization::AppCapabilityAccess::{AppCapability, AppCapabilityAccessStatus as Access},
    core::HSTRING,
};

fn capability(cap: Cap) -> Result<(), Hotspot> {
    match cap {
        Cap::Enabled => Ok(()),
        Cap::DisabledByHardwareLimitation => Err(Hotspot::Hardware),
        Cap::DisabledByGroupPolicy | Cap::DisabledByOperator => Err(Hotspot::Policy),
        Cap::DisabledBySystemCapability => Err(Hotspot::Blocked),
        _ => Err(Hotspot::Unavailable),
    }
}

fn manager() -> Result<Manager, Hotspot> {
    let profile = Network::GetInternetConnectionProfile().map_err(|_| Hotspot::Offline)?;
    capability(Manager::GetTetheringCapabilityFromConnectionProfile(&profile).map_err(|_| Hotspot::Blocked)?)?;
    Manager::CreateFromConnectionProfile(&profile).map_err(|_| Hotspot::Blocked)
}

pub(super) fn key() -> Option<Secret> {
    let config = manager().ok()?.GetCurrentAccessPointConfiguration().ok()?;
    let pass = config.Passphrase().ok()?.to_string_lossy();
    (!pass.is_empty()).then_some(Secret(pass))
}

fn switch(on: bool, apply: impl FnOnce(bool) -> Option<Status>) -> Result<(), Hotspot> {
    match apply(on) {
        Some(Status::Success) => Ok(()),
        Some(Status::AlreadyOn) if on => Ok(()),
        Some(Status::OperationInProgress) => Err(if on { Hotspot::Starting } else { Hotspot::Stopping }),
        Some(Status::WiFiDeviceOff | Status::MobileBroadbandDeviceOff) => Err(Hotspot::Offline),
        None => Err(Hotspot::Blocked),
        _ => Err(Hotspot::Unavailable),
    }
}

pub(super) fn set(on: bool) -> Result<(), Hotspot> {
    let m = manager()?;
    switch(on, |enable| {
        let op = if enable { m.StartTetheringAsync() } else { m.StopTetheringAsync() };
        op.ok()?.join().ok()?.Status().ok()
    })
}

fn technology(class: Data) -> Option<&'static str> {
    if class.contains(Data::NewRadioNonStandalone) || class.contains(Data::NewRadioStandalone) {
        Some("5G")
    } else if class.contains(Data::LteAdvanced) {
        Some("4G")
    } else { None }
}

pub(super) fn read(mobile: Option<bool>, details: bool) -> Sharing {
    let mut s = Sharing::default();
    s.hotspot = match manager() {
        Err(reason) => reason,
        Ok(m) => {
            if details {
                s.name = m.GetCurrentAccessPointConfiguration().and_then(|c| c.Ssid()).ok().map(|v| v.to_string_lossy());
            }
            match m.TetheringOperationalState() {
                Ok(State::On) => Hotspot::On(m.ClientCount().ok()),
                Ok(State::Off) => Hotspot::Off,
                Ok(State::InTransition) => Hotspot::Starting,
                _ => Hotspot::Unavailable,
            }
        }
    };
    if mobile.is_some() {
        s.mobile_allowed = AppCapability::Create(&HSTRING::from("cellularDeviceControl"))
            .and_then(|a| a.CheckAccess()) == Ok(Access::Allowed);
        if mobile == Some(true) && let Ok(profiles) = Network::GetConnectionProfiles() {
            for profile in profiles {
                let Ok(info) = profile.WwanConnectionProfileDetails() else { continue };
                s.carrier = profile.GetNetworkNames().and_then(|names| names.GetAt(0)).ok().map(|name| name.to_string_lossy());
                s.generation = info.GetCurrentDataClass().ok().and_then(technology);
                s.signal = profile.GetSignalBars().and_then(|bars| bars.Value()).ok();
                break;
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotspot_and_modem_without_hardware() {
        assert_eq!(capability(Cap::DisabledBySystemCapability), Err(Hotspot::Blocked));
        assert_eq!(capability(Cap::DisabledByHardwareLimitation), Err(Hotspot::Hardware));
        assert_eq!(switch(true, |_| None), Err(Hotspot::Blocked));
        assert_eq!(switch(false, |on| { assert!(!on); Some(Status::Success) }), Ok(()));
        assert_eq!(technology(Data::LteAdvanced), Some("4G"));
        assert_eq!(technology(Data::LteAdvanced | Data::NewRadioNonStandalone), Some("5G"));
        assert_eq!(technology(Data::None), None);
    }
}
