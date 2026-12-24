//! Reports of the LCD cap.
//! Pure functions, bytes in and out.

use jpeg_encoder::{ColorType, Encoder, EncodingError, SamplingFactor};

/// Gives the screen back. The meaning of the first two is inferred: OpenLinkHub sends all three
/// when it stops.
pub const RELEASE: [[u8; 4]; 3] = [[0x03, 0x1e, 0x01, 0x01], [0x03, 0x1d, 0x00, 0x01], FULL];
/// The end of a JPEG.
const END: [u8; 2] = [0xff, 0xd9];
const FULL: [u8; 4] = [0x03, 0x0b, 0x40, 0x01];

const PACKET: usize = 1024;
/// Picture bytes in one packet.
pub const CHUNK: usize = 1016;
/// The packet number is one byte.
pub const MAX_JPEG: usize = 256 * CHUNK;
const QUALITY: u8 = 75;
/// Pixels in one independent part of a JPEG: 180 parts on a screen of 480x480.
/// Smaller parts are shared more often, but each one costs a few bytes.
pub const PART: (u16, u16) = (5 * BLOCK, BLOCK);
const BLOCK: u16 = 16;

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
/// Unlike those it has restart markers, so that [`split`] can take it apart.
pub fn jpeg(rgb: &[u8], (width, height): (u16, u16)) -> Result<Vec<u8>, EncodingError> {
    const JFIF: std::ops::Range<usize> = 2..20;
    let mut jpeg = Vec::new();
    let mut encoder = Encoder::new(&mut jpeg, QUALITY);
    encoder.set_sampling_factor(SamplingFactor::R_4_2_0);
    encoder.set_restart_interval(PART.0 / BLOCK);
    encoder.encode(rgb, width, height, ColorType::Rgb)?;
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

/// The headers of a JPEG from [`jpeg`], and its parts without the markers between them.
pub fn split(jpeg: &[u8]) -> Option<(&[u8], Vec<&[u8]>)> {
    const SCAN: u8 = 0xda;
    let mut at = 2;
    loop {
        let &[0xff, marker, high, low] = jpeg.get(at..at + 4)? else {
            return None;
        };
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
        if marker == SCAN {
            break;
        }
    }
    let (header, scan) = jpeg.split_at_checked(at)?;
    let scan = scan.strip_suffix(&END)?;
    // Inside of a part 0 follows every 0xff.
    let (mut parts, mut start) = (Vec::new(), 0);
    for (i, pair) in scan.windows(2).enumerate() {
        if let [0xff, 0xd0..=0xd7] = pair {
            parts.push(scan.get(start..i)?);
            start = i + 2;
        }
    }
    parts.push(scan.get(start..)?);
    Some((header, parts))
}

/// The opposite of [`split`].
pub fn join(header: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len() + 2).sum();
    let mut jpeg = Vec::with_capacity(header.len() + length);
    jpeg.extend(header);
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            jpeg.extend([0xff, 0xd0 + ((i - 1) % 8) as u8]);
        }
        jpeg.extend(*part);
    }
    jpeg.extend(END);
    jpeg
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
