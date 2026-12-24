//! Values that are safe by construction.

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Lowest pump speed in percent. Nothing can lower it.
pub const PUMP_FLOOR: u8 = 50;
/// Lowest fan speed in percent, apart from a full stop where the device data allows it.
pub const FAN_FLOOR: u8 = 20;

/// How often the cooling loop reads its sources and posts duties.
pub const CONTROL_PERIOD: Duration = Duration::from_secs(1);
/// A reading older than this counts as failed.
pub const READING_MAX_AGE: Duration = Duration::from_secs(3);
/// Without a fresh duty for this long, a device thread sets 100 percent by itself.
pub const DUTY_DEADLINE: Duration = Duration::from_secs(5);
/// Unchanged duties are sent again this often, so a lost write heals.
pub const DUTY_RESEND: Duration = Duration::from_secs(5);

/// A color, written as `"#rrggbb"` in files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const BLACK: Rgb = Rgb::new(0, 0, 0);

    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }
}

impl From<Rgb> for String {
    fn from(c: Rgb) -> String {
        format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
    }
}

impl TryFrom<String> for Rgb {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        let hex = s
            .strip_prefix('#')
            .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        let value = hex.and_then(|h| u32::from_str_radix(h, 16).ok());
        let [_, r, g, b] = value
            .ok_or_else(|| format!("`{s}` is not a color, expected `#rrggbb`"))?
            .to_be_bytes();
        Ok(Rgb::new(r, g, b))
    }
}

/// An RGB8 picture, row by row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub rgb: Vec<u8>,
}

/// A part of a picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Area {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Area {
    pub fn all((width, height): (u16, u16)) -> Self {
        let (x, y) = (0, 0);
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    /// The smallest area with both.
    pub fn union(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self {
            x,
            y,
            width: right - x,
            height: bottom - y,
        }
    }

    /// The smallest area with this one whose borders are multiples of `width` and `height`.
    pub fn snap(self, width: u16, height: u16) -> Self {
        let (x, y) = (self.x / width * width, self.y / height * height);
        Self {
            x,
            y,
            width: (self.x + self.width).next_multiple_of(width) - x,
            height: (self.y + self.height).next_multiple_of(height) - y,
        }
    }

    /// The place in this area of the pixel `at` of a picture that is `across` pixels wide.
    pub fn place(self, at: usize, across: u16) -> Option<usize> {
        let across = usize::from(across).max(1);
        let x = (at % across).checked_sub(self.x.into())?;
        let y = (at / across).checked_sub(self.y.into())?;
        let width = usize::from(self.width);
        (x < width && y < self.height.into()).then_some(y * width + x)
    }
}

impl Frame {
    pub fn crop(&self, area: Area) -> Self {
        let across = usize::from(self.width) * 3;
        let left = usize::from(area.x) * 3;
        let rows = self.rgb.chunks(across.max(1));
        let rows = rows.skip(area.y.into()).take(area.height.into());
        let rows = rows.filter_map(|row| row.get(left..left + usize::from(area.width) * 3));
        Self {
            width: area.width,
            height: area.height,
            rgb: rows.flatten().copied().collect(),
        }
    }

    pub fn solid(width: u16, height: u16, c: Rgb) -> Self {
        let rgb = [c.r, c.g, c.b].repeat(usize::from(width) * usize::from(height));
        Self { width, height, rgb }
    }
}

/// What hangs on a cooling channel. Anything unknown is treated as a pump.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    #[default]
    Pump,
    Fan,
}

/// What the user said hangs on each channel of a device.
pub type Roles = BTreeMap<u8, Role>;

/// A speed for one channel. Only [`CoolingChannel::duty`] and [`Duty::full`] make one.
/// Channel numbers repeat between devices, so [`crate::session::Session::set_duties`] applies the
/// limits of its own device again before anything is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duty {
    channel: u8,
    percent: u8,
}

impl Duty {
    /// 100 percent, the safe state of every channel.
    pub const fn full(channel: u8) -> Self {
        Self {
            channel,
            percent: 100,
        }
    }

    pub const fn channel(self) -> u8 {
        self.channel
    }

    pub const fn percent(self) -> u8 {
        self.percent
    }
}

/// A cooling channel with its final role and limits. Built by [`crate::data::channels`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoolingChannel {
    id: u8,
    name: String,
    role: Role,
    floor: u8,
    zero_rpm: bool,
}

impl CoolingChannel {
    /// `min` can only raise the floor of the role. Pumps never stop.
    pub(crate) fn new(id: u8, name: String, role: Role, min: Option<u8>, zero_rpm: bool) -> Self {
        let base = match role {
            Role::Pump => PUMP_FLOOR,
            Role::Fan => FAN_FLOOR,
        };
        Self {
            id,
            name,
            role,
            floor: min.unwrap_or(base).clamp(base, 100),
            zero_rpm: zero_rpm && role == Role::Fan,
        }
    }

