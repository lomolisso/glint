//! The 480x480 screen on Corsair Elite LCD coolers.
//!
//! Ported from OpenLinkHub (GPL-3.0-or-later), `src/devices/cc` and `src/devices/lcd`.

#[cfg(test)]
pub(crate) mod tests;
mod cache;
pub mod wire;

use glint_core::data;
use glint_core::device::{Screen, ScreenSettings};
use glint_core::transport::HidIo;
use glint_core::{Device, DeviceError, Driver, Frame, Info, Open, Probe, ReleaseKind};

pub const DRIVER: Driver = Driver {
    protocol: "corsair-lcd",
    probe: Probe::Passive,
    release: ReleaseKind::Command,
    cooling: false,
    risk: None,
    max_fps: 30,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Width and height in pixels.
    pub size: u16,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        match self.size {
            1..=1024 => Ok(()),
            other => Err(format!("`size` is {other}, expected 1 to 1024")),
        }
    }
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    Ok(Box::new(Lcd::new(io, file)?))
}

struct Lcd {
    io: Box<dyn HidIo>,
    size: u16,
    /// Sent again by every `init`, so they survive a suspend.
    settings: ScreenSettings,
    jpegs: cache::Cache,
}

impl Lcd {
    fn new(io: Box<dyn HidIo>, file: &str) -> Result<Self, DeviceError> {
        let Params { size } = data::params(file).map_err(DeviceError::Invalid)?;
        Ok(Self {
            io,
            size,
            settings: ScreenSettings {
                brightness: 100,
                rotation: 0,
            },
            jpegs: cache::Cache::default(),
        })
    }

    fn set_backlight(&mut self) -> Result<(), DeviceError> {
        let report = wire::backlight(self.settings.brightness);
        Ok(self.io.set_feature(&report)?)
    }

    fn set_rotation(&mut self) -> Result<(), DeviceError> {
        let report = wire::rotation(self.settings.rotation);
        Ok(self.io.set_feature(&report)?)
    }

    fn send_jpeg(&mut self, jpeg: &[u8]) -> Result<(), DeviceError> {
        if jpeg.len() > wire::MAX_JPEG {
            return Err(DeviceError::Invalid(format!(
                "the picture has {} bytes as JPEG, the screen takes at most {}",
                jpeg.len(),
                wire::MAX_JPEG
            )));
        }
        for packet in wire::packets(jpeg) {
            self.io.write(&packet)?;
        }
        Ok(())
    }
}

impl Device for Lcd {
    /// OpenLinkHub does not send the rotation here, so it can lose it after a restart.
    fn init(&mut self) -> Result<Info, DeviceError> {
        self.set_backlight()?;
        self.set_rotation()?;
        Ok(Info {
            screen: Some((self.size, self.size)),
            ..Info::default()
        })
    }

    fn release(&mut self, _: Option<&[u8]>) -> Result<(), DeviceError> {
        self.hide()
    }

    fn screen(&mut self) -> Option<&mut dyn Screen> {
        Some(self)
    }
}

impl Screen for Lcd {
    fn configure(&mut self, settings: ScreenSettings) -> Result<(), DeviceError> {
        if settings.brightness > 100 || settings.rotation > 3 {
            return Err(DeviceError::Invalid(format!(
                "brightness must be 0 to 100 and rotation 0 to 3, not {} and {}",
                settings.brightness, settings.rotation
            )));
        }
        self.settings = settings;
        self.set_backlight()?;
        self.set_rotation()
    }

    fn show_again(&mut self, key: u64) -> Result<bool, DeviceError> {
        match self.jpegs.get(key) {
            Some(jpeg) => self.send_jpeg(&jpeg).map(|()| true),
            None => Ok(false),
        }
    }

    fn show(&mut self, frame: &Frame, key: Option<u64>) -> Result<(), DeviceError> {
        let size = usize::from(self.size);
        if (frame.width, frame.height) != (self.size, self.size)
            || frame.rgb.len() != size * size * 3
        {
            return Err(DeviceError::Invalid(format!(
                "a frame must be {size}x{size} pixels, not {}x{} with {} bytes",
                frame.width,
                frame.height,
                frame.rgb.len()
            )));
        }
        let jpeg = wire::jpeg(&frame.rgb, self.size)
            .map_err(|e| DeviceError::Invalid(format!("JPEG: {e}")))?;
        if let Some(key) = key {
            self.jpegs.add(key, &jpeg);
        }
        self.send_jpeg(&jpeg)
    }

    /// Sends every report even if one fails, and returns the first error.
    fn hide(&mut self) -> Result<(), DeviceError> {
        let mut result = Ok(());
        for report in &wire::RELEASE {
            result = result.and(self.io.set_feature(report));
        }
        Ok(result?)
    }
}
