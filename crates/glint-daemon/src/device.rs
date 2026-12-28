//! The thread that owns the devices of one node, and how it treats each of them.
//!
//! [`Worker::turn`] does at most one transaction, then looks at the mailbox again. Speeds go first,
//! those of any device on the node. So a new speed waits for one transaction at most, however many
//! pictures and frames are there. After that the devices take turns.
//!
//! A `Unit` is one device: how it starts, fails, restarts and ends. What it does while it runs is
//! in `work`, and what is known only as long as a session lasts is in `Live`.

mod settings;
mod work;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use glint_client::types::{self, State};
use glint_cooling::keeper::{Keeper, Recovery};
use glint_core::bus::Found;
use glint_core::data::{Detected, Entry};
use glint_core::device::{PanelSettings, ScreenSettings};
use glint_core::session::{self, Markers, Session};
use glint_core::{CoolingChannel, DeviceError, Info, Rgb, Role, TransportError};

use crate::board::{PanelInfo, SensorReading};
use crate::config::{Config, DeviceConfig};
use crate::mailbox::{Mail, Mailbox, Mode, Picture, Stats};
use crate::settings::Request;
use crate::shared::Shared;
use crate::sys;

/// The thread looks at everything at least this often, so it also bounds how late the duty
/// deadline is noticed.
const TICK: Duration = Duration::from_millis(500);
/// Pause after a failure, so that a short disturbance does not use up all attempts.
const RETRY: Duration = Duration::from_millis(200);
/// Time between attempts to start a device or to find it again.
const RECONNECT: Duration = Duration::from_secs(3);
const START_ATTEMPTS: u32 = 3;
const INCOMPLETE: &str = "the stored picture is incomplete, store it again";

/// A found device with its data file. It keeps its name for the life of the daemon.
pub struct Member {
    pub name: String,
    pub found: Found,
    pub entry: Entry,
}

impl Member {
    /// The same device, perhaps under another node after it was plugged in again.
    fn same(&self, other: &Detected<'_>) -> bool {
        let id = other.entry.map(|e| &e.info.id);
        id == Some(&self.entry.info.id) && identity(&self.found) == identity(&other.found)
    }
}

/// What was found, without the node.
pub fn identity(found: &Found) -> Found {
    let mut found = found.clone();
    match &mut found {
        Found::Hid { node, .. } | Found::GpuI2c { node, .. } | Found::Memory { node, .. } => {
            *node = PathBuf::new();
        }
    }
    found
}

/// Owns all devices of one node.
pub struct Worker {
    shared: Arc<Shared>,
    mailbox: Arc<Mailbox>,
    mode: Mode,
    config: Arc<Config>,
    units: Vec<Unit>,
}

impl Worker {
    pub fn new(
        shared: Arc<Shared>,
        mailbox: Arc<Mailbox>,
        markers: &Markers,
        members: Vec<Member>,
        now: Instant,
    ) -> Self {
        let unit = |member: Member| {
            shared.claim(&member.name, vec![member.found.clone()]);
            Unit::new(shared.clone(), markers.clone(), member, now)
        };
        Self {
            units: members.into_iter().map(unit).collect(),
            mode: Mode::Run,
            config: shared.config(),
            mailbox,
            shared,
        }
    }

    /// `alive` is set in every round, for the watchdog.
    pub fn run(mut self, alive: &AtomicBool) {
        loop {
            alive.store(true, Ordering::SeqCst);
            match self.turn(Instant::now()) {
                Some(next) => self.mailbox.wait(next),
                None => return,
            }
        }
    }

