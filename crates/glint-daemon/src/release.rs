//! Returns devices that a crashed daemon left behind to their own control.

use std::fs;
use std::io;
use std::thread;

use anyhow::{Context, Result, bail};
use glint_core::bus::Found;
use glint_core::data::Detected;
use glint_core::session::{self, Marker, Markers};
use glint_core::{ReleaseKind, TransportError};

use crate::owner::Lock;
use crate::shared::System;

/// Releases every device with a marker, all at the same time. A marker stays if that fails.
/// Refuses while a daemon runs, because then nothing was left behind.
pub fn release(system: &System) -> Result<()> {
    let _lock = Lock::take(&system.run)?;
    let names = marked(system).context("crash markers")?;
    if names.is_empty() {
        tracing::info!("no device was left behind");
        return Ok(());
    }
    let markers = Markers::new(system.marker_dir())?;
    let found = (system.discover)().context("discovery")?;
    let detected = system.catalog.detect(found);
    let failed = thread::scope(|scope| {
        let threads: Vec<_> = names
            .iter()
            .map(|name| {
                let one = || release_one(system, &markers, &detected, name);
                (name, scope.spawn(one))
            })
            .collect();
        let mut failed = Vec::new();
        for (name, thread) in threads {
            let result = thread
                .join()
                .unwrap_or_else(|_| Err("the driver failed".into()));
            match result {
                Ok(()) => tracing::info!("{name}: released"),
                Err(error) => {
                    tracing::error!("{name}: {error}");
                    failed.push(format!("{name}: {error}"));
                }
            }
        }
        failed
    });
    if !failed.is_empty() {
        bail!("not released: {}", failed.join("; "));
    }
    Ok(())
}

/// The names of all markers.
fn marked(system: &System) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(system.marker_dir()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        names.extend(name.strip_suffix(".json").map(String::from));
    }
    names.sort();
    Ok(names)
}

/// The marker proves that the user enabled the device.
fn release_one(
    system: &System,
    markers: &Markers,
    detected: &[Detected<'_>],
    name: &str,
) -> Result<(), String> {
    let marker = markers.read(name).map_err(|e| format!("marker: {e}"))?;
    let marker = marker.ok_or("the marker is gone")?;
    if can_be_released(&marker) {
        let device = detected
            .iter()
            .find(|d| d.found.node() == marker.node && is_same(d, name))
            .ok_or_else(|| {
                let node = marker.node.display();
                format!("the device on {node} or its data file is gone")
            })?;
        session::connect(device, true, &system.open)
            .and_then(|mut handle| handle.release(&marker))
            .map_err(|error| match error {
                e if e == TransportError::Busy.into() => format!("{e}, by another program"),
                e => e.to_string(),
            })?;
    } else {
        tracing::warn!("{name}: no way back, the last state stays until power off");
    }
    markers.remove(name).map_err(|e| format!("marker: {e}"))
}

/// A HID node belongs to one device. Of two equal ones, the name can be the other's after a
/// replug, such as `hub` instead of `hub-2`.
fn is_same(detected: &Detected<'_>, name: &str) -> bool {
    let Some(entry) = detected.entry else {
        return false;
    };
    let copy = |rest: &str| {
        let number = rest.strip_prefix('-');
        rest.is_empty() || number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    };
    let hid = matches!(detected.found, Found::Hid { .. });
    detected.name == name || (hid && name.strip_prefix(&entry.info.id).is_some_and(copy))
}

fn can_be_released(marker: &Marker) -> bool {
    match marker.release {
        ReleaseKind::Command => true,
        ReleaseKind::Snapshot => marker.snapshot.is_some(),
        ReleaseKind::None => false,
    }
}
