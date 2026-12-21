//! The thread that owns the devices of one node, and how it treats each of them.
//!
//! [`Worker::turn`] does at most one transaction, then looks at the mailbox again. So a new speed
//! waits for one transaction at most, however many pictures and frames are there.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use glint_client::types::{self, State};
use glint_cooling::keeper::{Keeper, Recovery};
use glint_core::bus::Found;
use glint_core::data::{Detected, Entry};
use glint_core::device::{PanelSettings, Progress, ScreenSettings, Upload};
use glint_core::session::{self, Markers, Session};
use glint_core::types::CONTROL_PERIOD;
use glint_core::{CoolingChannel, DeviceError, Info, Rgb, Role, TransportError};

use crate::board::{PanelInfo, SensorReading};
use crate::config::{Config, DeviceConfig};
use crate::mailbox::{Mail, Mailbox, Mode, Picture, Stats};
use crate::owner;
use crate::panels;
use crate::shared::Shared;

/// The thread looks at everything at least this often, so it also bounds how late the duty
/// deadline is noticed.
const TICK: Duration = Duration::from_millis(500);
/// Pause after a failure, so that a short disturbance does not use up all attempts.
const RETRY: Duration = Duration::from_millis(200);
/// Time between attempts to start a device or to find it again.
const RECONNECT: Duration = Duration::from_secs(3);
const START_ATTEMPTS: u32 = 3;
/// A device with cooling goes on without lights after this many failed frames in a row.
const LIGHT_ATTEMPTS: u32 = 3;
const LIGHT_RETRY: Duration = Duration::from_secs(1);