    /// Takes the mail, then does the most urgent thing. Returns when to come back if there is no
    /// new mail, or `None` after the stop.
    pub fn turn(&mut self, now: Instant) -> Option<Instant> {
        let (mode, mail) = self.mailbox.take();
        let config = self.shared.config();
        // Before a resume, or a device that was disabled meanwhile would start once more.
        if mode == Mode::Run && !Arc::ptr_eq(&config, &self.config) {
            self.config = config;
            for unit in &mut self.units {
                let _span = unit.span();
                unit.reconfigure(now, self.shared.device_config(&unit.member.name));
            }
        }
        if mode != self.mode {
            for unit in &mut self.units {
                let _span = unit.span();
                match mode {
                    Mode::Run => unit.resume(now),
                    Mode::Released | Mode::Stop => unit.release(),
                }
            }
            self.mode = mode;
        }
        match mode {
            Mode::Run => {}
            Mode::Released => {
                self.mailbox.reached(mode);
                return Some(now + TICK);
            }
            Mode::Stop => {
                self.units.clear();
                self.mailbox.reached(mode);
                return None;
            }
        }
        self.deliver(now, mail);
        if self.work(now) {
            return Some(now);
        }
        self.mailbox.reached(mode);
        let next = self.units.iter().filter_map(|unit| unit.next(now)).min();
        Some(next.unwrap_or(now + TICK).min(now + TICK))
    }

    /// Does one thing for one device. `false` if there is nothing to do now.
    fn work(&mut self, now: Instant) -> bool {
        let urgent = self.units.iter_mut().any(|unit| {
            let _span = unit.span();
            unit.cool(now)
        });
        if urgent {
            return true;
        }
        let worked = self.units.iter_mut().position(|unit| {
            let _span = unit.span();
            unit.work(now)
        });
        // It goes to the end of the line, or it could keep the bus from the others.
        if let Some(index) = worked {
            self.units.rotate_left(index + 1);
        }
        worked.is_some()
    }

    fn deliver(&mut self, now: Instant, mut mail: Mail) {
        for unit in &mut self.units {
            let name = &unit.member.name;
            unit.picture = mail.pictures.remove(name).or(unit.picture.take());
            let (duties, frame) = (mail.duties.remove(name), mail.frames.remove(name));
            let stats = mail.stats.remove(name);
            let requests = mail.requests.remove(name);
            if let Some(live) = &mut unit.live {
                // Duties for an earlier session may come from temperatures of before a sleep.
                if let Some(post) = duties.filter(|post| post.session == live.number) {
                    live.keeper.post(post.at, post.duties);
                }
                live.frame = frame.or(live.frame.take());
                live.stats = stats.or(live.stats.take());
                live.requests.extend(requests.unwrap_or_default());
            }
            if let Some(upload) = mail.uploads.remove(name) {
                unit.store(now, upload);
            }
        }
        // Lights on the same bus would make the long transfer even longer. The next frame comes soon.
        let mut live: Vec<_> = self
            .units
            .iter_mut()
            .filter_map(|u| u.live.as_mut())
            .collect();
        if live.iter().any(|live| live.upload_at.is_some()) {
            live.iter_mut().for_each(|live| live.frame = None);
        }
    }
}

/// One device.
struct Unit {
    shared: Arc<Shared>,
    markers: Markers,
    member: Member,
    config: DeviceConfig,
    /// `None` while the device is missing, disabled or given up. Dropping it releases the device.
    live: Option<Live>,
    /// When to start the device. `None` without a session means never.
    start_at: Option<Instant>,
    start_attempts: u32,
    /// The device was not found, which was reported.
    lost: bool,
    /// A device on a graphics card failed. It is left alone until the daemon starts again.
    hung: bool,
    /// The panel stores a picture, or a session ended while it did.
    incomplete: bool,
    /// Waits for a session that can show it. The inner `None` gives the screen back to its own
    /// picture.
    picture: Option<Option<Picture>>,
}

/// A session and what is true only during it. Every start and restart makes a new one, so nothing
/// is left of the one before.
struct Live {
    session: Session,
    /// Number of the session on the board.
    number: u64,
    /// Counts failures also for a device without cooling. It then has no channels.
    keeper: Keeper,
    /// The last restart failed.
    restart: bool,
    /// Nothing is sent before, apart from a release.
    paused_until: Instant,
    cools: bool,
    has_sensors: bool,
    speeds_at: Instant,
    /// Speeds were read, temperatures are next.
    temperatures_due: bool,
    /// Last successful traffic.
    active_at: Instant,

