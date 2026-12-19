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

/// One color for the whole card, not saved. Byte 4 is the zone, 0 for all.
pub fn color(c: Rgb) -> [u8; 8] {
    [0x40, c.r, c.g, c.b, 0, 0, 0, 0]
}
