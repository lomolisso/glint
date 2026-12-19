//! Reports of the board.
//! Pure functions, bytes in and out.

use glint_core::Rgb;

use super::{Header, Params};

/// Feature report with the settings of every zone.
pub const STATE: u8 = 0x52;
pub const STATE_LEN: usize = 185;
/// Anything but 0 here makes the board write its flash.
pub const SAVE_FLAG: usize = 184;
/// Effect of the onboard zone, which decides whether the board is in direct mode.
pub const MASTER_EFFECT: usize = 74;

/// Feature report with the colors of one packet.
pub const COLORS: u8 = 0x53;
pub const COLORS_LEN: usize = 725;

const STATIC: u8 = 0x01;
pub const DIRECT: u8 = 0x25;

/// Packet with the onboard LEDs and the 12 V header.
const BOARD: [u8; 2] = [6, 0];

impl Header {
    const ALL: [Header; 3] = [Header::Jrainbow1, Header::Jrainbow2, Header::Jrainbow3];

    pub fn max_leds(self) -> u8 {
        match self {
            Header::Jrainbow1 => 200,
            Header::Jrainbow2 | Header::Jrainbow3 => 240,
        }
    }

    fn packet(self) -> [u8; 2] {
        match self {
            Header::Jrainbow1 => [4, 0],
            Header::Jrainbow2 => [4, 1],
            Header::Jrainbow3 => [5, 0],
        }
    }
}

/// `level` is speed and brightness, `sync` the zones that follow this one.
fn zone(effect: u8, level: u8, sync: u8) -> [u8; 10] {
    [effect, 0, 0, 0, level, 0, 0, 0, sync, 0]
}

/// Turns on direct mode with a separate color packet for each of `headers`.
pub fn direct_mode(headers: &[Header]) -> Vec<u8> {
    let mut report = vec![STATE];
    report.extend(zone(STATIC, 0x08, 0x80)); // JRGB1
    report.extend(zone(STATIC, 0x2a, 0x80)); // JPIPE1
    report.extend(zone(STATIC, 0x2a, 0x80)); // JPIPE2
    for header in Header::ALL {
        let (sync, unused_count) = match header {
            Header::Jrainbow1 | Header::Jrainbow2 => (0x80, 40),
            Header::Jrainbow3 => (0x82, 120),
        };
        let (effect, count) = if headers.contains(&header) {
            (DIRECT, header.max_leds())
        } else {
            (STATIC, unused_count)
        };
        report.extend(zone(effect, 0x29, sync));
        report.push(count);
    }
    report.extend(zone(STATIC, 0x28, 0x80)); // JCORSAIR outer
    report.extend(zone(DIRECT, 0xa9, 0xb1)); // onboard LED 0, the master
    for _ in 1..10 {
        report.extend(zone(STATIC, 0x28, 0x80)); // other onboard LEDs
    }
    report.extend(zone(STATIC, 0x2a, 0x80)); // JRGB2
    report.push(0); // save flag
    report
}

/// The reports of one frame. `leds` holds all zones in the order of [`Params::zones`].
pub fn frame(params: &Params, leds: &[Rgb]) -> Vec<Vec<u8>> {
    let mut leds = leds.iter().copied();
    let mut reports = Vec::new();
    for header in &params.headers {
        let part = leds.by_ref().take(header.max_leds().into());
        reports.push(colors(header.packet(), part));
    }
    let mut board: Vec<_> = leds.by_ref().take(params.onboard_leds.into()).collect();
    if let Some(slot) = params.jrgb_slot {
        board.resize(slot.into(), Rgb::BLACK);
        board.extend(leds);
    }
    reports.push(colors(BOARD, board));
    reports
}

fn colors([h1, h2]: [u8; 2], leds: impl IntoIterator<Item = Rgb>) -> Vec<u8> {
    let mut report = vec![COLORS, DIRECT, h1, h2, 0];
    report.extend(leds.into_iter().flat_map(|c| [c.r, c.g, c.b]));
    report.resize(COLORS_LEN, 0);
    report
}
