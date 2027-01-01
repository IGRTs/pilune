//! HID devices connected through USB: listing them, asking and answering frame by frame, and the real name of the
//! device behind a wireless receiver.

use pilune_core::t;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use pilune_core::data::DeviceKind;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_GETIDLIST_FILTER_ENUMERATOR, CM_Get_DevNode_PropertyW,
    CM_Get_Device_ID_List_SizeW, CM_Get_Device_ID_ListW, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_PropertyW, CM_LOCATE_DEVNODE_NORMAL, CM_LOCATE_DEVNODE_PHANTOM, CM_Locate_DevNodeW, CR_SUCCESS,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    GUID_DEVINTERFACE_HID, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FreePreparsedData, HidD_GetPreparsedData,
    HidD_SetOutputReport, HidP_GetCaps, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_BusReportedDeviceDesc, DEVPKEY_Device_CompatibleIds, DEVPKEY_Device_ContainerId,
    DEVPKEY_Device_InstanceId, DEVPKEY_Device_Parent, DEVPROPTYPE, DEVPROP_TYPE_GUID, DEVPROP_TYPE_STRING,
};
use windows::Win32::Foundation::{
    CloseHandle, DEVPROPKEY, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{GUID, HSTRING, PCWSTR, Result};

/// Two writes in a row never take longer than this, even while the device is asleep.
const WRITE_WAIT: Duration = Duration::from_millis(300);

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: The handle was given out by the call that made it, and is closed only once.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// A group of frames of a device: the usage page and the frame length, with the byte for the frame id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub page: u16,
    pub usage: u16,
    pub input: u16,
    pub output: u16,
}

/// The paths of the groups of frames of the devices that `wanted(vid, pid)` accepts. No other device is opened.
pub fn list(wanted: impl Fn(u16, u16) -> bool) -> Vec<(String, u16, u16)> {
    let mut len = 0u32;
    let (class, flags) = (&GUID_DEVINTERFACE_HID, CM_GET_DEVICE_INTERFACE_LIST_PRESENT);
    // SAFETY: Only writes the number of characters needed into `len`.
    if unsafe { CM_Get_Device_Interface_List_SizeW(&mut len, class, PCWSTR::null(), flags) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has exactly the number of characters just asked for.
    if unsafe { CM_Get_Device_Interface_ListW(class, PCWSTR::null(), &mut buf, flags) } != CR_SUCCESS {
        return Vec::new();
    }
    strings(&buf)
        .into_iter()
        .map(|path| {
            // Collections without IDs can still advertise standard battery fields.
            let (vid, pid) = ids(&path).unwrap_or_default();
            (path, vid, pid)
        })
        .filter(|(_, vid, pid)| wanted(*vid, *pid))
        .collect()
}

/// Several strings one after another, each ending with NUL.
fn strings(buf: &[u16]) -> Vec<String> {
    buf.split(|c| *c == 0).filter(|s| !s.is_empty()).map(String::from_utf16_lossy).collect()
}

/// `vid_373b&pid_11fe` is in the path or in the id of the device.
fn ids(path: &str) -> Option<(u16, u16)> {
    let path = path.to_ascii_lowercase();
    let hex = |tag: &str| {
        let at = path.find(tag)? + tag.len();
        u16::from_str_radix(path.get(at..at + 4)?, 16).ok()
    };
    // Bluetooth HID paths encode the vendor ID source before the four VID digits.
    let vid = hex("vid&0002").or_else(|| hex("vid_"))?;
    Some((vid, hex("pid_").or_else(|| hex("pid&"))?))
}

fn open(path: &str, access: u32) -> Result<Owned> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    // SAFETY: The path is a UTF-16 string that ends with NUL and lives through the call.
    unsafe { CreateFileW(&HSTRING::from(path), access, share, None, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, None) }.map(Owned)
}

struct Descriptor {
    file: Owned,
    data: PHIDP_PREPARSED_DATA,
    caps: HIDP_CAPS,
}

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: The descriptor owns this allocation until the file closes.
        unsafe { let _ = HidD_FreePreparsedData(self.data); }
    }
}

