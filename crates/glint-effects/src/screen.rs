//! Pictures and animations for screens.

use std::io::Cursor;
use std::panic::catch_unwind;
use std::path::Path;
use std::time::Duration;
use std::{error, fs};

use glint_core::Frame;
use image::codecs::gif::GifDecoder;
use image::codecs::png::PngDecoder;
use image::imageops::{self, FilterType};
use image::{
    AnimationDecoder, ImageDecoder, ImageFormat, ImageReader, Limits, RgbImage, RgbaImage,
};

use crate::Error;

const MAX_FILE: u64 = 64 << 20;
/// Width and height of the file, before it is scaled.
const MAX_SIDE: u32 = 4096;
/// All frames stay in memory, 0.7 MB each on a 480x480 screen.
const MAX_FRAMES: usize = 300;
/// Memory for decoding one frame.
const MAX_ALLOC: u64 = 256 << 20;
/// Pixels of all frames before scaling, to keep loading under some ten seconds.
const MAX_PIXELS: u64 = 1 << 30;
/// For animation frames without a delay, as in OpenLinkHub.
const NO_DELAY: Duration = Duration::from_millis(100);
/// How often a still picture is sent again. It is not known how long a screen keeps one.
pub const STILL: Duration = Duration::from_secs(1);

/// A picture or animation, scaled to a screen.
#[derive(Debug)]
pub struct Clip {
    frames: Vec<(Frame, Duration)>,
}

impl Clip {
    /// Reads a PNG, also an animated one, a JPEG or a GIF. Size and number of frames are limited.
    /// The picture is stretched to the screen. Transparent parts become black.
    pub fn load(path: &Path, width: u16, height: u16) -> Result<Self, Error> {
        read(path)
            .and_then(|file| Self::decode(&file, width, height))
            .map_err(|e| Error::Invalid(format!("{}: {e}", path.display())))
    }

    /// The same for the contents of a file.
    pub fn from_bytes(file: &[u8], width: u16, height: u16) -> Result<Self, Error> {
        Self::decode(file, width, height).map_err(|e| Error::Invalid(e.to_string()))
    }

    /// Every frame, and how long it stays.
    pub fn frames(&self) -> &[(Frame, Duration)] {
        &self.frames
    }

    /// A picture that breaks a decoder is an error like any other.
    fn decode(file: &[u8], width: u16, height: u16) -> Result<Self, Box<dyn error::Error>> {
        catch_unwind(|| Self::decode_any(file, width, height))
            .unwrap_or_else(|_| Err("it breaks the decoder".into()))
    }

    fn decode_any(file: &[u8], width: u16, height: u16) -> Result<Self, Box<dyn error::Error>> {
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_SIDE);
        limits.max_image_height = Some(MAX_SIDE);
        limits.max_alloc = Some(MAX_ALLOC);

        let mut reader = ImageReader::new(Cursor::new(file)).with_guessed_format()?;
        if reader.format() == Some(ImageFormat::Png) {
            let decoder = PngDecoder::with_limits(Cursor::new(file), limits.clone())?;
            if decoder.is_apng()? {
                return Self::animated_png(decoder, width, height);
            }
        }
        if reader.format() != Some(ImageFormat::Gif) {
            reader.limits(limits);
            let picture = reader.decode()?.into_rgba8();
            let frames = vec![(scale(&picture, width, height), STILL)];
            return Ok(Self { frames });
        }

