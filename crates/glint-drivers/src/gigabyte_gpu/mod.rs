//! Gigabyte graphics card lights (RGB Fusion 2). One color for the whole card.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `GigabyteRGBFusion2GPUController`. The order of the commands
//! follows the vendor's program, which sets the mode once and not before every color.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::time::Duration;

use glint_core::data;
use glint_core::device::{Lighting, Zone};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, Rgb, TransportError};

pub const DRIVER: Driver = Driver {
    protocol: "gigabyte-gpu",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: Some(
        "The light controller of similar cards has stopped answering after light changes from \
         Linux, once for good.",
    ),
    // A full frame takes about 20 packets, and the driver of the card keeps a core busy for each.
    max_fps: 5,
    open: Open::I2c(open),
    check: data::check_at::<Params, 0x71>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Number of fan rings with 8 colors each. Without it the card has one color.
    #[serde(default)]
    pub rings: u8,
    /// Lights with one color each, next to the rings.
    #[serde(default)]
    pub areas: Vec<Area>,
}

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Area {
    /// Number of the area in the protocol: 3, 5 or 6.
    pub id: u8,
    pub name: String,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        if self.rings > 3 {
            return Err(format!("`rings` is {}, expected 0 to 3", self.rings));
        }
        if self.rings == 0 && !self.areas.is_empty() {
            return Err("`areas` needs `rings`".into());
        }
        for (i, area) in self.areas.iter().enumerate() {
            if wire::area_color(area.id, Rgb::BLACK).is_none() {
                return Err(format!("area {} does not exist, use 3, 5 or 6", area.id));
            }
            let mut before = self.areas.iter().take(i);
            if before.any(|a| a.id == area.id || a.name == area.name) {
                return Err(format!("area {} `{}` is there twice", area.id, area.name));
            }
        }
        Ok(())
    }
}

fn open(io: Box<dyn I2cIo>, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    let params = data::params::<Params>(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(Lights {
        io,
        params,
        shown: Shown::Unknown,
        stopped: false,
    }))
}

/// The vendor's program waits as long after the mode, and after the colors of an area.
const MODE_TIME: Duration = Duration::from_millis(10);
/// And as long after each pair of a ring.
const PAIR_TIME: Duration = Duration::from_millis(2);
/// Pauses before a packet that failed is sent again. NVAPI on Windows fails a packet now and then
/// while the controller is fine, as a restart shows. A hung one gets at most two packets more.
const RESEND: [Duration; 2] = [Duration::from_millis(10), Duration::from_millis(100)];

/// Sends a packet, again after a failure that may pass. Every packet of this driver sets a mode or
/// colors, so one that arrives twice does no harm.
fn send(io: &mut dyn I2cIo, packet: &[u8]) -> Result<(), TransportError> {
    let mut result = io.write(packet);
    for pause in RESEND {
        match &result {
            Err(error @ (TransportError::Io(_) | TransportError::Timeout | TransportError::Busy)) => {
                tracing::warn!("the light controller did not take a packet, sending it again: {error}");
                io.pause(pause);
                result = io.write(packet);
            }
            _ => break,
        }
    }
    result
}

struct Lights {
    io: Box<dyn I2cIo>,
    params: Params,
    shown: Shown,
    /// Set by the first failure that a resend did not cure, and never cleared. More traffic could
    /// make a hung controller worse.
    stopped: bool,
}

/// What the card shows, if known.
enum Shown {
    Unknown,
    /// One color everywhere, which takes a single packet.
    Same(Rgb),
    /// A color for every LED. The card stays in this state, so that modes do not go back and forth.
    Each(Vec<Rgb>),
}

impl Lights {
    /// All traffic goes through here, so nothing is sent after a failure.
    fn talk<T>(
        &mut self,
        work: impl FnOnce(&mut dyn I2cIo) -> Result<T, DeviceError>,
    ) -> Result<T, DeviceError> {
        if self.stopped {
            return Err(DeviceError::Invalid(
                "the light controller failed before and is left alone".into(),
            ));
        }
        let result = work(self.io.as_mut());
        self.stopped = result.is_err();
        result
    }
}