impl Descriptor {
    fn open(path: &str) -> Option<Self> {
        let file = open(path, 0).ok()?;
        let mut data = PHIDP_PREPARSED_DATA::default();
        // SAFETY: The handle stays alive through Drop, including on a failed caps query.
        if unsafe { HidD_GetPreparsedData(file.0, &mut data) } == 0 { return None; }
        let mut desc = Self { file, data, caps: HIDP_CAPS::default() };
        // SAFETY: Windows initialized data and caps has the expected size.
        (unsafe { HidP_GetCaps(data, &mut desc.caps) } == HIDP_STATUS_SUCCESS).then_some(desc)
    }

    fn attributes(&self) -> Option<(u16, u16)> {
        use windows::Win32::Devices::HumanInterfaceDevice::{HIDD_ATTRIBUTES, HidD_GetAttributes};
        let mut attrs = HIDD_ATTRIBUTES { Size: size_of::<HIDD_ATTRIBUTES>() as u32, ..Default::default() };
        // SAFETY: The open collection and sized output buffer remain valid for this call.
        (unsafe { HidD_GetAttributes(self.file.0, &mut attrs) } != 0).then_some((attrs.VendorID, attrs.ProductID))
    }

    fn product(&self) -> String {
        use windows::Win32::Devices::HumanInterfaceDevice::HidD_GetProductString;
        let mut buf = [0u16; 128];
        // SAFETY: The buffer size is in bytes. Never query the serial number.
        if unsafe { HidD_GetProductString(self.file.0, buf.as_mut_ptr().cast(), size_of_val(&buf) as u32) } == 0 {
            return String::new();
        }
        clean_product(&String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())]))
    }
}

fn clean_product(name: &str) -> String {
    if name.contains(['/', '\\', ':']) || name.chars().any(char::is_control) {
        return String::new();
    }
    name.trim().to_owned()
}

pub fn diagnostics() -> String {
    list(|_, _| true).into_iter().filter_map(|(path, vid, pid)| {
        let d = Descriptor::open(&path)?;
        let (vid, pid) = d.attributes().unwrap_or((vid, pid));
        let c = &d.caps;
        Some(format!("VID={vid:04X} PID={pid:04X} product={:?} page={:04X} usage={:04X} input={} output={} feature={}",
            d.product(), c.UsagePage, c.Usage, c.InputReportByteLength, c.OutputReportByteLength, c.FeatureReportByteLength))
    }).collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join("\r\n")
}

mod battery;
pub use battery::read_battery;

pub(crate) fn node_metadata(interface_path: &str) -> (Option<String>, Option<String>) {
    let mut buf = [0u16; 260];
    let mut size = size_of_val(&buf) as u32;
    let mut prop_type = DEVPROPTYPE::default();
    // SAFETY: Reads UTF-16 device instance ID of the HID interface into stack buffer `buf`.
    let status = unsafe {
        CM_Get_Device_Interface_PropertyW(
            &HSTRING::from(interface_path),
            &DEVPKEY_Device_InstanceId,
            &mut prop_type,
            Some(buf.as_mut_ptr().cast()),
            &mut size,
            0,
        )
    };
    if status != CR_SUCCESS || prop_type != DEVPROP_TYPE_STRING {
        return (None, None);
    }
    let Some(instance_id) = strings(&buf[..(size as usize / 2).min(buf.len())]).into_iter().next() else {
        return (None, None);
    };

    let mut node = 0u32;
    // SAFETY: Passes NUL-terminated HSTRING instance ID to locate the present DevNode.
    if unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from(&instance_id), CM_LOCATE_DEVNODE_NORMAL) } != CR_SUCCESS {
        return (Some(instance_id), None);
    }

    let mut guid = GUID::zeroed();
    let mut guid_size = size_of::<GUID>() as u32;
    let mut guid_type = DEVPROPTYPE::default();
    // SAFETY: Reads 16-byte GUID property DEVPKEY_Device_ContainerId into `guid`.
    let container_id = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_ContainerId,
            &mut guid_type,
            Some((&raw mut guid).cast()),
            &mut guid_size,
            0,
        )
    };
    let container_id = (container_id == CR_SUCCESS
        && guid_type == DEVPROP_TYPE_GUID
        && guid_size as usize == size_of::<GUID>()
        && guid != GUID::zeroed()
        // The system container is shared by unrelated internal devices.
        && guid != GUID::from_u128(0x00000000_0000_0000_ffff_ffffffffffff))
    .then(|| format!("{guid:?}"));

    (Some(instance_id), container_id)
}

