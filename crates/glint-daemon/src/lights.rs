//! The effects loop: renders the look and posts frames and pictures to the device threads.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use glint_cooling::source::Reader;
use glint_core::types::CONTROL_PERIOD;
use glint_core::{Celsius, ReleaseKind, Rgb};
use glint_effects::canvas::Canvas;
use glint_effects::effect::Effect;
use glint_effects::gauge::{Gauge, Layer};
use glint_effects::layout::Layout;
use glint_effects::orbit::Orbit;
use glint_effects::screen::STILL;

use crate::board::Status;
use crate::look::{self, Lamp, Projection, Show, Source};
use crate::mailbox::Picture;
use crate::shared::{Shared, led_count};
use crate::values::{CpuLoad, Values};

/// Time between two frames. Slower devices take the newest one when they are ready.
const FRAME: Duration = Duration::from_millis(33);
/// Time between two looks at the devices and temperatures while nothing moves.
const IDLE: Duration = Duration::from_millis(500);
/// Shown until someone sets a first look, where taking control ended the own lights of a device.
const FIRST_LIGHT: Rgb = Rgb::new(64, 64, 64);
/// Unchanged frames are sent again this often, so a lost one heals.
const REFRESH: Duration = Duration::from_secs(5);
/// Rounds with more pictures than this take more memory than they are worth: 20 seconds.
const KEPT_STEPS: u32 = 600;

struct LitLamp {
    lamp: Lamp,
    effect: Effect,
    /// `None` if it does not fit a device that came later.
    layout: Option<Layout>,
    temperature: Option<Celsius>,
    leds: Vec<Rgb>,
}

/// The last frame passed to a device.
struct Posted {
    at: Instant,
    frame: Vec<Rgb>,
    /// When a device that takes fewer frames than are painted is ready for the next one.
    due: Instant,
}

struct Projector {
    projection: Projection,
    /// The gauges as drawn for a size of the screen.
    layer: Option<((u16, u16), Arc<Layer>)>,
    orbit: Option<((u16, u16), Arc<Orbit>)>,
    /// Tells its pictures from those of all others.
    number: u64,
    /// When the next picture is due.
    next: Instant,
}

pub struct Lights {
    shared: Arc<Shared>,
    reader: Reader,
    /// Versions of the scene and of the board that the fields below belong to.
    scene: u64,
    board: Option<u64>,
    show: Option<Arc<Show>>,
    lamps: Vec<LitLamp>,
    projectors: Vec<Projector>,
    /// The running devices.
    devices: BTreeMap<String, Status>,
    posted: BTreeMap<String, Posted>,
    /// Projectors made so far.
    numbers: u64,
    cpu_load: CpuLoad,
    values_at: Option<Instant>,
}

