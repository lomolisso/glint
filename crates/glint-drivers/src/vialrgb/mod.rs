//! Lights of keyboards with Vial, a version of the open QMK firmware.
//!
//! From the firmware, `quantum/vialrgb.c` (GPL-2.0-or-later), and OpenRGB (GPL-2.0-or-later),
//! `QMKVialRGBController`.
//!
//! glint takes only the lights. Keys and macros belong to the Vial app.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::time::{Duration, Instant};

use glint_core::data;
use glint_core::device::{Lighting, Zone};
use glint_core::transport::HidIo;
use glint_core::{
    Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, Rgb, TransportError,
};

use wire::{COLORS, Light, Mode, Reply, Report};

type Result<T> = std::result::Result<T, DeviceError>;

const TIMEOUT: Duration = Duration::from_millis(500);
const LOOK_EVERY: Duration = Duration::from_secs(5);
/// The firmware counts its lights with one byte.
const MOST_LIGHTS: u16 = 255;

pub const DRIVER: Driver = Driver {
    protocol: "vialrgb",
    probe: Probe::Read,
    release: ReleaseKind::Snapshot,
    cooling: false,
    risk: None,
    max_fps: 30,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

/// None. The keyboard says where its lights are.
#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Params {}

impl data::Params for Params {}

struct Keyboard {
    io: Box<dyn HidIo>,
    /// For each color of a frame, the number of its light in the firmware.
    order: Vec<usize>,
    /// In the order of the firmware.
    shown: Vec<Option<Rgb>>,
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>> {
    data::params::<Params>(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(Keyboard {
        io,
        order: Vec::new(),
        shown: Vec::new(),
    }))
}

fn bad(command: &'static str, got: Vec<u8>) -> DeviceError {
    DeviceError::BadReply { command, got }
}

impl Keyboard {
    /// The keyboard answers everything, also what the Vial app asks at the same time.
    fn ask(&mut self, request: &Report) -> Result<Vec<u8>> {
        self.io.drain()?;
        self.io.write(request)?;
        let end = Instant::now() + TIMEOUT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(TransportError::Timeout.into());
            }
            let mut answer = wire::Answer::default();
            let length = self.io.read(&mut answer, left)?;
            match wire::reply(request, answer.get(..length).unwrap_or(&answer)) {
                Reply::Data(data) => return Ok(data),
                Reply::Unknown => {
                    let message = "the firmware of the keyboard has no VialRGB";
                    return Err(DeviceError::Invalid(message.into()));
                }
                Reply::Other => {}
            }
        }
    }

    fn mode(&mut self) -> Result<Mode> {
        let data = self.ask(&wire::get_mode())?;
        Mode::read(&data).ok_or_else(|| bad("read mode", data))
    }

    /// Colors are sent back as they came, so a lost or cut one is noticed.
    fn send_colors(&mut self, request: &Report) -> Result<()> {
        let answer = self.ask(request)?;
        if request.get(3..) != Some(answer.as_slice()) {
            return Err(bad("colors", answer));
        }
        Ok(())
    }
}

impl Device for Keyboard {
    fn snapshot(&mut self) -> Result<Option<Vec<u8>>> {
        let data = self.ask(&wire::get_info())?;
        match data.first_chunk().map(|v| u16::from_le_bytes(*v)) {
            Some(wire::VERSION) => {}
            _ => return Err(bad("read version", data)),
        }
        let mode = self.mode()?;
        Ok((mode.number() != wire::DIRECT).then(|| mode.0.to_vec()))
    }

    /// Lights are in two zones: those of the keys, and the others. Both go from left to right.
    fn init(&mut self) -> Result<Info> {
        let data = self.ask(&wire::get_count())?;
        let count = data.first_chunk().map_or(0, |n| u16::from_le_bytes(*n));
        if !(1..=MOST_LIGHTS).contains(&count) {
            return Err(bad("count lights", data));
        }
        let mut lights = Vec::new();
        for number in 0..count {
            let data = self.ask(&wire::get_light(number))?;
            let light = Light::read(&data).ok_or_else(|| bad("find light", data))?;
            lights.push((usize::from(number), light));
        }
        lights.sort_by_key(|(_, light)| (light.underglow, light.x, light.y));
        self.shown = vec![None; lights.len()];
        self.order = lights.iter().map(|(number, _)| *number).collect();

        let mode = self.mode()?;
        self.ask(&wire::set_mode(&mode.direct()))?;

        let zone = |name: &str, underglow| {
            let lights = lights.iter().filter(|(_, l)| l.underglow == underglow);
            let places: Vec<_> = lights.map(|(_, l)| (l.x, l.y)).collect();
            Zone {
                name: name.into(),
                leds: places.len(),
                places,
            }
        };
        let mut zones = vec![zone("keys", false), zone("underglow", true)];
        zones.retain(|zone| zone.leds > 0);
        Ok(Info {
            zones,
            ..Info::default()
        })
    }

    fn release(&mut self, snapshot: Option<&[u8]>) -> Result<()> {
        let mode = snapshot.and_then(Mode::read);
        let mode = mode.ok_or_else(|| DeviceError::Invalid("no state to restore".into()))?;
        self.ask(&wire::set_mode(&mode)).map(drop)
    }

    fn keepalive_every(&self) -> Option<Duration> {
        Some(LOOK_EVERY)
    }

    /// The keyboard needs none. This only notices that it was unplugged, and sends nothing.
    fn keepalive(&mut self) -> Result<()> {
        Ok(self.io.drain()?)
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }
}

impl Lighting for Keyboard {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()> {
        if leds.len() != self.order.len() {
            let message = format!("{} colors for {} lights", leds.len(), self.order.len());
            return Err(DeviceError::Invalid(message));
        }
        let mut frame = vec![Rgb::BLACK; leds.len()];
        for (number, color) in self.order.iter().zip(leds) {
            if let Some(place) = frame.get_mut(*number) {
                *place = *color;
            }
        }
        for (first, colors) in (0..).step_by(COLORS).zip(frame.chunks(COLORS)) {
            let at = usize::from(first);
            let shown = self.shown.get(at..at + colors.len()).unwrap_or_default();
            if shown.iter().copied().eq(colors.iter().copied().map(Some)) {
                continue;
            }
            self.send_colors(&wire::colors(first, colors))?;
            for (shown, color) in self.shown.iter_mut().skip(at).zip(colors) {
                *shown = Some(*color);
            }
        }
        Ok(())
    }
}
