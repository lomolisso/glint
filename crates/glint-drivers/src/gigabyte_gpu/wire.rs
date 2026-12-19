//! Packets of the graphics card lights.
//! Pure functions, bytes in and out.

use glint_core::Rgb;

/// Asks for the version. The only request that has a reply.
pub const PROBE: [u8; 8] = [0xab, 0, 0, 0, 0, 0, 0, 0];

/// The version in the reply to [`PROBE`], or `None` if this is no light controller.
/// Zeros mean a hung controller or the wrong bus. A monitor bus can echo the request byte.
pub fn version(reply: [u8; 4]) -> Option<String> {
    match reply {
        [0xab, 0xab, 0xab, 0xab] => None,
        [0xab, a, b, c] => Some(format!("{a:02x}.{b:02x}.{c:02x}")),
        _ => None,
    }
}

/// All lights together, as an area.
pub const ALL: u8 = 1;
/// The fan rings, as an area.
pub const RINGS: u8 = 2;
/// Colors in one ring.
pub const RING: usize = 8;

/// Ends the effect that an area runs by itself, or it ignores colors. Mode 1 is a fixed color, then
/// speed, brightness in percent up to 99, a flag and the area. Not saved. These are the exact bytes
/// that the vendor's program sends to this controller.
pub fn fixed_color(area: u8) -> [u8; 8] {
    [0x88, 1, 5, 99, 0, area, 0, 0]
}

/// Two neighbours of the rings. All rings count as one line, four packets for each.
pub fn ring_pair(pair: u8, a: Rgb, b: Rgb) -> [u8; 8] {
    [0xb0 + pair, 1, a.r, a.g, a.b, b.r, b.g, b.b]
}

/// The color of an area that has only one, or `None` if there is no such area.
pub fn area_color(area: u8, c: Rgb) -> Option<[u8; 8]> {
    let command = match area {
        3 => 0xbd,
        5 => 0xbc,
        6 => 0xbe,
        _ => return None,
    };
    Some([command, 0, c.r, c.g, c.b, 0, 0, 0])
}

/// One color for the whole card, not saved. Byte 4 is the zone, 0 for all.
pub fn color(c: Rgb) -> [u8; 8] {
    [0x40, c.r, c.g, c.b, 0, 0, 0, 0]
}
