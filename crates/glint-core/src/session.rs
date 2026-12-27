//! Owns a device from the first byte to its release, also across a crash.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::bus::Found;
use crate::data::{self, CoolingRule, Detected, Verification};
use crate::device::{
    Device, Driver, Info, Lighting, Open, Panel, ReleaseKind, Rpm, Screen, Sensors, Setting,
    Settings, Values,
};
use crate::error::{DeviceError, TransportError};
use crate::transport::{I2cAddress, Io};
use crate::types::{CoolingChannel, Duty, Role, Roles};

/// Release is tried this often before giving up.
const RELEASE_ATTEMPTS: usize = 3;

/// Written before a device is taken over and removed once it is released.
/// Whatever is left after a crash still has to be released.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub name: String,
    pub node: PathBuf,
    pub release: ReleaseKind,
    pub snapshot: Option<Vec<u8>>,
}

impl Marker {
    /// Whether the device can get back to its own behavior.
    pub fn has_way_back(&self) -> bool {
        match self.release {
            ReleaseKind::Command => true,
            ReleaseKind::Snapshot => self.snapshot.is_some(),
            ReleaseKind::None | ReleaseKind::Unneeded => false,
        }
    }
}

/// The marker directory, `/run/glint/active` in the daemon.
#[derive(Debug, Clone)]
pub struct Markers(PathBuf);

