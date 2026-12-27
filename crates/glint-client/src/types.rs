//! The types of the interface, field by field as in `dev.glint.Control.varlink`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Zone {
    pub name: String,
    pub leds: u32,
    /// Column and row of each LED, from the top left.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<Vec<(u8, u8)>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Pump,
    Fan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel {
    pub name: String,
    pub role: Role,
    /// Nobody has said yet what is plugged in, so it counts as a pump.
    pub asked: bool,
    pub percent: Option<u8>,
    pub rpm: Option<u16>,
    pub stalled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sensor {
    pub name: String,
    pub celsius: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Unsupported,
    Disabled,
    Running,
    Released,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub name: String,
    pub model: String,
    pub state: State,
    pub error: Option<String>,
    pub risk: Option<String>,
    pub verification: Option<String>,
    pub release: Option<String>,
    pub firmware: Option<String>,
    pub zones: Vec<Zone>,
    pub channels: Vec<Channel>,
    pub sensors: Vec<Sensor>,
    pub screen: Option<(u16, u16)>,
    /// How much of a picture is stored, in percent.
    pub storing: Option<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Segment {
    pub device: String,
    pub zone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leds: Option<(usize, usize)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    pub at: f64,
    /// `#rrggbb`
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SensorRef {
    pub device: String,
    pub sensor: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Right,
    Left,
    Down,
    Up,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub effect: String,
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor: Option<SensorRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(default)]
    pub stops: Vec<Stop>,
    pub order: Vec<Segment>,
}

/// A picture, live values, or values over a picture.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Screen {
    pub device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orbit: Option<Orbit>,
    #[serde(default)]
    pub gauges: Vec<Gauge>,
}

/// Lines that circle the center. Gauges have no ring then.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Orbit {
    /// `#rrggbb`, around the circle.
    #[serde(default)]
    pub colors: Vec<String>,
    /// Seconds for one round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<u32>,
}

/// A live value with a ring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Gauge {
    pub value: String,
    /// Instead of the usual sensor of a temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sensor: Option<SensorRef>,
    /// `#rrggbb`, along the ring.
    #[serde(default)]
    pub colors: Vec<String>,
    /// Color of number and label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The value that fills the ring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// Live values on a panel that draws them by itself.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Panel {
    pub device: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// Seconds per value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interval: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// Layouts that take turns. Replaces `layout`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle: Option<Vec<u8>>,
    /// Seconds per layout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cycle_interval: Option<u8>,
    /// How values are drawn over the stored picture or animation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<Overlay>,
}

/// Color and place of values over a stored picture, in pixels from the top left.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Overlay {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<u16>,
}

/// Everything that can be seen. The same names are used in look files.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Look {
    #[serde(default)]
    pub lights: Vec<Light>,
    #[serde(default)]
    pub screens: Vec<Screen>,
    #[serde(default)]
    pub panels: Vec<Panel>,
}

/// Something else that can be chosen on a device, as text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setting {
    pub name: String,
    pub value: String,
    /// The device keeps it without power.
    pub stored: bool,
    /// What can be entered, in words.
    pub accepts: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewValue {
    pub name: String,
    pub value: String,
}
