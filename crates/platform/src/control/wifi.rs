//! Connect to a Wi-Fi network with a password, and read the details and the password of the connected network.
use pilune_core::t;
use super::radio::{Wlan, known, ssid};
use crate::status::wlan_ok;
use pilune_core::{
    data::{Secret, WifiAbout},
    wifi::Tried,
};
use std::{
    ffi::c_void,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ptr,
    sync::mpsc::{self, Sender},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_BUFFER_OVERFLOW, ERROR_SUCCESS},
        NetworkManagement::{IpHelper::*, WiFi::*},
        Networking::WinSock::{AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS},
    },
    core::{GUID, HSTRING, PWSTR},
};

/// Windows tries a few times by itself before it gives up, and a weak access point needs a few seconds to let a device
/// in.
const JOIN: Duration = Duration::from_secs(20);
/// After an attempt that failed because of a wrong key, only wait this much longer.
const LAST_CHANCE: Duration = Duration::from_secs(4);

// ---- Connecting ----

/// The names of the kinds of key and encryption in a network profile. `None` when an account is needed to sign in, or
/// for the outdated WEP key.
pub(super) fn lock(n: &WLAN_AVAILABLE_NETWORK_V2) -> Option<(&'static str, &'static str)> {
    let cipher = if n.dot11DefaultCipherAlgorithm == DOT11_CIPHER_ALGO_TKIP { "TKIP" } else { "AES" };
    match n.dot11DefaultAuthAlgorithm {
        DOT11_AUTH_ALGO_80211_OPEN if !n.bSecurityEnabled.as_bool() => Some(("open", "none")),
        DOT11_AUTH_ALGO_OWE => Some(("OWE", "AES")),
        DOT11_AUTH_ALGO_WPA_PSK => Some(("WPAPSK", cipher)),
        DOT11_AUTH_ALGO_RSNA_PSK => Some(("WPA2PSK", cipher)),
        DOT11_AUTH_ALGO_WPA3_SAE => Some(("WPA3SAE", "AES")),
        _ => None,
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // XML 1.0 does not take control characters, while a network name may have them.
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn unescape(s: &str) -> String {
    let named = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")];
    named.iter().fold(s.to_string(), |s, (from, to)| s.replace(from, to))
}

/// A network profile in the form that Windows uses. The network name is written in hexadecimal, as it is made of bytes
/// and may not be text.
fn profile(name: &str, id: &[u8], (auth, cipher): (&str, &str), key: Option<&str>) -> String {
    let hex: String = id.iter().map(|b| format!("{b:02X}")).collect();
    let shared = key.map_or(String::new(), |k| {
        let kind = if k.len() == 64 { "networkKey" } else { "passPhrase" };
        format!(
            "<sharedKey><keyType>{kind}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            escape(k)
        )
    });
    format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{}</name><SSIDConfig><SSID><hex>{hex}</hex></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{cipher}</encryption>\
         <useOneX>false</useOneX></authEncryption>{shared}</security></MSM></WLANProfile>",
        escape(name)
    )
}

fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let from = xml.find(&format!("<{name}>"))? + name.len() + 2;
    xml.get(from..)?.split_once(&format!("</{name}>")).map(|(value, _)| value)
}

/// The reasons that say the key does not match. Windows has a range of its own for every error while keys are
/// exchanged.
fn wrong_key(reason: u32) -> bool {
    matches!(reason, WLAN_REASON_CODE_MSMSEC_PSK_MISMATCH_SUSPECTED | WLAN_REASON_CODE_KEY_MISMATCH)
}

struct Note {
    done: bool,
    reason: u32,
    profile: String,
}

