//! The source for the Recycle Bin: asks every 30 seconds with `SHQueryRecycleBinW`, opens it, and empties exactly the
//! list that was captured.

use pilune_core::t;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

// After emptying it, the next successful reading has to be sent even when the number of items is the same.
static GENERATION: AtomicU64 = AtomicU64::new(0);

use pilune_core::msg::{Emit, Event};
use pilune_core::widget::Data as WidgetData;
use pilune_core::widget::machine::{BinInfo, Data};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOFX_EARLYFAILURE,
    FOLDERID_RecycleBinFolder, FileOperation, IEnumShellItems, IFileOperation, ILFree, ILGetSize,
    IShellItem, KF_FLAG_DEFAULT, SHGetIDListFromObject, SHGetKnownFolderItem, SHQUERYRBINFO,
    SHQueryRecycleBinW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use super::{Ctx, Source};
use crate::worker::{self, PollHandle, Worker};

/// 15 beats × 2 seconds = 30 seconds.
const EVERY_TICKS: u32 = 15;



#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinCleanOutcome {
    Cleaned,
    Changed,
    Failed,
}

struct BinSource {
    _poll: PollHandle,
}

impl Source for BinSource {}

pub(super) fn start(ctx: &Ctx) -> Box<dyn Source> {
    let emit = ctx.emit.clone();
    let mut last: Option<BinInfo> = None;
    let mut generation = GENERATION.load(Ordering::Relaxed);
    let poll = ctx.worker.every(EVERY_TICKS, move || {
        let current = GENERATION.load(Ordering::Relaxed);
        if current != generation {
            last = None;
            generation = current;
        }
        if let Some(info) = displayed_bin()
            && last.as_ref() != Some(&info)
        {
            last = Some(info.clone());
            emit(Event::Widget(WidgetData::Machine(Data::Bin(info))));
        }
    });
    Box::new(BinSource { _poll: poll })
}

pub(super) fn open() {
    worker::aside(|| {
        // SAFETY: Fixed UTF-16 strings that end with NUL are valid through the call that opens the Recycle Bin.
        unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                w!("shell:RecycleBinFolder"),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    });
}

fn displayed_bin() -> Option<BinInfo> {
    let mut info = read_bin()?;
    let snapshot = snapshot_bin()?;
    if snapshot.len() as u64 != info.items {
        return None;
    }
    info.snapshot = Arc::new(snapshot);
    Some(info)
}

pub(super) fn empty(expected: Arc<Vec<Vec<u8>>>, worker: &Worker, emit: Emit) {
    worker.slow(move || {
        if clean_bin_matching(&expected) != BinCleanOutcome::Cleaned {
            emit(Event::Say(t!("Không dọn được Thùng rác. Hãy kiểm tra lại danh sách và xác nhận lại", "Could not empty Recycle Bin. Review and confirm again").into()));
        }
        if let Some(info) = displayed_bin() {
            emit(Event::Widget(WidgetData::Machine(Data::Bin(info))));
        }
        GENERATION.fetch_add(1, Ordering::Relaxed);
    });
}

