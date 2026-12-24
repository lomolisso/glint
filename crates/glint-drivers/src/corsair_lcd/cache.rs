//! JPEGs of pictures that come back, such as the frames of an animation, so that they are drawn and
//! encoded once.
//!
//! Pictures that differ only in a number share most of their parts, so each part is kept once.

use std::collections::HashMap;
use std::sync::Arc;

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
    bytes: usize,
}

impl Cache {
    pub fn get(&self, key: u64) -> Option<Vec<u8>> {
        let numbers = self.pictures.get(&key)?;
        let parts = numbers.iter().map(|n| self.parts.get(*n as usize));
        let parts: Option<Vec<&[u8]>> = parts.map(|part| part.map(AsRef::as_ref)).collect();
        Some(wire::join(&self.header, &parts?))
    }

    pub fn add(&mut self, key: u64, jpeg: &[u8]) {
        let Some((header, parts)) = wire::split(jpeg) else {
            return;
        };
        if self.bytes > BUDGET || self.header != header {
            *self = Self {
                header: header.into(),
                ..Self::default()
            };
        }
        let numbers: Box<[u32]> = parts.into_iter().map(|part| self.number(part)).collect();
        self.bytes += size_of_val(&*numbers) + PART;
        self.pictures.insert(key, numbers);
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
    use super::*;

    fn picture(seed: u8) -> Vec<u8> {
        let mut rgb = vec![seed; 480 * 480 * 3];
        for (i, byte) in rgb.iter_mut().enumerate().take(200_000) {
            *byte = (i * usize::from(seed) % 251) as u8;
        }
        wire::jpeg(&rgb, 480).unwrap()
    }

    #[test]
    fn a_kept_picture_has_the_same_bytes() {
        let mut cache = Cache::default();
        for seed in 1..5 {
            cache.add(seed.into(), &picture(seed));
        }
        for seed in 1..5 {
            assert_eq!(cache.get(seed.into()), Some(picture(seed)));
        }
        assert_eq!(cache.get(9), None);
    }

    #[test]
    fn equal_parts_are_kept_once() {
        let mut cache = Cache::default();
        cache.add(1, &picture(1));
        let (parts, bytes) = (cache.parts.len(), cache.bytes);
        cache.add(2, &picture(1));
        assert_eq!(cache.parts.len(), parts);
        assert!(cache.bytes < bytes + 1000);
    }

    #[test]
    fn memory_is_limited() {
        let mut cache = Cache::default();
        let mut random = 1_u32;
        let mut most = 0;
        for key in 0..120 {
            let mut rgb = vec![0; 480 * 480 * 3];
            rgb.fill_with(|| {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (random >> 24) as u8
            });
            let jpeg = wire::jpeg(&rgb, 480).unwrap();
            cache.add(key, &jpeg);
            assert_eq!(cache.get(key), Some(jpeg), "the newest is always there");
            most = most.max(cache.bytes);
        }
        assert!(cache.pictures.len() < 120, "the budget was not reached");
        assert!(most < BUDGET + wire::MAX_JPEG + 180 * PART + 1000, "{most}");
    }
}