pub(crate) fn battery_id(path: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let (instance, container) = node_metadata(path);
    if let Some(id) = container {
        return id;
    }
    // A USB HID transport can own several collections. Never group by a hub or bus.
    let parent = instance.as_deref().and_then(|id| property(id, &DEVPKEY_Device_Parent).into_iter().next())
        .filter(|id| id.to_ascii_uppercase().starts_with("USB\\VID_"));
    let mut hash = DefaultHasher::new();
    parent.as_deref().or(instance.as_deref()).unwrap_or(path).to_ascii_uppercase().hash(&mut hash);
    format!("hid:{:016x}", hash.finish())
}

pub(crate) struct Collection {
    pub shape: Shape,
    pub feature: u16,
    pub battery: Option<(DeviceKind, String)>,
    pub attributes: Option<(u16, u16)>,
}

pub(crate) fn inspect(path: &str) -> Option<Collection> {
    let descriptor = Descriptor::open(path)?;
    let caps = descriptor.caps;
    let shape = Shape {
        page: caps.UsagePage,
        usage: caps.Usage,
        input: caps.InputReportByteLength,
        output: caps.OutputReportByteLength,
    };
    Some(Collection {
        shape,
        feature: caps.FeatureReportByteLength,
        battery: descriptor.battery_identity(),
        attributes: descriptor.attributes(),
    })
}

/// A group of frames that is open for questions and answers.
pub struct Port {
    io: std::cell::RefCell<Option<Request>>,
    input: usize,
}

struct Request {
    file: Owned,
    event: Owned,
    op: Box<OVERLAPPED>,
    frame: Vec<u8>,
    path: String,
}

// SAFETY: Both handles are owned, and the kernel only retains pointers to stable
// allocations. Parked requests are never accessed again until their event fires.
unsafe impl Send for Request {}

// Reserve space before issuing I/O, even if several drivers stop responding.
static PARKED: [std::sync::Mutex<Option<Request>>; 16] =
    [const { std::sync::Mutex::new(None) }; 16];

fn reap(path: &str) -> bool {
    for slot in &PARKED {
        if let Ok(mut slot) = slot.try_lock() && let Some(req) = slot.as_ref() {
            // SAFETY: The request owns the event until completion.
            if unsafe { WaitForSingleObject(req.event.0, 0) } == WAIT_OBJECT_0 {
                *slot = None;
            } else if req.path == path {
                return false;
            }
        }
    }
    true
}

impl Port {
    pub fn open(path: &str, input: u16) -> Option<Self> {
        Self::with_access(path, input, GENERIC_READ.0 | GENERIC_WRITE.0)
    }

    pub(crate) fn read_only(path: &str, input: u16) -> Option<Self> {
        Self::with_access(path, input, GENERIC_READ.0)
    }

    pub(crate) fn open_feature(path: &str) -> Option<Self> {
        // Feature IOCTLs require no read/write access to the interrupt endpoints.
        Self::with_access(path, 0, 0)
    }