unsafe extern "system" fn on_note(data: *mut L2_NOTIFICATION_DATA, tx: *mut c_void) {
    // SAFETY: Windows gives memory that lives during the call. `tx` lives until after unregistering, which waits for
    // the call to finish.
    let (n, tx) = unsafe { (&*data, &*tx.cast::<(GUID, Sender<Note>)>()) };
    let code = WLAN_NOTIFICATION_ACM(n.NotificationCode as i32);
    let done = code == wlan_notification_acm_connection_complete;
    if n.InterfaceGuid != tx.0 || n.NotificationSource != WLAN_NOTIFICATION_SOURCE_ACM
        || !(done || code == wlan_notification_acm_connection_attempt_fail)
        || n.pData.is_null()
        || (n.dwDataSize as usize) < size_of::<WLAN_CONNECTION_NOTIFICATION_DATA>()
    {
        return;
    }
    // SAFETY: Both codes above always come with this type, and the size was just checked.
    let c = unsafe { &*n.pData.cast::<WLAN_CONNECTION_NOTIFICATION_DATA>() };
    let _ = tx.1.send(Note { done, reason: c.wlanReasonCode, profile: wide(&c.strProfileName) });
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())])
}

fn read_profile(client: &Wlan, id: &GUID, name: &str, mut flags: u32) -> Option<(String, u32)> {
    let mut xml = PWSTR::null();
    // SAFETY: Windows allocates a string that ends with NUL, which is given back after copying.
    unsafe {
        if !wlan_ok("WlanGetProfile", WlanGetProfile(client.0, id, &HSTRING::from(name), None, &mut xml, Some(&mut flags), None)) || xml.is_null() {
            return None;
        }
        let out = xml.to_string().ok();
        WlanFreeMemory(xml.0.cast());
        out.map(|xml| (xml, flags))
    }
}

fn write_profile(client: &Wlan, id: &GUID, xml: &str, existing: Option<u32>) -> std::result::Result<(), Tried> {
    let xml = HSTRING::from(xml);
    // A profile for the whole computer, as when connecting through Windows. A company computer may forbid it, and then
    // it is saved for this user only.
    save_scope(existing, |scope| {
        let mut reason = 0;
        // SAFETY: The XML is NUL-terminated and both the GUID and reason outlive the call.
        let rc = unsafe { WlanSetProfile(client.0, id, scope, &xml, None, existing.is_some(), None, &mut reason) };
        wlan_ok("WlanSetProfile", rc);
        wlan_ok("WlanSetProfile(reason)", reason);
        rc
    })
}

fn save_scope(existing: Option<u32>, mut write: impl FnMut(u32) -> u32) -> std::result::Result<(), Tried> {
    let flags = existing.unwrap_or_default();
    if flags & WLAN_PROFILE_GROUP_POLICY != 0 { return Err(Tried::Restricted); }
    let mut rc = write(flags & WLAN_PROFILE_USER);
    if rc == ERROR_ACCESS_DENIED.0 && existing.is_none() { rc = write(WLAN_PROFILE_USER); }
    match rc {
        0 => Ok(()),
        c if c == ERROR_ACCESS_DENIED.0 => Err(Tried::Restricted),
        _ => Err(Tried::Failed),
    }
}

/// Connect and wait for the result, [`JOIN`] at most. With a password a new profile is written. If connecting fails,
/// the old profile is put back or the new one deleted,
/// so Windows does not keep a wrong password.
pub(super) fn join(name: &str, key: Option<&Secret>, adapter: Option<u128>) -> Tried {
    let Ok(client) = Wlan::open() else { return Tried::Failed };
    let Some(id) = client.adapter().map(|a| a.InterfaceGuid) else { return Tried::Failed };
    if Some(id.to_u128()) != adapter { return Tried::Failed; }
    let nets = client.networks(&id);
    let mut same = nets.iter().filter(|n| ssid(&n.dot11Ssid).as_deref() == Some(name));
    let saved = same.clone().find(|n| known(n));
    let Some(net) = saved.or_else(|| same.next()) else { return Tried::Failed };
    let label = saved.map_or_else(|| name.to_string(), |n| wide(&n.strProfileName));
    let old = if saved.is_some() && key.is_some() {
        let Some(previous) = read_profile(&client, &id, &label, 0) else { return Tried::Restricted };
        Some(previous)
    } else { None };
    let fresh = key.is_some() || saved.is_none();
    if fresh {
        let Some(lock) = lock(net) else { return Tried::Failed };
        let bytes = &net.dot11Ssid.ucSSID[..net.dot11Ssid.uSSIDLength as usize];
        if super::radio::needs_password(net) != key.is_some() { return Tried::Failed; }
        let xml = profile(&label, bytes, lock, key.map(|k| k.0.as_str()));
        if let Err(error) = write_profile(&client, &id, &xml, old.as_ref().map(|(_, flags)| *flags)) {
            return error;
        }
    }
    let how = connect(&client, &id, &label, net.dot11BssType);
    if how != Tried::Joined && fresh {
        match old {
            Some((xml, flags)) => _ = write_profile(&client, &id, &xml, Some(flags)),
            // SAFETY: The name ends with NUL and lives during the call, and this very connection made the profile.
            None => _ = wlan_ok("WlanDeleteProfile", unsafe { WlanDeleteProfile(client.0, &id, &HSTRING::from(&label), None) }),
        }
    }
    how
}

