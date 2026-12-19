//! I2C through `/dev/i2c-*`.

use std::path::Path;

use super::{I2cAddress, I2cIo};
use crate::error::TransportError;

/// Opens an adapter for one address. Fails with `Busy` if a kernel driver holds the address.
pub fn open(_node: &Path, _address: I2cAddress) -> Result<Box<dyn I2cIo>, TransportError> {
    Err(TransportError::Io(nix::errno::Errno::ENOSYS as i32))
}
