//! The look: what lights and screens show. Checked when it is set, stored for the next start.

use std::collections::{BTreeMap, HashSet};
use std::fs;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::hash::{BuildHasher, RandomState};
use std::io;
#[cfg(unix)]
use std::io::Read;
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use glint_client::types::{self, Light, Look, Panel, Screen};
use glint_core::device::{Overlay, PanelSettings, ScreenSettings, Zone};
use glint_core::{Rgb, TempKind};
use glint_effects::effect::{Effect, EffectConfig, Stop};
use glint_effects::gauge::{Gauge, MAX_GAUGES};
use glint_effects::layout::{Layout, Segment};
use glint_effects::screen::Clip;
#[cfg(unix)]
use nix::fcntl::OFlag;
#[cfg(unix)]
use nix::sys::statfs::{self, fstatfs};
#[cfg(unix)]
use nix::unistd::{Gid, Uid, geteuid, setfsgid, setfsuid};

use crate::board::{Board, Status};
use crate::lock;

pub(crate) const MAX_PICTURE: u64 = 64 << 20;
const MAX_SCREENS: usize = 16;
const MAX_LIGHTS: usize = 256;
const MAX_LABEL: usize = 16;
/// Seconds.
const ORBIT_ROUND: u32 = 16;

/// Values of a panel, in the order of [`PanelSettings::shown`].
const VALUES: [&str; 8] = [
    "temperature",
    "core-clock",
    "core-load",
    "fan-speed",
    "memory-clock",
    "memory-load",
    FRAME_RATE,
    "power",
];
/// Only the running game knows it, so it would always be 0.
const FRAME_RATE: &str = "frame-rate";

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

/// What a gauge shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Heat(Heat),
    CpuLoad,
    GpuLoad,
    Pump,
}

#[derive(Debug, Clone)]
pub struct Projection {
    pub device: String,
    pub picture: Option<PathBuf>,
    pub gauges: Vec<(Source, Gauge)>,
    /// Colors and the time of one round.
    pub orbit: Option<(Vec<Rgb>, Duration)>,
    pub settings: ScreenSettings,
    /// Decoded for this size. `None` without a picture or if the screen was missing.
    pub clip: Option<((u16, u16), Arc<Clip>)>,
}

/// A look that was checked and is ready to be shown.
#[derive(Debug)]
pub struct Show {
    pub look: Look,
    pub start: Instant,
    pub lamps: Vec<Lamp>,
    pub projections: Vec<Projection>,
    /// By device.
    pub panels: Vec<(String, PanelSettings)>,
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
            store: Store(dir.into(), RandomState::new()),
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

    #[cfg(test)]
    pub fn set(&self, look: Look, board: &Board) -> Result<(), String> {
        self.set_for(User::me(), look, board)
    }

