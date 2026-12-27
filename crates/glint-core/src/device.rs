//! What a driver provides: one [`Driver`] entry and a [`Device`] with optional capabilities.

use std::collections::BTreeMap;
use std::time::Duration;

use crate::error::DeviceError;
use crate::transport::{HidIo, I2cIo};
use crate::types::{Area, Celsius, Duty, Frame, Implausible, Rgb, TempKind};

type Result<T> = std::result::Result<T, DeviceError>;

/// How a device gets back to its own stored behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReleaseKind {
    /// A fixed sequence, with the reply checked. Required for cooling.
    Command,
    /// State read before the first write is written back.
    Snapshot,
    /// No known way back. Lighting only: the last colors stay until power off.
    None,
    /// Nothing to give back: the device keeps running by itself, and glint only changes its
    /// settings on request.
    Unneeded,
}

impl ReleaseKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Snapshot => "snapshot",
            Self::None => "none",
            Self::Unneeded => "unneeded",
        }
    }
}

/// What finding out whether the device answers costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
    /// Nothing is sent.
    Passive,
    Read,
    /// Only after an exact ID match, never as a scan.
    Writes,
}

/// Builds a device from its transport and the text of its data file. Must not do any I/O.
pub type Build<T> = fn(Box<T>, &str) -> Result<Box<dyn Device>>;

/// The bus a driver works on.
#[derive(Clone, Copy)]
pub enum Open {
    Hid(Build<dyn HidIo>),
    I2c(Build<dyn I2cIo>),
}

/// Registry entry of a driver.
#[derive(Clone, Copy)]
pub struct Driver {
    /// The name data files use in `protocol`.
    pub protocol: &'static str,
    pub probe: Probe,
    pub release: ReleaseKind,
    /// Whether the driver can control fans or pumps.
    pub cooling: bool,
    /// A known risk the user must accept by enabling the device, even if it is verified.
    pub risk: Option<&'static str>,
    /// Frames per second the device and its bus can take. No meaning without lights.
    pub max_fps: u32,
    pub open: Open,
    /// Checks a data file against the driver's parameters, see [`crate::data::check`].
    pub check: fn(&str) -> std::result::Result<(), String>,
    /// JSON schema of a whole data file, see [`crate::data::schema`].
    pub schema: fn() -> schemars::Schema,
}

impl Driver {
    /// Evaluated at compile time by the registry.
    pub const fn validated(self) -> Self {
        assert!(
            !self.cooling || matches!(self.release, ReleaseKind::Command),
            "a cooling driver must declare ReleaseKind::Command"
        );
        assert!(self.max_fps > 0, "a driver needs a frame rate");
        self
    }

    /// Shortest time between two frames.
    pub fn frame_gap(&self) -> Duration {
        Duration::from_secs(1) / self.max_fps
    }
}

/// A run of LEDs, such as a fan or a header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub name: String,
    pub leds: usize,
    /// Column and row of each LED, from the top left, or empty if the device does not say.
    pub places: Vec<(u8, u8)>,
}