    pub fn id(&self) -> u8 {
        self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn floor(&self) -> u8 {
        self.floor
    }

    pub fn zero_rpm(&self) -> bool {
        self.zero_rpm
    }

    /// Raises a duty that was made for another device or role to the limits of this channel.
    pub(crate) fn limit(&self, duty: Duty) -> Duty {
        self.duty(f64::from(duty.percent))
    }

    /// Rounds and clamps a request. Anything that is not a number becomes 100 percent.
    pub fn duty(&self, percent: f64) -> Duty {
        let rounded = percent.round();
        let percent = if !rounded.is_finite() {
            100
        } else if rounded == 0.0 && self.zero_rpm {
            0
        } else {
            rounded.clamp(f64::from(self.floor), 100.0) as u8
        };
        Duty {
            channel: self.id,
            percent,
        }
    }
}

/// Where a temperature comes from. Decides which values are plausible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TempKind {
    Coolant,
    Probe,
    Cpu,
    Gpu,
    Memory,
}

impl TempKind {
    fn max(self) -> f64 {
        match self {
            TempKind::Coolant => 80.0,
            TempKind::Probe => 100.0,
            TempKind::Cpu | TempKind::Gpu | TempKind::Memory => 120.0,
        }
    }
}

/// A plausible temperature. Zero, negative, infinite and extreme values cannot be built.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Celsius(f64);

/// A reading outside the plausible range of its source.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("{value} C is not a plausible {kind:?} temperature")]
pub struct Implausible {
    pub kind: TempKind,
    pub value: f64,
}

impl Celsius {
    pub fn new(kind: TempKind, value: f64) -> Result<Self, Implausible> {
        if (1.0..=kind.max()).contains(&value) {
            Ok(Self(value))
        } else {
            Err(Implausible { kind, value })
        }
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl fmt::Display for Celsius {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.1} C", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn channel(role: Role, min: Option<u8>, zero: bool) -> CoolingChannel {
        CoolingChannel::new(3, "x".into(), role, min, zero)
    }

    proptest! {
        #[test]
        fn no_request_goes_under_the_floor(
            bits in any::<u64>(), min in proptest::option::of(any::<u8>()), zero: bool, pump: bool,
        ) {
            let role = if pump { Role::Pump } else { Role::Fan };
            let request = f64::from_bits(bits);
            let duty = channel(role, min, zero).duty(request);
            let floor = if pump { PUMP_FLOOR } else { FAN_FLOOR };
            let stopped = duty.percent() == 0 && zero && !pump && request.round() == 0.0;
            prop_assert!(stopped || (floor..=100).contains(&duty.percent()));
            prop_assert_eq!(duty.channel(), 3);
        }

        #[test]
        fn celsius_is_always_plausible(bits in any::<u64>()) {
            if let Ok(c) = Celsius::new(TempKind::Cpu, f64::from_bits(bits)) {
                prop_assert!((1.0..=120.0).contains(&c.get()));
            }
        }
    }

    #[test]
    fn duty_edges() {
        let pump = channel(Role::Pump, Some(10), true);
        assert_eq!(pump.duty(0.0).percent(), 50);
        assert_eq!(pump.duty(90.4545).percent(), 90);
        let fan = channel(Role::Fan, None, true);
        assert_eq!(fan.duty(0.0).percent(), 0);
        assert_eq!(fan.duty(-5.0).percent(), 20);
        assert_eq!(fan.duty(1.0).percent(), 20);
        assert_eq!(fan.duty(f64::NAN).percent(), 100);
        assert_eq!(fan.duty(f64::NEG_INFINITY).percent(), 100);
        assert_eq!(channel(Role::Fan, Some(35), false).duty(0.0).percent(), 35);
    }

    #[test]
    fn implausible_temperatures_are_errors() {
        for bad in [0.0, -4.0, 81.0, f64::NAN, f64::INFINITY] {
            assert!(Celsius::new(TempKind::Coolant, bad).is_err(), "{bad}");
        }
        assert_eq!(Celsius::new(TempKind::Coolant, 27.7).unwrap().get(), 27.7);
    }

    #[test]
    fn colors_parse_and_print() {
        let wine = Rgb::try_from("#8c1625".to_string()).unwrap();
        assert_eq!(wine, Rgb::new(0x8c, 0x16, 0x25));
        assert_eq!(String::from(wine), "#8c1625");
        for bad in ["8c1625", "#8c162", "#+c1625", "#8c16250"] {
            assert!(Rgb::try_from(bad.to_string()).is_err(), "{bad}");
        }
    }
}
