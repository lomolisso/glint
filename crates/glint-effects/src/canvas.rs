//! What a screen shows at one moment, drawn only when someone needs the pixels.

use std::sync::Arc;
use std::time::Duration;

use glint_core::{Frame, Rgb};

use crate::gauge::Layer;
use crate::orbit::Orbit;
use crate::screen::Clip;

/// From the bottom to the top. All parts are made for `size`.
#[derive(Debug, Clone, Default)]
pub struct Canvas {
    pub size: (u16, u16),
    /// A frame of an animation, or black.
    pub picture: Option<(Arc<Clip>, usize)>,
    /// With the time since the start and the time of one round.
    pub orbit: Option<(Arc<Orbit>, Duration, Duration)>,
    pub gauges: Option<Arc<Layer>>,
    /// Two canvases with the same key look the same. `None` if this one hardly comes back.
    pub key: Option<u64>,
}

impl Canvas {
    pub fn draw(&self) -> Frame {
        let picture = self.picture.as_ref();
        let picture = picture.and_then(|(clip, number)| clip.frames().get(*number));
        let (width, height) = self.size;
        let mut frame = match picture {
            Some((picture, _)) => picture.clone(),
            None => Frame::solid(width, height, Rgb::BLACK),
        };
        if let Some((orbit, time, round)) = &self.orbit {
            orbit.draw(*time, *round, &mut frame);
        }
        if let Some(gauges) = &self.gauges {
            gauges.draw(&mut frame);
        }
        frame
    }
}