impl Zone {
    /// LEDs whose places are not known.
    pub fn new(name: impl Into<String>, leds: usize) -> Self {
        Self {
            name: name.into(),
            leds,
            places: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensorInfo {
    pub id: u8,
    pub name: String,
    pub kind: TempKind,
}

/// What `init` found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Info {
    pub firmware: Option<String>,
    /// LED zones in wire order.
    pub zones: Vec<Zone>,
    /// Cooling channels with something connected.
    pub cooling: Vec<u8>,
    pub sensors: Vec<SensorInfo>,
    /// Width and height of the screen.
    pub screen: Option<(u16, u16)>,
}

/// One opened device. Calls block, and one thread owns it.
pub trait Device: Send {
    /// For [`ReleaseKind::Snapshot`]: reads the state to restore later. Runs before `init` and
    /// changes nothing. `None` if the device is already in direct mode.
    fn snapshot(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }

    /// Takes control. A cooling driver writes [`Duty::full`] to every channel right after
    /// entering software mode, before any LED setup. The session releases the device on an error.
    fn init(&mut self) -> Result<Info>;

    /// Gives control back. Must work on a fresh handle without `init`, after any failed command
    /// and more than once.
    fn release(&mut self, snapshot: Option<&[u8]>) -> Result<()>;

    /// How long the device may go without traffic.
    fn keepalive_every(&self) -> Option<Duration> {
        None
    }

    fn keepalive(&mut self) -> Result<()> {
        Ok(())
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        None
    }

    fn cooling(&mut self) -> Option<&mut dyn Cooling> {
        None
    }

    fn sensors(&mut self) -> Option<&mut dyn Sensors> {
        None
    }

    fn screen(&mut self) -> Option<&mut dyn Screen> {
        None
    }

    fn panel(&mut self) -> Option<&mut dyn Panel> {
        None
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        None
    }
}

pub trait Lighting {
    /// Shows one color per LED, all zones of [`Info::zones`] in a row. Volatile only.
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rpm {
    pub channel: u8,
    pub rpm: u16,
}

/// Reached only through [`crate::session::Session`], which applies the limits.
pub trait Cooling {
    /// Channels that are not listed keep their speed.
    fn set_duties(&mut self, duties: &[Duty]) -> Result<()>;
    /// Current speeds. A stopped fan reads 0, never its last value.
    fn speeds(&mut self) -> Result<Vec<Rpm>>;
    /// For a device that still looks for its fans after `init`: the connected channels, once when
    /// it is done. Until then, [`Info::cooling`] has every channel that may be connected. New
    /// channels already run at [`Duty::full`].
    fn found(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub sensor: u8,
    pub value: std::result::Result<Celsius, Implausible>,
}

pub trait Sensors {
    fn temperatures(&mut self) -> Result<Vec<Reading>>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSettings {
    /// 0 to 100. The driver picks the nearest level the device has.
    pub brightness: u8,
    /// Quarter turns, 0 to 3.
    pub rotation: u8,
}

/// A picture that is only drawn as far as a driver needs it. One that keeps nothing just calls
/// [`Picture::draw`] with the whole area.
pub trait Picture {
    fn size(&self) -> (u16, u16);
    fn draw(&self, area: Area) -> Frame;
    /// Pictures with the same key are equal. `None` if this one hardly comes back.
    fn key(&self) -> Option<u64> {
        None
    }
    /// Pictures with the same key here are equal outside of their areas.
    fn base(&self) -> Option<(u64, Area)> {
        None
    }
}

impl Picture for Frame {
    fn size(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    fn draw(&self, area: Area) -> Frame {
        self.crop(area)
    }
}

/// A screen that takes pictures without writing flash.
pub trait Screen {
    fn configure(&mut self, settings: ScreenSettings) -> Result<()>;
    /// The picture must have the size in [`Info::screen`].
    fn show(&mut self, picture: &dyn Picture) -> Result<()>;
    /// Back to what the screen shows by itself. [`Screen::configure`] comes before the next picture.
    fn hide(&mut self) -> Result<()>;
}

/// Values for a panel that draws its own layout.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PanelStats {
    pub temperature: u8,
    pub core_mhz: u16,
    pub core_load: u8,
    pub fan_rpm: u16,
    pub memory_mhz: u16,
    pub memory_load: u8,
    pub fps: u16,
    pub watts: u16,
}

/// What a panel shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelSettings {
    pub on: bool,
    /// Number of the built-in layout. The driver refuses one that would need an upload.
    pub layout: u8,
    /// Which values take turns, in the order of the fields of [`PanelStats`].
    pub shown: [bool; 8],
    /// Seconds per value.
    pub interval: u8,
    /// Layouts that take turns instead of `layout`, 0 for the unused places at the end.
    pub cycle: [u8; 7],
    /// Seconds per layout of `cycle`.
    pub cycle_interval: u8,
    /// How values are drawn over a stored picture or animation.
    pub overlay: Option<Overlay>,
}

/// Place and color of the values over a stored picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overlay {
    pub color: Rgb,
    pub x: u16,
    pub y: u16,
}

/// What a panel can show and store.
#[derive(Debug, Clone, Copy)]
pub struct PanelSpec {
    /// Numbers of the layouts.
    pub layouts: &'static [u8],
    /// Those that show a stored picture.
    pub stored: &'static [u8],
    /// Width and height of stored pictures.
    pub size: (u16, u16),
    /// Prepares pictures of that size with one delay for all. Sends nothing.
    pub encode: fn(&[Frame], Duration) -> Result<Upload>,
}

/// A picture or animation, as the panel stores it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub data: Vec<u8>,
    /// 0 for a still picture.
    pub frames: u16,
    pub delay_ms: u8,
}

/// How far an upload is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Busy { percent: u8, wait: Duration },
    Done,
}

/// A screen that can only show built-in layouts without writing flash.
pub trait Panel {
    fn spec(&self) -> PanelSpec;
    fn configure(&mut self, settings: &PanelSettings) -> Result<()>;
    fn show_stats(&mut self, stats: &PanelStats) -> Result<()>;
    /// Writes flash, which wears out, and replaces the stored picture of the same kind. So this is
    /// only for a direct request of the user. Sends nothing yet.
    fn start_upload(&mut self, upload: Upload) -> Result<()>;
    /// Sends the next part of the upload. To be called again after the time in [`Progress::Busy`].
    fn upload_step(&mut self) -> Result<Progress>;
}

/// Something a user can choose on a device, as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    /// Unique on the device. Dots make groups, such as `profile-1.button.back`.
    pub name: String,
    pub value: String,
    /// The device keeps it without power.
    pub stored: bool,
    /// What can be entered, in words.
    pub accepts: String,
}

/// New values by the name of the setting.
pub type Values = BTreeMap<String, String>;

/// Everything a user can choose besides colors, speeds and pictures. Reached only through
/// [`crate::session::Session`], which guards the stored ones.
pub trait Settings {
    /// All settings with their current values.
    fn read(&mut self) -> Result<Vec<Setting>>;
    /// Whether the device keeps this setting without power. `None` if there is no such setting.
    fn is_stored(&self, name: &str) -> Option<bool>;
    /// Checks all values and prepares the change. An error means that nothing changes. Sends no
    /// write yet. A value that [`Settings::read`] returned is always accepted.
    fn start_change(&mut self, values: &Values) -> Result<()>;
    /// Does the next short piece of the change. `true` when it is complete. Only memory that
    /// differs is written, and it is read back.
    fn change_step(&mut self) -> Result<bool>;
}
