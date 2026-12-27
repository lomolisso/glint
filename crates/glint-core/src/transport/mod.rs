//! Access to the buses. Drivers see only these traits.

#[cfg(unix)]
pub mod hidraw;
#[cfg(unix)]
pub mod i2cdev;

use std::time::Duration;

use crate::bus::Found;
use crate::error::TransportError;

type Result<T> = std::result::Result<T, TransportError>;

/// A HID device, with the buffer layout of hidraw: what is written starts with the report number,
/// 0 if the device has none. What is read starts with it only if the device has numbered reports.
pub trait HidIo: Send {
    fn write(&mut self, report: &[u8]) -> Result<()>;
    /// Waits for one input report and returns its length.
    fn read(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize>;
    fn set_feature(&mut self, report: &[u8]) -> Result<()>;
    /// `buf[0]` selects the report. Returns its length.
    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize>;
    /// Drops input reports that are already waiting. Sends nothing, so it is also a cheap way to
    /// notice that the device is gone.
    fn drain(&mut self) -> Result<()>;
    /// Waits as the protocol demands. Tests record it instead.
    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// One chip on an I2C bus. The address is fixed when the transport is opened,
/// so a driver cannot reach any other chip.
pub trait I2cIo: Send {
    fn read_byte(&mut self, register: u8) -> Result<u8>;
    fn write_byte(&mut self, register: u8, value: u8) -> Result<()>;
    /// SMBus block write, at most 32 bytes.
    fn write_block(&mut self, register: u8, data: &[u8]) -> Result<()>;
    /// One raw message, without register or length byte.
    fn write(&mut self, data: &[u8]) -> Result<()>;
    /// One raw message that fills `buf`.
    fn read(&mut self, buf: &mut [u8]) -> Result<()>;
    fn pause(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// The kind of I2C bus, which decides what is denied on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum I2cBus {
    /// The bus with the memory modules.
    Smbus,
    /// An adapter of a graphics card. May also carry a monitor.
    Gpu,
}

/// An address that passed the deny list. No data file can get around it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct I2cAddress {
    bus: I2cBus,
    address: u8,
}

impl I2cAddress {
    pub fn new(bus: I2cBus, address: u8) -> Result<Self> {
        let denied = match bus {
            // SPD page and write protection, power controllers, SPD contents.
            I2cBus::Smbus => matches!(address, 0x30..=0x37 | 0x48..=0x57),
            // Monitor control and identification (DDC/CI, EDID).
            I2cBus::Gpu => matches!(address, 0x30 | 0x37 | 0x50..=0x57),
        };
        if denied || !(0x08..=0x77).contains(&address) {
            return Err(TransportError::Denied);
        }
        Ok(Self { bus, address })
    }

    pub fn get(self) -> u8 {
        self.address
    }

    pub fn bus(self) -> I2cBus {
        self.bus
    }
}

/// An open transport.
pub enum Io {
    Hid(Box<dyn HidIo>),
    I2c(Box<dyn I2cIo>),
}

/// Opens the real device. `address` is set for devices on I2C and must have been checked for the
/// bus the device is on.
pub fn open(found: &Found, address: Option<I2cAddress>) -> Result<Io> {
    if found.i2c_bus() != address.map(I2cAddress::bus) {
        return Err(TransportError::Denied);
    }
    match (found, address) {
        (Found::Hid { node, .. }, None) => open_hid(node).map(Io::Hid),
        (Found::GpuI2c { node, .. } | Found::Memory { node, .. }, Some(address)) => {
            open_i2c(node, address).map(Io::I2c)
        }
        _ => Err(TransportError::Denied),
    }
}

#[cfg(unix)]
fn open_hid(node: &std::path::Path) -> Result<Box<dyn HidIo>> {
    hidraw::open(node)
}

#[cfg(unix)]
fn open_i2c(node: &std::path::Path, address: I2cAddress) -> Result<Box<dyn I2cIo>> {
    i2cdev::open(node, address)
}

#[cfg(windows)]
fn open_hid(node: &std::path::Path) -> Result<Box<dyn HidIo>> {
    crate::windows::hid::open(node)
}

/// Graphics card adapters go through NVAPI, the memory bus through PawnIO. Discovery names the
/// node after the way to reach it.
#[cfg(windows)]
fn open_i2c(node: &std::path::Path, address: I2cAddress) -> Result<Box<dyn I2cIo>> {
    match address.bus() {
        I2cBus::Gpu => crate::windows::nvapi::open(node, address),
        I2cBus::Smbus => crate::windows::pawnio::open_smbus(node, address),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dangerous_addresses_are_denied() {
        for address in (0x30..=0x37)
            .chain(0x48..=0x57)
            .chain([0x00, 0x07, 0x78, 0xff])
        {
            assert_eq!(
                I2cAddress::new(I2cBus::Smbus, address),
                Err(TransportError::Denied),
                "{address:#x}"
            );
        }
        for address in (0x50..=0x57).chain([0x30, 0x37]) {
            assert!(
                I2cAddress::new(I2cBus::Gpu, address).is_err(),
                "{address:#x}"
            );
        }
    }

    #[test]
    fn an_address_for_another_bus_is_not_opened() {
        let module = Found::Memory {
            node: "/nonexistent".into(),
            spd_address: 0x50,
            part: "X".into(),
        };
        let gpu = I2cAddress::new(I2cBus::Gpu, 0x48).unwrap();
        assert_eq!(open(&module, Some(gpu)).err(), Some(TransportError::Denied));
        assert_eq!(open(&module, None).err(), Some(TransportError::Denied));
    }

    #[test]
    fn lighting_addresses_are_allowed() {
        for address in 0x18..=0x1f {
            assert_eq!(
                I2cAddress::new(I2cBus::Smbus, address).unwrap().get(),
                address
            );
        }
        for address in [0x61, 0x71] {
            assert!(I2cAddress::new(I2cBus::Gpu, address).is_ok());
        }
    }
}