        let count = count_frames(file).ok_or("the file is incomplete")?;
        if !(1..=MAX_FRAMES).contains(&count) {
            return Err(format!("{count} frames, expected 1 to {MAX_FRAMES}").into());
        }
        let mut decoder = GifDecoder::new(Cursor::new(file))?;
        decoder.set_limits(limits)?;
        let (wide, high) = decoder.dimensions();
        if u64::from(wide) * u64::from(high) * count as u64 > MAX_PIXELS {
            return Err(format!("{count} frames of {wide}x{high} are too much to load").into());
        }
        let mut frames = Vec::with_capacity(count);
        for frame in decoder.into_frames() {
            let frame = frame?;
            let delay = match Duration::from(frame.delay()) {
                _ if count == 1 => STILL,
                Duration::ZERO => NO_DELAY,
                delay => delay,
            };
            frames.push((scale(frame.buffer(), width, height), delay));
        }
        Ok(Self { frames })
    }

    /// The file does not tell the number of its frames in time, so they are counted on the way.
    fn animated_png(
        decoder: PngDecoder<Cursor<&[u8]>>,
        width: u16,
        height: u16,
    ) -> Result<Self, Box<dyn error::Error>> {
        let (wide, high) = decoder.dimensions();
        let pixels = u64::from(wide) * u64::from(high);
        let most = MAX_FRAMES.min((MAX_PIXELS / pixels.max(1)) as usize);
        let mut frames = Vec::new();
        for frame in decoder.apng()?.into_frames() {
            if frames.len() == most {
                return Err(format!("more than {most} frames of {wide}x{high}").into());
            }
            let frame = frame?;
            let delay = match Duration::from(frame.delay()) {
                Duration::ZERO => NO_DELAY,
                delay => delay,
            };
            frames.push((scale(frame.buffer(), width, height), delay));
        }
        if let [(_, delay)] = frames.as_mut_slice() {
            *delay = STILL;
        }
        if frames.is_empty() {
            return Err("no frames".into());
        }
        Ok(Self { frames })
    }

    /// The number of the frame to show at `time` since the start, and how long it stays. Animations
    /// repeat.
    pub fn frame(&self, time: Duration) -> Option<(usize, Duration)> {
        let total: Duration = self.frames.iter().map(|(_, delay)| *delay).sum();
        let mut left = time.as_nanos().checked_rem(total.as_nanos())?;
        for (i, (_, delay)) in self.frames.iter().enumerate() {
            let delay = delay.as_nanos();
            if left < delay {
                return Some((i, Duration::from_nanos((delay - left) as u64)));
            }
            left -= delay;
        }
        None
    }
}

/// A still picture.
impl From<Frame> for Clip {
    fn from(frame: Frame) -> Self {
        let frames = vec![(frame, STILL)];
        Self { frames }
    }
}

fn read(path: &Path) -> Result<Vec<u8>, Box<dyn error::Error>> {
    let info = fs::metadata(path)?;
    if !info.is_file() {
        return Err("not a file".into());
    }
    if info.len() > MAX_FILE {
        return Err(format!("larger than {} MiB", MAX_FILE >> 20).into());
    }
    Ok(fs::read(path)?)
}

/// Counts the frames of a GIF without decoding them. `None` if the file ends too early.
fn count_frames(gif: &[u8]) -> Option<usize> {
    let color_table = |flags: u8| match flags {
        0x80.. => 6 << (flags & 7),
        _ => 0,
    };
    let mut at = 13 + color_table(*gif.get(10)?);
    let mut frames = 0;
    loop {
        match *gif.get(at)? {
            // Extension
            0x21 => at += 2,
            // Frame
            0x2c => {
                frames += 1;
                at += 11 + color_table(*gif.get(at + 9)?);
            }
            _ => return Some(frames),
        }
        // Data blocks with their length in front, up to an empty one.
        while let length @ 1.. = *gif.get(at)? {
            at += 1 + usize::from(length);
        }
        at += 1;
    }
}

