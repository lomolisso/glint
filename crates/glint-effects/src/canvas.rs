//! What a screen shows at one moment, drawn only when and where someone needs the pixels.

use std::sync::Arc;
use std::time::Duration;

use glint_core::device::Picture;
use glint_core::{Area, Frame, Rgb};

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
    /// Of everything, and of everything below the gauges. `None` if this one hardly comes back.
    pub keys: Option<(u64, u64)>,
}

impl Picture for Canvas {
    fn size(&self) -> (u16, u16) {
        self.size
    }

    fn draw(&self, area: Area) -> Frame {
        let picture = self.picture.as_ref();
        let picture = picture.and_then(|(clip, number)| clip.frames().get(*number));
        let mut frame = match picture {
            Some((picture, _)) => picture.crop(area),
            None => Frame::solid(area.width, area.height, Rgb::BLACK),
        };
        if let Some((orbit, time, round)) = &self.orbit {
            orbit.draw(*time, *round, area, &mut frame);
        }
        if let Some(gauges) = &self.gauges {
            gauges.draw(area, &mut frame);
        }
        frame
    }

    fn key(&self) -> Option<u64> {
        self.keys.map(|(key, _)| key)
    }

    fn base(&self) -> Option<(u64, Area)> {
        let (_, base) = self.keys?;
        Some((base, self.gauges.as_ref()?.area()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gauge::Gauge;

    /// Every part of a picture equals the same part of the whole one.
    #[test]
    fn an_area_is_drawn_like_the_whole() {
        let size = (480, 480);
        let mut below = Frame::solid(480, 480, Rgb::BLACK);
        for (i, byte) in below.rgb.iter_mut().enumerate() {
            *byte = (i % 241) as u8;
        }
        let gauge = |ring| Gauge {
            value: Some(47),
            max: 100,
            label: "CPU".into(),
            colors: vec![Rgb::new(255, 0, 0), Rgb::new(0, 0, 255)],
            text: Rgb::new(255, 255, 255),
            ring,
        };
        let orbit = Arc::new(Orbit::new(&[Rgb::new(200, 0, 40)], 480, 480));
        for (picture, ring) in [
            (None, false),
            (Some((Arc::new(Clip::from(below)), 0)), true),
        ] {
            let gauges = Layer::new(&[gauge(ring)], 480, 480);
            let inside = gauges.area();
            let canvas = Canvas {
                size,
                picture,
                orbit: Some((
                    orbit.clone(),
                    Duration::from_millis(1234),
                    Duration::from_secs(9),
                )),
                gauges: Some(Arc::new(gauges)),
                keys: None,
            };
            let whole = canvas.draw(Area::all(size));
            let area = |x, y, width, height| Area {
                x,
                y,
                width,
                height,
            };
            for area in [
                inside,
                inside.snap(80, 16),
                area(0, 0, 80, 16),
                area(33, 401, 211, 79),
                area(479, 479, 1, 1),
            ] {
                assert!(canvas.draw(area) == whole.crop(area), "{area:?}");
            }
            let bare = Canvas {
                gauges: None,
                ..canvas.clone()
            };
            let mut without = bare.draw(Area::all(size));
            for (i, (a, b)) in without
                .rgb
                .chunks_mut(3)
                .zip(whole.rgb.chunks(3))
                .enumerate()
            {
                if inside.place(i, 480).is_some() {
                    a.copy_from_slice(b);
                }
            }
            assert!(without == whole, "the gauges reach out of their area");
        }
    }
}
