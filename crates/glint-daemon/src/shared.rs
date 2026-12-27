//! What the threads share, and the parts of the computer, which tests replace.

use std::collections::{BTreeMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glint_client::types::State;
use glint_core::TransportError;
use glint_core::bus::Found;
use glint_core::data::{self, Catalog, DataError};
use glint_core::device::PanelStats;
use glint_core::discovery;
use glint_core::transport::{self, I2cAddress, Io};

use crate::board::Board;
use crate::config::{self, Config, DeviceConfig};
use crate::lock;
use crate::look::Scene;
use crate::mailbox::{Mailbox, Mode};
use crate::panels::Cards;
use crate::sys;

/// How long clients wait for all devices to change hands.
const CHANGE_TIME: Duration = Duration::from_secs(10);

type Discover = dyn Fn() -> io::Result<Vec<Found>> + Send + Sync;
type Open = dyn Fn(&Found, Option<I2cAddress>) -> Result<Io, TransportError> + Send + Sync;
pub type Protected = dyn Fn(&Path) -> Result<bool, String> + Send + Sync;
type Card = dyn Fn(&str) -> Result<PanelStats, String> + Send + Sync;

/// The shipped and local data files, and what is wrong with the local ones that were skipped.
pub fn catalog() -> Result<(Catalog, Vec<DataError>)> {
    let mut catalog = glint_drivers::catalog().map_err(|errors| {
        let errors: Vec<_> = errors.iter().map(ToString::to_string).collect();
        anyhow::anyhow!("shipped data files: {}", errors.join("\n"))
    })?;
    let skipped = catalog.add_local(&sys::paths().devices, 0);
    Ok((catalog, skipped))
}

/// The computer as the daemon sees it.
pub struct System {
    pub config: PathBuf,
    /// Survives a restart of the computer.
    pub state: PathBuf,
    pub run: PathBuf,
    pub sys: PathBuf,
    pub proc: PathBuf,
    /// Whether only an administrator can change the configuration.
    pub protected: Box<Protected>,
    pub catalog: Catalog,
    pub discover: Box<Discover>,
    pub open: Box<Open>,
    /// Live values of the graphics card with a PCI address.
    pub card: Box<Card>,
}

impl System {
    pub fn real() -> Result<Self> {
        let paths = sys::paths();
        let (catalog, skipped) = catalog()?;
        for error in skipped {
            tracing::error!("local data file skipped: {error}");
        }
        let (cards, sysfs) = (Cards::default(), paths.sys.clone());
        Ok(Self {
            config: paths.config,
            state: paths.state,
            run: paths.run,
            sys: paths.sys,
            proc: paths.proc,
            protected: Box::new(|file| data::protected(file, 0)),
            catalog,
            discover: Box::new(move || discovery::discover(&sysfs, discovery::UDEV.as_ref())),
            open: Box::new(transport::open),
            card: Box::new(move |card| cards.read(card)),
        })
    }

    /// Without a file nothing is configured, so only verified devices are used.
    pub fn read_config(&self) -> Result<Config> {
        let path = &self.config;
        let name = path.display();
        match path.metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                tracing::warn!("{name} does not exist");
                return Ok(Config::default());
            }
            info => info.with_context(|| format!("{name}"))?,
        };
        let safe = (self.protected)(path).map_err(|e| anyhow::anyhow!("{name}: {e}"))?;
        if !safe {
            bail!("{name} must be writable by {} only", data::ADMIN);
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("{name}"))?;
        config::parse(&text, &self.catalog).map_err(|e| anyhow::anyhow!("{name}: {e}"))
    }

    pub fn marker_dir(&self) -> PathBuf {
        self.run.join("active")
    }
}

/// For the main thread.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Stop,
    /// The thread with this name.
    Panicked(String),
    /// Look for devices that were missing.
    Rescan,
}

/// The mailboxes of all device threads, and the mode they are in.
#[derive(Default)]
struct Threads {
    mode: Mode,
    mailboxes: Vec<Arc<Mailbox>>,
}

pub struct Shared {
    pub system: System,
    pub board: Board,
    pub scene: Scene,
    pub events: Sender<Event>,
    config: Mutex<Arc<Config>>,
    threads: Mutex<Threads>,
    /// Where each device was found last.
    nodes: Mutex<BTreeMap<String, Found>>,
    stopping: AtomicBool,
    stopped: (Mutex<()>, Condvar),
}