fn connect(client: &Wlan, id: &GUID, label: &str, bss: DOT11_BSS_TYPE) -> Tried {
    let (tx, rx) = mpsc::channel::<Note>();
    let tx = Box::new((*id, tx));
    let listen = |on: bool| {
        let (source, call) = if on { (WLAN_NOTIFICATION_SOURCE_ACM, Some(on_note as _)) } else { (WLAN_NOTIFICATION_SOURCE_NONE, None) };
        // SAFETY: `tx` lives longer than the registration: it is always removed at the end of the function, and Windows
        // waits for a running call before it returns.
        unsafe { WlanRegisterNotification(client.0, source, false, call, Some(ptr::from_ref(&*tx).cast()), None, None) }
    };
    if !wlan_ok("WlanRegisterNotification", listen(true)) {
        return Tried::Failed;
    }
    let wide_label = HSTRING::from(label);
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: windows::core::PCWSTR(wide_label.as_ptr()),
        dot11BssType: bss,
        ..Default::default()
    };
    // SAFETY: The profile name ends with NUL and lives until WlanConnect returns.
    let started = wlan_ok("WlanConnect", unsafe { WlanConnect(client.0, id, &params, None) });
    let how = if started { wait(&rx, label, JOIN, LAST_CHANCE) } else { Tried::Failed };
    wlan_ok("WlanRegisterNotification", listen(false));
    how
}

fn wait(rx: &mpsc::Receiver<Note>, label: &str, mut left: Duration, last: Duration) -> Tried {
    let mut how = Tried::Failed;
    let mut from = Instant::now();
    while let Ok(note) = rx.recv_timeout(left.saturating_sub(from.elapsed())) {
        if note.profile != label {
            continue;
        }
        if note.done && note.reason == WLAN_REASON_CODE_SUCCESS {
            return Tried::Joined;
        }
        wlan_ok("WlanConnect(reason)", note.reason);
        if wrong_key(note.reason) {
            how = Tried::WrongKey;
        }
        if note.done {
            return how;
        }
        if how == Tried::WrongKey {
            (left, from) = (last.min(left.saturating_sub(from.elapsed())), Instant::now());
        }
    }
    how
}

// ---- The connected network ----

/// The password that Windows keeps for the connected network. `None` when Windows does not let it be read or the
/// network has none.
pub fn key(adapter: Option<u128>, expected: Option<&str>) -> Option<Secret> {
    let client = Wlan::open().ok()?;
    let id = client.adapter()?.InterfaceGuid;
    let link = client.current(&id)?;
    if Some(id.to_u128()) != adapter || ssid(&link.wlanAssociationAttributes.dot11Ssid).as_deref() != expected {
        return None;
    }
    let name = wide(&link.strProfileName);
    let (xml, _) = read_profile(&client, &id, &name, WLAN_PROFILE_GET_PLAINTEXT_KEY)?;
    (tag(&xml, "protected")? == "false").then(|| tag(&xml, "keyMaterial").map(|k| Secret(unescape(k))))?
}

