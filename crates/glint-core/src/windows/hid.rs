//! HID through the HID class driver, with the buffer layout of hidraw that [`HidIo`] promises.
//!
//! Windows differs from hidraw in three ways, and this file hides them:
//! - Every report has its full length from the descriptor. Shorter writes are filled with zeros.
//! - What is read always starts with the report number, also 0 for a device without numbered
//!   reports. That 0 is removed, as hidraw does not send it.
//! - Reads are overlapped. A read that times out stays pending and is picked up by the next one,
//!   so no report is lost, and its buffer lives until the kernel is done with it.

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::time::Duration;

use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    HIDD_ATTRIBUTES, HIDP_CAPS, HIDP_STATUS_SUCCESS, HidD_FlushQueue, HidD_FreePreparsedData,
    HidD_GetAttributes, HidD_GetFeature, HidD_GetPreparsedData, HidD_SetFeature, HidP_GetCaps,
};
use windows_sys::Win32::Foundation::{
    ERROR_IO_INCOMPLETE, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE,
    INVALID_HANDLE_VALUE, WAIT_TIMEOUT,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING, ReadFile,
    WriteFile,
};
use windows_sys::Win32::System::IO::{
    CancelIoEx, GetOverlappedResult, GetOverlappedResultEx, OVERLAPPED,
};
use windows_sys::Win32::System::Threading::{CreateEventW, ResetEvent};

use super::{last_error, last_transport_error, wide};
use crate::error::TransportError;
use crate::transport::HidIo;

type Result<T> = std::result::Result<T, TransportError>;

/// A write that takes longer has failed. The kernel of Linux gives a USB write 5 seconds too.
const WRITE_TIME: Duration = Duration::from_secs(5);
/// Input reports that are dropped at most by [`HidIo::drain`].
const QUEUE: usize = 64;

/// Report lengths with the report number, and the top-level usage, from the descriptor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Caps {
    pub usage_page: u16,
    pub usage: u16,
    pub input: usize,
    pub output: usize,
    pub feature: usize,
}

/// Opens a device path from discovery, without asking the device anything.
fn create(node: &Path, access: u32, flags: u32) -> Result<OwnedHandle> {
    let path = wide(node);
    // SAFETY: the path ends with 0, the other arguments are plain values.
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            flags,
            std::ptr::null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(last_transport_error());
    }
    // SAFETY: a valid handle that nothing else owns.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

/// A handle for questions only: no reading or writing, so nothing reaches the device.
pub(crate) fn query(node: &Path) -> Result<OwnedHandle> {
    create(node, 0, 0)
}

/// Vendor and product, kept by the HID class driver.
pub(crate) fn attributes(handle: &OwnedHandle) -> Option<(u16, u16)> {
    let mut attributes = HIDD_ATTRIBUTES {
        Size: size_of::<HIDD_ATTRIBUTES>() as u32,
        VendorID: 0,
        ProductID: 0,
        VersionNumber: 0,
    };
    // SAFETY: the handle is open and the structure has its size set.
    let ok = unsafe { HidD_GetAttributes(handle.as_raw_handle(), &mut attributes) };
    ok.then_some((attributes.VendorID, attributes.ProductID))
}

/// The capabilities, from the descriptor the HID class driver parsed when the device came.
pub(crate) fn caps(handle: &OwnedHandle) -> Option<Caps> {
    let mut data = 0;
    // SAFETY: the handle is open, `data` receives a pointer that is freed below.
    if !unsafe { HidD_GetPreparsedData(handle.as_raw_handle(), &mut data) } {
        return None;
    }
    // SAFETY: an all-zero HIDP_CAPS is valid, it is only numbers.
    let mut caps: HIDP_CAPS = unsafe { std::mem::zeroed() };
    // SAFETY: `data` is valid until it is freed right after.
    let status = unsafe { HidP_GetCaps(data, &mut caps) };
    // SAFETY: freed once.
    unsafe { HidD_FreePreparsedData(data) };
    (status == HIDP_STATUS_SUCCESS).then_some(Caps {
        usage_page: caps.UsagePage,
        usage: caps.Usage,
        input: caps.InputReportByteLength.into(),
        output: caps.OutputReportByteLength.into(),
        feature: caps.FeatureReportByteLength.into(),
    })
}

/// Opens a device for reading and writing.
pub fn open(node: &Path) -> Result<Box<dyn HidIo>> {
    let handle = create(node, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_OVERLAPPED)?;
    let caps = caps(&handle).ok_or(TransportError::Io(super::last_error() as i32))?;
    Ok(Box::new(Hid {
        read: Transfer::new(caps.input)?,
        write: Transfer::new(caps.output.max(1))?,
        handle,
        caps,
        pending: false,
    }))
}