    fn with_access(path: &str, input: u16, access: u32) -> Option<Self> {
        if !reap(path) { return None; }
        let file = open(path, access).ok()?;
        // SAFETY: Makes an unnamed event, which `Owned` closes.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        let io = Request {
            file, event: Owned(event), op: Box::default(), frame: vec![], path: path.into(),
        };
        Some(Self { io: std::cell::RefCell::new(Some(io)), input: input.into() })
    }

    /// Send `request`, then read until `read` recognizes the answer or `wait` is over. A device that is asleep stays
    /// silent.
    pub fn ask<T>(&self, request: &[u8], wait: Duration, read: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        // SAFETY: The request owns its buffer through completion.
        let wrote = self.transfer(WRITE_WAIT, request.to_vec(), |file, frame, op| unsafe {
            WriteFile(file, Some(frame), None, Some(op))
        });
        if wrote.is_none() {
            // Some 8K receivers only accept output reports. Never retry a parked port.
            let file = self.io.borrow().as_ref()?.file.0;
            let mut sent = request.to_vec();
            // SAFETY: The buffer is live for this synchronous call.
            let set = unsafe { HidD_SetOutputReport(file, sent.as_mut_ptr().cast(), sent.len() as u32) };
            if set == 0 {
                return None;
            }
        }
        self.receive(wait, read)
    }

    pub(crate) fn ask_fresh<T>(&self, request: &[u8], wait: Duration, read: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        use windows::Win32::Devices::HumanInterfaceDevice::HidD_FlushQueue;
        let file = self.io.borrow().as_ref()?.file.0;
        // SAFETY: Only discard queued events on this worker's own collection handle.
        if unsafe { HidD_FlushQueue(file) } == 0 { return None; }
        // SAFETY: The request stays live through completion or cancellation.
        let (_, n) = self.transfer(WRITE_WAIT, request.to_vec(), |file, frame, op| unsafe {
            WriteFile(file, Some(frame), None, Some(op))
        })?;
        if n != request.len() { return None; }
        self.receive(wait, read)
    }

    fn receive<T>(&self, wait: Duration, mut read: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        let end = Instant::now() + wait;
        loop {
            let left = end.checked_duration_since(Instant::now())?;
            let frame = self.read_frame(left)?;
            if let Some(answer) = read(&frame) {
                return Some(answer);
            }
        }
    }

    pub(crate) fn read_frame(&self, wait: Duration) -> Option<Vec<u8>> {
        // SAFETY: The request owns the entire output buffer through completion.
        let (mut frame, n) = self.transfer(wait, vec![0; self.input], |file, frame, op| unsafe {
            ReadFile(file, Some(frame), None, Some(op))
        })?;
        if n > frame.len() { return None; }
        frame.truncate(n);
        Some(frame)
    }

    /// Send once, then retrieve the delayed response without repeating the command.
    pub(crate) fn feature<T, const N: usize>(
        &self, request: &[u8; N], delay: Duration, attempts: u8, parse: impl Fn(&[u8]) -> Option<T>,
    ) -> Option<T> {
        // hidclass.h: HID_IN_CTL_CODE(100) and HID_OUT_CTL_CODE(100).
        const IOCTL_HID_SET_FEATURE: u32 = 0x000B_0191;
        const IOCTL_HID_GET_FEATURE: u32 = 0x000B_0192;
        let id = *request.first()?;
        let len = u32::try_from(N).ok()?;
        // SAFETY: The request retains its input and OVERLAPPED through completion.
        self.transfer(WRITE_WAIT, request.to_vec(), |file, request, op| unsafe {
            DeviceIoControl(file, IOCTL_HID_SET_FEATURE, Some(request.as_ptr().cast()), len,
                None, 0, None, Some(op))
        })?;
        for _ in 0..attempts {
            std::thread::sleep(delay);
            let mut reply = vec![0; N];
            reply[0] = id;
            // SAFETY: HIDClass takes the report ID in the output buffer. It lives through transfer.
            let (reply, n) = self.transfer(WRITE_WAIT, reply, |file, reply, op| unsafe {
                DeviceIoControl(file, IOCTL_HID_GET_FEATURE, None, 0,
                    Some(reply.as_mut_ptr().cast()), len, None, Some(op))
            })?;
            // HIDClass can exclude the synthetic zero ID from the byte count for unnumbered features.
            let n = if id == 0 && reply[0] == 0 && n == N - 1 { N } else { n };
            if let Some(value) = parse(reply.get(..n)?) {
                return Some(value);
            }
        }
        None
    }

    fn transfer(
        &self, wait: Duration, frame: Vec<u8>,
        start: impl FnOnce(HANDLE, &mut [u8], *mut OVERLAPPED) -> Result<()>,
    ) -> Option<(Vec<u8>, usize)> {
        let mut slot = PARKED.iter().find_map(|s| s.try_lock().ok().filter(|s| s.is_none()))?;
        let mut io = self.io.borrow_mut();
        let req = io.as_mut()?;
        req.frame = frame;
        *req.op = OVERLAPPED { hEvent: req.event.0, ..Default::default() };
        let op = &raw mut *req.op;
        if let Err(e) = start(req.file.0, &mut req.frame, op) {
            if e.code() != ERROR_IO_PENDING.to_hresult() { return None; }
            let ms = wait.as_millis().min(u128::from(u32::MAX - 1)) as u32;
            // SAFETY: Even if cancellation fails, retain all kernel-visible storage
            // and both handles until the manual-reset completion event is signalled.
            unsafe {
                if WaitForSingleObject(req.event.0, ms) != WAIT_OBJECT_0 {
                    let _ = CancelIoEx(req.file.0, Some(op));
                    if WaitForSingleObject(req.event.0, 50) != WAIT_OBJECT_0 {
                        *slot = io.take();
                        return None;
                    }
                }
            }
        }
        let mut n = 0;
        // SAFETY: Completed synchronously or the event was signalled.
        unsafe { GetOverlappedResult(req.file.0, op, &mut n, false).ok()?; }
        Some((std::mem::take(&mut req.frame), n as usize))
    }
}

