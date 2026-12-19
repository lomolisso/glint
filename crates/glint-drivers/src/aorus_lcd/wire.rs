//! Commands of the panel.
//! Pure functions, bytes in and out. The command that saves the settings is left out on purpose,
//! because they come from glint at every start.

use std::time::Duration;

use glint_core::Rgb;
use glint_core::device::{Overlay, PanelStats, Upload};

use super::picture::page_count;

/// Every command has this size.
pub type Packet = [u8; 256];

/// Three with live values, the stored picture, text and animation, and a clock.
pub const LAYOUTS: [u8; 7] = [1, 2, 3, PICTURE, 5, ANIMATION, 7];
pub const STORED: [u8; 3] = [PICTURE, 5, ANIMATION];
pub const PICTURE: u8 = 4;
pub const ANIMATION: u8 = 6;
/// Takes turns between the layouts that [`cycle`] names.
pub const CYCLE: u8 = 10;

/// Second to fifth byte of every command.
const MARK: [u8; 4] = [0xcb, 0x55, 0xac, 0x38];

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
    let head = [opcode].into_iter().chain(MARK);
    for (to, from) in packet.iter_mut().zip(head.chain(parameters.iter().copied())) {
        *to = from;
    }
    packet
}

pub fn power(on: bool) -> Packet {
    packet(0xe7, &[if on { 1 } else { 2 }])
}

pub fn layout(number: u8) -> Packet {
    packet(0xe5, &[number])
}

/// Which layouts take turns, and the seconds for each.
pub fn cycle(layouts: [u8; 7], interval: u8) -> Packet {
    let [a, b, c, d, e, f, g] = layouts;
    packet(0xf3, &[interval, a, b, c, d, e, f, g])
}

/// Draws the values over the stored picture or animation, or stops that. The four zeros and 320 are
/// the place of the picture itself, as the vendor's program sends it.
pub fn overlay(animation: bool, overlay: Option<Overlay>) -> Packet {
    let on = u8::from(overlay.is_some());
    let Overlay { color, x, y } = overlay.unwrap_or(Overlay {
        color: Rgb::new(255, 255, 255),
        x: 146,
        y: 64,
    });
    let kind = if animation { 1 } else { 2 };
    let ([x, x_low], [y, y_low]) = (x.to_be_bytes(), y.to_be_bytes());
    let Rgb { r, g, b } = color;
    packet(0xea, &[kind, r, g, b, 0, 0, 1, 64, x, x_low, y, y_low, on])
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

/// Begins or ends an upload.
pub fn upload(begin: bool) -> Packet {
    packet(0xf2, &[if begin { 1 } else { 2 }])
}

/// Erases the place for the picture, after which the panel waits for the pages.
pub fn upload_header(upload: &Upload) -> Packet {
    // The software of the vendor has the same places for the 30 and 40 series. Those of the 50
    // series are others.
    let (place, chip): (u32, u8) = match upload.frames {
        0 => (0x01f2_5800, 1),
        _ => (0, 2),
    };
    let [a, b, c, d] = place.to_be_bytes();
    let [p, q, r, s] = (page_count(upload) as u32).to_be_bytes();
    let [frames, frames_low] = upload.frames.to_be_bytes();
    let delay = if upload.frames == 0 { 0 } else { upload.delay_ms };
    let (_, unit, _) = erase_unit(upload);
    packet(
        0xf1,
        &[
            a, b, c, d, chip, p, q, r, s, frames, frames_low, delay, unit,
        ],
    )
}

/// Size and number of the blocks that are erased at once, and the time for each.
fn erase_unit(upload: &Upload) -> (usize, u8, Duration) {
    if upload.data.len() < 20_480 {
        (4 << 10, 1, Duration::from_millis(400))
    } else {
        (64 << 10, 2, Duration::from_secs(2))
    }
}

/// The panel cannot be asked while it erases.
pub fn erase_time(upload: &Upload) -> Duration {
    let (size, _, time) = erase_unit(upload);
    let blocks = upload.data.len().div_ceil(size);
    time * blocks as u32 + Duration::from_secs(1)
}

pub fn holds_bootloader(data: &[u8]) -> bool {
    data.windows(4).any(|w| w == BOOTLOADER)
}

/// Whether a page of data looks like a command.
pub fn is_command(page: &[u8]) -> bool {
    page.get(1..5) == Some(&MARK)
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
