//! Reports of the VialRGB protocol. Pure functions, bytes in and out.
//!
//! The constructors below are everything that can be sent. Commands that change keys, save or
//! start the bootloader are left to the Vial app.

use glint_core::Rgb;

/// The report number comes first, and the keyboard has none.
pub const LENGTH: usize = 33;
pub type Report = [u8; LENGTH];
/// What the keyboard answers has no report number.
pub type Answer = [u8; LENGTH - 1];

pub const VERSION: u16 = 1;
/// Shows the colors of [`colors`]. The other modes are effects of the keyboard.
pub const DIRECT: u16 = 1;
/// As many as fit in a report.
pub const COLORS: usize = 9;
/// Under the case or at its side, not under a key.
const UNDERGLOW: u8 = 2;

const SET: u8 = 7;
const GET: u8 = 8;
/// In place of the command, if the firmware does not know it.
const UNKNOWN: u8 = 0xff;

fn report(command: u8, value: u8, data: &[u8]) -> Report {
    let mut report = [0; LENGTH];
    let bytes = [0, command, value].into_iter().chain(data.iter().copied());
    for (to, from) in report.iter_mut().zip(bytes) {
        *to = from;
    }
    report
}

pub fn get_info() -> Report {
    report(GET, 0x40, &[])
}

pub fn get_mode() -> Report {
    report(GET, 0x41, &[])
}

pub fn get_count() -> Report {
    report(GET, 0x43, &[])
}

pub fn get_light(light: u16) -> Report {
    report(GET, 0x44, &light.to_le_bytes())
}

/// Changes the mode until the keyboard loses power. The firmware can also save it, but only with
/// another command.
pub fn set_mode(mode: &Mode) -> Report {
    report(SET, 0x41, &mode.0)
}

/// At most [`COLORS`], from this light on. They stay in memory.
pub fn colors(first: u16, colors: &[Rgb]) -> Report {
    let colors = colors.get(..COLORS).unwrap_or(colors);
    let mut data = first.to_le_bytes().to_vec();
    data.push(u8::try_from(colors.len()).unwrap_or(0));
    data.extend(colors.iter().flat_map(|color| hsv(*color)));
    report(SET, 0x42, &data)
}

pub enum Reply {
    /// Everything after the command.
    Data(Vec<u8>),
    Unknown,
    /// An answer to another program.
    Other,
}

pub fn reply(request: &Report, answer: &[u8]) -> Reply {
    let [_, command, value, ..] = request;
    match answer {
        [c, v, data @ ..] if (c, v) == (command, value) => Reply::Data(data.to_vec()),
        [UNKNOWN, v, ..] if v == value => Reply::Unknown,
        _ => Reply::Other,
    }
}

/// Number, speed, hue, saturation and brightness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode(pub [u8; 6]);

impl Mode {
    pub fn read(data: &[u8]) -> Option<Self> {
        data.first_chunk().copied().map(Self)
    }

    pub fn number(self) -> u16 {
        let [low, high, ..] = self.0;
        u16::from_le_bytes([low, high])
    }

    /// The colors of glint. The rest stays, in case somebody saves it with a key.
    pub fn direct(self) -> Self {
        let [_, _, rest @ ..] = self.0;
        let [low, high] = DIRECT.to_le_bytes();
        let [speed, hue, saturation, brightness] = rest;
        Self([low, high, speed, hue, saturation, brightness])
    }
}

/// Where a light is. Both go from 0 at the top left to about 224 and 64.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Light {
    pub x: u8,
    pub y: u8,
    pub underglow: bool,
}

impl Light {
    pub fn read(data: &[u8]) -> Option<Self> {
        let [x, y, flags, ..] = *data.first_chunk::<5>()?;
        Some(Self {
            x,
            y,
            underglow: flags & UNDERGLOW != 0,
        })
    }
}

/// The inverse of `hsv_to_rgb` in the firmware, which has 43 steps of hue between two of red,
/// yellow, green, cyan, blue and magenta.
fn hsv(Rgb { r, g, b }: Rgb) -> [u8; 3] {
    let [r, g, b] = [r, g, b].map(u32::from);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let range = most - least;
    if range == 0 {
        return [0, 0, byte(most)];
    }
    // The sixth of the circle, and how far the middle color is in it.
    let part = |middle: u32| (middle - least) * 255 / range;
    let (sixth, rest) = match (r, g, b) {
        _ if r == most && b == least => (0, part(g)),
        _ if g == most && b == least => (1, 255 - part(r)),
        _ if g == most && r == least => (2, part(b)),
        _ if b == most && r == least => (3, 255 - part(g)),
        _ if b == most => (4, part(r)),
        _ => (5, 255 - part(b)),
    };
    let hue = (sixth * 85 + rest / 3).div_ceil(2);
    [byte(hue), byte((range * 255 + most / 2) / most), byte(most)]
}

fn byte(value: u32) -> u8 {
    u8::try_from(value).unwrap_or(u8::MAX)
}