fn mac(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

fn security(auth: DOT11_AUTH_ALGORITHM) -> &'static str {
    match auth {
        DOT11_AUTH_ALGO_80211_OPEN => t!("Mạng mở", "Open"),
        DOT11_AUTH_ALGO_80211_SHARED_KEY => "WEP",
        DOT11_AUTH_ALGO_WPA | DOT11_AUTH_ALGO_WPA_PSK => "WPA",
        DOT11_AUTH_ALGO_RSNA => "WPA2 Enterprise",
        DOT11_AUTH_ALGO_RSNA_PSK => "WPA2",
        DOT11_AUTH_ALGO_WPA3_SAE => "WPA3",
        DOT11_AUTH_ALGO_WPA3 | DOT11_AUTH_ALGO_WPA3_ENT => "WPA3 Enterprise",
        DOT11_AUTH_ALGO_OWE => t!("Mạng mở, có mã hoá", "Open, encrypted"),
        _ => "",
    }
}

#[allow(non_upper_case_globals)]
fn standard(phy: DOT11_PHY_TYPE) -> &'static str {
    match phy {
        dot11_phy_type_hrdsss => "Wi-Fi 1",
        dot11_phy_type_ofdm => "Wi-Fi 2",
        dot11_phy_type_erp => "Wi-Fi 3",
        dot11_phy_type_ht => "Wi-Fi 4",
        dot11_phy_type_vht => "Wi-Fi 5",
        dot11_phy_type_he => "Wi-Fi 6",
        dot11_phy_type_eht => "Wi-Fi 7",
        _ => "",
    }
}

/// The part that rarely changes: the frequency and the addresses. Asking Windows takes about 30 ms, so it is not asked
/// again on every beat of 2 seconds.
pub(super) struct Kept {
    at: Instant,
    ip: String,
    about: WifiAbout,
}
const KEEP: Duration = Duration::from_secs(20);

/// The IPv4 address in use, and every other detail.
pub(super) fn about(
    client: &Wlan,
    id: &GUID,
    link: Option<&WLAN_CONNECTION_ATTRIBUTES>,
    kept: &mut Option<Kept>,
) -> (Option<String>, WifiAbout) {
    let bssid = link.map_or(String::new(), |l| mac(&l.wlanAssociationAttributes.dot11Bssid));
    kept.take_if(|k| k.at.elapsed() >= KEEP || k.about.bssid != bssid);
    let mut out = kept.as_ref().map_or_else(WifiAbout::default, |k| k.about.clone());
    out.bssid = bssid;
    if let Some(l) = link {
        let (a, s) = (&l.wlanAssociationAttributes, &l.wlanSecurityAttributes);
        out.security = if s.dot11AuthAlgorithm == DOT11_AUTH_ALGO_80211_OPEN && s.bSecurityEnabled.as_bool() {
            "WEP"
        } else { security(s.dot11AuthAlgorithm) };
        out.standard = standard(a.dot11PhyType);
        (out.rx, out.tx) = (a.ulRxRate / 1_000, a.ulTxRate / 1_000);
        out.quality = a.wlanSignalQuality.min(100) as u8;
        out.saved = s.dot11AuthAlgorithm != DOT11_AUTH_ALGO_OWE && s.bSecurityEnabled.as_bool() && !s.bOneXEnabled.as_bool() && l.strProfileName[0] != 0;
        out.dbm = rssi(client, id);
        if kept.is_none() {
            out.mhz = station(client, id, a, s);
        }
    }
    if let Some(k) = kept {
        return (Some(k.ip.clone()), out);
    }
    let ip = addresses(id, &mut out);
    // There is no address yet, so ask again on the next beat.
    *kept = ip.clone().map(|ip| Kept { at: Instant::now(), ip, about: out.clone() });
    (ip, out)
}

