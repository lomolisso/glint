//! Logitech mice with HID++ 2.0 on a cable: lights, resolution and the profiles they store.
//!
//! Ported from libratbag (MIT), `hidpp20.c`, and OpenRGB (GPL-2.0-or-later),
//! `LogitechProtocolCommon`. What they do not have comes from recordings of G HUB.
//!
//! glint takes only the lights. Buttons and resolution stay with the mouse, so they work the same
//! without glint.

mod action;
mod light;
mod memory;
#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use glint_core::data;
use glint_core::device::{Lighting, Setting, Settings, Values, Zone};
use glint_core::transport::HidIo;
use glint_core::{
    Device, DeviceError, Driver, Info, Open, ReleaseKind, Rgb, TransportError,
};

use memory::{Memory, Sector};
use wire::{Answer, Data, DpiRange, Function, Geometry};

type Result<T> = std::result::Result<T, DeviceError>;

const TIMEOUT: Duration = Duration::from_millis(500);
/// The longest report of these mice, with room to spare.
const REPORT: usize = 64;
const LIVE_DPI: &str = "dpi";
const STARTUP: &str = "startup-effect";

pub const DRIVER: Driver = Driver {
    protocol: "logitech-hidpp",
    release: ReleaseKind::Command,
    cooling: false,
    risk: None,
    // As often as G HUB.
    max_fps: 30,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Names of the lights, in the order of the live commands.
    pub lights: Vec<String>,
    /// The same names in the order in which a stored profile has them.
    pub stored_lights: Vec<String>,
    /// Names of the buttons, in the order of a stored profile.
    pub buttons: Vec<String>,
}

impl data::Params for Params {
    fn validate(&self) -> std::result::Result<(), String> {
        for (list, names, most) in [
            ("lights", &self.lights, 4),
            ("stored-lights", &self.stored_lights, 2),
            ("buttons", &self.buttons, 16),
        ] {
            let unique: BTreeSet<_> = names.iter().collect();
            let good = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
            let named = names.iter().all(|n| !n.is_empty() && n.chars().all(good));
            if unique.len() != names.len() || !named || names.len() > most {
                return Err(format!(
                    "`{list}` needs at most {most} different names of a-z, 0-9 and -"
                ));
            }
        }
        if !self.stored_lights.iter().all(|n| self.lights.contains(n)) {
            return Err("`stored-lights` has a name that is not in `lights`".into());
        }
        Ok(())
    }
}

/// A piece of a change.
enum Step {
    Dpi(u16),
    Startup(bool),
    Sector(u16, Sector),
}