/// Puts the picture on black and stretches it, with the same filter as OpenLinkHub.
fn scale(picture: &RgbaImage, width: u16, height: u16) -> Frame {
    let opaque = RgbImage::from_fn(picture.width(), picture.height(), |x, y| {
        let [r, g, b, alpha] = picture.get_pixel(x, y).0;
        let dim = |c: u8| (u16::from(c) * u16::from(alpha) / 255) as u8;
        image::Rgb([dim(r), dim(g), dim(b)])
    });
    let scaled = imageops::resize(&opaque, width.into(), height.into(), FilterType::CatmullRom);
    Frame {
        width,
        height,
        rgb: scaled.into_raw(),
    }
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use glint_core::Rgb;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, ExtendedColorType, ImageEncoder, Rgba};
    use proptest::prelude::*;

    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn solid([r, g, b, _]: [u8; 4], width: u16, height: u16) -> Frame {
        Frame::solid(width, height, Rgb::new(r, g, b))
    }

    /// An animation of single colors with delays in milliseconds.
    fn gif(frames: &[([u8; 4], u32)], size: u32) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = GifEncoder::new(&mut file);
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for (color, delay) in frames {
            let picture = RgbaImage::from_pixel(size, size, Rgba(*color));
            let delay = Delay::from_numer_denom_ms(*delay, 1);
            let frame = image::Frame::from_parts(picture, 0, 0, delay);
            encoder.encode_frame(frame).unwrap();
        }
        drop(encoder);
        file
    }

    /// Red, then green, made with `ffmpeg` at 4 frames per second.
    const ANIMATED_PNG: &[u8] = include_bytes!("animated.png");

    #[test]
    fn an_animated_png_is_an_animation() {
        let clip = Clip::from_bytes(ANIMATED_PNG, 4, 4).unwrap();
        let expected = [(solid(RED, 4, 4), ms(250)), (solid(GREEN, 4, 4), ms(250))];
        assert!(clip.frames() == expected, "{:?}", clip.frames());
        let cut = &ANIMATED_PNG[..ANIMATED_PNG.len() - 40];
        assert!(Clip::from_bytes(cut, 4, 4).is_err());
    }

    /// A picture that has the size of the screen already loses nothing.
    #[test]
    fn a_fitting_picture_stays_the_same() {
        let picture = RgbaImage::from_fn(8, 4, |x, y| Rgba([x as u8 * 31, y as u8 * 63, 5, 255]));
        let clip = Clip::from_bytes(&png(&picture), 8, 4).unwrap();
        let rgb: Vec<u8> = picture.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
        assert_eq!(clip.frames()[0].0.rgb, rgb);
    }

    fn png(picture: &RgbaImage) -> Vec<u8> {
        let mut file = Vec::new();
        image::codecs::png::PngEncoder::new(&mut file)
            .write_image(
                picture,
                picture.width(),
                picture.height(),
                ExtendedColorType::Rgba8,
            )
            .unwrap();
        file
    }

    fn error(file: &[u8]) -> String {
        Clip::decode(file, 8, 8).unwrap_err().to_string()
    }

    #[test]
    fn a_gif_plays_at_its_own_delays_and_repeats() {
        let file = gif(&[(RED, 40), (GREEN, 200), (BLUE, 0)], 6);
        let clip = Clip::decode(&file, 12, 8).unwrap();
        // The last frame has no delay and stays 100 ms, so one round takes 340 ms.
        for round in [0, 340, 340_000] {
            for (time, color, stays) in [
                (0, RED, 40),
                (39, RED, 1),
                (40, GREEN, 200),
                (239, GREEN, 1),
                (240, BLUE, 100),
                (339, BLUE, 1),
            ] {
                let (number, left) = clip.frame(ms(round + time)).unwrap();
                assert_eq!(left, ms(stays), "{round} + {time}");
                assert_eq!(clip.frames()[number].0, solid(color, 12, 8));
            }
        }
        assert!(clip.frame(Duration::MAX).is_some());
    }

    #[test]
    fn a_still_picture_is_shown_again_every_second() {
        let picture = RgbaImage::from_pixel(5, 7, Rgba(BLUE));
        for file in [png(&picture), gif(&[(BLUE, 50)], 4)] {
            let clip = Clip::decode(&file, 8, 8).unwrap();
            let expected = solid(BLUE, 8, 8);
            assert_eq!(clip.frames()[0].0, expected);
            assert_eq!(clip.frame(ms(0)), Some((0, ms(1000))));
            assert_eq!(clip.frame(ms(5000)), Some((0, ms(1000))));
        }
    }

    #[test]
    fn a_jpeg_is_read() {
        let mut file = Vec::new();
        image::codecs::jpeg::JpegEncoder::new(&mut file)
            .write_image(&[128; 16 * 16 * 3], 16, 16, ExtendedColorType::Rgb8)
            .unwrap();
        let clip = Clip::decode(&file, 8, 8).unwrap();
        assert_eq!(clip.frames[0].0, solid([128; 4], 8, 8));
    }

    #[test]
    fn transparent_parts_are_black() {
        let picture = RgbaImage::from_fn(2, 1, |x, _| Rgba([200, 100, 50, [0, 128][x as usize]]));
        let clip = Clip::decode(&png(&picture), 2, 1).unwrap();
        assert_eq!(clip.frames[0].0.rgb, [0, 0, 0, 100, 50, 25]);
    }

    #[test]
    fn too_many_frames_are_refused_before_decoding() {
        let mut frames = vec![(RED, 10); MAX_FRAMES];
        let file = gif(&frames, 1);
        assert_eq!(count_frames(&file), Some(MAX_FRAMES));
        assert_eq!(Clip::decode(&file, 1, 1).unwrap().frames.len(), MAX_FRAMES);
        frames.push((RED, 10));
        assert_eq!(error(&gif(&frames, 1)), "301 frames, expected 1 to 300");
    }

    /// The GIF only claims to be large, so the header alone decides.
    #[test]
    fn large_pictures_are_refused_before_decoding() {
        let mut file = gif(&[(RED, 10)], 1);
        let largest = png(&RgbaImage::new(MAX_SIDE, 1));
        assert!(Clip::decode(&largest, 8, 8).is_ok());
        let wide = png(&RgbaImage::new(MAX_SIDE + 1, 1));
        let refused = error(&wide);
        assert!(refused.contains("limit"), "{refused}");
        file[6..8].copy_from_slice(&(MAX_SIDE as u16 + 1).to_le_bytes());
        assert_eq!(error(&file), refused);
    }

    #[test]
    fn load_names_the_file_in_errors() {
        let path = env::temp_dir().join(format!("glint-screen-{}.gif", process::id()));
        fs::write(&path, gif(&[(RED, 10), (BLUE, 10)], 2)).unwrap();
        let clip = Clip::load(&path, 4, 4);
        fs::write(&path, "not a picture").unwrap();
        let bad = Clip::load(&path, 4, 4);
        fs::remove_file(&path).unwrap();
        assert_eq!(clip.unwrap().frames.len(), 2);

        let name = path.display().to_string();
        let missing = Clip::load(&path, 4, 4);
        let folder = Clip::load(&env::temp_dir(), 4, 4);
        assert!(folder.unwrap_err().to_string().ends_with("not a file"));
        for result in [bad, missing] {
            assert!(result.unwrap_err().to_string().starts_with(&name));
        }
    }

    proptest! {
        /// Damaged files give an error or a picture, never a panic.
        #[test]
        fn damaged_files_do_not_panic(
            cut in 0_usize..400,
            at in 0_usize..400,
            value: u8,
        ) {
            let pictures = [
                gif(&[(RED, 10), (GREEN, 20), (BLUE, 30)], 4),
                png(&RgbaImage::from_pixel(4, 4, Rgba(RED))),
            ];
            for mut file in pictures {
                file.truncate(file.len().saturating_sub(cut / 4));
                if let Some(byte) = file.get_mut(at) {
                    *byte = value;
                }
                if let Ok(clip) = Clip::decode(&file, 4, 4) {
                    prop_assert!(clip.frame(Duration::ZERO).is_some());
                }
            }
        }
    }
}
