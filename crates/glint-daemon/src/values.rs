//! Values that effects and gauges follow.

use std::time::Instant;

use glint_client::types::Role;
use glint_cooling::source::{self, Reader, SourceId};
use glint_core::Celsius;

use crate::board::Status;
use crate::look::{Heat, Source};
use crate::sys;

/// Reads the values of one pass.
pub struct Values<'a> {
    pub devices: &'a [Status],
    pub reader: &'a mut Reader,
    /// In percent.
    pub cpu_load: Option<f64>,
    pub now: Instant,
}

impl Values<'_> {
    /// `None` if the source fails.
    pub fn read(&mut self, source: &Source) -> Option<u32> {
        let value = match source {
            Source::Heat(heat) => self.temperature(heat)?.get(),
            Source::CpuLoad => self.cpu_load?,
            Source::GpuLoad => self.reader.nvidia_load(0).ok()?.into(),
            Source::Pump => {
                let mut channels = self.devices.iter().flat_map(|s| &s.device.channels);
                let pump = channels.find(|c| c.role == Role::Pump && !c.asked)?;
                pump.rpm?.into()
            }
        };
        Some(value.round().max(0.0) as u32)
    }

    /// `None` if the source fails. The effects then show their hottest color.
    pub fn temperature(&mut self, heat: &Heat) -> Option<Celsius> {
        match heat {
            Heat::Sensor { device, sensor } => self
                .devices
                .iter()
                .find(|s| s.device.name == *device)?
                .readings
                .iter()
                .find(|r| r.info.name == *sensor)?
                .fresh(self.now),
            Heat::Any(kind) => self
                .devices
                .iter()
                .flat_map(|s| &s.readings)
                .filter(|r| r.info.kind == *kind)
                .filter_map(|r| r.fresh(self.now))
                .max_by(|a, b| a.get().total_cmp(&b.get())),
            Heat::Gpu => self.reader.read(&SourceId::Nvidia { index: 0 }).ok(),
            Heat::Cpu => source::processors().find_map(|source| self.reader.read(&source).ok()),
        }
    }
}

/// How busy the processor was between two calls.
#[derive(Default)]
pub struct CpuLoad {
    /// Busy and whole time since the start of the computer.
    last: Option<(u64, u64)>,
}

impl CpuLoad {
    pub fn read(&mut self) -> Option<f64> {
        self.step(sys::cpu_times()?)
    }

    fn step(&mut self, (busy, all): (u64, u64)) -> Option<f64> {
        let (old_busy, old_all) = self.last.replace((busy, all))?;
        let passed = all.checked_sub(old_all).filter(|t| *t > 0)?;
        Some(busy.saturating_sub(old_busy) as f64 * 100.0 / passed as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_load_is_the_busy_part_since_the_last_call() {
        let mut load = CpuLoad::default();
        assert_eq!(load.step((20, 100)), None);
        assert_eq!(load.step((50, 200)), Some(30.0));
        assert_eq!(load.step((50, 200)), None, "no time passed");
    }
}