/// The frequency of the very access point that is connected, in MHz.
fn station(client: &Wlan, id: &GUID, a: &WLAN_ASSOCIATION_ATTRIBUTES, s: &WLAN_SECURITY_ATTRIBUTES) -> Option<u32> {
    let mut list = ptr::null_mut();
    // SAFETY: Windows allocates an array with exactly dwNumberOfItems items, which is given back after the search.
    unsafe {
        let secured = s.bSecurityEnabled.as_bool();
        if !client.check_station(WlanGetNetworkBssList(client.0, id, Some(&a.dot11Ssid), a.dot11BssType, secured, None, &mut list)) || list.is_null() {
            return None;
        }
        let first = ptr::addr_of!((*list).wlanBssEntries).cast::<WLAN_BSS_ENTRY>();
        let rows = std::slice::from_raw_parts(first, (*list).dwNumberOfItems as usize);
        let found = rows.iter().find(|b| b.dot11Bssid == a.dot11Bssid).map(|b| b.ulChCenterFrequency / 1_000);
        WlanFreeMemory(list.cast());
        found
    }
}

fn rssi(client: &Wlan, id: &GUID) -> Option<i32> {
    let (mut data, mut len) = (ptr::null_mut(), 0);
    // SAFETY: This code returns one LONG number, and the size is checked before reading.
    unsafe {
        if !wlan_ok("WlanQueryInterface(rssi)", WlanQueryInterface(client.0, id, wlan_intf_opcode_rssi, None, &mut len, &mut data, None)) || data.is_null() {
            return None;
        }
        let value = (len as usize >= size_of::<i32>()).then(|| data.cast::<i32>().read());
        WlanFreeMemory(data);
        value.filter(|v| (-120..0).contains(v))
    }
}

