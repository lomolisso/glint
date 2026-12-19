//! Pictures and animations for screens.

use std::path::Path;
use std::time::Duration;

use glint_core::Frame;

use crate::Error;

/// A picture or animation, scaled to a screen.
#[derive(Debug)]
pub struct Clip {}

impl Clip {
    /// Reads a PNG, JPEG or GIF. Size and number of frames are limited.
    pub fn load(_path: &Path, _width: u16, _height: u16) -> Result<Self, Error> {
        Err(Error::NotImplemented)
    }

    /// The frame to show at `time` since the start, and how long it stays. Animations repeat.
    pub fn frame(&self, _time: Duration) -> Option<(&Frame, Duration)> {
        None
    }
}
