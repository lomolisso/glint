//! Random numbers of the effects.

use glint_core::Rgb;

/// SplitMix64, a small generator that tests can repeat.
#[derive(Debug)]
pub struct Random(pub u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to just below 1.
    pub fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn color(&mut self) -> Rgb {
        let [r, g, b, ..] = self.next().to_le_bytes();
        Rgb::new(r, g, b)
    }
}

/// The first three `Intn(256)` of Go's `math/rand` with this seed.
///
/// Ported from Go (BSD-3-Clause, Copyright 2009 The Go Authors), `math/rand/rng.go`. Go fills a
/// table of 607 words, but the first three numbers are sums of only six of them.
pub fn seeded_color(seed: u64) -> Rgb {
    const MODULUS: u64 = (1 << 31) - 1;
    let step = |x: u64| x * 48271 % MODULUS;
    let seed = match seed % MODULUS {
        0 => 89_482_311,
        s => s,
    };
    // `salt` is entry `index` of Go's `rngCooked`.
    let word = |index: usize, salt: i64| {
        let x = (0..20 + 3 * index).fold(seed, |x, _| step(x));
        let (a, b, c) = (step(x), step(step(x)), step(step(step(x))));
        (a << 40) ^ (b << 20) ^ c ^ salt as u64
    };
    let byte = |x: u64, y: u64| (x.wrapping_add(y) >> 32) as u8;
    Rgb::new(
        byte(
            word(333, -4_633_371_852_008_891_965),
            word(606, 4_152_330_101_494_654_406),
        ),
        byte(
            word(332, 4_287_360_518_296_753_003),
            word(605, 9_103_922_860_780_351_547),
        ),
        byte(
            word(331, -1_072_987_336_855_386_047),
            word(604, 8_382_142_935_188_824_023),
        ),
    )
}

/// A number from 0 to 1 that depends only on `values`. From OpenLinkHub, `rgb.go`.
pub fn hash01(values: [f64; 3]) -> f64 {
    let mut sum = 0.0;
    for (i, v) in values.into_iter().enumerate() {
        sum += (v * 12.9898 + i as f64 * 78.233).sin() * 43758.5453;
    }
    (sum % 1.0).abs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeded_colors_match_go() {
        let expected = [
            "#fa12f9", "#210fc7", "#e2aadc", "#60f9e0", "#1dd475", "#2a2c99", "#5cd3a8", "#1eeead",
            "#a0fc41", "#5d5826", "#6ef03b", "#981735",
        ];
        for (seed, color) in expected.into_iter().enumerate() {
            assert_eq!(String::from(seeded_color(seed as u64)), color, "{seed}");
        }
    }
}
