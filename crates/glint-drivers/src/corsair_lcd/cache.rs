//! JPEGs of pictures that come back, such as the frames of an animation or a still picture that is
//! sent every second. Encoding takes much longer than looking at the pixels.

/// Pictures seen once, before their JPEG is kept.
const SEEN: usize = 1024;
/// At most this many bytes of JPEG, a long animation at the largest size.
const BUDGET: usize = 16 << 20;

/// Two hashes of the pixels, so that two pictures never share one in practice.
pub type Key = (u64, u64);

#[derive(Default)]
pub struct Cache {
    seen: Vec<Key>,
    kept: Vec<(Key, Vec<u8>)>,
    bytes: usize,
}

impl Cache {
    pub fn get(&self, key: Key) -> Option<&[u8]> {
        let kept = self.kept.iter().find(|(k, _)| *k == key);
        kept.map(|(_, jpeg)| jpeg.as_slice())
    }

    /// Keeps the JPEG of a picture that comes for the second time. Pictures that never repeat,
    /// such as an orbit, take no memory.
    pub fn add(&mut self, key: Key, jpeg: &[u8]) {
        if !self.seen.contains(&key) {
            if self.seen.len() == SEEN {
                self.seen.clear();
            }
            self.seen.push(key);
            return;
        }
        if self.bytes + jpeg.len() > BUDGET {
            self.kept.clear();
            self.bytes = 0;
        }
        self.bytes += jpeg.len();
        self.kept.push((key, jpeg.to_vec()));
    }
}

pub fn key(rgb: &[u8]) -> Key {
    const MUL: [u64; 4] = [
        0x517c_c1b7_2722_0a95,
        0x9e37_79b9_7f4a_7c15,
        0xc2b2_ae3d_27d4_eb4f,
        0x1656_67b1_9e37_79f9,
    ];
    // Four independent lanes, so the multiplications do not wait for each other.
    let mut lanes = [rgb.len() as u64, !(rgb.len() as u64), 1, 2];
    let (blocks, rest) = rgb.as_chunks::<32>();
    for block in blocks {
        let (words, _) = block.as_chunks::<8>();
        for ((lane, word), mul) in lanes.iter_mut().zip(words).zip(MUL) {
            *lane = (lane.rotate_left(5) ^ u64::from_le_bytes(*word)).wrapping_mul(mul);
        }
    }
    for &byte in rest {
        lanes[0] = (lanes[0].rotate_left(5) ^ u64::from(byte)).wrapping_mul(MUL[0]);
    }
    let [a, b, c, d] = lanes;
    (
        (a ^ c.rotate_left(32)).wrapping_mul(MUL[2]),
        (b ^ d.rotate_left(32)).wrapping_mul(MUL[3]),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_kept_when_it_comes_back() {
        let mut cache = Cache::default();
        let (red, blue) = ([255, 0, 0].repeat(9), [0, 0, 255].repeat(9));
        cache.add(key(&red), b"red");
        assert_eq!(cache.get(key(&red)), None, "once is not enough");
        cache.add(key(&blue), b"blue");
        cache.add(key(&red), b"red");
        assert_eq!(cache.get(key(&red)), Some(&b"red"[..]));
        assert_eq!(cache.get(key(&blue)), None);
    }

    #[test]
    fn pictures_that_differ_in_one_byte_differ() {
        let mut picture = vec![7; 480 * 480 * 3];
        let before = key(&picture);
        picture[123_457] = 8;
        assert_ne!(key(&picture), before);
        assert_ne!(key(&picture[..9]), key(&picture[..10]));
    }

    #[test]
    fn pictures_that_never_repeat_take_no_memory() {
        let mut cache = Cache::default();
        for i in 0..5_000_u32 {
            cache.add(key(&i.to_le_bytes()), &[0; 20_000]);
        }
        assert_eq!(cache.bytes, 0);
        assert!(cache.seen.len() <= SEEN);
    }
}
