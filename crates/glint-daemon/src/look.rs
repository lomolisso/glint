//! The look: what lights and screens show. Checked when it is set, stored for the next start.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use glint_client::types::{Light, Look, Screen};
use glint_core::device::{ScreenSettings, Zone};
use glint_core::{Rgb, TempKind};
use glint_effects::effect::{Effect, EffectConfig, Stop};
use glint_effects::layout::{Layout, Segment};
use glint_effects::screen::Clip;
use nix::fcntl::OFlag;

use crate::board::{Board, Status};
use crate::lock;

const MAX_PICTURE: u64 = 64 << 20;
const MAX_SCREENS: usize = 16;
const MAX_LIGHTS: usize = 256;

/// Where the temperature of an effect comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heat {
    /// A named sensor of a device.
    Sensor {
        device: String,
        sensor: String,
    },
    /// The hottest sensor of this kind on any device.
    Any(TempKind),
    Cpu,
    Gpu,
}

#[derive(Debug, Clone)]
pub struct Lamp {
    pub effect: EffectConfig,
    pub order: Vec<Segment>,
    pub heat: Option<Heat>,
}

#[derive(Debug, Clone)]
pub struct Projection {
    pub device: String,
    pub picture: PathBuf,
    pub settings: ScreenSettings,
    /// Decoded for this size. `None` if the screen was missing.
    pub clip: Option<((u16, u16), Arc<Clip>)>,
}

/// A look that was checked and is ready to be shown.
#[derive(Debug)]
pub struct Show {
    pub look: Look,
    pub start: Instant,
    pub lamps: Vec<Lamp>,
    pub projections: Vec<Projection>,
}

/// Colors from a client for one device, with the number of its connection.
pub type Override = (u64, Vec<Rgb>);

#[derive(Default)]
struct State {
    show: Option<Arc<Show>>,
    overrides: BTreeMap<String, Override>,
    /// Grows with every change that should be seen at once.
    version: u64,
}

/// What is shown now.
pub struct Scene {
    store: Store,
    state: Mutex<State>,
    changed: Condvar,
    /// One look at a time is prepared, because pictures need a lot of memory.
    preparing: Mutex<()>,
}

impl Scene {
    pub fn new(dir: &Path) -> Self {
        Self {
            store: Store(dir.into()),
            state: Mutex::default(),
            changed: Condvar::new(),
            preparing: Mutex::default(),
        }
    }

    /// Shows the look of the last run. Lights are not worth a failed start.
    pub fn restore(&self, board: &Board) {
        let result = match self.store.load() {
            Ok(None) => return,
            Ok(Some(look)) => prepare(look, board),
            Err(error) => Err(error),
        };
        match result {
            Ok(show) => self.show(show),
            Err(error) => tracing::warn!("the last look is not shown: {error}"),
        }
    }

    /// Checks, stores and shows a look. Nothing changes on an error.
    pub fn set(&self, look: Look, board: &Board) -> Result<(), String> {
        let _guard = lock(&self.preparing);
        let result = self
            .store
            .copy_pictures(look)
            .and_then(|look| prepare(look, board))
            .and_then(|show| self.store.save(&show.look).map(|()| show));
        let result = result.map(|show| self.show(show));
        self.store.clean(&self.look());
        result
    }

    fn show(&self, show: Show) {
        let mut state = lock(&self.state);
        state.show = Some(Arc::new(show));
        state.overrides.clear();
        state.version += 1;
        self.changed.notify_all();
    }

    pub fn look(&self) -> Look {
        let show = lock(&self.state).show.clone();
        show.map(|s| s.look.clone()).unwrap_or_default()
    }

    /// Shows colors on one device until the connection ends or a look is set.
    pub fn set_frame(&self, connection: u64, device: &str, colors: Vec<Rgb>) {
        let mut state = lock(&self.state);
        let old = state.overrides.insert(device.into(), (connection, colors));
        if old.is_none() {
            state.version += 1;
            self.changed.notify_all();
        }
    }

    pub fn end_connection(&self, connection: u64) {
        let mut state = lock(&self.state);
        state.overrides.retain(|_, (owner, _)| *owner != connection);
    }

    pub fn current(&self) -> (u64, Option<Arc<Show>>, BTreeMap<String, Override>) {
        let state = lock(&self.state);
        (state.version, state.show.clone(), state.overrides.clone())
    }