struct Mouse {
    io: Box<dyn HidIo>,
    params: Params,
    /// Where the mouse keeps each feature page.
    features: BTreeMap<u16, u8>,
    /// For each light, the number of its effect with one color.
    fixed: Vec<u8>,
    shown: Vec<Option<Rgb>>,
    dpi: Option<DpiRange>,
    has_startup: bool,
    memory: Option<Memory>,
    /// A write failed, so the next change also writes what may be broken.
    repair: bool,
    steps: VecDeque<Step>,
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>> {
    Ok(Box::new(Mouse {
        io,
        params: data::params(file).map_err(DeviceError::Invalid)?,
        features: BTreeMap::new(),
        fixed: Vec::new(),
        shown: Vec::new(),
        dpi: None,
        has_startup: false,
        memory: None,
        repair: false,
        steps: VecDeque::new(),
    }))
}

fn refused(function: &Function) -> DeviceError {
    DeviceError::Invalid(format!("the mouse refused `{}`", function.name))
}

impl Mouse {
    /// `None` if the mouse refuses. Reports of keys on the same channel are dropped unread.
    fn send(&mut self, index: u8, function: &Function, data: &[u8]) -> Result<Option<Data>> {
        let packet = wire::packet(index, function, data);
        self.io.drain()?;
        self.io.write(&packet)?;
        let end = Instant::now() + TIMEOUT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(TransportError::Timeout.into());
            }
            let mut report = [0; REPORT];
            let length = self.io.read(&mut report, left)?;
            match wire::answer(&packet, report.get(..length).unwrap_or(&report)) {
                Answer::Data(data) => return Ok(Some(data)),
                Answer::Refused => return Ok(None),
                Answer::Other => {}
            }
        }
    }

    /// `None` if the mouse does not have the feature or refuses.
    fn try_ask(&mut self, function: &Function, data: &[u8]) -> Result<Option<Data>> {
        let index = match self.features.get(&function.page) {
            Some(index) => *index,
            None => {
                let page = function.page.to_be_bytes();
                let answer = self.send(0, &wire::FIND, &page)?;
                let index = answer.map_or(0, |[index, ..]| index);
                self.features.insert(function.page, index);
                index
            }
        };
        match index {
            0 => Ok(None),
            _ => self.send(index, function, data),
        }
    }

    fn ask(&mut self, function: &Function, data: &[u8]) -> Result<Data> {
        self.try_ask(function, data)?
            .ok_or_else(|| refused(function))
    }

    fn control_lights(&mut self, on: bool) -> Result<()> {
        let on = u8::from(on);
        self.ask(&wire::CONTROL_LIGHTS, &[on, on]).map(drop)
    }

    /// Finds the effect with one color of every light.
    fn find_effects(&mut self) -> Result<Vec<u8>> {
        let [count, ..] = self.ask(&wire::LIGHTS, &[])?;
        if usize::from(count) != self.params.lights.len() {
            let known = self.params.lights.len();
            return Err(DeviceError::Invalid(format!(
                "the mouse has {count} lights, its data file names {known}"
            )));
        }
        let mut fixed = Vec::new();
        for light in 0..count {
            let [_, _, _, effects, ..] = self.ask(&wire::LIGHT, &[light])?;
            let mut found = None;
            for effect in 0..effects {
                let [_, _, high, low, ..] = self.ask(&wire::EFFECT, &[light, effect])?;
                if u16::from_be_bytes([high, low]) == wire::FIXED {
                    found = Some(effect);
                    break;
                }
            }
            let missing = || DeviceError::Invalid(format!("light {light} takes no color"));
            fixed.push(found.ok_or_else(missing)?);
        }
        Ok(fixed)
    }

    fn startup(&mut self) -> Result<Option<bool>> {
        let answer = self.try_ask(&wire::GET_STARTUP, &[0, 1])?;
        Ok(answer.and_then(|answer| match answer {
            [0, 1, 1, ..] => Some(true),
            [0, 1, 2, ..] => Some(false),
            _ => None,
        }))
    }

    fn read_sector(&mut self, number: u16, size: usize) -> Result<Sector> {
        let mut sector = Vec::with_capacity(size);
        let [high, low] = number.to_be_bytes();
        for offset in (0..size).step_by(16) {
            let [a, b] = u16::try_from(offset).unwrap_or(u16::MAX).to_be_bytes();
            sector.extend(self.ask(&wire::READ, &[high, low, a, b])?);
        }
        Ok(sector)
    }

    fn load_memory(&mut self) -> Result<()> {
        let about = self.try_ask(&wire::MEMORY, &[])?;
        self.memory = match about.as_ref().and_then(Geometry::read) {
            Some(geometry) => {
                let read = |sector| self.read_sector(sector, geometry.size);
                Some(Memory::load(geometry, read)?)
            }
            None => None,
        };
        self.repair = false;
        Ok(())
    }

    /// Writes a whole sector and reads it back.
    fn write_sector(&mut self, number: u16, data: &[u8]) -> Result<()> {
        let [high, low] = number.to_be_bytes();
        let [a, b] = u16::try_from(data.len()).unwrap_or(u16::MAX).to_be_bytes();
        self.ask(&wire::START_WRITE, &[high, low, 0, 0, a, b])?;
        for part in data.chunks(16) {
            self.ask(&wire::WRITE, part)?;
        }
        self.ask(&wire::END_WRITE, &[])?;
        let got = self.read_sector(number, data.len())?;
        if got != data {
            return Err(DeviceError::BadReply {
                command: "read back",
                got,
            });
        }
        Ok(())
    }

    fn do_step(&mut self, step: Step) -> Result<()> {
        match step {
            Step::Dpi(dpi) => {
                let [high, low] = dpi.to_be_bytes();
                self.ask(&wire::SET_DPI, &[0, high, low]).map(drop)
            }
            Step::Startup(on) => {
                let state = if on { 1 } else { 2 };
                self.ask(&wire::SET_STARTUP, &[0, 1, state]).map(drop)
            }
            Step::Sector(number, data) => {
                let written = self.write_sector(number, &data);
                self.repair = written.is_err();
                if let Some(memory) = &mut self.memory {
                    match &written {
                        Ok(()) => memory.insert(number, data),
                        Err(_) => memory.lose(number),
                    }
                }
                written
            }
        }
    }
}

impl Device for Mouse {
    fn init(&mut self) -> Result<Info> {
        self.features.clear();
        self.steps.clear();
        self.fixed = self.find_effects()?;
        self.shown = vec![None; self.fixed.len()];
        let firmware = self.try_ask(&wire::FIRMWARE, &[0])?;
        let range = self.try_ask(&wire::DPI_RANGE, &[0])?;
        self.dpi = range.as_ref().and_then(DpiRange::read);
        self.has_startup = self.startup()?.is_some();
        self.load_memory()?;
        self.control_lights(true)?;
        let zone = |name: &String| Zone::new(name, 1);
        Ok(Info {
            firmware: firmware.as_ref().and_then(wire::firmware),
            zones: self.params.lights.iter().map(zone).collect(),
            ..Info::default()
        })
    }