/// List every item in the Recycle Bin with its raw PIDL as its identity.
/// The calling thread has to have set up COM as STA.
fn enumerate_bin_items(drive: Option<&str>) -> Option<Vec<(Vec<u8>, IShellItem)>> {
    // SAFETY: COM is set up as STA on the current thread, and FOLDERID_RecycleBinFolder is only opened for reading.
    let enumerator: IEnumShellItems = unsafe {
        let folder: IShellItem =
            SHGetKnownFolderItem(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT, None).ok()?;
        folder.BindToHandler(None, &BHID_EnumItems).ok()?
    };

    let mut entries = Vec::new();
    let mut batch: [Option<IShellItem>; 32] = std::array::from_fn(|_| None);
    loop {
        let mut fetched = 0u32;
        // SAFETY: `enumerator` is valid on the current COM thread, and every item is taken out of `batch`.
        unsafe { enumerator.Next(&mut batch, Some(&mut fetched)) }.ok()?;
        if fetched == 0 {
            break;
        }
        for slot in batch.iter_mut().take(fetched as usize) {
            let Some(item) = slot.take() else {
                continue;
            };
            // SAFETY: `item` is valid, and the PIDL that the Shell allocated is copied and then freed at once with
            // `ILFree`.
            let bytes = unsafe {
                let pidl = SHGetIDListFromObject(&item).ok()?;
                if pidl.is_null() {
                    return None;
                }
                let len = ILGetSize(Some(pidl)) as usize;
                let out = if len > 0 {
                    Some(std::slice::from_raw_parts(pidl.cast::<u8>(), len).to_vec())
                } else {
                    None
                };
                ILFree(Some(pidl));
                out?
            };
            if let Some(letter) = drive {
                // SAFETY: The item owns its PIDL. Free the copied Shell display name on all paths.
                let path = unsafe {
                    let raw = item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH).ok()?;
                    let path = raw.to_string().ok();
                    windows::Win32::System::Com::CoTaskMemFree(Some(raw.0.cast()));
                    path?
                };
                if !path.get(..2).is_some_and(|s| s.eq_ignore_ascii_case(letter))
                    || !path.get(2..).is_some_and(|s| s.starts_with('\\')) { continue; }
            }
            entries.push((bytes, item));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Some(entries)
}

pub(crate) fn snapshot_bin() -> Option<Vec<Vec<u8>>> { drive_snapshot(None) }

pub(crate) fn drive_snapshot(drive: Option<&str>) -> Option<Vec<Vec<u8>>> {
    let _com = crate::icons::ComGuard::init();
    Some(enumerate_bin_items(drive)?.into_iter().map(|(k, _)| k).collect())
}

pub(crate) fn same_bin<'a>(before: &[Vec<u8>], now: impl Iterator<Item = &'a Vec<u8>>) -> bool {
    now.eq(before)
}

/// Compare the items in the Recycle Bin with the snapshot of the scan, and only delete those that match.
pub(crate) fn clean_bin_matching(expected: &[Vec<u8>]) -> BinCleanOutcome {
    clean_drive(expected, None)
}

pub(crate) fn clean_drive(expected: &[Vec<u8>], drive: Option<&str>) -> BinCleanOutcome {
    if expected.is_empty() {
        return BinCleanOutcome::Cleaned;
    }
    let _com = crate::icons::ComGuard::init();
    let Some(entries) = enumerate_bin_items(drive) else {
        return BinCleanOutcome::Failed;
    };
    if !same_bin(expected, entries.iter().map(|(key, _)| key)) {
        return BinCleanOutcome::Changed;
    }
    // SAFETY: COM is set up as STA, and only the `IShellItem`s that match the snapshot are queued to be deleted from
    // the Recycle Bin for good.
    unsafe {
        let Ok(op): windows::core::Result<IFileOperation> =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
        else {
            return BinCleanOutcome::Failed;
        };
        if op
            .SetOperationFlags(
                FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOFX_EARLYFAILURE,
            )
            .is_err()
        {
            return BinCleanOutcome::Failed;
        }
        for (_, item) in &entries {
            if op.DeleteItem(item, None).is_err() {
                return BinCleanOutcome::Failed;
            }
        }
        let result = op.PerformOperations();
        let aborted = op.GetAnyOperationsAborted();
        if result.is_ok() && aborted.is_ok_and(|flag| !flag.as_bool()) {
            BinCleanOutcome::Cleaned
        } else {
            BinCleanOutcome::Failed
        }
    }
}

pub(crate) fn read_bin() -> Option<BinInfo> { drive_bin(None) }

pub(crate) fn drive_bin(drive: Option<&str>) -> Option<BinInfo> {
    let root = drive.map(|d| windows::core::HSTRING::from(format!("{d}\\")));
    let path = root.as_ref().map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr()));
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // SAFETY: `cbSize` matches the struct `SHQUERYRBINFO`, and `PCWSTR::null()` asks for all drives together.
    unsafe { SHQueryRecycleBinW(path, &mut info) }.ok()?;
    Some(BinInfo { snapshot: Default::default(), items: info.i64NumItems.max(0) as u64, bytes: info.i64Size.max(0) as u64 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Đọc Thùng rác thật"]
    fn reads_recycle_bin_without_mutating() {
        assert!(read_bin().is_some(), "SHQueryRecycleBinW phải đọc được");
        assert!(snapshot_bin().is_some(), "Liệt kê mục Thùng rác phải đọc được chỉ đọc");
    }
}

#[test]
#[ignore = "Đo riêng nguồn dữ liệu khi nghỉ"]
fn perf_poll_displayed_bin() {
    let _com = crate::icons::ComGuard::init();
    crate::worker::measure_poll("Thùng rác", 2, 30, displayed_bin);
}
