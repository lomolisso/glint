//! Lists devices from sysfs. Opens no device node and sends nothing.

use std::io;
use std::path::Path;

use crate::bus::Found;

/// Reads `<sysfs>/class/hidraw`, `<sysfs>/class/i2c-dev` and the `spd5118` eeprom files.
/// `sysfs` is `/sys`, or a copy of it in tests.
pub fn discover(_sysfs: &Path) -> io::Result<Vec<Found>> {
    Err(io::ErrorKind::Unsupported.into())
}