impl Lights {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            reader: Reader::new(&shared.system.sys),
            shared,
            scene: 0,
            board: None,
            show: None,
            lamps: Vec::new(),
            projectors: Vec::new(),
            devices: BTreeMap::new(),
            posted: BTreeMap::new(),
            numbers: 0,
            cpu_load: CpuLoad::default(),
            values_at: None,
        }
    }

    pub fn run(mut self) {
        while !self.shared.stopping() {
            let next = self.paint(Instant::now());
            self.shared.scene.wait(self.scene, next);
        }
    }

    /// Posts what is due and returns when to come back.
    pub fn paint(&mut self, now: Instant) -> Instant {
        let (scene, show, overrides) = self.shared.scene.current();
        if scene != self.scene {
            self.scene = scene;
            self.change_show(show, now);
        }
        // Read first: a change while the devices are copied is then seen next time.
        let board = self.shared.board.version();
        if self.board != Some(board) {
            self.board = Some(board);
            self.change_devices(now);
        }
        self.read_values(now);
        let mut next = now + IDLE;
        for projector in &mut self.projectors {
            if let Some(due) = projector.project(now, self.show.as_deref(), &self.devices) {
                next = next.min(due);
            }
        }
        let mut frames = match self.show.clone() {
            Some(show) => self.render(now.saturating_duration_since(show.start)),
            None => self.first_light(),
        };
        let moves = !overrides.is_empty() || self.lamps.iter().any(|l| l.effect.moves());
        for (device, (_, colors)) in overrides {
            frames.insert(device, colors);
        }
        for (device, frame) in frames {
            self.post(now, device, frame);
        }
        if !moves {
            return next;
        }
        // A picture that is due shortly after the next frame takes that frame along.
        match now + FRAME {
            frame if next > frame && next < frame + FRAME / 4 => next,
            frame => next.min(frame),
        }
    }

    fn change_show(&mut self, show: Option<Arc<Show>>, now: Instant) {
        let same = match (&self.show, &show) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        if same {
            return;
        }
        let (lamps, projections) = match &show {
            Some(show) => (show.lamps.clone(), show.projections.clone()),
            None => Default::default(),
        };
        self.lamps = (0u64..)
            .zip(lamps)
            .filter_map(|(seed, lamp)| {
                // Checked before, so an error is not expected here.
                let effect = Effect::new(&lamp.effect, seed).ok()?;
                Some(LitLamp {
                    lamp,
                    effect,
                    layout: None,
                    temperature: None,
                    leds: Vec::new(),
                })
            })
            .collect();
        // A screen that is no longer in the look would keep its last picture.
        for old in self.projectors.iter().map(|p| &p.projection.device) {
            let status = self.devices.get(old);
            if let Some(mailbox) = status.and_then(|s| s.mailbox.as_ref())
                && !projections.iter().any(|p| p.device == *old)
            {
                mailbox.post_picture(old, None);
            }
        }
        let projector = |projection| {
            self.numbers += 1;
            Projector {
                projection,
                layer: None,
                orbit: None,
                number: self.numbers,
                next: now,
            }
        };
        self.projectors = projections.into_iter().map(projector).collect();
        self.show = show;
        self.board = None;
        self.values_at = None;
    }

    /// Fits everything to the devices that run now.
    fn change_devices(&mut self, now: Instant) {
        let running = self.shared.board.all().into_iter().filter(Status::running);
        let devices: BTreeMap<_, _> = running.map(|s| (s.device.name.clone(), s)).collect();
        // A device that started again shows nothing of what was posted before.
        self.posted.retain(|name, _| {
            let (old, new) = (self.devices.get(name), devices.get(name));
            old.map(|s| s.session) == new.map(|s| s.session)
        });
        let zones = devices.iter().map(|(n, s)| (n.clone(), look::zones(s)));
        let zones = zones.collect();
        for lamp in &mut self.lamps {
            let layout = Layout::new(&lamp.lamp.order, &zones)
                .and_then(|layout| Ok((lamp.lamp.places(&layout)?, layout)))
                .inspect_err(|e| tracing::warn!("one light of the look is off: {e}"));
            lamp.layout = layout.ok().map(|(places, layout)| {
                lamp.effect.set_places(places);
                layout
            });
        }
        for projector in &mut self.projectors {
            let projection = &mut projector.projection;
            projector.next = now;
            if let Some(status) = devices.get(&projection.device) {
                let loaded = match status.device.screen {
                    Some(size) => projection.load(size),
                    None => Err("it has no screen for pictures".into()),
                };
                if let Err(error) = loaded {
                    tracing::warn!("nothing to show on `{}`: {error}", projection.device);
                }
            }
        }
        self.devices = devices;
    }

    fn read_values(&mut self, now: Instant) {
        if self.values_at.is_some_and(|at| now < at) {
            return;
        }
        self.values_at = Some(now + CONTROL_PERIOD);
        let mut gauges = self.projectors.iter().flat_map(|p| &p.projection.gauges);
        let cpu_load = match gauges.any(|(source, _)| *source == Source::CpuLoad) {
            true => self.cpu_load.read(),
            false => None,
        };
        let devices = self.shared.board.all();
        let mut values = Values {
            devices: &devices,
            reader: &mut self.reader,
            cpu_load,
            now,
        };
        for lamp in &mut self.lamps {
            if let Some(heat) = &lamp.lamp.heat {
                lamp.temperature = values.temperature(heat);
            }
        }
        for projector in &mut self.projectors {
            for (source, gauge) in &mut projector.projection.gauges {
                let value = values.read(source);
                if gauge.value != value {
                    gauge.value = value;
                    projector.layer = None;
                }
            }
        }
    }

    /// Devices that have left their own effects for glint would be dark. The others keep the lights
    /// they have, so they get nothing.
    fn first_light(&self) -> BTreeMap<String, Vec<Rgb>> {
        let dark = |s: &&Status| match s.release {
            Some(ReleaseKind::Command | ReleaseKind::Snapshot) => true,
            Some(ReleaseKind::None | ReleaseKind::Unneeded) | None => false,
        };
        let devices = self.devices.values().filter(dark);
        devices
            .map(|s| {
                let leds = led_count(&s.device.zones);
                (s.device.name.clone(), vec![FIRST_LIGHT; leds])
            })
            .collect()
    }

    /// One frame for every running device with LEDs. LEDs without a light are off. A device with a
    /// risk gets nothing unless the look names it.
    fn render(&mut self, time: Duration) -> BTreeMap<String, Vec<Rgb>> {
        let dark = |s: &Status| vec![Rgb::BLACK; led_count(&s.device.zones)];
        let orders = self.lamps.iter().flat_map(|l| &l.lamp.order);
        let named = |name: &String| orders.clone().any(|s| s.device == *name);
        let lit = self.devices.iter();
        let lit = lit.filter(|(name, status)| status.device.risk.is_none() || named(name));
        let mut frames: BTreeMap<_, _> = lit
            .map(|(name, status)| (name.clone(), dark(status)))
            .collect();
        for lamp in &mut self.lamps {
            if let Some(layout) = &lamp.layout {
                lamp.leds.resize(layout.len(), Rgb::BLACK);
                lamp.effect.render(time, lamp.temperature, &mut lamp.leds);
                layout.apply(&lamp.leds, &mut frames);
            }
        }
        frames
    }

    /// Passes a frame on if it is new, or was not sent for a while. A device that takes fewer
    /// frames than are painted gets one on the paint closest to when it is ready, so that its
    /// thread does not wake for frames that it would only replace.
    fn post(&mut self, now: Instant, device: String, frame: Vec<Rgb>) {
        let Some(status) = self.devices.get(&device) else {
            return;
        };
        let Some(mailbox) = &status.mailbox else {
            return;
        };
        let last = self.posted.get(&device);
        let Some(due) = pace(now, status.frame_gap, last.map(|p| p.due)) else {
            return;
        };
        let unchanged =
            last.is_some_and(|p| p.frame == frame && now.saturating_duration_since(p.at) < REFRESH);
        if unchanged || frame.is_empty() {
            return;
        }
        mailbox.post_frame(&device, frame.clone());
        self.posted.insert(
            device,
            Posted {
                at: now,
                frame,
                due,
            },
        );
    }
}

