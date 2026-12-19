//! Pictures as the panel stores them: RGB565, animations with runs of equal pixels packed.

use std::time::Duration;

use glint_core::device::Upload;
use glint_core::{DeviceError, Frame};

use super::wire::{self, Packet};

pub const SIZE: (u16, u16) = (320, 170);
/// The limits of aorus-rtx30-lcd. The space on the panel is not known.
const MAX_FRAMES: usize = 255;
const MAX_DATA: usize = 4 << 20;
/// Most pixels in one run.
const RUN: usize = 0x7fff;
const RAW: u16 = 1;
const PACKED: u16 = 3;

/// One frame is a still picture, more are an animation with the same delay for each.
pub fn encode(frames: &[Frame], delay: Duration) -> Result<Upload, DeviceError> {
    let refuse = |problem: String| Err(DeviceError::Invalid(problem));
    if !(1..=MAX_FRAMES).contains(&frames.len()) {
        let count = frames.len();
        return refuse(format!("{count} frames, the panel takes 1 to {MAX_FRAMES}"));
    }
    let length = usize::from(SIZE.0) * usize::from(SIZE.1) * 3;
    if frames.iter().any(|f| f.rgb.len() != length) {
        return refuse(format!("the panel has {}x{} pixels", SIZE.0, SIZE.1));
    }
    let still = frames.len() == 1;
    let blobs: Vec<_> = frames
        .iter()
        .map(|frame| {
            let pixels = pixels(frame);
            if still {
                pixels.iter().flat_map(|p| p.to_le_bytes()).collect()
            } else {
                pack(&pixels)
            }
        })
        .collect();
    let data = container(&blobs, if still { RAW } else { PACKED });
    if data.len() > MAX_DATA {
        let size = data.len() as f64 / f64::from(1 << 20);
        return refuse(format!(
            "{size:.1} MiB on the panel, at most {} fit. Use fewer frames or calmer ones",
            MAX_DATA >> 20
        ));
    }
    // If the panel loses count, it takes a page for a command.
    if data.chunks(256).any(wire::is_command) || wire::holds_bootloader(&data) {
        return refuse("this picture contains a command of the panel, change it a little".into());
    }
    Ok(Upload {
        data,
        frames: if still { 0 } else { frames.len() as u16 },
        delay_ms: delay.as_millis().clamp(1, 255) as u8,
    })
}

fn pixels(frame: &Frame) -> Vec<u16> {
    let (pixels, _) = frame.rgb.as_chunks::<3>();
    let pixel = |&[r, g, b]: &[u8; 3]| {
        u16::from(r >> 3) << 11 | u16::from(g >> 2) << 5 | u16::from(b >> 3)
    };
    pixels.iter().map(pixel).collect()
}

/// Same rules as the software of the vendor: a run starts at three equal pixels.
fn pack(pixels: &[u16]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = pixels;
    while !rest.is_empty() {
        let window = rest.get(..RUN).unwrap_or(rest);
        let equal = |w: &[u16]| matches!(w, [a, b, c] if a == b && b == c);
        let run = window.windows(3).position(equal);
        let run = run.filter(|_| window.len() > 3).unwrap_or(window.len());
        let (plain, run) = window.split_at(run);
        if !plain.is_empty() {
            out.extend((plain.len() as u16).to_le_bytes());
            out.extend(plain.iter().flat_map(|p| p.to_le_bytes()));
        }
        let mut length = 0;
        if let Some(color) = run.first() {
            length = run.iter().take_while(|p| *p == color).count();
            out.extend((length as u16 | 0x8000).to_le_bytes());
            out.extend(color.to_le_bytes());
        }
        rest = rest.get(plain.len() + length..).unwrap_or_default();
    }
    out
}

/// Number of frames, then place, size and format of each, then their data.
fn container(blobs: &[Vec<u8>], format: u16) -> Vec<u8> {
    let mut out = (blobs.len() as u16).to_le_bytes().to_vec();
    let mut end = 2 + 10 * blobs.len();
    for blob in blobs {
        end += blob.len();
        out.extend((end as u32 - 1).to_le_bytes());
        for value in [SIZE.0, SIZE.1, format] {
            out.extend(value.to_le_bytes());
        }
    }
    out.extend(blobs.iter().flatten());
    out
}

/// One more than needed if the data ends with a page, like the software of the vendor.
pub fn page_count(upload: &Upload) -> usize {
    upload.data.len() / 256 + 1
}

/// Filled up with zeros.
pub fn page(upload: &Upload, number: usize) -> Packet {
    let mut page = [0; 256];
    let data = upload.data.chunks(256).nth(number).unwrap_or_default();
    for (to, from) in page.iter_mut().zip(data) {
        *to = *from;
    }
    page
}

