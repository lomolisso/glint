//! HID through `/dev/hidraw*`. The only file where `unsafe` is allowed, for the feature ioctls.
#![allow(unsafe_code)]

use std::path::Path;

use super::HidIo;
use crate::error::TransportError;

/// Opens a hidraw node without blocking reads.
pub fn open(_node: &Path) -> Result<Box<dyn HidIo>, TransportError> {
    Err(TransportError::Io(nix::errno::Errno::ENOSYS as i32))
}