    /// Waits until something new should be shown, at most until `until`.
    pub fn wait(&self, seen: u64, until: Instant) {
        let time = until.saturating_duration_since(Instant::now());
        let state = lock(&self.state);
        let _ = self
            .changed
            .wait_timeout_while(state, time, |state| state.version == seen);
    }

    pub fn wake(&self) {
        lock(&self.state).version += 1;
        self.changed.notify_all();
    }
}

/// Number of LEDs and zones as the effects want them.
pub fn zones(status: &Status) -> Vec<Zone> {
    let zones = status.device.zones.iter();
    zones
        .map(|z| Zone {
            name: z.name.clone(),
            leds: z.leds as usize,
        })
        .collect()
}

/// Checks a look against the devices that run now. Missing ones are skipped.
fn prepare(look: Look, board: &Board) -> Result<Show, String> {
    if look.lights.len() > MAX_LIGHTS || look.screens.len() > MAX_SCREENS {
        return Err(format!(
            "a look has at most {MAX_LIGHTS} lights and {MAX_SCREENS} screens"
        ));
    }
    let running: BTreeMap<String, Status> = board
        .all()
        .into_iter()
        .filter(Status::running)
        .map(|s| (s.device.name.clone(), s))
        .collect();
    let all_zones = running.iter().map(|(n, s)| (n.clone(), zones(s))).collect();

    let mut lamps = Vec::new();
    for light in &look.lights {
        let lamp = lamp(light)?;
        Effect::new(&lamp.effect, 0).map_err(|e| e.to_string())?;
        Layout::new(&lamp.order, &all_zones).map_err(|e| e.to_string())?;
        if let Some(Heat::Sensor { device, sensor }) = &lamp.heat
            && let Some(status) = running.get(device)
            && !status.device.sensors.iter().any(|s| s.name == *sensor)
        {
            return Err(format!("`{device}` has no sensor `{sensor}`"));
        }
        lamps.push(lamp);
    }

    let mut seen = HashSet::new();
    let mut projections = Vec::new();
    for screen in &look.screens {
        let device = &screen.device;
        if !seen.insert(device) {
            return Err(format!("`{device}` has two pictures"));
        }
        let mut projection = projection(screen)?;
        if let Some(status) = running.get(device) {
            let size = status.device.screen;
            let size = size.ok_or_else(|| format!("`{device}` has no screen for pictures"))?;
            projection.load(size)?;
        }
        projections.push(projection);
    }
    Ok(Show {
        start: Instant::now(),
        look,
        lamps,
        projections,
    })
}

fn color(text: &str) -> Result<Rgb, String> {
    Rgb::try_from(text.to_string())
}

fn lamp(light: &Light) -> Result<Lamp, String> {
    let colors = light.colors.iter().map(|c| color(c));
    let stops = light.stops.iter().map(|s| {
        let color = color(&s.color)?;
        Ok(Stop { at: s.at, color })
    });
    let order = light.order.iter().map(|s| Segment {
        device: s.device.clone(),
        zone: s.zone.clone(),
        leds: s.leds,
    });
    let heat = match light.effect.as_str() {
        "cpu-temperature" => Some(Heat::Cpu),
        "gpu-temperature" => Some(Heat::Gpu),
        "liquid-temperature" => Some(Heat::Any(TempKind::Coolant)),
        "probe-temperature" => Some(Heat::Any(TempKind::Probe)),
        _ => None,
    };
    let heat = match (&light.sensor, heat) {
        (Some(_), None) => {
            return Err(format!("effect `{}` takes no sensor", light.effect));
        }
        (Some(sensor), Some(_)) => Some(Heat::Sensor {
            device: sensor.device.clone(),
            sensor: sensor.sensor.clone(),
        }),
        (None, heat) => heat,
    };
    Ok(Lamp {
        effect: EffectConfig {
            effect: light.effect.clone(),
            colors: colors.collect::<Result<_, _>>()?,
            stops: stops.collect::<Result<_, String>>()?,
            speed: light.speed,
            brightness: light.brightness,
        },
        order: order.collect(),
        heat,
    })
}

fn projection(screen: &Screen) -> Result<Projection, String> {
    let brightness = screen.brightness.unwrap_or(100);
    if brightness > 100 {
        return Err(format!("brightness {brightness} is above 100"));
    }
    let rotation = match screen.rotation.unwrap_or(0) {
        0 => 0,
        90 => 1,
        180 => 2,
        270 => 3,
        other => return Err(format!("rotation {other} is not 0, 90, 180 or 270")),
    };
    Ok(Projection {
        device: screen.device.clone(),
        picture: screen.picture.clone().into(),
        settings: ScreenSettings {
            brightness,
            rotation,
        },
        clip: None,
    })
}

