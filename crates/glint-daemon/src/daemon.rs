//! Starts all threads, watches them and stops them.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use glint_core::bus::Found;
use glint_core::session::Markers;

use crate::board::Status;
use crate::cooling::Cooling;
use crate::device::{Member, Worker, identity};
use crate::lights::Lights;
use crate::mailbox::{Mailbox, Mode};
use crate::owner::Lock;
use crate::panels::Panels;
use crate::shared::{Event, Shared, System};
use crate::{server, threads};

/// How often the main thread checks the others.
const CHECK: Duration = Duration::from_secs(1);
/// How often it looks for configured devices that are missing.
const RESCAN: Duration = Duration::from_secs(10);
/// How long devices have to be released. What is left then is the work of `glint release`.
const STOP_TIME: Duration = Duration::from_secs(10);

/// A thread that must show that it is alive.
struct Watched {
    name: String,
    alive: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

/// The running daemon. Dropping it releases all devices.
pub struct Daemon {
    pub shared: Arc<Shared>,
    events: Receiver<Event>,
    markers: Markers,
    devices: Vec<Watched>,
    cooling: Option<Watched>,
    /// What was found so far, without nodes.
    known: Vec<Found>,
    socket: PathBuf,
    /// Last, so it ends after everything else.
    _lock: Lock,
}

impl Daemon {
    /// Fails before any device is touched if something is wrong.
    pub fn start(system: System) -> Result<Self> {
        let lock = Lock::take(&system.run)?;
        let config = system.read_config()?;
        let markers = Markers::new(system.marker_dir()).context("crash markers")?;
        let socket = system.run.join("glint.sock");
        let listener = server::listen(&socket).context("socket")?;
        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Shared::new(system, config, sender));

        let mut daemon = Self {
            shared: shared.clone(),
            events,
            markers,
            devices: Vec::new(),
            cooling: None,
            known: Vec::new(),
            socket,
            _lock: lock,
        };
        daemon.scan()?;
        for name in shared.missing() {
            tracing::warn!("`{name}` is in the configuration but was not found");
        }
        let cooling = Cooling::new(shared.clone());
        daemon.cooling = Some(daemon.watched("cooling", |alive| cooling.run(alive))?);
        shared.scene.restore(&shared.board);
        let lights = Lights::new(shared.clone());
        threads::spawn("lights", shared.events.clone(), || lights.run())?;
        let panels = Panels::new(shared.clone());
        threads::spawn("panels", shared.events.clone(), || panels.run())?;
        let events = shared.events.clone();
        threads::spawn("server", events, move || server::serve(&shared, &listener))?;
        Ok(daemon)
    }

    /// Ends [`Daemon::supervise`].
    pub fn events(&self) -> Sender<Event> {
        self.shared.events.clone()
    }

    fn watched(
        &self,
        name: &str,
        work: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> Result<Watched> {
        let alive = Arc::new(AtomicBool::new(true));
        let flag = alive.clone();
        let thread = threads::spawn(name, self.events(), move || work(&flag))?;
        Ok(Watched {
            name: name.into(),
            alive,
            thread,
        })
    }

    /// Finds devices and starts a thread for each node with new ones.
    fn scan(&mut self) -> Result<()> {
        let shared = self.shared.clone();
        let found = (shared.system.discover)().context("discovery")?;
        let first = self.known.is_empty();
        let mut nodes: BTreeMap<PathBuf, Vec<Member>> = BTreeMap::new();
        let mut known = Vec::new();
        for detected in shared.system.catalog.detect(found) {
            let id = identity(&detected.found);
            if self.known.contains(&id) || shared.board.get(&detected.name).is_some() {
                continue;
            }
            known.push(id);
            let Some(entry) = detected.entry else {
                if first {
                    shared.board.add(Status::new(&detected, None));
                }
                continue;
            };
            let node = detected.found.node().to_path_buf();
            let bus = detected.found.i2c_bus().is_some();
            if bus
                && self
                    .devices
                    .iter()
                    .any(|w| node.as_os_str() == w.name.as_str())
            {
                tracing::warn!("`{}` came late, restart to use it", detected.name);
                continue;
            }
            nodes.entry(node).or_default().push(Member {
                name: detected.name,
                found: detected.found,
                entry: entry.clone(),
            });
        }
        self.known.extend(known);
        for (node, members) in nodes {
            self.start_devices(node, members)?;
        }
        Ok(())
    }

    /// One thread owns everything behind a node.
    fn start_devices(&mut self, node: PathBuf, members: Vec<Member>) -> Result<()> {
        let mailbox = Arc::new(Mailbox::default());
        for member in &members {
            let detected = glint_core::data::Detected {
                name: member.name.clone(),
                found: member.found.clone(),
                entry: Some(&member.entry),
            };
            let status = Status::new(&detected, Some(mailbox.clone()));
            self.shared.board.add(status);
        }
        self.shared.add_thread(&mailbox);
        let shared = self.shared.clone();
        let worker = Worker::new(shared, mailbox, &self.markers, members, Instant::now());
        let name = node.to_string_lossy();
        let watched = self.watched(&name, |alive| worker.run(alive))?;
        self.devices.push(watched);
        Ok(())
    }

    /// Whether every thread with a duty went through its loop since the last `true`.
    fn healthy(&self) -> bool {
        let all = || self.devices.iter().chain(&self.cooling);
        let healthy = all().all(|w| w.alive.load(Ordering::SeqCst));
        if healthy {
            all().for_each(|w| w.alive.store(false, Ordering::SeqCst));
        }
        healthy
    }

    /// Runs until the stop event or a panic, then releases all devices. Calls `alive` for the
    /// watchdog, but not while a thread hangs.
    pub fn supervise(mut self, alive: impl Fn()) -> Result<()> {
        let mut rescan_at = Instant::now() + RESCAN;
        loop {
            match self.events.recv_timeout(CHECK) {
                Ok(Event::Stop) | Err(RecvTimeoutError::Disconnected) => return self.stop(),
                Ok(Event::Panicked(name)) => {
                    let stopped = self.stop();
                    stopped.with_context(|| format!("thread `{name}` failed"))?;
                    bail!("thread `{name}` failed, all devices were released");
                }
                Ok(Event::Rescan) => rescan_at = Instant::now(),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.healthy() {
                alive();
            }
            if rescan_at <= Instant::now() {
                rescan_at = Instant::now() + RESCAN;
                if !self.shared.missing().is_empty()
                    && let Err(error) = self.scan()
                {
                    tracing::warn!("{error:#}");
                }
            }
        }
    }

    /// Releases all devices at the same time and waits for them, but not forever.
    pub fn stop(&mut self) -> Result<()> {
        self.shared.set_mode(Mode::Stop);
        self.shared.stop();
        let end = Instant::now() + STOP_TIME;
        while self.devices.iter().any(|w| !w.thread.is_finished()) && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        self.devices.retain(|w| !w.thread.is_finished());
        // Wakes the server, so that it ends too.
        #[cfg(unix)]
        let _ = std::os::unix::net::UnixStream::connect(&self.socket);
        #[cfg(windows)]
        crate::windows::wake(&self.socket);
        let _ = std::fs::remove_file(&self.socket);
        if self.devices.is_empty() {
            return Ok(());
        }
        let stuck: Vec<_> = self.devices.iter().map(|w| w.name.as_str()).collect();
        bail!("devices that do not answer: {}", stuck.join(", "));
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if !self.shared.stopping()
            && let Err(error) = self.stop()
        {
            tracing::error!("{error}");
        }
    }
}
