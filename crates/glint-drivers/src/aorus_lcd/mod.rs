//! The LCD Edge View panel on AORUS graphics cards.
//!
//! Ported from aorus-rtx30-lcd (MIT), with a hazard documented by aorus-lcd (GPL-3.0-or-later).

#[cfg(test)]
pub(crate) mod tests;
mod picture;
pub mod wire;

use std::time::Duration;

use glint_core::data;
use glint_core::device::{Panel, PanelSettings, PanelSpec, PanelStats, Progress, Upload};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind};

use wire::{Packet, Query};

/// The panel drops an incomplete packet after one second, according to aorus-lcd.
const RESYNC: Duration = Duration::from_millis(1500);
/// Time to take the settings before they are read back, as in aorus-rtx30-lcd.
const SETTLE: Duration = Duration::from_millis(300);
/// Pauses of an upload, as in aorus-rtx30-lcd.
const BEFORE_UPLOAD: Duration = Duration::from_millis(2500);
const UPLOAD_PAUSE: Duration = Duration::from_millis(500);
const PAGE_PAUSE: Duration = Duration::from_millis(1);
const REDRAW: Duration = Duration::from_secs(1);

pub const DRIVER: Driver = Driver {
    protocol: "aorus-lcd",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: None,
    max_fps: 30,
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
    Ok(Box::new(EdgeView {
        io,
        ready: false,
        overlaid: [false; 2],
        job: None,
    }))
}

struct EdgeView {
    io: Box<dyn I2cIo>,
    /// Whether the panel is known to expect the start of a packet. It counts bytes across writes,
    /// so after a broken one it would take values of the next packet for a command, and some
    /// values equal the commands that save and erase.
    ready: bool,
    /// Whether glint drew values over the stored picture and animation.
    overlaid: [bool; 2],
    job: Option<(Upload, Stage)>,
}

/// What an upload does next.
#[derive(Debug, Clone, Copy)]
enum Stage {
    Select,
    Begin,
    Erase,
    Page(usize),
    End,
    Check,
    Redraw,
    Show,
}

