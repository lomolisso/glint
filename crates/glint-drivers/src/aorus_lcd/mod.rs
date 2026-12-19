//! The LCD Edge View panel on AORUS graphics cards. Built-in layouts only, no uploads.
//!
//! Ported from aorus-rtx30-lcd (MIT), with a hazard documented by aorus-lcd (GPL-3.0-or-later).

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::time::Duration;

use glint_core::data;
use glint_core::device::{Panel, PanelSettings, PanelStats};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind};

use wire::{Packet, Query};

/// The panel drops an incomplete packet after one second, according to aorus-lcd.
const RESYNC: Duration = Duration::from_millis(1500);
/// Time to take the settings before they are read back, as in aorus-rtx30-lcd.
const SETTLE: Duration = Duration::from_millis(300);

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
    Ok(Box::new(EdgeView { io, ready: false }))
}

struct EdgeView {
    io: Box<dyn I2cIo>,
    /// Whether the panel is known to expect the start of a packet. It counts bytes across writes,
    /// so after a broken one it would take values of the next packet for a command, and some
    /// values equal the commands that save and erase.
    ready: bool,
}

impl EdgeView {
    /// All writes go through here. Nothing is sent after a failure until `init` has worked.
    fn send(&mut self, packet: &Packet) -> Result<(), DeviceError> {
        if wire::enters_bootloader(packet) {
            return Err(DeviceError::Invalid(
                "these values would restart the panel into its bootloader".into(),
            ));
        }
        if !self.ready {
            return Err(DeviceError::Invalid(
                "the panel must be started again after an error".into(),
            ));
        }
        let result = self.io.write(packet);
        self.ready = result.is_ok();
        Ok(result?)
    }

    fn ask(&mut self, query: Query) -> Result<[u8; 4], DeviceError> {
        self.send(&query.packet())?;
        let mut reply = [0; 4];
        let result = self.io.read(&mut reply);
        self.ready = result.is_ok() && reply[0] == query as u8;
        result?;
        if !self.ready {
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
    /// The queries hold nothing but zeros after the header, so they do no harm even if the panel
    /// is in the middle of a packet. Then their answers are wrong and nothing else is sent.
    fn init(&mut self) -> Result<Info, DeviceError> {
        self.io.pause(RESYNC);
        self.ready = true;
        let reply = self.ask(Query::Firmware)?;
        let Some(version) = wire::version(reply) else {
            self.ready = false;
            return Err(bad_reply(Query::Firmware, reply));
        };
        // In upload mode commands are not carried out and can abort the upload.
        let reply = self.ask(Query::Upload)?;
        if !wire::idle(reply) {
            self.ready = false;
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
    fn layouts(&self) -> &'static [u8] {
        &wire::BUILT_IN
    }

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
        self.io.pause(SETTLE);
        let state = wire::parse_layout(self.ask(Query::Layout)?);
        let values = wire::parse_shown(self.ask(Query::Shown)?);
        if state != (layout, on) || values != (shown, interval) {
            tracing::warn!(?state, ?values, "the panel did not take all settings");
        }
        // The panel resets its bus if no write follows a read within a second.
        self.send(&wire::power(on))
    }

    fn show_stats(&mut self, stats: &PanelStats) -> Result<(), DeviceError> {
        self.send(&wire::stats(stats))
    }
}
