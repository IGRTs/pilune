//! One outstanding directory notification per watch. A filesystem may finish
//! cancellation after its watcher has stopped.

use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::sync::Mutex;
use windows::Win32::{
    Foundation::{ERROR_IO_INCOMPLETE, HANDLE, WAIT_OBJECT_0},
    Storage::FileSystem::*,
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Threading::{CreateEventW, ResetEvent, WaitForSingleObject},
    },
};

struct Request {
    dir: File,
    event: OwnedHandle,
    op: Box<OVERLAPPED>,
    buf: Box<[u32]>,
}

// SAFETY: The only embedded handle belongs to event. Moving the owner leaves
// both kernel pointers stable. Parked requests are only polled by event.
unsafe impl Send for Request {}

static PARKED: Mutex<Vec<Request>> = Mutex::new(Vec::new());

impl Request {
    fn signaled(&self, ms: u32) -> bool {
        // SAFETY: The private manual-reset event stays open throughout the wait.
        unsafe { WaitForSingleObject(HANDLE(self.event.as_raw_handle()), ms) == WAIT_OBJECT_0 }
    }
}

pub(crate) struct Changes {
    request: Option<Request>,
    pending: bool,
}

impl Changes {
    pub(crate) fn new(dir: File, words: usize) -> io::Result<Self> {
        let mut parked = PARKED.lock().unwrap();
        parked.retain(|r| !r.signaled(0));
        if parked.len() >= 64 {
            return Err(io::ErrorKind::TimedOut.into());
        }
        drop(parked);
        // SAFETY: Take sole ownership of a new unnamed event.
        let event = unsafe { OwnedHandle::from_raw_handle(CreateEventW(None, true, false, None)?.0) };
        let request = Request { dir, event, op: Box::default(), buf: vec![0; words].into_boxed_slice() };
        Ok(Self { request: Some(request), pending: false })
    }

    pub(crate) fn event(&self) -> HANDLE {
        HANDLE(self.request.as_ref().unwrap().event.as_raw_handle())
    }

    pub(crate) fn arm(&mut self, subtree: bool) -> io::Result<()> {
        if self.pending {
            return Ok(());
        }
        let event = self.event();
        let r = self.request.as_mut().unwrap();
        let mut filter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_SIZE;
        if subtree {
            filter |= FILE_NOTIFY_CHANGE_DIR_NAME;
        }
        *r.op = OVERLAPPED { hEvent: event, ..Default::default() };
        // SAFETY: Both allocations stay fixed and owned until completion, including on drop.
        unsafe {
            ResetEvent(event)?;
            ReadDirectoryChangesW(
                HANDLE(r.dir.as_raw_handle()),
                r.buf.as_mut_ptr().cast(),
                size_of_val(&*r.buf) as u32,
                subtree,
                filter,
                None,
                Some(&mut *r.op),
                None,
            )?;
        }
        self.pending = true;
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> io::Result<&[u32]> {
        let r = self.request.as_ref().unwrap();
        let mut count = 0;
        // SAFETY: Never expose the buffer while the operation is incomplete.
        let result = unsafe { GetOverlappedResult(HANDLE(r.dir.as_raw_handle()), &*r.op, &mut count, false) };
        if !matches!(&result, Err(e) if e.code() == ERROR_IO_INCOMPLETE.to_hresult()) {
            self.pending = false;
        }
        result?;
        Ok(&r.buf[..(count as usize).div_ceil(4)])
    }
}

impl Drop for Changes {
    fn drop(&mut self) {
        if self.pending {
            let r = self.request.take().unwrap();
            // SAFETY: The operation belongs to this directory and remains allocated until signaled.
            unsafe { let _ = CancelIoEx(HANDLE(r.dir.as_raw_handle()), Some(&*r.op)); }
            if !r.signaled(50) {
                PARKED.lock().unwrap().push(r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use windows::Win32::System::Threading::SetEvent;

    #[test]
    fn late_completion_keeps_its_storage_until_signaled() {
        // No real request: cancellation cannot signal this private event.
        let open = || Changes::new(File::open("NUL").unwrap(), 1024).unwrap();
        let mut watch = open();
        let event = watch.event();
        watch.pending = true;
        let start = Instant::now();
        drop(watch);
        assert!(start.elapsed() < Duration::from_secs(1));
        let retained = || PARKED.lock().unwrap().iter().any(|r| r.event.as_raw_handle() == event.0);
        assert!(retained());
        // SAFETY: The parked entry still owns the unsignaled event.
        unsafe { SetEvent(event).unwrap() };
        drop(open());
        assert!(!retained());
    }
}