fn ip(a: &SOCKET_ADDRESS) -> Option<IpAddr> {
    let len = a.iSockaddrLength as usize;
    if a.lpSockaddr.is_null() || len < size_of::<SOCKADDR_IN>() {
        return None;
    }
    // SAFETY: It is not null and long enough for the type that goes with the address family.
    unsafe {
        match (*a.lpSockaddr).sa_family {
            AF_INET => Some(Ipv4Addr::from((*a.lpSockaddr.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr.to_ne_bytes()).into()),
            AF_INET6 if len >= size_of::<SOCKADDR_IN6>() => {
                Some(Ipv6Addr::from((*a.lpSockaddr.cast::<SOCKADDR_IN6>()).sin6_addr.u.Byte).into())
            }
            _ => None,
        }
    }
}

/// The addresses of the Wi-Fi adapter: IPv4 is returned, and the rest is written to `out`.
fn addresses(id: &GUID, out: &mut WifiAbout) -> Option<String> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size = 16_384u32;
    // An array of u64, so the struct is aligned correctly.
    let mut buf = vec![0u64; size as usize / 8];
    let ok = (0..3).any(|_| {
        // SAFETY: The buffer is exactly `size` bytes long.
        let rc = unsafe { GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(buf.as_mut_ptr().cast()), &mut size) };
        if rc == ERROR_BUFFER_OVERFLOW.0 {
            buf.resize((size as usize).div_ceil(8), 0);
        }
        rc == ERROR_SUCCESS.0
    });
    if !ok {
        return None;
    }
    let name = format!("{{{id:?}}}");
    // SAFETY: The linked list lies completely within `buf`, and every pointer in it was written by Windows and lives
    // until the end of the function.
    unsafe {
        let mut at = buf.as_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        while !at.is_null() && !(*at).AdapterName.to_string().is_ok_and(|n| n.eq_ignore_ascii_case(&name)) {
            at = (*at).Next;
        }
        let a = at.as_ref()?;
        out.mac = mac(a.PhysicalAddress.get(..a.PhysicalAddressLength as usize).unwrap_or_default());
        let mut ipv4 = None;
        let mut u = a.FirstUnicastAddress;
        while let Some(row) = u.as_ref() {
            match ip(&row.Address) {
                Some(IpAddr::V4(v)) if ipv4.is_none() => (ipv4, out.prefix) = (Some(v.to_string()), Some(row.OnLinkPrefixLength)),
                Some(IpAddr::V6(v)) if out.ipv6.is_none() && !v.is_unicast_link_local() => out.ipv6 = Some(v.to_string()),
                _ => {}
            }
            u = row.Next;
        }
        let mut gates = vec![];
        let mut g = a.FirstGatewayAddress;
        while let Some(row) = g.as_ref() {
            gates.extend(ip(&row.Address));
            g = row.Next;
        }
        let mut dns = vec![];
        let mut d = a.FirstDnsServerAddress;
        while let Some(row) = d.as_ref() {
            dns.extend(ip(&row.Address));
            d = row.Next;
        }
        // The IPv4 address is shorter and more familiar, so it comes first.
        gates.sort_by_key(IpAddr::is_ipv6);
        dns.sort_by_key(IpAddr::is_ipv6);
        out.gateway = gates.first().map(IpAddr::to_string);
        out.dns = dns.iter().map(IpAddr::to_string).collect();
        ipv4
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn policy_and_profile_scope() {
        let mut calls = Vec::new();
        let mut fake = |scope| { calls.push(scope); if scope == 0 { ERROR_ACCESS_DENIED.0 } else { 0 } };
        assert_eq!(save_scope(Some(WLAN_PROFILE_GROUP_POLICY), &mut fake), Err(Tried::Restricted));
        assert_eq!(save_scope(Some(0), &mut fake), Err(Tried::Restricted));
        assert_eq!(save_scope(Some(WLAN_PROFILE_USER), &mut fake), Ok(()));
        assert_eq!(save_scope(None, fake), Ok(()));
        assert_eq!(calls, [0, WLAN_PROFILE_USER, 0, WLAN_PROFILE_USER]);
    }

    #[test]
    fn wifi_regression_timeout() {
        assert!(!wrong_key(WLAN_REASON_CODE_SECURITY_TIMEOUT));
    }
    #[test]
    fn profile_keeps_strange_names_and_passwords() {
        let xml = profile("A&B <5G>", "A&B <5G>".as_bytes(), ("WPA2PSK", "AES"), Some("a<b>&\"c'd"));
        assert_eq!(tag(&xml, "name"), Some("A&amp;B &lt;5G&gt;"));
        assert_eq!(tag(&xml, "hex"), Some("412642203C35473E"));
        assert_eq!(tag(&xml, "keyType"), Some("passPhrase"));
        assert_eq!(unescape(tag(&xml, "keyMaterial").unwrap()), "a<b>&\"c'd");
        assert_eq!(unescape(&escape("&lt; đã là chữ")), "&lt; đã là chữ");
        let hex = "0f".repeat(32);
        assert_eq!(tag(&profile("x", b"x", ("WPA2PSK", "AES"), Some(&hex)), "keyType"), Some("networkKey"));
        let open = profile("Cà phê", "Cà phê".as_bytes(), ("open", "none"), None);
        assert!(!open.contains("sharedKey"));
    }

    fn net(auth: DOT11_AUTH_ALGORITHM, cipher: DOT11_CIPHER_ALGORITHM, secured: bool) -> WLAN_AVAILABLE_NETWORK_V2 {
        WLAN_AVAILABLE_NETWORK_V2 {
            dot11DefaultAuthAlgorithm: auth,
            dot11DefaultCipherAlgorithm: cipher,
            bSecurityEnabled: secured.into(),
            ..Default::default()
        }
    }

    #[test]
    fn only_shared_passwords_are_asked_here() {
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_RSNA_PSK, DOT11_CIPHER_ALGO_CCMP, true)), Some(("WPA2PSK", "AES")));
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_WPA_PSK, DOT11_CIPHER_ALGO_TKIP, true)), Some(("WPAPSK", "TKIP")));
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_WPA3_SAE, DOT11_CIPHER_ALGO_CCMP, true)), Some(("WPA3SAE", "AES")));
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_NONE, false)), Some(("open", "none")));
        // WEP and company networks.
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_80211_OPEN, DOT11_CIPHER_ALGO_WEP, true)), None);
        assert_eq!(lock(&net(DOT11_AUTH_ALGO_RSNA, DOT11_CIPHER_ALGO_CCMP, true)), None);
    }

    #[test]
    fn the_result_comes_from_our_own_attempt() {
        let run = |notes: &[(bool, u32, &str)]| {
            let (tx, rx) = mpsc::channel();
            for (done, reason, name) in notes {
                tx.send(Note { done: *done, reason: *reason, profile: (*name).into() }).unwrap();
            }
            let hold = tx;
            let how = wait(&rx, "Nhà", Duration::from_millis(60), Duration::from_millis(20));
            drop(hold);
            how
        };
        let wrong = WLAN_REASON_CODE_MSMSEC_PSK_MISMATCH_SUSPECTED;
        assert_eq!(run(&[(true, 0, "Khác"), (true, 0, "Nhà")]), Tried::Joined);
        assert_eq!(run(&[(false, wrong, "Nhà"), (true, WLAN_REASON_CODE_NETWORK_NOT_AVAILABLE, "Nhà")]), Tried::WrongKey);
        assert_eq!(run(&[(false, wrong, "Nhà")]), Tried::WrongKey, "không có tin cuối thì hết giờ là xong");
        assert_eq!(run(&[(false, wrong, "Nhà"), (true, 0, "Nhà")]), Tried::Joined, "Windows tự thử lại và được");
        assert_eq!(run(&[(true, WLAN_REASON_CODE_ASSOCIATION_FAILURE, "Nhà")]), Tried::Failed);
        assert_eq!(run(&[(true, 0, "Khác")]), Tried::Failed);
    }

    /// Reads the real computer and only prints whether something is there. It does not connect, disconnect or write a
    /// profile.
    #[test]
    fn reads_the_connected_network() {
        let Some((client, id)) = Wlan::open().ok().and_then(|c| c.adapter().map(|a| (c, a.InterfaceGuid))) else {
            return println!("không có Wi-Fi");
        };
        let Some(link) = client.current(&id) else { return println!("chưa nối mạng nào") };
        let start = Instant::now();
        let mut kept = None;
        let (ip, a) = about(&client, &id, Some(&link), &mut kept);
        println!("đọc chi tiết mất {:?}", start.elapsed());
        for (what, run) in [
            ("mạng đang nối", &(|| _ = client.current(&id)) as &dyn Fn()),
            ("bộ phát", &|| _ = station(&client, &id, &link.wlanAssociationAttributes, &link.wlanSecurityAttributes)),
            ("dBm", &|| _ = rssi(&client, &id)),
            ("địa chỉ", &|| _ = addresses(&id, &mut WifiAbout::default())),
            ("các mạng quanh đây", &|| _ = client.networks(&id)),
        ] {
            let start = Instant::now();
            (0..5).for_each(|_| run());
            println!("{what}: {:?} mỗi lần", start.elapsed() / 5);
        }
        println!(
            "ip {} kiểu khoá {} chuẩn {} tần số {} dBm {} tốc độ {} bộ phát {} máy {} ipv6 {} cổng {} dns {}",
            ip.is_some(), !a.security.is_empty(), !a.standard.is_empty(), a.mhz.is_some(), a.dbm.is_some(),
            a.rx > 0 && a.tx > 0, a.bssid.len() == 17, a.mac.len() == 17, a.ipv6.is_some(), a.gateway.is_some(), a.dns.len()
        );
        assert!(a.quality <= 100 && !a.mac.is_empty());
        let start = Instant::now();
        let again = about(&client, &id, Some(&link), &mut kept);
        println!("lần sau mất {:?}", start.elapsed());
        assert_eq!((again.0, &again.1.mac, again.1.mhz, &again.1.dns), (ip, &a.mac, a.mhz, &a.dns));
        println!("đọc được mật khẩu đã lưu: {}", key(Some(id.to_u128()), ssid(&link.wlanAssociationAttributes.dot11Ssid).as_deref()).is_some());
    }
}
