//! The cooling loop: reads temperatures, computes speeds and posts them to the device threads.
//!
//! It waits for no device, client or picture. If it hangs itself, for example in a broken sensor
//! driver, each device goes to 100 percent after its deadline, see [`glint_cooling::keeper`].

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use glint_cooling::controller::{Controller, Policy, Readings};
use glint_cooling::source::{Reader, SourceId};
use glint_core::types::CONTROL_PERIOD;

use crate::board::Status;
use crate::config::Config;
use crate::mailbox::Duties;
use crate::shared::Shared;

pub struct Cooling {
    shared: Arc<Shared>,
    reader: Reader,
    config: Arc<Config>,
    /// With the session each one was made for.
    controllers: BTreeMap<String, (u64, Controller)>,
}

impl Cooling {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            reader: Reader::new(&shared.system.sys),
            config: shared.config(),
            shared,
            controllers: BTreeMap::new(),
        }
    }

    pub fn run(mut self, alive: &AtomicBool) {
        while !self.shared.stopping() {
            alive.store(true, Ordering::SeqCst);
            self.step();
            self.shared.sleep(CONTROL_PERIOD);
        }
    }

    /// Posts one duty per channel of every running device, changed or not.
    pub fn step(&mut self) {
        let config = self.shared.config();
        if !Arc::ptr_eq(&config, &self.config) {
            // The others keep what they know about failed sources.
            let policies = |c: &Config, name: &str| c.devices.get(name).map(|d| d.policies.clone());
            let old = &self.config;
            self.controllers
                .retain(|name, _| policies(old, name) == policies(&config, name));
            self.config = config;
        }
        let devices = self.shared.board.all();
        let readings = self.read(&devices);
        // Reading can take a while, and the age of each reading counts from here.
        let now = Instant::now();
        for status in devices {
            let name = &status.device.name;
            let Some(mailbox) = status
                .mailbox
                .as_ref()
                .filter(|_| status.running() && !status.channels.is_empty())
            else {
                continue;
            };
            let current = self.controllers.get(name).map(|(session, _)| *session);
            if current != Some(status.session) {
                let config = self.config.devices.get(name);
                let policies = config.map(|c| c.policies.clone()).unwrap_or_default();
                let controller = Controller::new(status.channels.clone(), policies);
                self.controllers
                    .insert(name.clone(), (status.session, controller));
            }
            if let Some((_, controller)) = self.controllers.get_mut(name) {
                let duties = Duties {
                    session: status.session,
                    at: now,
                    duties: controller.step(now, &readings),
                };
                mailbox.post_duties(name, duties);
            }
        }
    }

    /// Reads each source in use once.
    fn read(&mut self, devices: &[Status]) -> Readings {
        let policies = self
            .config
            .devices
            .values()
            .flat_map(|d| d.policies.values());
        let sources: HashSet<_> = policies
            .flat_map(|policy| match policy {
                Policy::Fixed(_) => &[],
                Policy::Curve { sources, .. } => sources.as_slice(),
            })
            .collect();
        let mut readings = Readings::new();
        for source in sources {
            let reading = match source {
                SourceId::Device { device, sensor } => {
                    let mut running = devices.iter().filter(|s| s.running());
                    let status = running.find(|s| s.device.name == *device);
                    status.map(
                        |s| match s.readings.iter().find(|r| sensor.means(&r.info)) {
                            Some(r) => (r.at, r.value.clone()),
                            None => (Instant::now(), Err(no_sensor(s))),
                        },
                    )
                }
                _ => {
                    let at = Instant::now();
                    Some((at, self.reader.read(source)))
                }
            };
            readings.extend(reading.map(|r| (source.clone(), r)));
        }
        readings
    }
}

/// A wrong name in the configuration.
fn no_sensor(status: &Status) -> String {
    let known: Vec<_> = status.readings.iter().map(|r| &*r.info.name).collect();
    format!("no such sensor, there are: {}", known.join(", "))
}
