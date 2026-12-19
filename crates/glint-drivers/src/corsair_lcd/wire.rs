//! Reports of the LCD cap.
//! Pure functions, bytes in and out.

use jpeg_encoder::{ColorType, Encoder, EncodingError, SamplingFactor};

/// Gives the screen back. The meaning of the first two is inferred: OpenLinkHub sends all three
/// when it stops.
pub const RELEASE: [[u8; 4]; 3] = [[0x03, 0x1e, 0x01, 0x01], [0x03, 0x1d, 0x00, 0x01], FULL];
const FULL: [u8; 4] = [0x03, 0x0b, 0x40, 0x01];

const PACKET: usize = 1024;
/// Picture bytes in one packet.
pub const CHUNK: usize = 1016;
/// The packet number is one byte.
pub const MAX_JPEG: usize = 256 * CHUNK;
const QUALITY: u8 = 75;

/// Feature report for the known backlight level nearest to `percent`.
pub fn backlight(percent: u8) -> [u8; 4] {
    let level = match percent {
        0..=16 => 0x01,
        17..=49 => 0x04,
        50..=82 => 0x10,
        _ => 0x40,
    };
    [0x03, 0x0b, level, 0x01]
}

/// Feature report for a rotation in quarter turns, 0 to 3.
pub fn rotation(turns: u8) -> [u8; 4] {
    [0x03, 0x0c, turns, 0x01]
}

/// A baseline JPEG like the ones OpenLinkHub sends: 4:2:0, no JFIF header, components 1 to 3.
pub fn jpeg(rgb: &[u8], size: u16) -> Result<Vec<u8>, EncodingError> {
    const JFIF: std::ops::Range<usize> = 2..20;
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, QUALITY);
    encoder.set_sampling_factor(SamplingFactor::R_4_2_0);
    encoder.encode(rgb, size, size, ColorType::Rgb)?;
    if jpeg.get(JFIF).is_some_and(|h| h.starts_with(&[0xff, 0xe0])) {
        jpeg.drain(JFIF);
    }
    number_components_from_one(&mut jpeg);
    Ok(jpeg)
}

/// The encoder counts from 0. The numbers are in the frame header and in the scan header.
fn number_components_from_one(jpeg: &mut [u8]) {
    const FRAME: u8 = 0xc0;
    const SCAN: u8 = 0xda;
    let mut at = 2;
    while let Some(&[0xff, marker, high, low]) = jpeg.get(at..at + 4) {
        let numbers: &[usize] = match marker {
            FRAME => &[10, 13, 16],
            SCAN => &[5, 7, 9],
            _ => &[],
        };
        for number in numbers {
            if let Some(number) = jpeg.get_mut(at + number) {
                *number += 1;
            }
        }
        if marker == SCAN {
            break;
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
}

/// Splits a picture of at most [`MAX_JPEG`] bytes into output reports.
/// The last one always has the final flag. OpenLinkHub leaves it out if the chunk is full.
pub fn packets(jpeg: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    let count = jpeg.len().div_ceil(CHUNK);
    (1..)
        .zip(0..=u8::MAX)
        .zip(jpeg.chunks(CHUNK))
        .map(move |((number, index), chunk)| {
            let last = u8::from(number == count);
            let [low, high] = (chunk.len() as u16).to_le_bytes();
            let mut packet = vec![0x02, 0x05, 0x00, last, index, 0x00, low, high];
            packet.extend(chunk);
            packet.resize(PACKET, 0);
            packet
        })
}