impl Markers {
    pub fn new(dir: impl Into<PathBuf>) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.join(format!("{name}.json"))
    }

    /// Replaces the marker in one step, so a crash never leaves half a file.
    pub fn write(&self, marker: &Marker) -> io::Result<()> {
        let path = self.path(&marker.name);
        let new = path.with_extension("new");
        fs::write(&new, serde_json::to_vec(marker)?)?;
        fs::rename(new, path)
    }

    pub fn read(&self, name: &str) -> io::Result<Option<Marker>> {
        match fs::read(self.path(name)) {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn remove(&self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.path(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

fn marker_error(e: io::Error) -> DeviceError {
    DeviceError::Marker(e.to_string())
}

/// An open device that glint does not control yet. Nothing was sent to it.
pub struct Handle {
    name: String,
    node: PathBuf,
    driver: Driver,
    rules: Vec<CoolingRule>,
    device: Box<dyn Device>,
}

impl Handle {
    pub(crate) fn new(
        name: &str,
        driver: Driver,
        rules: Vec<CoolingRule>,
        device: Box<dyn Device>,
    ) -> Self {
        Self {
            name: name.into(),
            node: PathBuf::new(),
            driver,
            rules,
            device,
        }
    }

    /// Releases a device as the marker of a crashed run says.
    pub fn release(&mut self, marker: &Marker) -> Result<(), DeviceError> {
        release(self.device.as_mut(), marker)
    }
}

/// Opens a detected device without sending anything. `open_io` is [`crate::transport::open`]
/// outside of tests. A device that is unverified or has a known risk is not even opened unless
/// the user `enabled` it.
pub fn connect(
    detected: &Detected<'_>,
    enabled: bool,
    open_io: impl FnOnce(&Found, Option<I2cAddress>) -> Result<Io, TransportError>,
) -> Result<Handle, DeviceError> {
    let entry = detected
        .entry
        .ok_or_else(|| DeviceError::Invalid("no data file for this device".into()))?;
    let needs_consent =
        entry.info.verification == Verification::Unverified || entry.driver.risk.is_some();
    if needs_consent && !enabled {
        return Err(DeviceError::NotEnabled);
    }
    let address = entry.info.r#match.address(&detected.found)?;
    let device = match (entry.driver.open, open_io(&detected.found, address)?) {
        (Open::Hid(open), Io::Hid(io)) => open(io, &entry.text)?,
        (Open::I2c(open), Io::I2c(io)) => open(io, &entry.text)?,
        _ => {
            return Err(DeviceError::Invalid(format!(
                "`{}` does not work on this bus",
                entry.info.protocol
            )));
        }
    };
    let rules = entry.info.cooling.clone();
    let mut handle = Handle::new(&detected.name, *entry.driver, rules, device);
    handle.node = detected.found.node().into();
    Ok(handle)
}

/// A device under control of glint, and the only way to its capabilities. While it is released,
/// nothing can be sent. Dropping it releases the device.
pub struct Session {
    handle: Handle,
    roles: Roles,
    channels: Vec<CoolingChannel>,
    marker: Marker,
    markers: Markers,
    active: bool,
}

impl Session {
    /// Stores the way back, then takes control. On an error the device is released again.
    /// `roles` is what the user said about the cooling channels.
    pub fn start(
        handle: Handle,
        markers: Markers,
        roles: Roles,
    ) -> Result<(Self, Info), DeviceError> {
        let marker = Marker {
            name: handle.name.clone(),
            node: handle.node.clone(),
            release: handle.driver.release,
            snapshot: None,
        };
        let mut session = Self {
            handle,
            roles,
            channels: Vec::new(),
            marker,
            markers,
            active: false,
        };
        let info = session.resume()?;
        Ok((session, info))
    }

    /// Takes control again after [`Self::release`], for example when the computer wakes up.
    /// On an error the device is released.
    pub fn resume(&mut self) -> Result<Info, DeviceError> {
        self.release()?;
        let result = self.take_over();
        if result.is_err()
            && let Err(e) = self.release()
        {
            tracing::error!(device = self.marker.name, "release failed: {e}");
        }
        result
    }

    fn take_over(&mut self) -> Result<Info, DeviceError> {
        let device = self.handle.device.as_mut();
        if self.marker.release == ReleaseKind::Snapshot {
            // A device still in direct mode after a crash has no new snapshot: keep the old one.
            let stored = self.markers.read(&self.marker.name).map_err(marker_error)?;
            if let Some(snapshot) = device.snapshot()?.or(stored.and_then(|m| m.snapshot)) {
                self.marker.snapshot = Some(snapshot);
            }
        }
        if self.marker.release != ReleaseKind::Unneeded {
            self.markers.write(&self.marker).map_err(marker_error)?;
        }
        self.active = true;
        let info = device.init()?;

        let cooling = self.handle.driver.cooling;
        if device.cooling().is_some() != cooling || !(cooling || info.cooling.is_empty()) {
            return Err(DeviceError::Invalid(
                "the driver and its registry entry disagree about cooling".into(),
            ));
        }
        self.set_channels(&info.cooling)?;
        Ok(info)
    }

    fn set_channels(&mut self, connected: &[u8]) -> Result<(), DeviceError> {
        let rules = self.handle.rules.iter();
        let pumps = rules
            .filter(|r| r.role == Role::Pump)
            .map(|r| r.channel)
            .chain(
                self.roles
                    .iter()
                    .filter(|r| *r.1 == Role::Pump)
                    .map(|r| *r.0),
            );
        for pump in pumps {
            if !connected.contains(&pump) {
                return Err(DeviceError::Invalid(format!(
                    "the pump on channel {pump} is missing"
                )));
            }
        }
        self.channels = data::channels(&self.handle.rules, connected, &self.roles);
        Ok(())
    }

    /// Asks a device that still looks for its fans. `true` if [`Self::channels`] changed. It is an
    /// error if a pump is missing.
    pub fn find_channels(&mut self) -> Result<bool, DeviceError> {
        let found = match self.device()?.cooling() {
            Some(cooling) => cooling.found()?,
            None => None,
        };
        let Some(found) = found else {
            return Ok(false);
        };
        let before = self.channels.clone();
        self.set_channels(&found)?;
        Ok(before != self.channels)
    }

    fn device(&mut self) -> Result<&mut dyn Device, DeviceError> {
        if self.active {
            Ok(self.handle.device.as_mut())
        } else {
            Err(DeviceError::Released)
        }
    }

    /// The cooling channels with their final roles and limits.
    pub fn channels(&self) -> &[CoolingChannel] {
        &self.channels
    }

    /// Writes speeds, each raised to the limits of this device. Nothing is written if a channel
    /// is unknown.
    pub fn set_duties(&mut self, duties: &[Duty]) -> Result<(), DeviceError> {
        let limited = duties
            .iter()
            .map(|duty| {
                let channel = self.channels.iter().find(|c| c.id() == duty.channel());
                channel.map(|c| c.limit(*duty)).ok_or_else(|| {
                    DeviceError::Invalid(format!("no cooling channel {}", duty.channel()))
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        match self.device()?.cooling() {
            Some(cooling) => cooling.set_duties(&limited),
            None => Err(DeviceError::Invalid("the device has no cooling".into())),
        }
    }

    /// Current speeds, empty for a device without cooling.
    pub fn speeds(&mut self) -> Result<Vec<Rpm>, DeviceError> {
        let cooling = self.device()?.cooling();
        cooling.map_or(Ok(Vec::new()), |c| c.speeds())
    }

    pub fn lighting(&mut self) -> Result<Option<&mut dyn Lighting>, DeviceError> {
        Ok(self.device()?.lighting())
    }

    pub fn sensors(&mut self) -> Result<Option<&mut dyn Sensors>, DeviceError> {
        Ok(self.device()?.sensors())
    }

    pub fn screen(&mut self) -> Result<Option<&mut dyn Screen>, DeviceError> {
        Ok(self.device()?.screen())
    }

    pub fn panel(&mut self) -> Result<Option<&mut dyn Panel>, DeviceError> {
        Ok(self.device()?.panel())
    }

    fn settings(&mut self) -> Result<&mut dyn Settings, DeviceError> {
        let settings = self.device()?.settings();
        settings.ok_or_else(|| DeviceError::Invalid("the device has no settings".into()))
    }

    /// Empty for a device without settings.
    pub fn read_settings(&mut self) -> Result<Vec<Setting>, DeviceError> {
        let settings = self.device()?.settings();
        settings.map_or(Ok(Vec::new()), |s| s.read())
    }

    /// Prepares new values. Those that the device keeps need `store`, because its memory wears out
    /// and the old values are lost. Nothing changes on an error.
    pub fn start_change(&mut self, values: &Values, store: bool) -> Result<(), DeviceError> {
        let settings = self.settings()?;
        for name in values.keys() {
            let problem = match settings.is_stored(name) {
                None => "is not a setting of this device",
                Some(true) if !store => "is kept by the device, so it has to be stored",
                Some(_) => continue,
            };
            return Err(DeviceError::Invalid(format!("`{name}` {problem}")));
        }
        settings.start_change(values)
    }

    /// Does the next piece of the change. `true` when it is complete.
    pub fn change_step(&mut self) -> Result<bool, DeviceError> {
        self.settings()?.change_step()
    }

    pub fn keepalive_every(&self) -> Option<Duration> {
        self.handle.device.keepalive_every()
    }

    pub fn keepalive(&mut self) -> Result<(), DeviceError> {
        self.device()?.keepalive()
    }

    /// Returns the device to its own behavior. The marker stays if that fails.
    pub fn release(&mut self) -> Result<(), DeviceError> {
        if !self.active {
            return Ok(());
        }
        release(self.handle.device.as_mut(), &self.marker)?;
        self.active = false;
        self.markers.remove(&self.marker.name).map_err(marker_error)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Err(e) = self.release() {
            tracing::error!(device = self.marker.name, "release failed: {e}");
        }
    }
}

/// Releases a device as its marker says.
fn release(device: &mut dyn Device, marker: &Marker) -> Result<(), DeviceError> {
    if marker.release == ReleaseKind::Unneeded {
        return Ok(());
    }
    if !marker.has_way_back() {
        tracing::warn!(
            device = marker.name,
            "no way back, the last state stays until power off"
        );
        return Ok(());
    }
    let mut result = Ok(());
    for _ in 0..RELEASE_ATTEMPTS {
        result = device.release(marker.snapshot.as_deref());
        if result.is_ok() {
            break;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Catalog;
    use crate::recording::Kind;
    use crate::testing::toy;

    const DRIVERS: &[Driver] = &[toy::DRIVER];

    #[test]
    fn unverified_devices_are_not_opened() {
        let text = toy::FILE.replace("verification = \"hardware\"", "");
        let catalog = Catalog::new(DRIVERS, [("toy-hub.toml", text.as_str())]).unwrap();
        let detected = catalog.detect(vec![toy::found()]);
        let refused = connect(&detected[0], false, |_, _| panic!("opened"));
        assert_eq!(refused.err(), Some(DeviceError::NotEnabled));
        let fake = toy::fake();
        let io = fake.clone();
        assert!(connect(&detected[0], true, |_, _| Ok(Io::Hid(Box::new(io)))).is_ok());
        assert!(fake.log().is_empty(), "connecting sends nothing");
    }

    /// A light whose state is one byte. 0xff is direct mode.
    struct Snap(std::sync::Arc<std::sync::atomic::AtomicU8>);

    impl Device for Snap {
        fn snapshot(&mut self) -> Result<Option<Vec<u8>>, DeviceError> {
            let state = self.0.load(std::sync::atomic::Ordering::SeqCst);
            Ok((state != 0xff).then(|| vec![state]))
        }
        fn init(&mut self) -> Result<Info, DeviceError> {
            self.0.store(0xff, std::sync::atomic::Ordering::SeqCst);
            Ok(Info::default())
        }
        fn release(&mut self, snapshot: Option<&[u8]>) -> Result<(), DeviceError> {
            self.0
                .store(snapshot.unwrap()[0], std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn a_snapshot_survives_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path().join("active")).unwrap();
        let driver = Driver {
            release: ReleaseKind::Snapshot,
            cooling: false,
            ..toy::DRIVER
        };
        let state = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(7));
        let start = || {
            let handle = Handle::new("snap", driver, vec![], Box::new(Snap(state.clone())));
            Session::start(handle, markers.clone(), Roles::new())
                .unwrap()
                .0
        };
        // A crash: the session is never dropped.
        std::mem::forget(start());
        assert_eq!(state.load(std::sync::atomic::Ordering::SeqCst), 0xff);
        let kept = markers.read("snap").unwrap().unwrap();
        assert_eq!(kept.snapshot, Some(vec![7]));
        // The next run sees direct mode and must not store it.
        drop(start());
        assert_eq!(state.load(std::sync::atomic::Ordering::SeqCst), 7);
        assert_eq!(markers.read("snap").unwrap(), None);
    }

    #[test]
    fn a_failed_release_keeps_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path()).unwrap();
        let fake = toy::fake();
        let (session, _) = start_toy(&fake, &markers, Roles::new()).unwrap();
        fake.unplug();
        drop(session);
        assert!(markers.read("toy").unwrap().is_some());
    }

    fn start_toy(
        fake: &crate::testing::Fake,
        markers: &Markers,
        roles: Roles,
    ) -> Result<(Session, Info), DeviceError> {
        let (info, _) = data::lint(toy::FILE, DRIVERS).unwrap();
        let handle = Handle::new("toy", toy::DRIVER, info.cooling, toy::open(fake.clone()));
        Session::start(handle, markers.clone(), roles)
    }

    fn sent(fake: &crate::testing::Fake) -> Vec<Vec<u8>> {
        let log = fake.log();
        let out = log.iter().filter(|t| t.kind == Kind::Out);
        out.map(|t| t.data.clone()).collect()
    }

    #[test]
    fn a_duty_from_another_device_is_raised_to_the_floor() {
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path()).unwrap();
        let fake = toy::fake();
        let (mut session, _) = start_toy(&fake, &markers, Roles::new()).unwrap();
        // Channel 0 is a fan elsewhere and the pump here.
        let fan = CoolingChannel::new(0, "fan".into(), Role::Fan, None, true);
        for (request, written) in [(20.0, 50), (0.0, 50), (80.0, 80)] {
            session.set_duties(&[fan.duty(request)]).unwrap();
            assert_eq!(sent(&fake).last().unwrap(), &[2, 0, written]);
        }
        let before = fake.log().len();
        let unknown = [Duty::full(0), Duty::full(9)];
        assert!(session.set_duties(&unknown).is_err());
        assert_eq!(fake.log().len(), before, "all or nothing");
    }

    #[test]
    fn a_released_session_sends_nothing_until_it_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path()).unwrap();
        let fake = toy::fake();
        let (mut session, _) = start_toy(&fake, &markers, Roles::new()).unwrap();
        session.release().unwrap();
        let before = fake.log().len();
        assert_eq!(
            session.set_duties(&[Duty::full(0)]),
            Err(DeviceError::Released)
        );
        assert_eq!(session.keepalive(), Err(DeviceError::Released));
        assert!(session.lighting().is_err() && session.speeds().is_err());
        assert_eq!(fake.log().len(), before);

        session.resume().unwrap();
        assert!(markers.read("toy").unwrap().is_some(), "marked again");
        drop(session);
        assert_eq!(sent(&fake).last().unwrap(), &[1, 1], "released again");
        assert_eq!(markers.read("toy").unwrap(), None);
    }

    #[test]
    fn a_missing_pump_gives_control_back() {
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path()).unwrap();
        let fake = toy::fake();
        let error = start_toy(&fake, &markers, Roles::from([(5, Role::Pump)])).err();
        assert!(error.unwrap().to_string().contains("channel 5 is missing"));
        assert_eq!(sent(&fake).last().unwrap(), &[1, 1]);
    }

    #[test]
    fn a_risky_device_needs_consent_even_if_verified() {
        static RISKY: &[Driver] = &[Driver {
            risk: Some("may break"),
            ..toy::DRIVER
        }];
        let catalog = Catalog::new(RISKY, [("toy-hub.toml", toy::FILE)]).unwrap();
        let detected = catalog.detect(vec![toy::found()]);
        let refused = connect(&detected[0], false, |_, _| panic!("opened"));
        assert_eq!(refused.err(), Some(DeviceError::NotEnabled));
    }
}