    leds: usize,
    frame: Option<Vec<Rgb>>,
    frame_at: Instant,
    light_failures: u32,
    settings: Option<ScreenSettings>,
    stats: Option<Stats>,
    panel: Option<PanelSettings>,
    /// When the next part of a picture for the panel is due.
    upload_at: Option<Instant>,
    requests: VecDeque<Request>,
    /// Who waits for the end of the change that is going on.
    changing: Option<Request>,
}

impl Live {
    /// The device runs at 100 percent now, and its lights and screen are unknown.
    fn new(session: Session, info: &Info, now: Instant) -> Self {
        let channels = session.channels();
        Self {
            // Set by the board.
            number: 0,
            keeper: Keeper::new(channels, now),
            restart: false,
            paused_until: now,
            cools: !channels.is_empty(),
            has_sensors: !info.sensors.is_empty(),
            speeds_at: now,
            temperatures_due: false,
            active_at: now,
            leds: info.zones.iter().map(|z| z.leds).sum(),
            frame: None,
            frame_at: now,
            light_failures: 0,
            settings: None,
            stats: None,
            panel: None,
            upload_at: None,
            requests: VecDeque::new(),
            changing: None,
            session,
        }
    }
}

impl Unit {
    fn new(shared: Arc<Shared>, markers: Markers, member: Member, now: Instant) -> Self {
        Self {
            config: shared.device_config(&member.name),
            shared,
            markers,
            member,
            live: None,
            start_at: Some(now),
            start_attempts: 0,
            lost: false,
            hung: false,
            incomplete: false,
            picture: None,
        }
    }

    fn span(&self) -> tracing::span::EnteredSpan {
        tracing::info_span!("device", name = self.member.name).entered()
    }

    fn publish(&self, change: impl FnOnce(&mut types::Device)) {
        let board = &self.shared.board;
        board.update(&self.member.name, |status| change(&mut status.device));
    }

    fn start(&mut self, now: Instant) {
        self.start_at = None;
        if self.config.enabled == Some(false) {
            return self.publish(|d| d.state = State::Disabled);
        }
        // Every time, because another device can have the node by now.
        if !self.find() {
            if !self.lost {
                return self.lose(now);
            }
            self.start_at = Some(now + RECONNECT);
            return;
        }
        if let Some(tool) = sys::other_tool(&self.shared.system.proc) {
            let error = format!(
                "{tool} is running, stop it and run {}",
                glint_client::as_admin("glint reload")
            );
            return self.give_up(&error);
        }
        let detected = Detected {
            name: self.member.name.clone(),
            found: self.member.found.clone(),
            entry: Some(&self.member.entry),
        };
        let enabled = self.config.enabled == Some(true);
        let roles = self.config.roles.clone();
        let started = session::connect(&detected, enabled, &self.shared.system.open)
            .and_then(|handle| Session::start(handle, self.markers.clone(), roles));
        match started {
            Ok((session, info)) => self.started(now, session, info),
            Err(DeviceError::NotEnabled) => self.publish(|d| d.state = State::Disabled),
            Err(error) => self.start_failed(now, &error),
        }
    }

    /// Looks the device up again, and notes its current node.
    fn find(&mut self) -> bool {
        let system = &self.shared.system;
        let found = (system.discover)().unwrap_or_else(|e| {
            tracing::warn!("discovery failed: {e}");
            Vec::new()
        });
        let detected = system.catalog.detect(found);
        let same = detected.into_iter().filter(|d| self.member.same(d));
        let same = same.map(|d| d.found).collect();
        let Some(found) = self.shared.claim(&self.member.name, same) else {
            return false;
        };
        self.member.found = found;
        self.lost = false;
        true
    }

