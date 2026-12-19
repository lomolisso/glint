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
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, Rgb};

pub const DRIVER: Driver = Driver {
    protocol: "gigabyte-gpu",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: Some(
        "The light controller of similar cards has stopped answering after light changes from \
         Linux, once for good.",
    ),
    open: Open::I2c(open),
    check: data::check_at::<Params, 0x71>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {}

impl data::Params for Params {}

fn open(io: Box<dyn I2cIo>, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    data::params::<Params>(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(Lights {
        io,
        shown: None,
        stopped: false,
    }))
}

/// The vendor's program waits as long after the mode.
const MODE_TIME: Duration = Duration::from_millis(10);

struct Lights {
    io: Box<dyn I2cIo>,
    /// The color on the card, if known.
    shown: Option<Rgb>,
    /// Set by the first failure and never cleared. More traffic could make a hung controller worse.
    stopped: bool,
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
        self.shown = None;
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
            zones: vec![Zone {
                name: "Card".into(),
                leds: 1,
            }],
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

impl Lighting for Lights {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<(), DeviceError> {
        let &[color] = leds else {
            return Err(DeviceError::Invalid(format!(
                "the card has one color, got {}",
                leds.len()
            )));
        };
        if self.shown != Some(color) {
            let first = self.shown.is_none();
            self.talk(|io| {
                if first {
                    io.write(&wire::FIXED_COLOR)?;
                    io.pause(MODE_TIME);
                }
                Ok(io.write(&wire::color(color))?)
            })?;
            self.shown = Some(color);
        }
        Ok(())
    }
}