/// Shortest time between two frames.
pub fn frame_gap(protocol: &str) -> Duration {
    let per_second = match protocol {
        // One module takes two blocks on a slow bus that all modules share.
        "corsair-ddr5" => 15,
        // The driver pauses for 52 ms per frame.
        "msi-mystic-185" => 18,
        // A full frame takes about 20 packets, and the driver of the card keeps a core busy for each.
        "gigabyte-gpu" => 5,
        _ => 30,
    };
    Duration::from_secs(1) / per_second
}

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
        let worked = self.units.iter_mut().any(|unit| {
            let _span = unit.span();
            unit.work(now)
        });
        if worked {
            return Some(now);
        }
        self.mailbox.reached(mode);
        let next = self.units.iter().filter_map(|unit| unit.next(now)).min();
        Some(next.unwrap_or(now + TICK).min(now + TICK))
    }

    fn deliver(&mut self, now: Instant, mut mail: Mail) {
        for unit in &mut self.units {
            let name = &unit.member.name;
            // Duties for an earlier session may come from temperatures of before a sleep.
            if let Some(post) = mail.duties.remove(name)
                && post.session == unit.session_number
            {
                unit.keeper.post(post.at, post.duties);
            }
            unit.picture = mail.pictures.remove(name).or(unit.picture.take());
            unit.frame = mail.frames.remove(name).or(unit.frame.take());
            unit.stats = mail.stats.remove(name).or(unit.stats.take());
            if let Some(upload) = mail.uploads.remove(name) {
                unit.store(now, upload);
            }
        }
        // Lights on the same bus would make the long transfer even longer. The next frame comes soon.
        if self.units.iter().any(|unit| unit.upload_at.is_some()) {
            for unit in &mut self.units {
                unit.frame = None;
            }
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
    session: Option<Session>,
    /// Number of the current session on the board.
    session_number: u64,
    /// When to start the device. `None` without a session means never.
    start_at: Option<Instant>,
    start_attempts: u32,
    /// The device was not found, which was reported.
    lost: bool,
    /// A device on a graphics card failed. It is left alone until the daemon starts again.
    hung: bool,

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
    frame_gap: Duration,
    light_failures: u32,
    /// The inner `None` gives the screen back to its own picture.
    picture: Option<Option<Picture>>,
    settings: Option<ScreenSettings>,
    stats: Option<Stats>,
    panel: Option<PanelSettings>,
    /// When the next part of a picture for the panel is due.
    upload_at: Option<Instant>,
}

impl Unit {
    fn new(shared: Arc<Shared>, markers: Markers, member: Member, now: Instant) -> Self {
        Self {
            config: shared.device_config(&member.name),
            frame_gap: frame_gap(&member.entry.info.protocol),
            shared,
            markers,
            member,
            session: None,
            session_number: 0,
            start_at: Some(now),
            start_attempts: 0,
            lost: false,
            hung: false,
            keeper: Keeper::new(&[], now),
            restart: false,
            paused_until: now,
            cools: false,
            has_sensors: false,
            speeds_at: now,
            temperatures_due: false,
            active_at: now,
            leds: 0,
            frame: None,
            frame_at: now,
            light_failures: 0,
            picture: None,
            settings: None,
            stats: None,
            panel: None,
            upload_at: None,
        }
    }

    fn span(&self) -> tracing::span::EnteredSpan {
        tracing::info_span!("device", name = self.member.name).entered()
    }

    fn publish(&self, change: impl FnOnce(&mut types::Device)) {
        let board = &self.shared.board;
        board.update(&self.member.name, |status| change(&mut status.device));
    }

    /// Does one thing, the most urgent one first. `false` if there is nothing to do now.
    fn work(&mut self, now: Instant) -> bool {
        if self.session.is_none() {
            let due = self.start_at.is_some_and(|at| at <= now);
            if due {
                self.start(now);
            }
            return due;
        }
        if now < self.paused_until {
            return false;
        }
        if self.restart {
            self.try_restart(now);
            return true;
        }
        if self.write_duties(now) {
            return true;
        }
        if (self.cools || self.has_sensors) && self.speeds_at <= now {
            self.read_speeds(now);
            return true;
        }
        if self.temperatures_due {
            self.read_temperatures(now);
            return true;
        }
        self.keep_alive(now)
            || self.show_picture(now)
            || self.store_part(now)
            || self.show_stats(now)
            || self.show_frame(now)
    }

    /// When there is something to do again without new mail.
    fn next(&self, now: Instant) -> Option<Instant> {
        if self.session.is_none() {
            return self.start_at;
        }
        if now < self.paused_until {
            return Some(self.paused_until);
        }
        let speeds = (self.cools || self.has_sensors).then_some(self.speeds_at);
        let frame = self.frame.as_ref().map(|_| self.frame_at);
        speeds.into_iter().chain(frame).chain(self.upload_at).min()
    }

    // Start and end

    fn start(&mut self, now: Instant) {
        self.start_at = None;
        if self.config.enabled == Some(false) {
            return self.publish(|d| d.state = State::Disabled);
        }
        if let Some(tool) = owner::other_tool(&self.shared.system.proc) {
            let error = format!(
                "{tool} is running, stop it and run {}",
                glint_client::as_admin("glint reload")
            );
            return self.give_up(&error);
        }
        // Every time, because another device can have the node by now.
        if !self.find() {
            if !self.lost {
                return self.lose(now);
            }
            self.start_at = Some(now + RECONNECT);
            return;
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
            Ok((session, info)) => {
                self.session = Some(session);
                self.started(now, info);
            }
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
        self.session = None;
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
        self.start_at = Some(now + RECONNECT);
    }

    /// The device runs at 100 percent now, and its lights and screen are unknown.
    fn started(&mut self, now: Instant, info: Info) {
        let Some(session) = &mut self.session else {
            return;
        };
        let spec = session.panel().ok().flatten().map(|p| p.spec());
        let panel = spec.map(|spec| PanelInfo {
            spec,
            card: panels::card(&self.shared.system.sys, &self.member.found),
        });
        let channels = session.channels().to_vec();
        tracing::info!(firmware = info.firmware, "under control");
        self.keeper = Keeper::new(&channels, now);
        self.restart = false;
        self.start_attempts = 0;
        self.paused_until = now;
        self.cools = !channels.is_empty();
        self.has_sensors = !info.sensors.is_empty();
        self.speeds_at = now;
        self.temperatures_due = false;
        self.active_at = now;
        self.leds = info.zones.iter().map(|z| z.leds).sum();
        self.frame = None;
        self.frame_at = now;
        self.light_failures = 0;
        self.settings = None;
        self.stats = None;
        self.panel = None;
        self.upload_at = None;

        let shown = self.shown_channels(&channels);
        let number = &mut self.session_number;
        self.shared.board.update(&self.member.name, |status| {
            let device = &mut status.device;
            device.state = State::Running;
            device.error = None;
            device.firmware = info.firmware;
            device.zones = info
                .zones
                .iter()
                .map(|z| types::Zone {
                    name: z.name.clone(),
                    leds: z.leds as u32,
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
        let Some(session) = &self.session else {
            return;
        };
        let channels = session.channels().to_vec();
        let names: Vec<_> = channels.iter().map(CoolingChannel::name).collect();
        tracing::info!("connected: {}", names.join(", "));
        self.keeper.set_channels(&channels, now);
        self.cools = !channels.is_empty();
        let mut shown = self.shown_channels(&channels);
        let number = &mut self.session_number;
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
            *number = status.session;
        });
    }

    /// For sleep and stop. The session stays, so that it can resume.
    fn release(&mut self) {
        let Some(session) = &mut self.session else {
            return;
        };
        match session.release() {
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
        let Some(session) = &mut self.session else {
            return;
        };
        match session.resume() {
            Ok(info) => self.started(now, info),
            Err(error) => self.start_failed(now, &error),
        }
    }

    /// Follows a configuration that was read again. New roles need a new session, new policies do
    /// not. A device that was given up gets another chance.
    fn reconfigure(&mut self, now: Instant, config: DeviceConfig) {
        let same = config.enabled == self.config.enabled && config.roles == self.config.roles;
        self.config = config;
        let idle = self.session.is_none() && self.start_at.is_none();
        if self.hung || (same && !idle) {
            return;
        }
        self.release();
        self.session = None;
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
        self.session = None;
        self.lost = true;
        self.start_attempts = 0;
        self.start_at = Some(now + RECONNECT);
        self.fail("the device is gone, waiting for it");
    }

    /// Gives the device back and sends nothing more.
    fn give_up(&mut self, error: &str) {
        tracing::error!("given up: {error}");
        self.release();
        self.session = None;
        self.start_at = None;
        self.fail(error);
    }

    fn failed(&mut self, now: Instant, error: &DeviceError) {
        self.paused_until = now + RETRY;
        if self.is_lost(error) {
            return self.lose(now);
        }
        if self.fragile() {
            self.hung = true;
            return self.give_up(&error.to_string());
        }
        match self.keeper.failed() {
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
        let Some(session) = &mut self.session else {
            return;
        };
        match session.resume() {
            Ok(info) => {
                let mut keeper = std::mem::replace(&mut self.keeper, Keeper::new(&[], now));
                let before = self.channels();
                self.started(now, info);
                if before == self.channels() {
                    keeper.restarted(now);
                    self.keeper = keeper;
                }
            }
            Err(error) => {
                self.restart = true;
                self.failed(now, &error);
            }
        }
    }

    fn channels(&self) -> Vec<CoolingChannel> {
        let status = self.shared.board.get(&self.member.name);
        status.map(|s| s.channels).unwrap_or_default()
    }

    // Work

    fn write_duties(&mut self, now: Instant) -> bool {
        let (Some(session), Some(duties)) = (&mut self.session, self.keeper.due(now)) else {
            return false;
        };
        match session.set_duties(&duties) {
            Ok(()) => {
                self.keeper.written(now);
                self.active_at = now;
                let ids: Vec<_> = session.channels().iter().map(|c| c.id()).collect();
                self.publish(|device| {
                    for (id, channel) in ids.iter().zip(&mut device.channels) {
                        let duty = duties.iter().find(|d| d.channel() == *id);
                        channel.percent = duty.map(|d| d.percent()).or(channel.percent);
                    }
                });
            }
            Err(error) => self.failed(now, &error),
        }
        true
    }

    /// Speeds that cannot be read count as a pump that does not turn.
    fn read_speeds(&mut self, now: Instant) {
        self.speeds_at = now + CONTROL_PERIOD;
        self.temperatures_due = self.has_sensors;
        let Some(session) = self.session.as_mut().filter(|_| self.cools) else {
            return;
        };
        let found = session.find_channels();
        if found == Ok(true) {
            self.channels_found(now);
        }
        let Some(session) = &mut self.session else {
            return;
        };
        let result = found.and_then(|_| session.speeds());
        let ids: Vec<_> = session.channels().iter().map(|c| c.id()).collect();
        let speeds = result.as_deref().unwrap_or_default();
        for pump in self.keeper.observe(speeds) {
            tracing::error!("`{}` does not turn, held at 100 percent", pump.name);
        }
        self.publish(|device| {
            for (id, channel) in ids.iter().zip(&mut device.channels) {
                channel.rpm = speeds.iter().find(|s| s.channel == *id).map(|s| s.rpm);
                channel.stalled = self.keeper.stalled(*id);
            }
        });
        match result {
            Ok(_) => self.active_at = now,
            Err(error) => self.failed(now, &error),
        }
    }

    /// Curves that use a failed sensor go to full speed, see [`glint_cooling::controller`].
    fn read_temperatures(&mut self, now: Instant) {
        self.temperatures_due = false;
        let Some(session) = &mut self.session else {
            return;
        };
        let result = match session.sensors() {
            Ok(Some(sensors)) => sensors.temperatures(),
            Ok(None) => return,
            Err(error) => Err(error),
        };
        self.shared.board.update(&self.member.name, |status| {
            let shown = status.device.sensors.iter_mut();
            for (reading, shown) in status.readings.iter_mut().zip(shown) {
                reading.at = now;
                reading.value = match &result {
                    Err(error) => Err(error.to_string()),
                    Ok(readings) => readings
                        .iter()
                        .find(|r| r.sensor == reading.info.id)
                        .ok_or("no reading".to_string())
                        .and_then(|r| r.value.map_err(|e| e.to_string())),
                };
                shown.celsius = reading.value.as_ref().ok().map(|c| c.get());
            }
        });
        match result {
            Ok(_) => self.active_at = now,
            Err(error) if self.is_lost(&error) => self.lose(now),
            Err(error) => tracing::warn!("temperatures not read: {error}"),
        }
    }

    fn keep_alive(&mut self, now: Instant) -> bool {
        let Some(session) = &mut self.session else {
            return false;
        };
        let silent = now.saturating_duration_since(self.active_at);
        if session.keepalive_every().is_none_or(|every| silent < every) {
            return false;
        }
        match session.keepalive() {
            Ok(()) => self.active_at = now,
            Err(error) => self.failed(now, &error),
        }
        true
    }

    fn show_picture(&mut self, now: Instant) -> bool {
        let (Some(session), Some(picture)) = (&mut self.session, self.picture.take()) else {
            return false;
        };
        let result = match session.screen() {
            Ok(None) => return false,
            Err(error) => Err(error),
            Ok(Some(screen)) => match picture {
                None => {
                    self.settings = None;
                    screen.hide()
                }
                Some(picture) if self.settings != Some(picture.settings) => {
                    let result = screen.configure(picture.settings);
                    if result.is_ok() {
                        self.settings = Some(picture.settings);
                        self.picture = Some(Some(picture));
                    }
                    result
                }
                Some(picture) => screen.show(&picture.frame),
            },
        };
        match result {
            // The picture is at fault, not the device.
            Err(DeviceError::Invalid(error)) => self.note(&format!("picture not shown: {error}")),
            Err(error) => self.failed(now, &error),
            Ok(()) => self.worked(now),
        }
        true
    }

    fn store(&mut self, now: Instant, upload: Upload) {
        let panel = match &mut self.session {
            Some(session) => session.panel(),
            None => Ok(None),
        };
        let started = match panel {
            Ok(Some(panel)) => panel.start_upload(upload),
            Ok(None) => return self.publish(|d| d.storing = None),
            Err(error) => Err(error),
        };
        match started {
            Ok(()) => {
                tracing::info!("storing a picture");
                // What the look wants is set again afterwards.
                self.panel = None;
                self.upload_at = Some(now);
            }
            Err(error) => {
                self.publish(|d| d.storing = None);
                self.note(&format!("picture not stored: {error}"));
            }
        }
    }

    /// Sends the next part of the picture, if it is due.
    fn store_part(&mut self, now: Instant) -> bool {
        let (Some(session), Some(at)) = (&mut self.session, self.upload_at) else {
            return false;
        };
        if now < at {
            return false;
        }
        let progress = match session.panel() {
            Ok(Some(panel)) => panel.upload_step(),
            Ok(None) => Ok(Progress::Done),
            Err(error) => Err(error),
        };
        self.upload_at = None;
        match progress {
            Ok(Progress::Busy { percent, wait }) => {
                // The time of the transfer does not count.
                let spent = now.max(Instant::now());
                self.upload_at = Some(spent + wait);
                self.worked(now);
                self.publish(|d| d.storing = Some(percent));
            }
            Ok(Progress::Done) => {
                tracing::info!("the picture is stored");
                self.worked(now);
                self.publish(|d| d.storing = None);
            }
            Err(error) => {
                tracing::error!("the picture is incomplete, store it again after a restart");
                self.failed(now, &error);
            }
        }
        true
    }

    fn show_stats(&mut self, now: Instant) -> bool {
        if self.upload_at.is_some() {
            return false;
        }
        let (Some(session), Some((settings, stats))) = (&mut self.session, self.stats.take())
        else {
            return false;
        };
        let new = self.panel != Some(settings);
        let result = match session.panel() {
            Ok(None) => return false,
            Err(error) => Err(error),
            Ok(Some(panel)) if new => {
                let result = panel.configure(&settings);
                if result.is_ok() {
                    self.panel = Some(settings);
                    self.stats = Some((settings, stats));
                }
                result
            }
            // Nobody would see the values.
            Ok(Some(_)) if !settings.on || settings.shown == [false; 8] => return false,
            Ok(Some(panel)) => panel.show_stats(&stats),
        };
        match result {
            // The values are at fault, not the device.
            Err(DeviceError::Invalid(error)) => self.note(&format!("values not shown: {error}")),
            Err(error) => self.failed(now, &error),
            Ok(()) => self.worked(now),
        }
        true
    }

    fn show_frame(&mut self, now: Instant) -> bool {
        if now < self.frame_at {
            return false;
        }
        let Some(frame) = self.frame.take().filter(|f| f.len() == self.leds) else {
            return false;
        };
        if self.light_failures >= LIGHT_ATTEMPTS {
            return false;
        }
        let Some(session) = &mut self.session else {
            return false;
        };
        self.frame_at = now + self.frame_gap;
        let result = match session.lighting() {
            Ok(None) => return false,
            Ok(Some(lighting)) => lighting.set_leds(&frame),
            Err(error) => Err(error),
        };
        match result {
            Ok(()) => {
                self.light_failures = 0;
                self.worked(now);
            }
            Err(error) if self.cools && !self.is_lost(&error) => self.light_failed(now, &error),
            Err(error) => self.failed(now, &error),
        }
        true
    }

    fn worked(&mut self, now: Instant) {
        self.active_at = now;
        if !self.cools {
            self.keeper.written(now);
        }
    }

    /// Lights are not worth a restart of the pump. If the whole device has a problem, the next
    /// speed shows it.
    fn light_failed(&mut self, now: Instant, error: &DeviceError) {
        self.light_failures += 1;
        self.frame_at = now + LIGHT_RETRY;
        if self.light_failures == LIGHT_ATTEMPTS {
            self.note(&format!("lights are off until the next start: {error}"));
        } else {
            tracing::warn!("lights not written: {error}");
        }
    }

    /// A problem that does not stop the device. Logged once.
    fn note(&self, problem: &str) {
        let mut new = false;
        self.publish(|device| {
            new = device.error.as_deref() != Some(problem);
            device.error = Some(problem.into());
        });
        if new {
            tracing::warn!("{problem}");
        }
    }
}