    /// Checks, stores and shows a look from a client. Nothing changes on an error.
    pub fn set_for(&self, user: User, look: Look, board: &Board) -> Result<(), String> {
        let _guard = lock(&self.preparing);
        let given: Vec<_> = look.screens.iter().map(|s| s.picture.clone()).collect();
        let result = self
            .store
            .copy_pictures(look, user)
            .and_then(|look| {
                let copies: Vec<_> = look.screens.iter().map(|s| s.picture.clone()).collect();
                // The client knows its own path, not that of the copy.
                let own_path = |error: String| {
                    let paths = copies.iter().zip(&given);
                    paths.fold(error, |e, pair| match pair {
                        (Some(copy), Some(path)) => e.replace(copy, path),
                        _ => e,
                    })
                };
                prepare(look, board).map_err(own_path)
            })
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

/// [`check`], where a picture that breaks a decoder does not stop the daemon.
fn prepare(look: Look, board: &Board) -> Result<Show, String> {
    let checked = catch_unwind(AssertUnwindSafe(|| check(look, board)));
    checked.unwrap_or_else(|_| Err("this look cannot be shown".into()))
}

/// Checks a look against the devices that run now. Missing ones are skipped.
fn check(look: Look, board: &Board) -> Result<Show, String> {
    let screens = look.screens.len().max(look.panels.len());
    if look.lights.len() > MAX_LIGHTS || screens > MAX_SCREENS {
        return Err(format!(
            "a look has at most {MAX_LIGHTS} lights, {MAX_SCREENS} screens and {MAX_SCREENS} panels"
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
        if let Some(heat) = &lamp.heat {
            check_sensor(heat, &running)?;
        }
        lamps.push(lamp);
    }

    let mut seen = HashSet::new();
    let mut projections = Vec::new();
    for screen in &look.screens {
        let device = &screen.device;
        if !seen.insert(device) {
            return Err(format!("`{device}` is in the look twice"));
        }
        let mut projection = projection(screen)?;
        if let Some(status) = running.get(device) {
            let size = status.device.screen;
            let size = size.ok_or_else(|| format!("`{device}` has no screen for pictures"))?;
            projection.load(size)?;
            for (source, _) in &projection.gauges {
                if let Source::Heat(heat) = source {
                    check_sensor(heat, &running)?;
                }
            }
        }
        projections.push(projection);
    }

    let mut panels = Vec::new();
    for panel in &look.panels {
        let device = &panel.device;
        if !seen.insert(device) {
            return Err(format!("`{device}` is in the look twice"));
        }
        let mut settings = panel_settings(panel)?;
        if let Some(status) = running.get(device) {
            let info = status.panel.as_ref();
            let info = info.ok_or_else(|| format!("`{device}` has no panel for live values"))?;
            let layouts = info.spec.layouts;
            let cycle = settings.cycle.iter().copied().filter(|l| *l != 0);
            let mut used: Vec<u8> = cycle.collect();
            if used.is_empty() {
                used.push(settings.layout);
            }
            if let Some(wrong) = used.iter().find(|l| !layouts.contains(l)) {
                return Err(format!(
                    "`{device}` has no layout {wrong}, use one of {layouts:?}"
                ));
            }
            let stored = |l: &u8| info.spec.stored.contains(l);
            if panel.values.is_none() && panel.overlay.is_none() && used.iter().all(stored) {
                settings.shown = [false; 8];
            }
            let (width, height) = info.spec.size;
            if let Some(over) = settings.overlay {
                if !used.iter().any(stored) {
                    let problem = "has no stored picture in this look to draw values over";
                    return Err(format!("`{device}` {problem}"));
                }
                if over.x >= width || over.y >= height {
                    return Err(format!(
                        "the values on `{device}` must start inside of {width}x{height}"
                    ));
                }
            }
        }
        panels.push((device.clone(), settings));
    }
    Ok(Show {
        start: Instant::now(),
        look,
        lamps,
        projections,
        panels,
    })
}

fn check_sensor(heat: &Heat, running: &BTreeMap<String, Status>) -> Result<(), String> {
    if let Heat::Sensor { device, sensor } = heat
        && let Some(status) = running.get(device)
        && !status.device.sensors.iter().any(|s| s.name == *sensor)
    {
        return Err(format!("`{device}` has no sensor `{sensor}`"));
    }
    Ok(())
}

/// The temperature an effect or a gauge is named after.
fn heat(name: &str) -> Option<Heat> {
    match name {
        "cpu-temperature" => Some(Heat::Cpu),
        "gpu-temperature" => Some(Heat::Gpu),
        "liquid-temperature" => Some(Heat::Any(TempKind::Coolant)),
        "probe-temperature" => Some(Heat::Any(TempKind::Probe)),
        _ => None,
    }
}

fn named_sensor(sensor: &types::SensorRef) -> Heat {
    Heat::Sensor {
        device: sensor.device.clone(),
        sensor: sensor.sensor.clone(),
    }
}

/// The values that fill a ring are those of OpenLinkHub.
fn gauge(gauge: &types::Gauge) -> Result<(Source, Gauge), String> {
    let name = gauge.value.as_str();
    let (source, label, max) = match name {
        "cpu-temperature" => (None, "CPU °C", 100),
        "gpu-temperature" => (None, "GPU °C", 90),
        "liquid-temperature" => (None, "LIQUID °C", 60),
        "probe-temperature" => (None, "PROBE °C", 60),
        "cpu-load" => (Some(Source::CpuLoad), "CPU %", 100),
        "gpu-load" => (Some(Source::GpuLoad), "GPU %", 100),
        "pump-speed" => (Some(Source::Pump), "PUMP RPM", 5000),
        _ => return Err(format!("a gauge cannot show `{name}`")),
    };
    let source = match (source, &gauge.sensor, heat(name)) {
        (Some(_), Some(_), _) => return Err(format!("`{name}` takes no sensor")),
        (Some(source), None, _) => source,
        (None, Some(sensor), _) => Source::Heat(named_sensor(sensor)),
        (None, None, heat) => Source::Heat(heat.ok_or("this gauge has no source")?),
    };
    let max = gauge.max.unwrap_or(max);
    if max == 0 {
        return Err("`max` of a gauge must be at least 1".into());
    }
    let label = gauge.label.as_deref().unwrap_or(label);
    if label.chars().count() > MAX_LABEL {
        return Err(format!("a label has at most {MAX_LABEL} characters"));
    }
    let white = Rgb::new(255, 255, 255);
    let mut colors = gauge
        .colors
        .iter()
        .map(|c| color(c))
        .collect::<Result<Vec<_>, _>>()?;
    if colors.is_empty() {
        colors.push(white);
    }
    let shown = Gauge {
        value: None,
        max,
        label: label.into(),
        colors,
        text: gauge.text.as_deref().map_or(Ok(white), color)?,
        ring: true,
    };
    Ok((source, shown))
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
    let heat = match (&light.sensor, heat(&light.effect)) {
        (Some(_), None) => {
            return Err(format!("effect `{}` takes no sensor", light.effect));
        }
        (Some(sensor), Some(_)) => Some(named_sensor(sensor)),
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

/// Colors, and the time of one round.
fn orbit(orbit: &types::Orbit) -> Result<(Vec<Rgb>, Duration), String> {
    let speed = orbit.speed.unwrap_or(ORBIT_ROUND);
    if !(1..=3600).contains(&speed) {
        return Err(format!("an orbit takes 1 to 3600 seconds, not {speed}"));
    }
    let colors = orbit.colors.iter().map(|c| color(c));
    let colors = colors.collect::<Result<_, _>>()?;
    Ok((colors, Duration::from_secs(speed.into())))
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
    let device = &screen.device;
    if screen.picture.is_none() && screen.gauges.is_empty() && screen.orbit.is_none() {
        return Err(format!("`{device}` needs a picture, gauges or an orbit"));
    }
    if screen.gauges.len() > MAX_GAUGES {
        return Err(format!("`{device}` has room for {MAX_GAUGES} gauges"));
    }
    let orbit = screen.orbit.as_ref().map(orbit).transpose()?;
    let mut gauges: Vec<_> = screen.gauges.iter().map(gauge).collect::<Result<_, _>>()?;
    for (_, gauge) in &mut gauges {
        gauge.ring = orbit.is_none();
    }
    Ok(Projection {
        device: device.clone(),
        picture: screen.picture.as_ref().map(PathBuf::from),
        gauges,
        orbit,
        settings: ScreenSettings {
            brightness,
            rotation,
        },
        clip: None,
    })
}

fn panel_settings(panel: &Panel) -> Result<PanelSettings, String> {
    let shown = match &panel.values {
        None => VALUES.map(|name| name != FRAME_RATE),
        Some(values) => {
            if values.iter().any(|v| v == FRAME_RATE) {
                return Err("glint cannot read the frame rate".into());
            }
            if let Some(wrong) = values.iter().find(|v| !VALUES.contains(&v.as_str())) {
                return Err(format!("`{wrong}` is not a value of a panel"));
            }
            VALUES.map(|name| values.iter().any(|v| v == name))
        }
    };
    let interval = panel.interval.unwrap_or(5);
    if interval == 0 {
        return Err("the interval of a panel must be at least 1 second".into());
    }
    let mut cycle = [0; 7];
    if let Some(layouts) = &panel.cycle {
        if panel.layout.is_some() {
            return Err("a panel takes `layout` or `cycle`, not both".into());
        }
        let distinct: HashSet<_> = layouts.iter().collect();
        if !(2..=cycle.len()).contains(&layouts.len())
            || distinct.len() != layouts.len()
            || layouts.contains(&0)
        {
            return Err("`cycle` needs 2 to 7 different layouts".into());
        }
        for (place, layout) in cycle.iter_mut().zip(layouts) {
            *place = *layout;
        }
    } else if panel.cycle_interval.is_some() {
        return Err("`cycle_interval` needs `cycle`".into());
    }
    let cycle_interval = panel.cycle_interval.unwrap_or(10);
    if cycle_interval == 0 {
        return Err("the cycle interval of a panel must be at least 1 second".into());
    }
    let overlay = match &panel.overlay {
        Some(over) => Some(Overlay {
            color: over
                .color
                .as_deref()
                .map_or(Ok(Rgb::new(255, 255, 255)), color)?,
            x: over.x.unwrap_or(146),
            y: over.y.unwrap_or(64),
        }),
        None => None,
    };
    Ok(PanelSettings {
        cycle,
        cycle_interval,
        overlay,
        on: panel.on.unwrap_or(true),
        layout: panel.layout.unwrap_or(1),
        shown,
        interval,
    })
}

impl Projection {
    pub fn load(&mut self, size: (u16, u16)) -> Result<(), String> {
        if let Some(picture) = &self.picture
            && self.clip.as_ref().is_none_or(|(loaded, _)| *loaded != size)
        {
            let clip = Clip::load(picture, size.0, size.1);
            self.clip = Some((size, Arc::new(clip.map_err(|e| e.to_string())?)));
        }
        Ok(())
    }
}

/// `/var/lib/glint`: the last look and its pictures. Clients see the names of the copies, so these
/// come from a hash with a secret key and tell nothing about the contents.
struct Store(PathBuf, RandomState);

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
    fn copy_pictures(&self, mut look: Look, user: User) -> Result<Look, String> {
        if look.screens.len() > MAX_SCREENS {
            return Err(format!("a look has at most {MAX_SCREENS} screens"));
        }
        for screen in &mut look.screens {
            let Some(path) = &mut screen.picture else {
                continue;
            };
            // A copy from an earlier look, as `GetLook` hands it out. The user may not be allowed
            // to read it, and it needs no copy.
            if self.is_copy(Path::new(path)) {
                continue;
            }
            let picture = user
                .read_picture(Path::new(path))
                .map_err(|e| format!("{path}: {e}"))?;
            let name = format!("{:016x}", self.1.hash_one(&picture));
            let copy = self.pictures().join(name);
            replace(&copy, &picture).map_err(|e| format!("picture not stored: {e}"))?;
            *path = copy.to_string_lossy().into();
        }
        Ok(look)
    }

    /// A picture this store made: a file named by its hash, right in the folder of pictures.
    fn is_copy(&self, path: &Path) -> bool {
        let named = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit()));
        named
            && path.parent() == Some(self.pictures().as_path())
            && fs::symlink_metadata(path).is_ok_and(|m| m.is_file())
    }

    /// Removes pictures that the look does not use.
    fn clean(&self, look: &Look) {
        let files = fs::read_dir(self.pictures()).into_iter().flatten();
        for path in files.flatten().map(|file| file.path()) {
            let mut used = look.screens.iter().flat_map(|s| &s.picture);
            if !used.any(|p| Path::new(p) == path)
                && let Err(e) = fs::remove_file(&path)
            {
                tracing::warn!("{}: {e}", path.display());
            }
        }
    }
}

#[cfg(unix)]
fn private_folder(path: &Path) -> io::Result<()> {
    let mut folder = fs::DirBuilder::new();
    folder.recursive(true).mode(0o700).create(path)
}

/// The installer gives `C:\ProgramData\glint` to SYSTEM and administrators only.
#[cfg(windows)]
fn private_folder(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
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

/// Who asks for a look.
#[cfg(windows)]
pub use crate::windows::User;

/// Who asks for a look.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
pub struct User {
    pub uid: u32,
    pub gid: u32,
}

#[cfg(unix)]
impl User {
    #[cfg(test)]
    pub fn me() -> Self {
        let (uid, gid) = (geteuid().as_raw(), nix::unistd::getegid().as_raw());
        Self { uid, gid }
    }

    /// Reads a picture with the rights of the user, not with those of the daemon. Additional groups
    /// of the user do not count.
    pub fn read_picture(self, path: &Path) -> Result<Vec<u8>, String> {
        if !geteuid().is_root() || self.uid == 0 {
            return read_picture(path);
        }
        // Both calls change only the thread that makes them, so it ends right after.
        let read = || {
            setfsgid(Gid::from_raw(self.gid));
            setfsuid(Uid::from_raw(self.uid));
            // They report no failure, but return what was set before. This value is never valid.
            if setfsuid(Uid::from_raw(u32::MAX)).as_raw() != self.uid {
                return Err("the rights of the user cannot be taken".into());
            }
            read_picture(path)
        };
        std::thread::scope(|s| s.spawn(read).join())
            .unwrap_or_else(|_| Err("the picture cannot be read".into()))
    }
}

/// Opening some special files has effects, `/dev/watchdog` for example restarts the computer. So the
/// path is looked up without opening it first.
#[cfg(unix)]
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
    let system = fstatfs(&place).map_err(|e| e.to_string())?;
    let special = [
        statfs::PROC_SUPER_MAGIC,
        statfs::SYSFS_MAGIC,
        statfs::DEBUGFS_MAGIC,
        statfs::TRACEFS_MAGIC,
    ];
    if !info.is_file() || special.contains(&system.filesystem_type()) {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `glint color` sends back the look it got, with the paths of the copies, which the user
    /// may not read. Those are kept as they are.
    #[test]
    fn copies_are_recognized() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store(dir.path().into(), RandomState::new());
        let copy = store.pictures().join("0123456789abcdef");
        replace(&copy, b"picture").unwrap();
        assert!(store.is_copy(&copy));

        let lookalikes = [
            store.pictures().join("../pictures/0123456789abcdef"),
            store.pictures().join("0123456789abcdeg"),
            store.pictures().join("0123456789abcde"),
            store.pictures().join("fedcba9876543210"),
            dir.path().join("0123456789abcdef"),
        ];
        fs::write(dir.path().join("0123456789abcdef"), b"elsewhere").unwrap();
        for path in lookalikes {
            assert!(!store.is_copy(&path), "{}", path.display());
        }
    }
}
