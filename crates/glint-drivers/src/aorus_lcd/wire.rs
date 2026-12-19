//! Commands of the panel.
//! Pure functions, bytes in and out. Commands that save or upload are left out on purpose:
//! they write the flash memory of the panel.

use glint_core::device::PanelStats;

/// Every command has this size.
pub type Packet = [u8; 256];

/// Layouts the panel draws by itself: three with live values and a clock.
/// 4 to 6 show uploaded pictures, and 10 takes turns between layouts that may be such pictures.
pub const BUILT_IN: [u8; 4] = [1, 2, 3, 7];

/// Restarts the panel into its bootloader, wherever it is in the traffic.
const BOOTLOADER: [u8; 4] = [0x01, 0x81, 0xfe, 0x7e];

/// Requests with a reply of 4 bytes that starts with the opcode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Query {
    Firmware = 0xd6,
    Upload = 0xd7,
    Layout = 0xde,
    Shown = 0xdf,
}

impl Query {
    pub fn packet(self) -> Packet {
        packet(self as u8, &[])
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Firmware => "firmware query",
            Self::Upload => "upload query",
            Self::Layout => "layout query",
            Self::Shown => "shown values query",
        }
    }
}

fn packet(opcode: u8, parameters: &[u8]) -> Packet {
    let mut packet = [0; 256];
    let head = [opcode, 0xcb, 0x55, 0xac, 0x38];
    for (to, from) in packet.iter_mut().zip(head.iter().chain(parameters)) {
        *to = *from;
    }
    packet
}

pub fn power(on: bool) -> Packet {
    packet(0xe7, &[if on { 1 } else { 2 }])
}

pub fn layout(number: u8) -> Packet {
    packet(0xe5, &[number])
}

/// Which values take turns, and the seconds for each.
pub fn shown(values: [bool; 8], interval: u8) -> Packet {
    let [a, b, c, d, e, f, g, h] = values.map(u8::from);
    packet(0xe1, &[a, b, c, d, e, f, g, h, interval])
}

pub fn stats(stats: &PanelStats) -> Packet {
    let [core, core_low] = stats.core_mhz.to_be_bytes();
    let [fan, fan_low] = stats.fan_rpm.to_be_bytes();
    let [memory, memory_low] = stats.memory_mhz.to_be_bytes();
    let [fps, fps_low] = stats.fps.to_be_bytes();
    let [watts, watts_low] = stats.watts.to_be_bytes();
    packet(
        0xe3,
        &[
            stats.temperature,
            core,
            core_low,
            stats.core_load,
            fan,
            fan_low,
            memory,
            memory_low,
            stats.memory_load,
            fps,
            fps_low,
            watts,
            watts_low,
        ],
    )
}

pub fn enters_bootloader(packet: &Packet) -> bool {
    packet.windows(4).any(|w| w == BOOTLOADER)
}

/// The version in the reply to [`Query::Firmware`]. Zero means there is no working panel.
pub fn version([_, version, ..]: [u8; 4]) -> Option<String> {
    (version != 0).then(|| format!("F{}.{}", version >> 4, version & 0xf))
}

/// Whether the reply to [`Query::Upload`] says that no picture is being written.
pub fn idle([_, state, ..]: [u8; 4]) -> bool {
    state == 0
}

/// The layout and whether the panel is on, from the reply to [`Query::Layout`].
pub fn parse_layout([_, number, power, _]: [u8; 4]) -> (u8, bool) {
    (number, power == 1)
}

/// The values that take turns and the interval, from the reply to [`Query::Shown`].
pub fn parse_shown([_, mask, interval, _]: [u8; 4]) -> ([bool; 8], u8) {
    (std::array::from_fn(|i| mask >> i & 1 == 1), interval)
}
