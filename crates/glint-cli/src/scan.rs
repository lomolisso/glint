use std::fmt::Write;

use glint_core::ReleaseKind;
use glint_core::bus::Found;
use glint_core::data::{Detected, Verification};

use crate::table::table;

pub fn text(devices: &[Detected], all: bool) -> String {
    let hidden = |d: &&Detected| d.entry.is_none() && matches!(d.found, Found::GpuI2c { .. });
    let mut shown: Vec<_> = devices.iter().filter(|d| all || !hidden(d)).collect();
    shown.sort_by_key(|d| d.entry.is_none());
    if shown.is_empty() {
        return "No devices found.\n".into();
    }
    let rows: Vec<_> = shown.iter().map(|d| row(d)).collect();
    let head = ["DEVICE", "MODEL", "DATA FILE", "VERIFICATION", "RELEASE"];
    let mut text = table(head, &rows);

    for device in &shown {
        if let Some(risk) = device.entry.and_then(|e| e.driver.risk) {
            let _ = write!(text, "\nRisk of {}: {risk}\n", device.name);
        }
    }
    let stays = |d: &&Detected| {
        d.entry
            .is_some_and(|e| e.driver.release == ReleaseKind::None)
    };
    if shown.iter().any(stays) {
        text += "\nRelease `none`: keeps what glint showed last until the power is off.\n";
    }
    let count = devices.len() - shown.len();
    if count > 0 {
        let _ = write!(
            text,
            "\nHidden: graphics card and display adapters without a data file ({count}). `--all` \
             shows them.\n"
        );
    }
    if shown.iter().any(|d| d.entry.is_some()) {
        text += &format!(
            "\nNothing was sent to any device. {} chooses which ones to use.\n",
            glint_client::as_admin("glint setup")
        );
    }
    text
}

fn row(device: &Detected) -> [String; 5] {
    let name = device.name.clone();
    let Some(entry) = device.entry else {
        let none = || "-".to_string();
        return [name, model(&device.found), "none".into(), none(), none()];
    };
    let origin = if entry.local { "local" } else { "shipped" };
    [
        name,
        entry.info.name.clone(),
        origin.into(),
        verification(entry.info.verification).into(),
        release(entry.driver.release).into(),
    ]
}

/// What the kernel says about a device without a data file. Leaves out serial numbers.
fn model(found: &Found) -> String {
    match found {
        Found::Hid {
            vendor,
            product,
            interface,
            name,
            ..
        } => {
            let interface = interface.map(|n| format!(", interface {n}"));
            let interface = interface.unwrap_or_default();
            format!("{vendor:04x}:{product:04x} {name}{interface}")
        }
        Found::GpuI2c { adapter, pci, .. } => {
            format!("{:04x}:{:04x} {adapter}", pci.vendor, pci.device)
        }
        Found::Memory { part, .. } => format!("memory module {part}"),
    }
}

pub fn verification(verification: Verification) -> &'static str {
    match verification {
        Verification::Hardware => "hardware",
        Verification::Community => "community",
        Verification::Unverified => "unverified",
    }
}

fn release(kind: ReleaseKind) -> &'static str {
    match kind {
        ReleaseKind::Command => "command",
        ReleaseKind::Snapshot => "snapshot",
        ReleaseKind::None => "none",
    }
}

#[cfg(test)]
pub mod tests {
    use glint_core::bus::{DISPLAY_CLASS, PciId};

    use super::*;

    pub fn hid(product: u16, interface: u8) -> Found {
        Found::Hid {
            node: "/dev/null".into(),
            vendor: 0x1b1c,
            product,
            interface: Some(interface),
            usage_page: 0xff42,
            usage: 1,
            name: "Some name".into(),
            unique: "SERIAL".into(),
        }
    }

    pub fn adapter(number: u8) -> Found {
        Found::GpuI2c {
            node: "/dev/null".into(),
            adapter: format!("NVIDIA i2c adapter {number} at 1:00.0"),
            pci: PciId {
                vendor: 0x10de,
                device: 0x2684,
                subvendor: 0x1458,
                subdevice: 0x40c0,
            },
            class: DISPLAY_CLASS,
        }
    }

    #[cfg(unix)]
    fn memory(spd_address: u8, part: &str) -> Found {
        Found::Memory {
            node: "/dev/null".into(),
            spd_address,
            part: part.into(),
        }
    }

    // Pins Linux paths and messages.
    #[cfg(unix)]
    #[test]
    fn scan() {
        let found = vec![
            hid(0x0c32, 0),
            hid(0x0c32, 1),
            adapter(1),
            adapter(2),
            adapter(3),
            memory(0x50, "CMT32GX5M2E6000C36"),
            memory(0x51, "OTHER"),
        ];
        let catalog = glint_drivers::catalog().unwrap();
        let devices = catalog.detect(found);
        insta::assert_snapshot!("scan", text(&devices, false));
        insta::assert_snapshot!("scan_all", text(&devices, true));
        assert!(!text(&devices, true).contains("SERIAL"));
    }

    #[test]
    fn scan_without_supported_devices() {
        let catalog = glint_drivers::catalog().unwrap();
        assert_eq!(text(&[], false), "No devices found.\n");
        insta::assert_snapshot!(text(&catalog.detect(vec![hid(1, 0), adapter(2)]), false));
    }
}