/// When a device that takes a frame every `gap` is ready for the one after a frame posted `now`, or
/// `None` if it is not ready for one now. Paints are [`FRAME`] apart, so the closest one counts. On
/// time, the next frame keeps the rhythm of the device; late, it counts from now. A device about as
/// fast as the paints gets every one, as before.
fn pace(now: Instant, gap: Duration, due: Option<Instant>) -> Option<Instant> {
    if gap < FRAME * 3 / 2 {
        return Some(now);
    }
    match due {
        Some(due) if now + FRAME / 2 < due => None,
        Some(due) if now <= due + FRAME / 2 => Some(due + gap),
        _ => Some(now + gap),
    }
}

/// A round as pictures about [`FRAME`] apart, so that every round shows the same ones: their number,
/// and how long each one stays.
fn steps(round: Duration) -> (u32, Duration) {
    let steps = (round.as_secs_f64() / FRAME.as_secs_f64()).round().max(1.0) as u32;
    (steps, round / steps)
}

impl Projector {
    /// Posts the picture if it is due: an animation at its own delays, an orbit
    /// with every frame, anything else every second.
    fn project(
        &mut self,
        now: Instant,
        show: Option<&Show>,
        devices: &BTreeMap<String, Status>,
    ) -> Option<Instant> {
        let Projection {
            device,
            settings,
            clip,
            gauges,
            orbit,
            ..
        } = &self.projection;
        let status = devices.get(device)?;
        let (mailbox, size) = (status.mailbox.as_ref()?, status.device.screen?);
        if self.next <= now {
            let time = now.saturating_duration_since(show?.start);
            let (picture, mut left) = match clip {
                Some((_, clip)) => {
                    let (number, left) = clip.frame(time)?;
                    (Some((clip.clone(), number)), left)
                }
                None => (None, STILL),
            };
            let still = clip.as_ref().is_none_or(|(_, c)| c.frames().len() == 1);
            let mut comes_back = true;
            let mut step = 0;
            let orbit = match orbit {
                Some((colors, round)) => {
                    let new = || (size, Arc::new(Orbit::new(colors, size.0, size.1)));
                    let kept = self.orbit.take().filter(|(drawn, _)| *drawn == size);
                    let (_, lines) = self.orbit.insert(kept.unwrap_or_else(new));
                    let (steps, long) = steps(*round);
                    let passed = time.as_nanos() / long.as_nanos().max(1);
                    step = (passed % u128::from(steps)) as u32;
                    let since = time.as_nanos() % long.as_nanos().max(1);
                    left = left.min(long.saturating_sub(Duration::from_nanos(since as u64)));
                    // Two loops of different lengths hardly ever meet again.
                    comes_back = still && steps <= KEPT_STEPS;
                    Some((lines.clone(), long * step, *round))
                }
                None => None,
            };
            let layer = if gauges.is_empty() {
                None
            } else {
                let new = || {
                    let gauges: Vec<Gauge> = gauges.iter().map(|(_, g)| g.clone()).collect();
                    (size, Arc::new(Layer::new(&gauges, size.0, size.1)))
                };
                let kept = self.layer.take().filter(|(drawn, _)| *drawn == size);
                Some(self.layer.insert(kept.unwrap_or_else(new)).1.clone())
            };
            let keys = comes_back.then(|| {
                let mut key = DefaultHasher::new();
                let number = picture.as_ref().map(|(_, number)| *number);
                (self.number, size, number, step).hash(&mut key);
                let base = key.finish();
                gauges.iter().for_each(|(_, gauge)| gauge.hash(&mut key));
                (key.finish(), base)
            });
            let canvas = Canvas {
                size,
                picture,
                orbit,
                gauges: layer,
                keys,
            };
            let settings = *settings;
            mailbox.post_picture(device, Some(Picture { settings, canvas }));
            self.next = now + left;
        }
        Some(self.next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames posted in 10 s of paints to a device that takes one every `gap`.
    fn posts(gap: Duration) -> usize {
        let start = Instant::now();
        let (mut due, mut posts) = (None, 0);
        for i in 0..300 {
            if let Some(next) = pace(start + FRAME * i, gap, due) {
                due = Some(next);
                posts += 1;
            }
        }
        posts
    }

    #[test]
    fn devices_get_frames_at_their_own_pace() {
        let per_second = |n: u32| Duration::from_secs(1) / n;
        assert_eq!(posts(per_second(30)), 300, "every paint");
        assert_eq!(posts(Duration::ZERO), 300);
        assert_eq!(posts(per_second(15)), 149);
        assert!(
            (178..=181).contains(&posts(per_second(18))),
            "{}",
            posts(per_second(18))
        );
        assert_eq!(posts(per_second(5)), 50);
    }

    #[test]
    fn a_round_has_the_same_pictures_every_time() {
        for seconds in [1, 9, 16, 3600] {
            let round = Duration::from_secs(seconds);
            let (count, long) = steps(round);
            assert!(long * count <= round && long * count + FRAME / 10 > round);
            assert!(long.abs_diff(FRAME) < FRAME / 50, "{seconds}: {long:?}");
        }
    }
}
