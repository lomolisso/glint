//! MSI Mystic Light boards with 185-byte reports.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `MSIMotherboard185Controller`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::time::{Duration, Instant};

use glint_core::data;
use glint_core::device::{Lighting, Zone};
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, Rgb};

/// Pause between two color reports, as in OpenRGB.
const COLORS_GAP: Duration = Duration::from_millis(13);

pub const DRIVER: Driver = Driver {
    protocol: "msi-mystic-185",
    probe: Probe::Read,
    release: ReleaseKind::Snapshot,
    cooling: false,
    risk: Some(
        "OpenRGB warns that early versions of its code for this controller family could damage \
         boards it was not tested on.",
    ),
    // Every frame has pauses of 52 ms.
    max_fps: 18,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// LEDs on the board itself.
    pub onboard_leds: u8,
    /// Position of the 12 V header in the onboard color packet, if the board has one.
    pub jrgb_slot: Option<u8>,
    /// Addressable headers.
    pub headers: Vec<Header>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Header {
    Jrainbow1,
    Jrainbow2,
    Jrainbow3,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        if self.onboard_leds > 10 {
            return Err(format!("`onboard-leds` is {}, at most 10", self.onboard_leds));
        }
        if self.jrgb_slot.is_some_and(|slot| slot > 10) {
            return Err("`jrgb-slot` must be 0 to 10".into());
        }
        if self.jrgb_slot.is_some_and(|slot| slot < self.onboard_leds) {
            return Err("`jrgb-slot` is taken by an onboard LED".into());
        }
        let unique: std::collections::HashSet<_> = self.headers.iter().collect();
        if unique.len() != self.headers.len() {
            return Err("`headers` lists a header twice".into());
        }
        Ok(())
    }
}

impl Params {
    /// In wire order. A header counts as full, since nothing tells how many LEDs it has.
    fn zones(&self) -> Vec<Zone> {
        let zone = |name: &str, leds: u8| Zone {
            name: name.into(),
            leds: leds.into(),
        };
        let mut zones = Vec::new();
        for header in &self.headers {
            let name = match header {
                Header::Jrainbow1 => "jrainbow1",
                Header::Jrainbow2 => "jrainbow2",
                Header::Jrainbow3 => "jrainbow3",
            };
            zones.push(zone(name, header.max_leds()));
        }
        if self.onboard_leds > 0 {
            zones.push(zone("onboard", self.onboard_leds));
        }
        if self.jrgb_slot.is_some() {
            zones.push(zone("jrgb1", 1));
        }
        zones
    }
}

struct Board {
    io: Box<dyn HidIo>,
    params: Params,
    /// When the last color report went out. The next one waits if it would follow too soon.
    colors_at: Option<Instant>,
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Ok(Box::new(Board {
        io,
        params: data::params(file).map_err(DeviceError::Invalid)?,
        colors_at: None,
    }))
}

impl Board {
    /// The only place that sends the state report. It never lets the board save to flash.
    fn send_state(&mut self, state: &[u8]) -> Result<(), DeviceError> {
        let mut report: [u8; wire::STATE_LEN] = state
            .try_into()
            .ok()
            .filter(|r: &[u8; wire::STATE_LEN]| r[0] == wire::STATE)
            .ok_or_else(|| DeviceError::Invalid("not a state of this board".into()))?;
        report[wire::SAVE_FLAG] = 0;
        Ok(self.io.set_feature(&report)?)
    }

    fn send_colors(&mut self, report: &[u8]) -> Result<(), DeviceError> {
        // A frame later the gap has passed by itself, only reports of one frame need the wait.
        if self.colors_at.is_some_and(|at| at.elapsed() < COLORS_GAP) {
            self.io.pause(COLORS_GAP);
        }
        self.colors_at = Some(Instant::now());
        Ok(self.io.set_feature(report)?)
    }
}

impl Device for Board {
    /// Also the check that the board speaks this protocol: others have reports of another length.
    fn snapshot(&mut self) -> Result<Option<Vec<u8>>, DeviceError> {
        // Larger than the report, so that a longer one is noticed.
        let mut buf = [0; 256];
        buf[0] = wire::STATE;
        let length = self.io.get_feature(&mut buf)?;
        let state = buf.get(..length).unwrap_or(&buf);
        if state.len() != wire::STATE_LEN || state.first() != Some(&wire::STATE) {
            return Err(DeviceError::BadReply {
                command: "read state",
                got: state.to_vec(),
            });
        }
        let direct = state.get(wire::MASTER_EFFECT) == Some(&wire::DIRECT);
        Ok((!direct).then(|| state.to_vec()))
    }

    fn init(&mut self) -> Result<Info, DeviceError> {
        self.send_state(&wire::direct_mode(&self.params.headers))?;
        Ok(Info {
            zones: self.params.zones(),
            ..Info::default()
        })
    }

    fn release(&mut self, snapshot: Option<&[u8]>) -> Result<(), DeviceError> {
        let snapshot =
            snapshot.ok_or_else(|| DeviceError::Invalid("no state to restore".into()))?;
        self.send_state(snapshot)
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }
}

impl Lighting for Board {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<(), DeviceError> {
        let expected: usize = self.params.zones().iter().map(|z| z.leds).sum();
        if leds.len() != expected {
            let message = format!("{} colors for {expected} LEDs", leds.len());
            return Err(DeviceError::Invalid(message));
        }
        for report in wire::frame(&self.params, leds) {
            self.send_colors(&report)?;
        }
        Ok(())
    }
}
