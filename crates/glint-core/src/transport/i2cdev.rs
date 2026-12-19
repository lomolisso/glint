//! I2C through `/dev/i2c-*`.

use std::path::Path;

use i2cdev::core::{I2CDevice, I2CMessage, I2CTransfer};
use i2cdev::linux::{LinuxI2CDevice, LinuxI2CMessage};
use nix::errno::Errno;

use super::hidraw::error;
use super::{I2cAddress, I2cIo, Result};
use crate::error::TransportError;

/// Longest SMBus block. The crate would cut a longer one.
const MAX_BLOCK: usize = 32;
/// Longest message that the kernel accepts in `I2C_RDWR`.
const MAX_MESSAGE: usize = 8192;

/// Opens an adapter for one address. Fails with `Busy` if a kernel driver holds the address.
pub fn open(node: &Path, address: I2cAddress) -> Result<Box<dyn I2cIo>> {
    // `new` sets the address with `I2C_SLAVE`, which makes that check. `I2C_RDWR` does not.
    let chip = LinuxI2CDevice::new(node, address.get().into()).map_err(error)?;
    Ok(Box::new(Chip(chip)))
}

fn limit(length: usize, max: usize) -> Result<()> {
    if length > max {
        return Err(TransportError::Io(Errno::EMSGSIZE as i32));
    }
    Ok(())
}

struct Chip(LinuxI2CDevice);

impl Chip {
    /// One `I2C_RDWR` call with one message, to the address given to `open`.
    fn transfer(&mut self, message: LinuxI2CMessage<'_>) -> Result<()> {
        match self.0.transfer(&mut [message]).map_err(error)? {
            1 => Ok(()),
            _ => Err(TransportError::Io(Errno::EIO as i32)),
        }
    }
}

impl I2cIo for Chip {
    fn read_byte(&mut self, register: u8) -> Result<u8> {
        self.0.smbus_read_byte_data(register).map_err(error)
    }

    fn write_byte(&mut self, register: u8, value: u8) -> Result<()> {
        self.0.smbus_write_byte_data(register, value).map_err(error)
    }

    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<()> {
        limit(data.len(), MAX_BLOCK)?;
        // SMBus block write: the length goes over the wire too, unlike `smbus_write_i2c_block_data`.
        self.0.smbus_write_block_data(register, data).map_err(error)
    }

    fn write(&mut self, data: &[u8]) -> Result<()> {
        limit(data.len(), MAX_MESSAGE)?;
        self.transfer(LinuxI2CMessage::write(data))
    }

    fn read(&mut self, buf: &mut [u8]) -> Result<()> {
        limit(buf.len(), MAX_MESSAGE)?;
        self.transfer(LinuxI2CMessage::read(buf))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::I2cBus;

    #[test]
    fn an_address_that_cannot_be_set_is_an_error() {
        let address = I2cAddress::new(I2cBus::Gpu, 0x71).unwrap();
        let open = |node: &str| open(Path::new(node), address).err();
        // Not an adapter, so the kernel refuses `I2C_SLAVE`.
        let refused = TransportError::Io(Errno::ENOTTY as i32);
        assert_eq!(open("/dev/null"), Some(refused));
        assert_eq!(open("/nonexistent/i2c"), Some(TransportError::Gone));
    }

    #[test]
    fn data_is_refused_instead_of_cut() {
        assert_eq!(limit(32, MAX_BLOCK), Ok(()));
        assert!(limit(33, MAX_BLOCK).is_err());
        assert_eq!(limit(8192, MAX_MESSAGE), Ok(()));
        assert!(limit(8193, MAX_MESSAGE).is_err());
    }
}