#[cfg(test)]
pub mod tests {
    use proptest::prelude::*;

    use super::*;

    /// The pixels of every frame.
    pub fn decode(data: &[u8]) -> Vec<Vec<u16>> {
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        let count = usize::from(word(0));
        let mut at = 2 + 10 * count;
        let frames = (0..count).map(|n| {
            let head = 2 + 10 * n;
            let end = usize::from(word(head)) + (usize::from(word(head + 2)) << 16) + 1;
            assert_eq!((word(head + 4), word(head + 6)), SIZE);
            let mut frame = Vec::new();
            while at < end {
                let (length, packed) = match word(head + 8) {
                    RAW => ((end - at) / 2, None),
                    PACKED => (usize::from(word(at) & 0x7fff), Some(word(at) >> 15 == 1)),
                    other => panic!("format {other}"),
                };
                at += 2 * usize::from(packed.is_some());
                if packed == Some(true) {
                    frame.extend(std::iter::repeat_n(word(at), length));
                    at += 2;
                } else {
                    frame.extend((0..length).map(|i| word(at + 2 * i)));
                    at += 2 * length;
                }
            }
            assert_eq!(at, end);
            frame
        });
        let frames = frames.collect();
        assert_eq!(at, data.len());
        frames
    }

    pub fn frame(color: impl Fn(usize) -> [u8; 3]) -> Frame {
        let count = usize::from(SIZE.0) * usize::from(SIZE.1);
        Frame {
            width: SIZE.0,
            height: SIZE.1,
            rgb: (0..count).flat_map(color).collect(),
        }
    }

    #[test]
    fn a_still_picture_is_not_packed() {
        let picture = frame(|i| [i as u8, (i >> 8) as u8, 255]);
        let upload = encode(std::slice::from_ref(&picture), Duration::ZERO).unwrap();
        assert_eq!((upload.data.len(), upload.frames), (108_812, 0));
        let head = [1, 0, 0x0b, 0xa9, 1, 0, 0x40, 1, 0xaa, 0, 1, 0];
        assert_eq!(upload.data[..12], head);
        assert_eq!(decode(&upload.data), [pixels(&picture)]);
        assert_eq!(page_count(&upload), 426);
        assert_eq!(page(&upload, 425)[12..], [0; 244]);
    }

    #[test]
    fn what_the_panel_cannot_take_is_refused() {
        let noise = frame(|i| (i as u32).wrapping_mul(2_654_435_761).to_le_bytes()[1..].try_into().unwrap());
        let error = |frames: &[Frame]| encode(frames, Duration::ZERO).unwrap_err().to_string();
        assert!(error(&[]).contains("0 frames"));
        assert!(error(&vec![noise.clone(); 256]).contains("256 frames"));
        assert!(error(&vec![noise; 60]).contains("MiB"));
        assert!(error(&[Frame::solid(4, 4, glint_core::Rgb::BLACK)]).contains("320x170"));
        // `01 81` and `fe 7e` as pixels restart the panel into its bootloader.
        let pixel = |p: u16| [(p >> 11 << 3) as u8, (p >> 5 << 2) as u8, (p << 3) as u8];
        let picture = frame(|i| match i {
            100 => pixel(0x8101),
            101 => pixel(0x7efe),
            _ => [0; 3],
        });
        assert!(error(&[picture]).contains("a command"));
    }

    /// Encodes the pictures in a file made by the software of the vendor, which is not free to
    /// share. The result must be the same file.
    #[test]
    #[ignore = "needs GLINT_TEST_ANIMATION, the path of an `animation.bin`"]
    fn the_same_as_the_vendor() {
        let path = std::env::var("GLINT_TEST_ANIMATION").unwrap();
        let theirs = std::fs::read(path).unwrap();
        let frames = decode(&theirs);
        let blobs: Vec<_> = frames.iter().map(|f| pack(f)).collect();
        assert!(frames.len() > 1 && container(&blobs, PACKED) == theirs);
    }

    proptest! {
        #[test]
        fn packing_loses_nothing(runs in prop::collection::vec((0u16..4, 1usize..40_000), 1..6)) {
            let pixels: Vec<u16> = runs.iter().flat_map(|(p, n)| std::iter::repeat_n(*p, *n)).collect();
            let packed = pack(&pixels);
            let mut words = packed.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b));
            let mut back = Vec::new();
            while let Some(head) = words.next() {
                let length = usize::from(head & 0x7fff);
                prop_assert!(length > 0);
                if head >> 15 == 1 {
                    back.extend(std::iter::repeat_n(words.next().unwrap(), length));
                } else {
                    back.extend(words.by_ref().take(length));
                }
            }
            prop_assert!(back == pixels);
        }
    }
}
