//! What is known about every device. Device threads write it, everyone else reads it.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glint_client::types::{self, State};
use glint_core::bus::Found;
use glint_core::data::{Detected, Verification};
use glint_core::device::{PanelSpec, SensorInfo};
use glint_core::types::READING_MAX_AGE;
use glint_core::{Celsius, CoolingChannel, ReleaseKind};

use crate::lock;
use crate::mailbox::Mailbox;

/// A sensor with its last result and the time of it.
#[derive(Debug, Clone)]
pub struct SensorReading {
    pub info: SensorInfo,
    pub at: Instant,
    pub value: Result<Celsius, String>,
}

impl SensorReading {
    /// The temperature, unless it is bad or too old.
    pub fn fresh(&self, now: Instant) -> Option<Celsius> {
        let age = now.saturating_duration_since(self.at);
        let value = self.value.as_ref().ok().copied();
        value.filter(|_| age <= READING_MAX_AGE)
    }
}

/// A panel that draws live values by itself.
#[derive(Debug, Clone)]
pub struct PanelInfo {
    pub spec: PanelSpec,
    /// PCI address of its graphics card.
    pub card: Option<String>,
}

#[derive(Clone)]
pub struct Status {
    /// As the API reports it.
    pub device: types::Device,
    /// Grows with every start of the device, so others notice that it begins anew.
    pub session: u64,
    pub channels: Vec<CoolingChannel>,
    pub readings: Vec<SensorReading>,
    pub panel: Option<PanelInfo>,
    /// Shortest time between two frames of lights that the device takes.
    pub frame_gap: Duration,
    /// `None` for a device that no thread owns.
    pub mailbox: Option<Arc<Mailbox>>,
}

impl Status {
    pub fn new(detected: &Detected<'_>, mailbox: Option<Arc<Mailbox>>) -> Self {
        let entry = detected.entry;
        let model = match (entry, &detected.found) {
            (Some(entry), _) => entry.info.name.clone(),
            (None, Found::Hid { name, .. }) => name.clone(),
            (None, Found::GpuI2c { adapter, .. }) => adapter.clone(),
            (None, Found::Memory { part, .. }) => part.clone(),
        };
        let state = match entry {
            Some(_) => State::Released,
            None => State::Unsupported,
        };
        let verification = entry.map(|e| match e.info.verification {
            Verification::Hardware => "hardware",
            Verification::Community => "community",
            Verification::Unverified => "unverified",
        });
        let release = entry.map(|e| match e.driver.release {
            ReleaseKind::Command => "command",
            ReleaseKind::Snapshot => "snapshot",
            ReleaseKind::None => "none",
        });
        Self {
            device: types::Device {
                name: detected.name.clone(),
                model,
                state,
                error: None,
                risk: entry.and_then(|e| e.driver.risk).map(String::from),
                verification: verification.map(String::from),
                release: release.map(String::from),
                firmware: None,
                zones: Vec::new(),
                channels: Vec::new(),
                sensors: Vec::new(),
                screen: None,
                storing: None,
            },
            session: 0,
            channels: Vec::new(),
            readings: Vec::new(),
            panel: None,
            frame_gap: entry.map_or(Duration::ZERO, |e| {
                crate::device::frame_gap(&e.info.protocol)
            }),
            mailbox,
        }
    }

    pub fn running(&self) -> bool {
        self.device.state == State::Running
    }
}

/// The lock is only held to copy values.
#[derive(Default)]
pub struct Board {
    devices: Mutex<BTreeMap<String, Status>>,
    version: AtomicU64,
}

impl Board {
    pub fn add(&self, status: Status) {
        lock(&self.devices).insert(status.device.name.clone(), status);
    }

    pub fn update(&self, name: &str, change: impl FnOnce(&mut Status)) {
        if let Some(status) = lock(&self.devices).get_mut(name) {
            let before = (status.session, status.running());
            change(status);
            if before != (status.session, status.running()) {
                self.version.fetch_add(1, Ordering::SeqCst);
            }
        }
    }

    /// Grows when a device starts or ends.
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    pub fn get(&self, name: &str) -> Option<Status> {
        lock(&self.devices).get(name).cloned()
    }

    pub fn all(&self) -> Vec<Status> {
        lock(&self.devices).values().cloned().collect()
    }

    /// For the API.
    pub fn report(&self) -> Vec<types::Device> {
        let devices = lock(&self.devices);
        devices.values().map(|s| s.device.clone()).collect()
    }
}
