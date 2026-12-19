//! HID through `/dev/hidraw*`. The only file where `unsafe` is allowed, for the feature ioctls.
#![allow(unsafe_code)]

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::fcntl::OFlag;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use super::{HidIo, Result};
use crate::error::TransportError;

/// Input reports that the kernel keeps for each open node (`HIDRAW_BUFFER_SIZE`).
const QUEUE: usize = 64;

// HIDIOCSFEATURE and HIDIOCGFEATURE of linux/hidraw.h. The length is part of the request.
nix::ioctl_readwrite_buf!(hid_set_feature, b'H', 0x06, u8);
nix::ioctl_readwrite_buf!(hid_get_feature, b'H', 0x07, u8);

/// Opens a hidraw node without blocking reads.
pub fn open(node: &Path) -> Result<Box<dyn HidIo>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(OFlag::O_NONBLOCK.bits())
        .open(node)
        .map_err(error)?;
    Ok(Box::new(Hidraw(file)))
}

/// Sorts errors of both buses by what the caller can do about them.
/// On I2C, `ENXIO` means that nothing answered at the address.
pub(super) fn error(error: impl Into<io::Error>) -> TransportError {
    let errno = error.into().raw_os_error().map(Errno::from_raw);
    match errno.unwrap_or(Errno::EIO) {
        Errno::ENODEV | Errno::ENXIO | Errno::ENOENT => TransportError::Gone,
        Errno::ETIMEDOUT => TransportError::Timeout,
        Errno::EBUSY => TransportError::Busy,
        Errno::EACCES | Errno::EPERM => TransportError::Denied,
        other => TransportError::Io(other as i32),
    }
}

struct Hidraw(File);

impl Hidraw {
    /// Waits until a report can be read. `false` if a signal came first.
    fn wait(&self, time: Duration) -> Result<bool> {
        // Round up to whole milliseconds, so that the wait is never too short.
        let time = time.saturating_add(Duration::from_micros(999));
        let time = PollTimeout::try_from(time).unwrap_or(PollTimeout::MAX);
        let mut fd = PollFd::new(self.0.as_fd(), PollFlags::POLLIN);
        match poll(std::slice::from_mut(&mut fd), time) {
            Ok(0) => Err(TransportError::Timeout),
            Ok(_) if fd.revents() == Some(PollFlags::POLLIN) => Ok(true),
            // POLLERR or POLLHUP: unplugged.
            Ok(_) => Err(TransportError::Gone),
            Err(Errno::EINTR) => Ok(false),
            Err(e) => Err(error(e)),
        }
    }
}

impl HidIo for Hidraw {
    fn write(&mut self, report: &[u8]) -> Result<()> {
        // One call is one report, so a short write cannot be continued.
        match self.0.write(report) {
            Ok(n) if n == report.len() => Ok(()),
            Ok(_) => Err(TransportError::Io(Errno::EIO as i32)),
            Err(e) => Err(error(e)),
        }
    }

    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize> {
        let start = Instant::now();
        loop {
            if !self.wait(timeout.saturating_sub(start.elapsed()))? {
                continue;
            }
            match self.0.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result.map_err(error),
            }
        }
    }

    fn set_feature(&mut self, report: &[u8]) -> Result<()> {
        let mut report = report.to_vec();
        // SAFETY: the descriptor is open, and the request carries the length of the live buffer.
        unsafe { hid_set_feature(self.0.as_raw_fd(), &mut report) }
            .map(drop)
            .map_err(error)
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize> {
        // SAFETY: as above. The kernel writes at most `buf.len()` bytes.
        let length = unsafe { hid_get_feature(self.0.as_raw_fd(), buf) }.map_err(error)?;
        Ok(usize::try_from(length).unwrap_or(0).min(buf.len()))
    }

    fn drain(&mut self) -> Result<()> {
        // Bounded, so a device that never stops talking cannot hold the thread.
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

#[cfg(test)]
mod tests {
    use std::os::fd::OwnedFd;
    use std::os::unix::net::{UnixDatagram, UnixStream};

    use super::*;

    const WAIT: Duration = Duration::from_millis(5);

    fn hidraw(end: impl Into<OwnedFd>) -> Hidraw {
        Hidraw(File::from(end.into()))
    }

    /// Like hidraw, a datagram socket keeps the limits of each report.
    fn device() -> (Hidraw, UnixDatagram) {
        let (host, device) = UnixDatagram::pair().unwrap();
        host.set_nonblocking(true).unwrap();
        device.set_nonblocking(true).unwrap();
        (hidraw(host), device)
    }

    #[test]
    fn errnos_become_what_the_caller_can_act_on() {
        use TransportError::*;
        for (errno, expected) in [
            (Errno::ENODEV, Gone),
            (Errno::ENXIO, Gone),
            (Errno::ENOENT, Gone),
            (Errno::ETIMEDOUT, Timeout),
            (Errno::EBUSY, Busy),
            (Errno::EACCES, Denied),
            (Errno::EPERM, Denied),
            (Errno::EIO, Io(5)),
            (Errno::EPIPE, Io(32)),
        ] {
            assert_eq!(error(errno), expected, "{errno}");
        }
        assert_eq!(error(io::Error::other("no errno")), Io(5));
    }

    #[test]
    fn reports_pass_whole_in_both_directions() {
        let (mut hid, device) = device();
        let mut buf = [0; 8];
        hid.write(&[0, 8, 1]).unwrap();
        assert_eq!(device.recv(&mut buf).unwrap(), 3);
        assert_eq!(buf[..3], [0, 8, 1]);
        device.send(&[7, 9]).unwrap();
        assert_eq!(hid.read(&mut buf, WAIT), Ok(2));
        assert_eq!(buf[..2], [7, 9]);
    }

    #[test]
    fn a_silent_device_times_out() {
        let (mut hid, _device) = device();
        let start = Instant::now();
        assert_eq!(hid.read(&mut [0; 8], WAIT), Err(TransportError::Timeout));
        assert!(start.elapsed() >= WAIT);
    }

    #[test]
    fn a_hang_up_is_gone_at_once() {
        let (host, device) = UnixStream::pair().unwrap();
        let mut hid = hidraw(host);
        drop(device);
        let start = Instant::now();
        let long = Duration::from_secs(60);
        assert_eq!(hid.read(&mut [0; 8], long), Err(TransportError::Gone));
        assert_eq!(hid.drain(), Err(TransportError::Gone));
        assert!(start.elapsed() < long);
    }

    #[test]
    fn drain_drops_what_is_waiting() {
        let (mut hid, device) = device();
        device.send(&[1, 1]).unwrap();
        device.send(&[2, 2]).unwrap();
        hid.drain().unwrap();
        device.send(&[3]).unwrap();
        let mut buf = [0; 8];
        assert_eq!(hid.read(&mut buf, WAIT), Ok(1));
        assert_eq!(buf[0], 3);
    }

    #[test]
    fn failed_calls_keep_their_errno() {
        let (mut hid, _device) = device();
        let not_hidraw = TransportError::Io(Errno::ENOTTY as i32);
        assert_eq!(hid.set_feature(&[3, 1]), Err(not_hidraw.clone()));
        assert_eq!(hid.get_feature(&mut [3, 0]), Err(not_hidraw));
        let missing = open(Path::new("/nonexistent/hidraw"));
        assert_eq!(missing.err(), Some(TransportError::Gone));
    }
}
