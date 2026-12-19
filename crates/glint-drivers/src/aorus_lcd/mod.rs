//! The LCD Edge View panel on AORUS graphics cards. Built-in layouts only, no uploads.
//!
//! Ported from aorus-rtx30-lcd (MIT), with a hazard documented by aorus-lcd (GPL-3.0-or-later).

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use glint_core::data;
use glint_core::device::{Panel, PanelSettings, PanelStats};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind};

use wire::{Packet, Query};

pub const DRIVER: Driver = Driver {
    protocol: "aorus-lcd",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: None,
    open: Open::I2c(open),
    check: data::check_at::<Params, 0x61>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {}

impl data::Params for Params {}

fn open(io: Box<dyn I2cIo>, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    data::params::<Params>(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(EdgeView { io }))
}

struct EdgeView {
    io: Box<dyn I2cIo>,
}

impl EdgeView {
    /// All writes go through here.
    fn send(&mut self, packet: &Packet) -> Result<(), DeviceError> {
        if wire::enters_bootloader(packet) {
            return Err(DeviceError::Invalid(
                "these values would restart the panel into its bootloader".into(),
            ));
        }
        Ok(self.io.write(packet)?)
    }

    fn ask(&mut self, query: Query) -> Result<[u8; 4], DeviceError> {
        self.send(&query.packet())?;
        let mut reply = [0; 4];
        self.io.read(&mut reply)?;
        if reply[0] != query as u8 {
            return Err(bad_reply(query, reply));
        }
        Ok(reply)
    }
}

fn bad_reply(query: Query, reply: [u8; 4]) -> DeviceError {
    DeviceError::BadReply {
        command: query.name(),
        got: reply.to_vec(),
    }
}

impl Device for EdgeView {
    fn init(&mut self) -> Result<Info, DeviceError> {
        let reply = self.ask(Query::Firmware)?;
        let version = wire::version(reply).ok_or_else(|| bad_reply(Query::Firmware, reply))?;
        // During an upload the panel would write our commands to flash as picture data.
        let reply = self.ask(Query::Upload)?;
        if !wire::idle(reply) {
            return Err(bad_reply(Query::Upload, reply));
        }
        Ok(Info {
            firmware: Some(version),
            ..Info::default()
        })
    }

    /// No way back is known without saving. The panel keeps its last values.
    fn release(&mut self, _snapshot: Option<&[u8]>) -> Result<(), DeviceError> {
        Ok(())
    }

    fn panel(&mut self) -> Option<&mut dyn Panel> {
        Some(self)
    }
}

impl Panel for EdgeView {
    fn configure(&mut self, settings: &PanelSettings) -> Result<(), DeviceError> {
        let &PanelSettings {
            on,
            layout,
            shown,
            interval,
        } = settings;
        if !wire::BUILT_IN.contains(&layout) {
            return Err(DeviceError::Invalid(format!(
                "layout {layout} is not built in, use one of {:?}",
                wire::BUILT_IN
            )));
        }
        if interval == 0 {
            return Err(DeviceError::Invalid(
                "the interval must be at least one second".into(),
            ));
        }
        self.send(&wire::layout(layout))?;
        self.send(&wire::shown(shown, interval))?;
        // Last, in case another command turns the panel on.
        self.send(&wire::power(on))?;

        // Commands are not acknowledged, so look at the result.
        let state = wire::parse_layout(self.ask(Query::Layout)?);
        let values = wire::parse_shown(self.ask(Query::Shown)?);
        if state != (layout, on) || values != (shown, interval) {
            tracing::warn!(?state, ?values, "the panel did not take all settings");
        }
        Ok(())
    }

    fn show_stats(&mut self, stats: &PanelStats) -> Result<(), DeviceError> {
        self.send(&wire::stats(stats))
    }
}