impl EdgeView {
    /// All writes go through here. Nothing is sent after a failure until `init` has worked.
    fn send(&mut self, packet: &Packet) -> Result<(), DeviceError> {
        if wire::holds_bootloader(packet) {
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

impl EdgeView {
    /// Only while nothing is uploaded, or the panel would store the command as a part of the picture.
    fn command(&mut self, packet: &Packet) -> Result<(), DeviceError> {
        if self.job.is_some() {
            return Err(DeviceError::Invalid("a picture is being stored".into()));
        }
        self.send(packet)
    }

    /// Each part is sent once. After a failure it is not known how much of it arrived, and the panel
    /// takes what it counts too much for commands. Without more data it ends the upload itself.
    fn step(&mut self, upload: &Upload, stage: Stage) -> Result<(Stage, Duration), DeviceError> {
        let layout = match upload.frames {
            0 => wire::PICTURE,
            _ => wire::ANIMATION,
        };
        Ok(match stage {
            Stage::Select => {
                self.check_idle()?;
                if upload.frames > 0 {
                    self.send(&wire::layout(layout))?;
                }
                (Stage::Begin, BEFORE_UPLOAD)
            }
            Stage::Begin => {
                self.send(&wire::upload(true))?;
                (Stage::Erase, UPLOAD_PAUSE)
            }
            Stage::Erase => {
                self.send(&wire::upload_header(upload))?;
                (Stage::Page(0), wire::erase_time(upload))
            }
            Stage::Page(number) => {
                self.send(&picture::page(upload, number))?;
                if number + 1 < picture::page_count(upload) {
                    (Stage::Page(number + 1), PAGE_PAUSE)
                } else {
                    (Stage::End, UPLOAD_PAUSE)
                }
            }
            Stage::End => {
                self.send(&wire::upload(false))?;
                (Stage::Check, REDRAW)
            }
            Stage::Check => {
                self.check_idle()?;
                (Stage::Redraw, Duration::ZERO)
            }
            // The panel draws the new picture only after another layout.
            Stage::Redraw => {
                self.send(&wire::layout(1))?;
                (Stage::Show, REDRAW)
            }
            Stage::Show => {
                self.send(&wire::layout(layout))?;
                (Stage::Show, Duration::ZERO)
            }
        })
    }

    fn check_idle(&mut self) -> Result<(), DeviceError> {
        let reply = self.ask(Query::Upload)?;
        if wire::idle(reply) {
            return Ok(());
        }
        self.ready = false;
        Err(bad_reply(Query::Upload, reply))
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
        self.job = None;
        self.io.pause(RESYNC);
        self.ready = true;
        let reply = self.ask(Query::Firmware)?;
        let Some(version) = wire::version(reply) else {
            self.ready = false;
            return Err(bad_reply(Query::Firmware, reply));
        };
        // In upload mode commands are not carried out and can abort the upload.
        self.check_idle()?;
        Ok(Info {
            firmware: Some(version),
            ..Info::default()
        })
    }

    /// No way back is known without saving. The panel keeps its last values.
    fn release(&mut self, _snapshot: Option<&[u8]>) -> Result<(), DeviceError> {
        if self.job.take().is_some() {
            self.ready = false;
            tracing::warn!("the picture is incomplete, store it again");
        }
        Ok(())
    }

    fn panel(&mut self) -> Option<&mut dyn Panel> {
        Some(self)
    }
}

impl Panel for EdgeView {
    fn spec(&self) -> PanelSpec {
        PanelSpec {
            layouts: &wire::LAYOUTS,
            stored: &wire::STORED,
            size: picture::SIZE,
            encode: picture::encode,
        }
    }

    fn configure(&mut self, settings: &PanelSettings) -> Result<(), DeviceError> {
        let &PanelSettings {
            on,
            layout,
            shown,
            interval,
            cycle,
            cycle_interval,
            overlay,
        } = settings;
        let turns = cycle.iter().take_while(|l| **l != 0).count();
        let (used, rest) = cycle.split_at(turns);
        let wanted = if turns == 0 { &[layout][..] } else { used };
        if let Some(wrong) = wanted.iter().find(|l| !wire::LAYOUTS.contains(l)) {
            return Err(DeviceError::Invalid(format!(
                "no layout {wrong}, use one of {:?}",
                wire::LAYOUTS
            )));
        }
        if rest.iter().any(|l| *l != 0) {
            return Err(DeviceError::Invalid("a gap in the cycle".into()));
        }
        if interval == 0 || (turns > 0 && cycle_interval == 0) {
            return Err(DeviceError::Invalid(
                "the interval must be at least one second".into(),
            ));
        }
        let (width, height) = picture::SIZE;
        if overlay.is_some_and(|o| o.x >= width || o.y >= height) {
            return Err(DeviceError::Invalid(format!(
                "the values must start inside of {width}x{height}"
            )));
        }
        let layout = if turns == 0 {
            self.command(&wire::layout(layout))?;
            layout
        } else {
            self.command(&wire::cycle(cycle, cycle_interval))?;
            self.io.pause(SETTLE);
            self.send(&wire::layout(wire::CYCLE))?;
            wire::CYCLE
        };
        for (i, kind) in [wire::PICTURE, wire::ANIMATION].into_iter().enumerate() {
            let over = overlay.filter(|_| wanted.contains(&kind));
            let before = self.overlaid.get_mut(i);
            // The command is only used for what a look asked for, and to undo that.
            if let Some(before) = before
                && (over.is_some() || *before)
            {
                *before = over.is_some();
                self.send(&wire::overlay(kind == wire::ANIMATION, over))?;
            }
        }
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
        self.command(&wire::stats(stats))
    }

    fn start_upload(&mut self, upload: Upload) -> Result<(), DeviceError> {
        if self.job.is_some() {
            return Err(DeviceError::Invalid("a picture is being stored".into()));
        }
        self.job = Some((upload, Stage::Select));
        Ok(())
    }

    fn upload_step(&mut self) -> Result<Progress, DeviceError> {
        let Some((upload, stage)) = self.job.take() else {
            return Ok(Progress::Done);
        };
        let (next, wait) = self.step(&upload, stage)?;
        if matches!(stage, Stage::Show) {
            return Ok(Progress::Done);
        }
        let percent = match next {
            Stage::Select | Stage::Begin | Stage::Erase => 0,
            Stage::Page(number) => number * 100 / picture::page_count(&upload),
            _ => 100,
        };
        self.job = Some((upload, next));
        Ok(Progress::Busy {
            percent: percent as u8,
            wait,
        })
    }
}