// ---- Device names ----

/// The kind and the name of the device `vid:pid`. A receiver usually only gives a general name ("2.4G Dongle"). Then
/// the name is taken that
/// the mouse or keyboard itself gave when it was plugged in to charge, as Windows also remembers devices that were
/// unplugged.
pub fn identity(vid: u16, pid: u16, fallback: DeviceKind) -> (DeviceKind, String) {
    let nodes: Vec<(u16, u16, String)> =
        usb_nodes().into_iter().filter_map(|id| ids(&id).map(|(v, p)| (v, p, id))).filter(|n| n.0 == vid).collect();
    let own = |pid: u16| nodes.iter().filter(move |n| n.1 == pid).map(|n| n.2.as_str());
    let kind_of = |pid: u16| {
        // The first interface of a device with several, or the very node of a device with one.
        own(pid).filter(|id| !id.contains("&MI_") || id.contains("&MI_00")).find_map(|id| boot_kind(&compatible_ids(id)))
    };
    let product = |pid: u16| own(pid).filter(|id| !id.contains("&MI_")).find_map(bus_name);

    let kind = kind_of(pid).unwrap_or(fallback);
    let others: BTreeSet<u16> = nodes.iter().map(|n| n.1).filter(|p| *p != pid).collect();
    let wired: BTreeSet<String> = others
        .into_iter()
        .filter(|p| kind_of(*p) == Some(kind))
        .filter_map(|p| model(&product(p)?))
        .collect();
    (kind, name(product(pid).as_deref(), &wired, vid, kind))
}

fn name(product: Option<&str>, wired: &BTreeSet<String>, vid: u16, kind: DeviceKind) -> String {
    if let Some(own) = product.and_then(model) {
        return own;
    }
    // When two devices of the same maker with different names were plugged in before, there is no telling which one is
    // in use.
    if let (1, Some(only)) = (wired.len(), wired.first()) {
        return only.clone();
    }
    let what = if kind == DeviceKind::Keyboard { t!("Bàn phím", "Keyboard") } else { t!("Chuột", "Mouse") };
    // The USB vendor ids of shared chips (Compx, Sonix) do not tell the brand.
    let brand = if vid == 0x373B { "ATK" } else { "2.4G" };
    format!("{what} {brand}")
}

/// The proper name within a product name, without the words for its kind. `None` when there are only general words.
pub fn model(product: &str) -> Option<String> {
    const COMMON: &[&str] = &["wireless", "mouse", "keyboard", "gaming", "usb", "device", "dual", "tri", "mode", "2.4g", "2.4ghz"];
    const OF_RECEIVER: &[&str] = &["nano", "1k", "2k", "4k", "8k"];
    let is_receiver = |w: &str| w.starts_with("dongle") || w.starts_with("receiver");
    let words: Vec<(&str, String)> = product.split_whitespace().map(|w| (w, w.to_ascii_lowercase())).collect();
    let receiver = words.iter().any(|(_, w)| is_receiver(w));
    let left: Vec<&str> = words
        .iter()
        .filter(|(_, w)| !COMMON.contains(&w.as_str()) && !is_receiver(w) && !(receiver && OF_RECEIVER.contains(&w.as_str())))
        .map(|(raw, _)| *raw)
        .collect();
    (!left.is_empty()).then(|| left.join(" "))
}

