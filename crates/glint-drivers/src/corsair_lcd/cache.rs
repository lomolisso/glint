//! JPEGs of pictures that come back, such as the frames of an animation, so that they are drawn and
//! encoded once.
//!
//! Pictures that differ only in a number share most of their parts, so each part is kept once, and
//! for a new number only the parts below it are made.

use std::collections::HashMap;
use std::sync::Arc;

use glint_core::device::Picture;
use glint_core::{Area, DeviceError};

use super::wire;

/// At most about this much memory.
const BUDGET: usize = 16 << 20;
/// Memory for a part besides its bytes: the counters, both references and the number.
const PART: usize = 64;

#[derive(Default)]
pub struct Cache {
    /// The same for all pictures of one size.
    header: Vec<u8>,
    parts: Vec<Arc<[u8]>>,
    numbers: HashMap<Arc<[u8]>, u32>,
    /// The parts of each picture by its key.
    pictures: HashMap<u64, Box<[u32]>>,
    /// The newest picture on each base, and the area where it differs from others on that base.
    bases: HashMap<u64, (u64, Area)>,
    bytes: usize,
}

fn encode(picture: &dyn Picture, area: Area) -> Result<Vec<u8>, DeviceError> {
    let frame = picture.draw(area);
    let size = (area.width, area.height);
    wire::jpeg(&frame.rgb, size).map_err(|e| DeviceError::Invalid(format!("JPEG: {e}")))
}

impl Cache {
    pub fn get(&self, key: u64) -> Option<Vec<u8>> {
        let numbers = self.pictures.get(&key)?;
        let parts = numbers.iter().map(|n| self.parts.get(*n as usize));
        let parts: Option<Vec<&[u8]>> = parts.map(|part| part.map(AsRef::as_ref)).collect();
        Some(wire::join(&self.header, &parts?))
    }

    /// Draws and encodes what is not there yet, keeps it if it may come back, and returns the JPEG.
    pub fn add(&mut self, picture: &dyn Picture) -> Result<Vec<u8>, DeviceError> {
        if self.bytes > BUDGET {
            *self = Self::default();
        }
        if let Some(jpeg) = self.patch(picture)? {
            return Ok(jpeg);
        }
        let jpeg = encode(picture, Area::all(picture.size()))?;
        if let (Some(key), Some((header, parts))) = (picture.key(), wire::split(&jpeg)) {
            if self.header != header {
                *self = Self {
                    header: header.into(),
                    ..Self::default()
                };
            }
            let numbers = parts.into_iter().map(|part| self.number(part)).collect();
            self.keep(key, picture.base(), numbers);
        }
        Ok(jpeg)
    }

    /// The picture made from one with the same base, if there is one: only their areas differ.
    fn patch(&mut self, picture: &dyn Picture) -> Result<Option<Vec<u8>>, DeviceError> {
        let (across, down) = wire::PART;
        let (width, height) = picture.size();
        // Only then the parts are a grid.
        if width % across != 0 || height % down != 0 {
            return Ok(None);
        }
        let (Some(key), Some(base)) = (picture.key(), picture.base()) else {
            return Ok(None);
        };
        let Some((other, area)) = self.bases.get(&base.0) else {
            return Ok(None);
        };
        let Some(mut numbers) = self.pictures.get(other).cloned() else {
            return Ok(None);
        };
        let area = base.1.union(*area).snap(across, down);
        let jpeg = encode(picture, area)?;
        let Some((_, parts)) = wire::split(&jpeg) else {
            return Ok(None);
        };
        for (i, part) in parts.into_iter().enumerate() {
            let (columns, columns_all) = (area.width / across, usize::from(width / across));
            let (x, y) = (i % usize::from(columns), i / usize::from(columns));
            let at = (y + usize::from(area.y / down)) * columns_all + x;
            if let Some(number) = numbers.get_mut(at + usize::from(area.x / across)) {
                *number = self.number(part);
            }
        }
        self.keep(key, Some(base), numbers);
        Ok(self.get(key))
    }

    fn keep(&mut self, key: u64, base: Option<(u64, Area)>, numbers: Box<[u32]>) {
        self.bytes += size_of_val(&*numbers) + PART;
        self.pictures.insert(key, numbers);
        if let Some((base, area)) = base {
            self.bytes += PART;
            self.bases.insert(base, (key, area));
        }
    }

    fn number(&mut self, part: &[u8]) -> u32 {
        if let Some(number) = self.numbers.get(part) {
            return *number;
        }
        let number = self.parts.len() as u32;
        let part: Arc<[u8]> = part.into();
        self.bytes += part.len() + PART;
        self.parts.push(part.clone());
        self.numbers.insert(part, number);
        number
    }
}

#[cfg(test)]
mod tests {
    use glint_core::{Frame, Rgb};

    use super::*;

    /// Noise with a square on it.
    struct Fake {
        noise: u32,
        key: u64,
        square: Area,
    }

    impl Picture for Fake {
        fn size(&self) -> (u16, u16) {
            (480, 480)
        }

        fn draw(&self, area: Area) -> Frame {
            let mut frame = Frame::solid(480, 480, Rgb::BLACK);
            let mut random = self.noise;
            frame.rgb.fill_with(|| {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (random >> 24) as u8
            });
            for (i, pixel) in frame.rgb.chunks_mut(3).enumerate() {
                if self.square.place(i, 480).is_some() {
                    pixel.fill(self.key as u8);
                }
            }
            frame.crop(area)
        }

        fn key(&self) -> Option<u64> {
            Some(self.key)
        }

        fn base(&self) -> Option<(u64, Area)> {
            Some((self.noise.into(), self.square))
        }
    }

    fn fake(noise: u32, key: u64) -> Fake {
        let side = 40 + key as u16 % 100;
        let square = Area {
            x: 200 - side,
            y: 250 - side / 2,
            width: side,
            height: side,
        };
        Fake { noise, key, square }
    }

    #[test]
    fn a_patched_picture_has_the_same_bytes_as_a_new_one() {
        let mut cache = Cache::default();
        for key in [1, 90, 3, 50, 2] {
            let picture = fake(7, key);
            let whole = encode(&picture, Area::all((480, 480))).unwrap();
            assert!(cache.add(&picture).unwrap() == whole, "{key}");
            assert!(cache.get(key).unwrap() == whole, "{key}");
        }
        assert_eq!(cache.bases.len(), 1);
        assert!(cache.parts.len() < 400, "{}", cache.parts.len());
        assert!(cache.get(9).is_none());
    }

    #[test]
    fn memory_is_limited() {
        let mut cache = Cache::default();
        let mut most = 0;
        for key in 0..120 {
            let picture = fake(key as u32 + 1, key);
            cache.add(&picture).unwrap();
            assert!(cache.get(key).is_some(), "the newest is always there");
            most = most.max(cache.bytes);
        }
        assert!(cache.pictures.len() < 120, "the budget was not reached");
        assert!(most < BUDGET + wire::MAX_JPEG + 180 * PART + 1000, "{most}");
    }
}
