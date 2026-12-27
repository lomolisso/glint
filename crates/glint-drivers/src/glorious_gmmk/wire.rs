//! Reports of the vendor channel. Pure functions, bytes in and out.
//!
//! The constructors below are everything that can be sent. Two commands must never be added:
//! `30` starts the firmware update, and `01 ff` erases all settings.

use std::time::Duration;

pub const REPORT: u8 = 7;
/// The keyboard ignores a report of any other length.
pub const LENGTH: usize = 256;
const HEAD: usize = 8;
/// Added to the number of a command to read what it stored.
const READ: u8 = 0x80;
/// In a place that a request does not use and an answer clears last.
const PENDING: u8 = 1;

pub const PROFILES: u8 = 3;
pub const LAYERS: u8 = 3;
pub const PLACES: usize = 9;
/// Places in the tables of keys and lights. Not every one has a key.
pub const KEYS: usize = 120;
pub const COLOR_PAGES: u8 = 3;
/// 40 lights with 5 bytes each.
pub const COLOR_PAGE: usize = 200;

/// A layer of a profile, both counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    profile: u8,
    layer: u8,
}

impl Place {
    pub fn all() -> impl Iterator<Item = Self> {
        (0..PROFILES).flat_map(|profile| (0..LAYERS).map(move |layer| Self { profile, layer }))
    }

    /// From numbers that start at 1.
    pub fn new(profile: u8, layer: u8) -> Option<Self> {
        let place = Self {
            profile: profile.checked_sub(1)?,
            layer: layer.checked_sub(1)?,
        };
        (place.profile < PROFILES && place.layer < LAYERS).then_some(place)
    }

    /// Numbers that start at 1.
    pub fn numbers(self) -> [u8; 2] {
        [self.profile + 1, self.layer + 1]
    }

    pub fn index(self) -> usize {
        usize::from(self.profile * LAYERS + self.layer)
    }
}

/// What belongs to a place besides its tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Properties {
    pub effect: u8,
    /// Turns the super keys off. glint only keeps it.
    pub lock: u8,
    pub show_colors: u8,
    /// Of the colors of single keys.
    pub color_level: u8,
    pub brightness: u8,
    /// Changed by an Fn key. glint only keeps it.
    pub other: u8,
    pub latency: u8,
}

impl Properties {
    pub const LENGTH: usize = 16;

    /// As in [`Block::Properties`]. The first two are the place.
    pub fn read(stored: [u8; Self::LENGTH]) -> Self {
        let [_, _, effect, lock, show_colors, _, color_level, brightness, other, latency, ..] =
            stored;
        Self {
            effect,
            lock,
            show_colors,
            color_level,
            brightness,
            other,
            latency,
        }
    }
}

/// Something the keyboard stores, and that can be read back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    /// The place in use.
    Active,
    /// Speed, brightness and color of an effect.
    Effect(u8, Place),
    Keys(Place),
    /// How often a key repeats its macro.
    Modes(Place),
    Macro(u8),
    Colors(Place, u8),
    /// The [`Properties`] of all places.
    Properties,
    Polling,
}

impl Block {
    /// The report that asks for it.
    pub fn request(self) -> [u8; LENGTH] {
        let (command, [a, b, c, d]) = match self {
            Self::Active => (1, [0; 4]),
            Self::Effect(effect, place) => {
                // The keyboard takes the effect also for the profile, so its formula ends up in
                // the wrong place for most. These numbers lead it to the right one.
                let page = u16::from(effect) * 16 + u16::from(place.profile * LAYERS + place.layer);
                let [base, rest] = [(page + 4) / 19, (page + 4) % 19];
                let byte = |n: u16| u8::try_from(n).unwrap_or(u8::MAX);
                (2, [byte(base), byte(rest), 0, 0])
            }
            Self::Keys(place) => (3, at(place, 0)),
            Self::Modes(place) => (4, at(place, 0)),
            Self::Macro(number) => (5, [number, 0, 0, 0]),
            Self::Colors(place, page) => (6, at(place, page)),
            Self::Properties => (7, [0; 4]),
            Self::Polling => (8, [0; 4]),
        };
        report([command | READ, a, b, c, d, 0, PENDING], &[])
    }
}

fn at(place: Place, page: u8) -> [u8; 4] {
    let [profile, layer] = place.numbers();
    [profile, layer, 0, page]
}

/// What the keyboard answers to a request. `None` as long as it is not finished.
pub fn answer(block: Block, report: &[u8]) -> Option<&[u8]> {
    let [_, expected, ..] = block.request();
    match report.split_at_checked(HEAD)? {
        ([_, command, .., 0], data) if *command == expected => Some(data),
        _ => None,
    }
}

/// A report that stores something, and how long the keyboard needs for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub report: [u8; LENGTH],
    pub pause: Duration,
}

/// Without the report number. What is missing is 0.
fn report(head: [u8; HEAD - 1], data: &[u8]) -> [u8; LENGTH] {
    let mut report = [0; LENGTH];
    let bytes = [REPORT].into_iter().chain(head).chain(data.iter().copied());
    for (to, from) in report.iter_mut().zip(bytes) {
        *to = from;
    }
    report
}

/// The pauses are those of Glorious CORE. It ends a change with this command, which makes the
/// keyboard load everything again.
pub fn select(place: Place) -> Write {
    let [profile, layer] = place.numbers();
    write([1, profile, layer, 0, 0, 0, 0], &[], 550)
}

/// Goes to the place of the last [`properties`].
pub fn effect(effect: u8, data: &[u8]) -> Write {
    write([2, effect, 0, 0, 0, 0, 0], data, 100)
}

pub fn keys(place: Place, data: &[u8]) -> Write {
    let [profile, layer] = place.numbers();
    write([3, profile, layer, 0, 0, 0, 0], data, 150)
}

pub fn modes(place: Place, data: &[u8]) -> Write {
    let [profile, layer] = place.numbers();
    write([4, profile, layer, 0, 0, 0, 0], data, 150)
}

pub fn macro_steps(number: u8, data: &[u8]) -> Write {
    write([5, number, 0, 0, 0, 0, 0], data, 150)
}

/// Page 0 erases all three, so they are always sent together and in order.
pub fn colors(place: Place, page: u8, level: u8, data: &[u8]) -> Write {
    let [profile, layer] = place.numbers();
    write([6, profile, layer, 0x53, page, level, 0], data, 100)
}

/// Everything but the level of the colors, which goes with [`colors`]. `side_lights` is for all
/// places.
pub fn properties(place: Place, own: &Properties, side_lights: u8) -> Write {
    let [profile, layer] = place.numbers();
    let show = own.show_colors;
    let head = [7, profile, layer, own.effect, own.lock, show, side_lights];
    write(head, &[own.brightness, own.other, own.latency], 100)
}

pub fn polling(rate: u8) -> Write {
    write([8, 0, 0, 0, 0, 0, 0], &[rate, 1], 550)
}

fn write(head: [u8; HEAD - 1], data: &[u8], pause: u64) -> Write {
    Write {
        report: report(head, data),
        pause: Duration::from_millis(pause),
    }
}