/// One overlapped transfer: its event, its state and its buffer, which must not move or go away
/// while the kernel uses them. Hence the boxes.
struct Transfer {
    overlapped: Box<OVERLAPPED>,
    event: OwnedHandle,
    buf: Box<[u8]>,
}

impl Transfer {
    fn new(length: usize) -> Result<Self> {
        // Manual reset, so that a finished transfer stays signaled until it is collected.
        // SAFETY: no name and no security attributes.
        let event = unsafe { CreateEventW(std::ptr::null(), 1, 0, std::ptr::null()) };
        if event.is_null() {
            return Err(last_transport_error());
        }
        // SAFETY: a new handle that nothing else owns.
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        Ok(Self {
            // SAFETY: an all-zero OVERLAPPED is how one starts.
            overlapped: Box::new(unsafe { std::mem::zeroed() }),
            event,
            buf: vec![0; length].into_boxed_slice(),
        })
    }

    /// Prepares the structure for the next transfer.
    fn reset(&mut self) -> *mut OVERLAPPED {
        // SAFETY: as in `new`.
        *self.overlapped = unsafe { std::mem::zeroed() };
        self.overlapped.hEvent = self.event.as_raw_handle();
        // SAFETY: the event is open.
        unsafe { ResetEvent(self.event.as_raw_handle()) };
        &mut *self.overlapped
    }
}

struct Hid {
    handle: OwnedHandle,
    caps: Caps,
    read: Transfer,
    write: Transfer,
    /// A read was started and has not been collected.
    pending: bool,
}

// SAFETY: the raw pointers inside OVERLAPPED point into boxes that move with the struct, and only
// the thread that owns the struct uses it.
unsafe impl Send for Hid {}

impl Hid {
    fn raw(&self) -> HANDLE {
        self.handle.as_raw_handle()
    }

    /// Waits for a started transfer. `Ok(None)` if the time ran out and it is still going.
    fn finish(&mut self, read: bool, time: Duration) -> Result<Option<usize>> {
        let transfer = if read {
            &mut self.read
        } else {
            &mut self.write
        };
        let mut done = 0;
        // Round up, so the wait is never too short.
        let millis = time.as_micros().div_ceil(1000);
        let millis = u32::try_from(millis).unwrap_or(u32::MAX - 1);
        // SAFETY: the handle is open and the OVERLAPPED is the one of the transfer.
        let ok = unsafe {
            GetOverlappedResultEx(
                self.handle.as_raw_handle(),
                &*transfer.overlapped,
                &mut done,
                millis,
                0,
            )
        };
        if ok != 0 {
            return Ok(Some(done as usize));
        }
        match last_error() {
            code if still_running(code) => Ok(None),
            code => Err(super::error(code)),
        }
    }

    /// Stops a started transfer and waits until the kernel lets go of its buffer.
    fn cancel(&mut self, read: bool) {
        let handle = self.raw();
        let transfer = if read {
            &mut self.read
        } else {
            &mut self.write
        };
        let mut done = 0;
        // SAFETY: the handle is open. Waiting (the last 1) makes sure the transfer is over.
        unsafe {
            CancelIoEx(handle, &*transfer.overlapped);
            GetOverlappedResult(handle, &*transfer.overlapped, &mut done, 1);
        }
    }

    /// Starts a read unless one is pending.
    fn start_read(&mut self) -> Result<()> {
        if self.pending {
            return Ok(());
        }
        let handle = self.raw();
        let length = self.read.buf.len() as u32;
        let overlapped = self.read.reset();
        // SAFETY: the buffer and the OVERLAPPED live in boxes until the read is collected or
        // cancelled.
        let ok = unsafe {
            ReadFile(
                handle,
                self.read.buf.as_mut_ptr(),
                length,
                std::ptr::null_mut(),
                overlapped,
            )
        };
        if ok == 0 && last_error() != ERROR_IO_PENDING {
            return Err(last_transport_error());
        }
        // Also when it finished at once: the event is set, and `finish` collects it.
        self.pending = true;
        Ok(())
    }
}

/// What a read returned, as hidraw returns it. Without numbered reports the report number is 0
/// and left out.
fn unframe(report: &[u8]) -> &[u8] {
    match report.split_first() {
        Some((0, rest)) => rest,
        _ => report,
    }
}

/// What `GetOverlappedResultEx` reports for a transfer that is not done yet: `WAIT_TIMEOUT` after a
/// wait, `ERROR_IO_INCOMPLETE` without one.
fn still_running(code: u32) -> bool {
    matches!(code, WAIT_TIMEOUT | ERROR_IO_INCOMPLETE)
}