impl Device for Lights {
    fn init(&mut self) -> Result<Info, DeviceError> {
        self.shown = Shown::Unknown;
        let version = self.talk(|io| {
            let mut reply = [0; 4];
            io.write(&wire::PROBE)?;
            io.read(&mut reply)?;
            wire::version(reply).ok_or_else(|| DeviceError::BadReply {
                command: "probe",
                got: reply.to_vec(),
            })
        })?;
        Ok(Info {
            firmware: Some(version),
            zones: self.params.zones(),
            ..Info::default()
        })
    }

    /// No way back is known, the last color stays.
    fn release(&mut self, _snapshot: Option<&[u8]>) -> Result<(), DeviceError> {
        Ok(())
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }
}

impl Params {
    fn zones(&self) -> Vec<Zone> {
        if self.rings == 0 {
            let name = "Card".into();
            return vec![Zone { name, leds: 1 }];
        }
        let rings = (1..=self.rings).map(|n| Zone {
            name: format!("Fan {n}"),
            leds: wire::RING,
        });
        let areas = self.areas.iter().map(|area| Zone {
            name: area.name.clone(),
            leds: 1,
        });
        rings.chain(areas).collect()
    }
}

impl Lighting for Lights {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<(), DeviceError> {
        let expected: usize = self.params.zones().iter().map(|z| z.leds).sum();
        let first = match leds {
            [first, ..] if leds.len() == expected => *first,
            _ => {
                let got = leds.len();
                let problem = format!("the card has {expected} colors, got {got}");
                return Err(DeviceError::Invalid(problem));
            }
        };
        let same = leds.iter().all(|led| *led == first);
        let shown = std::mem::replace(&mut self.shown, Shown::Unknown);
        self.shown = match shown {
            Shown::Same(color) if same && color == first => Shown::Same(color),
            Shown::Same(_) if same => {
                self.talk(|io| Ok(send(io, &wire::color(first))?))?;
                Shown::Same(first)
            }
            Shown::Unknown if same => {
                self.talk(|io| {
                    send(io, &wire::fixed_color(wire::ALL))?;
                    io.pause(MODE_TIME);
                    Ok(send(io, &wire::color(first))?)
                })?;
                Shown::Same(first)
            }
            Shown::Each(before) => {
                self.set_each(leds, Some(&before))?;
                Shown::Each(leds.to_vec())
            }
            Shown::Same(_) | Shown::Unknown => {
                self.set_each(leds, None)?;
                Shown::Each(leds.to_vec())
            }
        };
        Ok(())
    }
}

impl Lights {
    /// Sends the areas that changed, each as the vendor's program does it, but never the command that
    /// saves them afterwards.
    fn set_each(&mut self, leds: &[Rgb], before: Option<&[Rgb]>) -> Result<(), DeviceError> {
        let (rings, areas) = leds.split_at(usize::from(self.params.rings) * wire::RING);
        let old = before.map(|b| b.split_at(rings.len()));
        if old.is_none_or(|(old, _)| old != rings) {
            self.talk(|io| {
                send(io, &wire::fixed_color(wire::RINGS))?;
                io.pause(MODE_TIME);
                let (pairs, _) = rings.as_chunks::<2>();
                for (pair, [a, b]) in (0..).zip(pairs) {
                    send(io, &wire::ring_pair(pair, *a, *b))?;
                    io.pause(PAIR_TIME);
                }
                io.pause(MODE_TIME);
                Ok(())
            })?;
        }
        let ids: Vec<u8> = self.params.areas.iter().map(|a| a.id).collect();
        for (i, (id, color)) in ids.into_iter().zip(areas).enumerate() {
            if old.is_some_and(|(_, old)| old.get(i) == Some(color)) {
                continue;
            }
            let Some(packet) = wire::area_color(id, *color) else {
                continue;
            };
            self.talk(|io| {
                send(io, &wire::fixed_color(id))?;
                io.pause(MODE_TIME);
                send(io, &packet)?;
                io.pause(PAIR_TIME);
                // The vendor's program does this for area 6 only.
                if id == 6 {
                    send(io, &wire::fixed_color(id))?;
                    io.pause(MODE_TIME);
                }
                Ok(())
            })?;
        }
        Ok(())
    }
}