impl Projection {
    pub fn load(&mut self, size: (u16, u16)) -> Result<(), String> {
        if self.clip.as_ref().is_none_or(|(loaded, _)| *loaded != size) {
            let clip = Clip::load(&self.picture, size.0, size.1);
            self.clip = Some((size, Arc::new(clip.map_err(|e| e.to_string())?)));
        }
        Ok(())
    }
}

/// `/var/lib/glint`: the last look and its pictures.
struct Store(PathBuf);

impl Store {
    fn pictures(&self) -> PathBuf {
        self.0.join("pictures")
    }

    fn look_file(&self) -> PathBuf {
        self.0.join("look.toml")
    }

    fn load(&self) -> Result<Option<Look>, String> {
        match fs::read_to_string(self.look_file()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
            Ok(text) => toml::from_str(&text).map(Some).map_err(|e| e.to_string()),
        }
    }

    fn save(&self, look: &Look) -> Result<(), String> {
        let text = toml::to_string(look).map_err(|e| e.to_string())?;
        replace(&self.look_file(), text.as_bytes()).map_err(|e| format!("look not stored: {e}"))
    }

    /// Copies every picture, so a look survives moved files. The copies replace the paths.
    fn copy_pictures(&self, mut look: Look) -> Result<Look, String> {
        if look.screens.len() > MAX_SCREENS {
            return Err(format!("a look has at most {MAX_SCREENS} screens"));
        }
        for screen in &mut look.screens {
            let picture = read_picture(Path::new(&screen.picture))
                .map_err(|e| format!("{}: {e}", screen.picture))?;
            let mut hasher = DefaultHasher::new();
            picture.hash(&mut hasher);
            let copy = self.pictures().join(format!("{:016x}", hasher.finish()));
            replace(&copy, &picture).map_err(|e| format!("picture not stored: {e}"))?;
            screen.picture = copy.to_string_lossy().into();
        }
        Ok(look)
    }

    /// Removes pictures that the look does not use.
    fn clean(&self, look: &Look) {
        let files = fs::read_dir(self.pictures()).into_iter().flatten();
        for path in files.flatten().map(|file| file.path()) {
            if !look.screens.iter().any(|s| Path::new(&s.picture) == path)
                && let Err(e) = fs::remove_file(&path)
            {
                tracing::warn!("{}: {e}", path.display());
            }
        }
    }
}

fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true).mode(0o700).create(path)
}

/// Writes a file in one step, so a crash never leaves half of it. Creates its folder if needed.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        private_folder(folder)?;
    }
    let new = path.with_extension("new");
    fs::write(&new, bytes)?;
    fs::rename(new, path)
}

/// Reads a picture for a client that may have fewer rights than the daemon. Opening some special
/// files has effects, `/dev/watchdog` for example restarts the computer. So the path is looked up
/// without opening it first. No error tells anything about the contents.
fn read_picture(path: &Path) -> Result<Vec<u8>, String> {
    if !path.is_absolute() {
        return Err("the path must be absolute".into());
    }
    let open = |path: &Path, flags: OFlag| {
        let mut options = OpenOptions::new();
        let options = options.read(true).custom_flags(flags.bits());
        options.open(path).map_err(|e| e.to_string())
    };
    let place = open(path, OFlag::O_PATH)?;
    let info = place.metadata().map_err(|e| e.to_string())?;
    let same = PathBuf::from(format!("/proc/self/fd/{}", place.as_raw_fd()));
    let target = fs::read_link(&same).map_err(|e| e.to_string())?;
    let special = ["/proc", "/sys", "/dev"];
    if !info.is_file() || special.iter().any(|dir| target.starts_with(dir)) {
        return Err("not a regular file".into());
    }
    let file = open(&same, OFlag::O_NONBLOCK | OFlag::O_NOCTTY)?;
    let mut picture = Vec::new();
    file.take(MAX_PICTURE + 1)
        .read_to_end(&mut picture)
        .map_err(|e| e.to_string())?;
    if picture.len() as u64 > MAX_PICTURE {
        return Err(format!("larger than {} MiB", MAX_PICTURE >> 20));
    }
    Ok(picture)
}
