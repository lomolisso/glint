//! Owns a device from the first byte to its release, also across a crash.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::bus::Found;
use crate::data::{Detected, Verification};
use crate::device::{Device, Driver, Info, Open, ReleaseKind};
use crate::error::{DeviceError, TransportError};
use crate::transport::{I2cAddress, Io};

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

/// Opens a detected device without sending anything. `open_io` is [`crate::transport::open`]
/// outside of tests. An unverified device is not even opened unless the user `enabled` it.
pub fn connect(
    detected: &Detected<'_>,
    enabled: bool,
    open_io: impl FnOnce(&Found, Option<I2cAddress>) -> Result<Io, TransportError>,
) -> Result<Box<dyn Device>, DeviceError> {
    let entry = detected
        .entry
        .ok_or_else(|| DeviceError::Invalid("no data file for this device".into()))?;
    if entry.info.verification == Verification::Unverified && !enabled {
        return Err(DeviceError::NotEnabled);
    }
    let address = entry.info.r#match.address(&detected.found)?;
    match (entry.driver.open, open_io(&detected.found, address)?) {
        (Open::Hid(open), Io::Hid(io)) => open(io, &entry.text),
        (Open::I2c(open), Io::I2c(io)) => open(io, &entry.text),
        _ => Err(DeviceError::Invalid(format!(
            "`{}` does not work on this bus",
            entry.info.protocol
        ))),
    }
}

/// A device under control of glint. Dropping it releases the device.
pub struct Session {
    device: Box<dyn Device>,
    marker: Marker,
    markers: Markers,
    active: bool,
}

impl Session {
    /// Stores the way back, then takes control. On an error the device is released again.
    pub fn start(
        name: &str,
        node: &Path,
        driver: &Driver,
        mut device: Box<dyn Device>,
        markers: Markers,
    ) -> Result<(Self, Info), DeviceError> {
        let snapshot = match driver.release {
            // A device still in direct mode after a crash has no new snapshot: keep the old one.
            ReleaseKind::Snapshot => match device.snapshot()? {
                Some(snapshot) => Some(snapshot),
                None => markers
                    .read(name)
                    .map_err(marker_error)?
                    .and_then(|m| m.snapshot),
            },
            _ => None,
        };
        let marker = Marker {
            name: name.into(),
            node: node.into(),
            release: driver.release,
            snapshot,
        };
        markers.write(&marker).map_err(marker_error)?;
        let mut session = Self {
            device,
            marker,
            markers,
            active: true,
        };
        // On an error, dropping the session releases the device.
        let info = session.device.init()?;
        if !driver.cooling && !info.cooling.is_empty() {
            return Err(DeviceError::Invalid(
                "the driver reports cooling it did not declare".into(),
            ));
        }
        Ok((session, info))
    }

    pub fn device(&mut self) -> &mut dyn Device {
        self.device.as_mut()
    }

    /// Returns the device to its own behavior. The marker stays if that fails.
    pub fn release(&mut self) -> Result<(), DeviceError> {
        if !self.active {
            return Ok(());
        }
        release(self.device.as_mut(), &self.marker)?;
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

/// Releases a device as its marker says. Also used on a fresh handle after a crash.
pub fn release(device: &mut dyn Device, marker: &Marker) -> Result<(), DeviceError> {
    let usable = match marker.release {
        ReleaseKind::Command => true,
        ReleaseKind::Snapshot => marker.snapshot.is_some(),
        ReleaseKind::None => false,
    };
    if !usable {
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
            let device = Box::new(Snap(state.clone()));
            Session::start("snap", Path::new("x"), &driver, device, markers.clone())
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
        let device = toy::open(fake.clone());
        let (session, _) =
            Session::start("toy", Path::new("x"), &toy::DRIVER, device, markers.clone()).unwrap();
        fake.unplug();
        drop(session);
        assert!(markers.read("toy").unwrap().is_some());
    }
}