    /// The mouse goes on with the lights of its profile.
    fn release(&mut self, _: Option<&[u8]>) -> Result<()> {
        self.control_lights(false)
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        Some(self)
    }
}

impl Lighting for Mouse {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()> {
        if leds.len() != self.fixed.len() {
            let message = format!("{} colors for {} lights", leds.len(), self.fixed.len());
            return Err(DeviceError::Invalid(message));
        }
        // Colors that do not change send nothing, and an unplugged mouse should still be noticed.
        self.io.drain()?;
        let lights = self.fixed.clone().into_iter().zip(self.shown.clone());
        for (light, (color, (effect, shown))) in (0_u8..).zip(leds.iter().zip(lights)) {
            if shown == Some(*color) {
                continue;
            }
            // The 2 is in every recording of G HUB. The last bytes stay 0, so nothing is stored.
            let data = [light, effect, color.r, color.g, color.b, 2];
            // Unknown until the mouse answers.
            let result = self.ask(&wire::SET_LIGHT, &data).map(drop);
            if let Some(shown) = self.shown.get_mut(usize::from(light)) {
                *shown = result.is_ok().then_some(*color);
            }
            result?;
        }
        Ok(())
    }
}

impl Settings for Mouse {
    fn read(&mut self) -> Result<Vec<Setting>> {
        let mut settings = Vec::new();
        if let Some(range) = self.dpi {
            let [_, high, low, ..] = self.ask(&wire::GET_DPI, &[0])?;
            settings.push(Setting {
                name: LIVE_DPI.into(),
                value: u16::from_be_bytes([high, low]).to_string(),
                stored: false,
                accepts: range.to_string(),
            });
        }
        if self.has_startup
            && let Some(on) = self.startup()?
        {
            settings.push(Setting {
                name: STARTUP.into(),
                value: if on { "yes" } else { "no" }.into(),
                stored: true,
                accepts: "yes or no".into(),
            });
        }
        if let (Some(memory), Some(range)) = (&self.memory, self.dpi) {
            settings.extend(memory.settings(&self.params, range));
        }
        Ok(settings)
    }

    fn is_stored(&self, name: &str) -> Option<bool> {
        match name {
            LIVE_DPI => self.dpi.map(|_| false),
            STARTUP => self.has_startup.then_some(true),
            _ => {
                let memory = self.memory.as_ref().filter(|_| self.dpi.is_some())?;
                memory.has(&self.params, name).then_some(true)
            }
        }
    }

    fn start_change(&mut self, values: &Values) -> Result<()> {
        self.steps.clear();
        let mut steps = VecDeque::new();
        if let (Some(memory), Some(range)) = (&self.memory, self.dpi) {
            let new = memory.with(&self.params, range, values);
            let new = new.map_err(DeviceError::Invalid)?;
            let changes = memory.changes(&new, self.repair);
            // As G HUB does: the profile in use also starts with its new resolution at once.
            let started = |profile| (memory.default_dpi(profile), new.default_dpi(profile));
            let started: BTreeMap<_, _> = changes.iter().map(|(n, _)| (*n, started(*n))).collect();
            steps.extend(changes.into_iter().map(|(n, data)| Step::Sector(n, data)));
            if !started.is_empty() {
                let [high, low, ..] = self.ask(&wire::CURRENT_PROFILE, &[])?;
                let current = started.get(&u16::from_be_bytes([high, low]));
                if let Some((old, Some(dpi))) = current
                    && *old != Some(*dpi)
                {
                    steps.push_back(Step::Dpi(*dpi));
                }
            }
        }
        if let Some(value) = values.get(STARTUP) {
            let on = match value.as_str() {
                "yes" => true,
                "no" => false,
                _ => {
                    let message = format!("{STARTUP}: `{value}` is not yes or no");
                    return Err(DeviceError::Invalid(message));
                }
            };
            if self.startup()? != Some(on) {
                steps.push_back(Step::Startup(on));
            }
        }
        if let (Some(value), Some(range)) = (values.get(LIVE_DPI), self.dpi) {
            let dpi = range.parse(value);
            let dpi = dpi.map_err(|e| DeviceError::Invalid(format!("{LIVE_DPI}: {e}")))?;
            steps.push_back(Step::Dpi(dpi));
        }
        self.steps = steps;
        Ok(())
    }

    fn change_step(&mut self) -> Result<bool> {
        if let Some(step) = self.steps.pop_front()
            && let Err(error) = self.do_step(step)
        {
            self.steps.clear();
            return Err(error);
        }
        Ok(self.steps.is_empty())
    }
}