    fn start_failed(&mut self, now: Instant, error: &DeviceError) {
        self.live = None;
        self.start_attempts += 1;
        if self.is_lost(error) {
            return self.lose(now);
        }
        self.hung = self.fragile();
        if self.hung || self.start_attempts >= START_ATTEMPTS {
            return self.give_up(&format!("did not start: {error}"));
        }
        tracing::warn!("did not start, trying again: {error}");
        self.fail(&error.to_string());
        // The failed start and the release can take seconds, and the device needs the full pause.
        self.start_at = Some(now.max(Instant::now()) + RECONNECT);
    }

    fn started(&mut self, now: Instant, mut session: Session, info: Info) {
        tracing::info!(firmware = info.firmware, "under control");
        self.start_attempts = 0;
        let spec = session.panel().ok().flatten().map(|p| p.spec());
        let panel = spec.map(|spec| PanelInfo {
            spec,
            card: sys::card(&self.shared.system.sys, &self.member.found),
        });
        let channels = session.channels().to_vec();
        let shown = self.shown_channels(&channels);
        let incomplete = self.incomplete;
        let mut live = Live::new(session, &info, now);
        let number = &mut live.number;
        self.shared.board.update(&self.member.name, |status| {
            let device = &mut status.device;
            device.state = State::Running;
            device.error = incomplete.then(|| INCOMPLETE.into());
            device.firmware = info.firmware;
            device.zones = info
                .zones
                .iter()
                .map(|z| types::Zone {
                    name: z.name.clone(),
                    leds: z.leds as u32,
                    places: (!z.places.is_empty()).then(|| z.places.clone()),
                })
                .collect();
            device.channels = shown;
            device.sensors = info
                .sensors
                .iter()
                .map(|s| types::Sensor {
                    name: s.name.clone(),
                    celsius: None,
                })
                .collect();
            device.screen = info.screen;
            device.storing = None;
            status.channels = channels;
            status.panel = panel;
            status.readings = info
                .sensors
                .into_iter()
                .map(|info| SensorReading {
                    info,
                    at: now,
                    value: Err("not read yet".into()),
                })
                .collect();
            status.session += 1;
            *number = status.session;
        });
        self.live = Some(live);
    }

    /// Channels for the API, at 100 percent.
    fn shown_channels(&self, channels: &[CoolingChannel]) -> Vec<types::Channel> {
        let rules = &self.member.entry.info.cooling;
        let asked = |id| {
            !self.config.roles.contains_key(&id)
                && rules.iter().find(|r| r.channel == id).is_none_or(|r| r.ask)
        };
        let shown = channels.iter().map(|c| types::Channel {
            name: c.name().into(),
            role: match c.role() {
                Role::Pump => types::Role::Pump,
                Role::Fan => types::Role::Fan,
            },
            asked: asked(c.id()),
            percent: Some(100),
            rpm: None,
            stalled: false,
        });
        shown.collect()
    }

    /// The device has found its fans. The new session number makes a new controller.
    fn channels_found(&mut self, now: Instant) {
        let Some(live) = &mut self.live else {
            return;
        };
        let channels = live.session.channels().to_vec();
        let names: Vec<_> = channels.iter().map(CoolingChannel::name).collect();
        tracing::info!("connected: {}", names.join(", "));
        live.keeper.set_channels(&channels, now);
        live.cools = !channels.is_empty();
        let mut shown = self.shown_channels(&channels);
        let mut number = 0;
        self.shared.board.update(&self.member.name, |status| {
            for channel in &mut shown {
                let mut old = status.device.channels.iter();
                if let Some(old) = old.find(|c| c.name == channel.name) {
                    *channel = old.clone();
                }
            }
            status.device.channels = shown;
            status.channels = channels;
            status.session += 1;
            number = status.session;
        });
        if let Some(live) = &mut self.live {
            live.number = number;
        }
    }