/// Copies what fits of `from` to the start of `to`, and says how much that was.
fn copy(to: &mut [u8], from: &[u8]) -> usize {
    let mut n = 0;
    for (to, from) in to.iter_mut().zip(from) {
        *to = *from;
        n += 1;
    }
    n
}

impl HidIo for Hid {
    fn write(&mut self, report: &[u8]) -> Result<()> {
        if report.is_empty() || report.len() > self.write.buf.len() {
            // As hidraw, which refuses a report longer than the descriptor allows.
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32,
            ));
        }
        self.write.buf.fill(0);
        copy(&mut self.write.buf, report);
        let handle = self.raw();
        let length = self.write.buf.len() as u32;
        let overlapped = self.write.reset();
        // SAFETY: as in `start_read`. The write is collected or cancelled before returning.
        let ok = unsafe {
            WriteFile(
                handle,
                self.write.buf.as_ptr(),
                length,
                std::ptr::null_mut(),
                overlapped,
            )
        };
        if ok == 0 && last_error() != ERROR_IO_PENDING {
            return Err(last_transport_error());
        }
        match self.finish(false, WRITE_TIME) {
            Ok(Some(n)) if n == self.write.buf.len() => Ok(()),
            Ok(Some(_)) => Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_WRITE_FAULT as i32,
            )),
            Ok(None) => {
                self.cancel(false);
                Err(TransportError::Timeout)
            }
            Err(e) => {
                self.cancel(false);
                Err(e)
            }
        }
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        self.start_read()?;
        let done = match self.finish(true, timeout) {
            Ok(Some(done)) => done,
            // Still pending: the next read picks it up.
            Ok(None) => return Err(TransportError::Timeout),
            Err(e) => {
                self.cancel(true);
                self.pending = false;
                return Err(e);
            }
        };
        self.pending = false;
        let report = unframe(self.read.buf.get(..done).unwrap_or_default());
        let length = copy(buf, report);
        Ok(length)
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<()> {
        if report.is_empty() || report.len() > self.caps.feature {
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32,
            ));
        }
        let mut full = vec![0; self.caps.feature];
        copy(&mut full, report);
        // SAFETY: the buffer has the length given.
        let ok = unsafe { HidD_SetFeature(self.raw(), full.as_ptr().cast(), full.len() as u32) };
        if ok {
            Ok(())
        } else {
            Err(last_transport_error())
        }
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize> {
        let Some(&number) = buf.first() else {
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32,
            ));
        };
        if self.caps.feature == 0 {
            return Err(TransportError::Io(
                windows_sys::Win32::Foundation::ERROR_INVALID_FUNCTION as i32,
            ));
        }
        let mut full = vec![0; self.caps.feature];
        copy(&mut full, &[number]);
        // SAFETY: as above.
        let ok =
            unsafe { HidD_GetFeature(self.raw(), full.as_mut_ptr().cast(), full.len() as u32) };
        if !ok {
            return Err(last_transport_error());
        }
        let length = copy(buf, &full);
        Ok(length)
    }

    fn drain(&mut self) -> Result<()> {
        // A finished read holds a report that is waiting, so it goes too.
        if self.pending {
            self.cancel(true);
            self.pending = false;
        }
        // SAFETY: the handle is open.
        if !unsafe { HidD_FlushQueue(self.raw()) } {
            return Err(last_transport_error());
        }
        // Reports that came in the meantime, bounded as on Linux.
        for _ in 0..QUEUE {
            match self.read(&mut [0], Duration::ZERO) {
                Ok(_) => {}
                Err(TransportError::Timeout) => break,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
}

impl Drop for Hid {
    fn drop(&mut self) {
        // The kernel must be done with the buffers before they are freed.
        if self.pending {
            self.cancel(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unfinished_transfer_is_no_error() {
        assert!(still_running(WAIT_TIMEOUT));
        assert!(
            still_running(ERROR_IO_INCOMPLETE),
            "what a wait of 0 ms reports"
        );
        assert!(!still_running(ERROR_IO_PENDING + 1));
    }

    #[test]
    fn report_zero_is_left_out_like_hidraw() {
        assert_eq!(unframe(&[0, 8, 1]), [8, 1]);
        assert_eq!(
            unframe(&[3, 8, 1]),
            [3, 8, 1],
            "a numbered report keeps its number"
        );
        assert_eq!(unframe(&[]), [] as [u8; 0]);
    }

    #[test]
    fn a_missing_device_is_gone() {
        let missing =
            Path::new(r"\\?\hid#vid_0000&pid_0000#0#{4d1e55b2-f16f-11cf-88cb-001111000030}");
        assert_eq!(open(missing).err(), Some(TransportError::Gone));
    }
}