/// The boot protocol of HID: 1 is a keyboard and 2 a mouse.
fn boot_kind(compatible: &[String]) -> Option<DeviceKind> {
    compatible.iter().find_map(|id| match id.to_ascii_uppercase().strip_prefix("USB\\CLASS_03&SUBCLASS_01&PROT_")? {
        "01" => Some(DeviceKind::Keyboard),
        "02" => Some(DeviceKind::Mouse),
        _ => None,
    })
}

/// The ids of every USB device that Windows remembers, also the unplugged ones.
fn usb_nodes() -> Vec<String> {
    let usb = HSTRING::from("USB");
    let mut len = 0u32;
    // SAFETY: Only writes the number of characters needed into `len`.
    if unsafe { CM_Get_Device_ID_List_SizeW(&mut len, &usb, CM_GETIDLIST_FILTER_ENUMERATOR) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut buf = vec![0u16; len as usize];
    // SAFETY: `buf` has exactly the number of characters just asked for.
    if unsafe { CM_Get_Device_ID_ListW(&usb, &mut buf, CM_GETIDLIST_FILTER_ENUMERATOR) } != CR_SUCCESS {
        return Vec::new();
    }
    strings(&buf).into_iter().map(|id| id.to_ascii_uppercase()).collect()
}

pub(crate) fn bus_name(id: &str) -> Option<String> {
    property(id, &DEVPKEY_Device_BusReportedDeviceDesc).into_iter().next()
}

fn compatible_ids(id: &str) -> Vec<String> {
    property(id, &DEVPKEY_Device_CompatibleIds)
}

/// A property of the device `id` that is a string or a list of strings.
fn property(id: &str, key: &DEVPROPKEY) -> Vec<String> {
    let mut node = 0u32;
    // SAFETY: The device id is a string that ends with NUL and lives through the call.
    if unsafe { CM_Locate_DevNodeW(&mut node, &HSTRING::from(id), CM_LOCATE_DEVNODE_PHANTOM) } != CR_SUCCESS {
        return Vec::new();
    }
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    let mut kind = DEVPROPTYPE::default();
    // SAFETY: `size` is the real size of `buf` in bytes, and Windows writes back how many were used.
    let status = unsafe { CM_Get_DevNode_PropertyW(node, key, &mut kind, Some(buf.as_mut_ptr().cast()), &mut size, 0) };
    if status != CR_SUCCESS {
        return Vec::new();
    }
    strings(&buf[..(size as usize / 2).min(buf.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stalled_cancellation_retains_storage_until_signalled() {
        // SAFETY: Private, initially unsignalled events. No device is opened.
        let event = || unsafe { CreateEventW(None, true, false, PCWSTR::null()).unwrap() };
        let done = event();
        let io = Request {
            file: Owned(event()), event: Owned(done), op: Box::default(), frame: vec![], path: "test-stalled".into(),
        };
        let port = Port { io: std::cell::RefCell::new(Some(io)), input: 1 };
        let start = Instant::now();
        let result = port.transfer(Duration::ZERO, vec![42], |_, _, _| {
            Err(windows::core::Error::from_hresult(ERROR_IO_PENDING.to_hresult()))
        });
        assert!(result.is_none() && start.elapsed() < Duration::from_secs(2));
        assert!(port.io.borrow().is_none());
        assert!(!reap("test-stalled"));
        // SAFETY: The parked request still owns this event.
        unsafe { windows::Win32::System::Threading::SetEvent(done).unwrap() };
        assert!(reap("test-stalled"));
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn diagnostics_reject_paths_and_extra_lines() {
        assert_eq!(clean_product(" MX Keys "), "MX Keys");
        for bad in [r"USB\VID_046D\secret", "mouse\nserial", "/private"] {
            assert!(clean_product(bad).is_empty());
        }
    }

    #[test]
    #[ignore = "local descriptor scan benchmark"]
    fn descriptor_scan_cost() {
        use windows::Win32::System::{Threading::GetCurrentThread, WindowsProgramming::QueryThreadCycleTime};
        let cycles = || {
            let mut n = 0;
            // SAFETY: The pseudo-handle is valid for this thread.
            unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut n).unwrap() };
            n
        };
        for all in [false, true] {
            let mut samples = vec![];
            for _ in 0..21 {
                let start = cycles();
                for (path, _, _) in list(|vid, pid| all || matches!((vid, pid), (0x373B | 0x3554 | 0x3710, _) | (0x0C45, 0xFEFE | 0xFDFD) | (0x05AC, 0x024F) | (0x046D, 0xC500..=0xC5FF))) {
                    if let Some(d) = Descriptor::open(&path) && all { std::hint::black_box(d.has_level()); }
                }
                samples.push(cycles() - start);
            }
            samples.sort_unstable();
            println!("scan all={all} cycles median={} p90={}", samples[10], samples[18]);
        }
    }

    #[test]
    fn ids_come_from_the_path() {
        assert_eq!(ids(r"\\?\hid#vid_373b&pid_11fe&mi_01&col05#8&8e7bc29&0&0004#{4d1e55b2}"), Some((0x373B, 0x11FE)));
        assert_eq!(ids("hid#vid&0002046d&pid&b023"), Some((0x046D, 0xB023)));
        assert_eq!(ids(r"USB\VID_0C45&PID_8006\5&1"), Some((0x0C45, 0x8006)));
        assert_eq!(ids(r"\\?\hid#{00001812-0000-1000-8000-00805f9b34fb}&dev_1"), None);
        assert_eq!(ids(r"\\?\hid#vid_37"), None);
    }

    #[test]
    fn model_drops_generic_words() {
        assert_eq!(model("Wireless mouse 8k NANO dongle-L"), None);
        assert_eq!(model("2.4G Dongle"), None);
        assert_eq!(model("USB Receiver"), None);
        assert_eq!(model("ATK A9 ULTRA MAX 2.0").as_deref(), Some("ATK A9 ULTRA MAX 2.0"));
        assert_eq!(model("M87 keyboard").as_deref(), Some("M87"));
        assert_eq!(model("LAMZU Pro 1K Receiver").as_deref(), Some("LAMZU Pro"));
        assert_eq!(model("Viper 8K").as_deref(), Some("Viper 8K"));
    }

    #[test]
    fn name_prefers_the_receiver_then_the_only_wired_twin_then_the_brand() {
        let (mouse, keyboard) = (DeviceKind::Mouse, DeviceKind::Keyboard);
        assert_eq!(name(Some("AJAZZ AK980 PRO 2.4G"), &set(&["M87"]), 0x0C45, keyboard), "AJAZZ AK980 PRO");
        assert_eq!(name(Some("2.4G Dongle"), &set(&["M87"]), 0x0C45, keyboard), "M87");
        assert_eq!(name(Some("2.4G Dongle"), &set(&["M87", "X87"]), 0x0C45, keyboard), "Bàn phím 2.4G");
        assert_eq!(name(None, &set(&[]), 0x373B, mouse), "Chuột ATK");
    }

    #[test]
    fn boot_protocol_tells_mouse_from_keyboard() {
        let ids = |s: &str| vec!["USB\\COMPAT_VID_373b&Class_03&SubClass_01&Prot_02".to_string(), s.to_string()];
        assert_eq!(boot_kind(&ids("USB\\Class_03&SubClass_01&Prot_02")), Some(DeviceKind::Mouse));
        assert_eq!(boot_kind(&ids("USB\\Class_03&SubClass_01&Prot_01")), Some(DeviceKind::Keyboard));
        assert_eq!(boot_kind(&ids("USB\\Class_03")), None);
    }

    /// Asks the real Windows: a wrong call gives an empty list without any error, so it has to be tried.
    #[test]
    fn windows_lists_usb_nodes_and_their_names() {
        let nodes = usb_nodes();
        println!("{} nút USB, {} nút có tên", nodes.len(), nodes.iter().filter(|id| bus_name(id).is_some()).count());
        if !nodes.is_empty() {
            assert!(nodes.iter().any(|id| !compatible_ids(id).is_empty()));
        }
    }
}