    /// For sleep and stop. The session stays, so that it can resume.
    fn release(&mut self) {
        let Some(live) = &mut self.live else {
            return;
        };
        match live.session.release() {
            Ok(()) => {
                tracing::info!("released");
                self.ended(State::Released, None);
            }
            Err(error) => {
                tracing::error!("release failed: {error}");
                self.ended(State::Failed, Some(format!("release failed: {error}")));
            }
        }
    }

    fn resume(&mut self, now: Instant) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        match live.session.resume() {
            Ok(info) => self.started(now, live.session, info),
            Err(error) => {
                drop(live);
                self.start_failed(now, &error);
            }
        }
    }

    /// Follows a configuration that was read again. New roles need a new session, new policies do
    /// not. A device that was given up gets another chance.
    fn reconfigure(&mut self, now: Instant, config: DeviceConfig) {
        let same = config.enabled == self.config.enabled && config.roles == self.config.roles;
        self.config = config;
        let idle = self.live.is_none() && self.start_at.is_none();
        if self.hung || (same && !idle) {
            return;
        }
        self.release();
        self.live = None;
        self.lost = false;
        self.start_attempts = 0;
        self.start_at = Some(now);
    }

    /// No session from here on, or a released one.
    fn ended(&self, state: State, error: Option<String>) {
        self.shared.board.update(&self.member.name, |status| {
            status.device.state = state;
            status.device.error = error;
            status.device.storing = None;
            for channel in &mut status.device.channels {
                (channel.percent, channel.rpm, channel.stalled) = (None, None, false);
            }
            for sensor in &mut status.device.sensors {
                sensor.celsius = None;
            }
            status.readings.clear();
        });
    }

    fn fail(&self, error: &str) {
        self.ended(State::Failed, Some(error.into()));
    }

    // Failures

    /// Only a HID device tells when it is gone. On I2C the same error means no answer.
    fn is_lost(&self, error: &DeviceError) -> bool {
        *error == TransportError::Gone.into() && self.member.found.i2c_bus().is_none()
    }

    /// More traffic could make a hung controller on a graphics card worse, so it is left alone
    /// after the first failure.
    fn fragile(&self) -> bool {
        matches!(self.member.found, Found::GpuI2c { .. })
    }

    fn lose(&mut self, now: Instant) {
        tracing::error!("the device is gone, waiting for it");
        self.live = None;
        self.lost = true;
        self.start_attempts = 0;
        self.start_at = Some(now + RECONNECT);
        self.fail("the device is gone, waiting for it");
    }

    /// Gives the device back and sends nothing more.
    fn give_up(&mut self, error: &str) {
        tracing::error!("given up: {error}");
        self.release();
        self.live = None;
        self.start_at = None;
        self.fail(error);
    }

    fn failed(&mut self, now: Instant, error: &DeviceError) {
        if let Some(live) = &mut self.live {
            live.paused_until = now + RETRY;
        }
        if self.is_lost(error) {
            return self.lose(now);
        }
        if self.fragile() {
            self.hung = true;
            return self.give_up(&error.to_string());
        }
        let recovery = self.live.as_mut().map(|live| live.keeper.failed());
        match recovery.unwrap_or(Recovery::GiveUp) {
            Recovery::Retry => tracing::warn!("trying again: {error}"),
            Recovery::Restart => {
                tracing::warn!("starting the device again: {error}");
                self.try_restart(now);
            }
            Recovery::GiveUp => self.give_up(&error.to_string()),
        }
    }

    /// Failures keep counting until something works, so a device cannot restart forever.
    fn try_restart(&mut self, now: Instant) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        match live.session.resume() {
            Ok(info) => {
                let mut keeper = live.keeper;
                self.started(now, live.session, info);
                if let Some(live) = &mut self.live {
                    keeper.set_channels(live.session.channels(), now);
                    keeper.restarted(now);
                    live.keeper = keeper;
                }
            }
            Err(error) => {
                live.restart = true;
                self.live = Some(live);
                self.failed(now, &error);
            }
        }
    }
}