impl Shared {
    pub fn new(system: System, config: Config, events: Sender<Event>) -> Self {
        Self {
            scene: Scene::new(&system.state),
            system,
            board: Board::default(),
            events,
            config: Mutex::new(Arc::new(config)),
            threads: Mutex::default(),
            nodes: Mutex::default(),
            stopping: AtomicBool::new(false),
            stopped: Default::default(),
        }
    }

    pub fn config(&self) -> Arc<Config> {
        lock(&self.config).clone()
    }

    pub fn device_config(&self, name: &str) -> DeviceConfig {
        self.config().devices.get(name).cloned().unwrap_or_default()
    }

    /// Reads the configuration again. Nothing changes on an error.
    pub fn reload(&self) -> Result<()> {
        let config = self.system.read_config()?;
        *lock(&self.config) = Arc::new(config);
        tracing::info!("the configuration was read again");
        for mailbox in &lock(&self.threads).mailboxes {
            mailbox.wake();
        }
        let _ = self.events.send(Event::Rescan);
        Ok(())
    }

    /// Picks the node of a device from the places where one like it was found: the one it had, else
    /// one that no equal device uses. A different device that was there before does not count: after
    /// a replug, nodes can be swapped.
    pub fn claim(&self, name: &str, found: Vec<Found>) -> Option<Found> {
        let mut nodes = lock(&self.nodes);
        let own = |f: &Found| nodes.get(name) == Some(f);
        let free = |f: &Found| {
            let mut others = nodes.iter().filter(|(other, _)| *other != name);
            f.i2c_bus().is_some() || !others.any(|(_, used)| used == f)
        };
        let pick = found.iter().find(|f| own(f));
        let pick = pick.or_else(|| found.iter().find(|f| free(f))).cloned()?;
        nodes.insert(name.into(), pick.clone());
        Some(pick)
    }

    /// Adds the mailbox of a new device thread.
    pub fn add_thread(&self, mailbox: &Arc<Mailbox>) {
        let mut threads = lock(&self.threads);
        mailbox.set_mode(threads.mode);
        threads.mailboxes.push(mailbox.clone());
    }

    /// Tells all device threads at once, so none waits for another.
    pub fn set_mode(&self, mode: Mode) -> Vec<Arc<Mailbox>> {
        let mut threads = lock(&self.threads);
        if threads.mode != Mode::Stop {
            threads.mode = mode;
        }
        for mailbox in &threads.mailboxes {
            mailbox.set_mode(mode);
        }
        threads.mailboxes.clone()
    }

    /// Releases or resumes every device and waits until that is done.
    pub fn change_mode(&self, mode: Mode) -> Result<(), String> {
        let end = Instant::now() + CHANGE_TIME;
        let before: HashSet<_> = self.failures().into_iter().collect();
        for mailbox in self.set_mode(mode) {
            let left = end.saturating_duration_since(Instant::now());
            if !mailbox.wait_reached(mode, left) {
                return Err("a device does not answer in time".into());
            }
        }
        let mut new = self.failures();
        new.retain(|failure| !before.contains(failure));
        if new.is_empty() {
            Ok(())
        } else {
            Err(new.join("; "))
        }
    }

    fn failures(&self) -> Vec<String> {
        let devices = self.board.report().into_iter();
        devices
            .filter(|d| d.state == State::Failed)
            .map(|d| format!("{}: {}", d.name, d.error.unwrap_or_default()))
            .collect()
    }

    /// Ends the loops that own no device.
    pub fn stop(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        drop(lock(&self.stopped.0));
        self.stopped.1.notify_all();
        self.scene.wake();
    }

    pub fn stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// Waits, or returns early when the daemon stops.
    pub fn sleep(&self, time: Duration) {
        let guard = lock(&self.stopped.0);
        let _ = self
            .stopped
            .1
            .wait_timeout_while(guard, time, |()| !self.stopping());
    }

    /// Configured devices that nobody has found yet.
    pub fn missing(&self) -> Vec<String> {
        let config = self.config();
        let wanted = config.devices.iter();
        wanted
            .filter(|(name, c)| c.enabled != Some(false) && self.board.get(name).is_none())
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// Number of LEDs, as [`glint_core::device::Lighting::set_leds`] wants them.
pub fn led_count(zones: &[glint_client::types::Zone]) -> usize {
    zones.iter().map(|z| z.leds as usize).sum()
}
