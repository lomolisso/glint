//! Registers and color blocks of the memory lighting controller.
//! Pure functions, bytes in and out.

use glint_core::Rgb;

/// Information block, one byte per read.
pub const INFO_DATA: u8 = 0x40;
pub const INFO_CHECKSUM: u8 = 0x42;
pub const ID_A: u8 = 0x43;
pub const ID_B: u8 = 0x44;
/// Writing 0 selects the information block.
pub const SELECT_INFO: u8 = 0x61;
/// Writing 0 starts reading at the first byte.
pub const START: u8 = 0x21;
/// The first and second block of a color packet.
pub const COLORS: [u8; 2] = [0x31, 0x32];

/// The most an SMBus block holds.
pub const BLOCK: usize = 32;

const CORSAIR: u16 = 0x1b1c;
/// Older firmware does not take direct colors.
const MIN_PROTOCOL: u8 = 4;

/// One access to the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access<'a> {
    Read(u8),
    Write(u8, u8),
    Block(u8, &'a [u8]),
}

impl Access<'_> {
    /// Everything else may change stored settings (0x82) or stop the module's firmware (0x23).
    pub fn allowed(self) -> bool {
        match self {
            Self::Read(register) => matches!(register, 0x30 | 0x40 | 0x42..=0x44),
            Self::Write(register, value) => matches!(register, 0x21 | 0x61) && value == 0,
            Self::Block(register, data) => {
                matches!(register, 0x31 | 0x32) && (1..=BLOCK).contains(&data.len())
            }
        }
    }
}

/// CRC-8 with polynomial 0x07, starting at 0.
pub fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| {
            (crc << 1) ^ if crc & 0x80 == 0 { 0 } else { 0x07 }
        })
    })
}

/// LED count, colors and checksum. `reversed` sends the last LED first.
pub fn packet(leds: &[Rgb], reversed: bool) -> Vec<u8> {
    let mut colors: Vec<_> = leds.iter().map(|c| [c.r, c.g, c.b]).collect();
    if reversed {
        colors.reverse();
    }
    let mut packet = vec![leds.len() as u8];
    packet.extend(colors.as_flattened());
    packet.push(crc8(&packet));
    packet
}

/// Whether registers [`ID_A`] and [`ID_B`] belong to a lighting controller.
pub fn is_controller(ids: [u8; 2]) -> bool {
    matches!(ids, [0x1a..=0x1c, 0x01 | 0x03 | 0x04])
}

/// Checks the information block and returns the firmware version. `Err` says why the module must
/// be left alone.
pub fn check_info(block: &[u8; 32], checksum: u8, product_ids: &[u16]) -> Result<String, String> {
    let expected = crc8(block);
    if checksum != expected {
        return Err(format!(
            "module information is damaged, checksum {checksum:02x} instead of {expected:02x}"
        ));
    }
    let word = |low, high| u16::from_le_bytes([low, high]);
    let vendor = word(block[0], block[1]);
    let product = word(block[2], block[3]);
    if vendor != CORSAIR || !product_ids.contains(&product) {
        return Err(format!("unknown module {vendor:04x}:{product:04x}"));
    }
    let protocol = block[28];
    if protocol < MIN_PROTOCOL {
        return Err(format!(
            "module protocol {protocol} has no direct colors, {MIN_PROTOCOL} or later is needed"
        ));
    }
    let build = word(block[10], block[11]);
    Ok(format!("{}.{}.{build}", block[9], block[8]))
}
