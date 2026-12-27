//! The supported hardware page.

use std::fmt::Write;

use glint_core::Probe;
use glint_core::bus::Match;
use glint_core::data::{CoolingRule, DeviceType, Entry};
use glint_core::types::{FAN_FLOOR, PUMP_FLOOR, Role};

const INTRO: &str = "\
# Supported hardware

This page is generated from the data files in `devices/`, the same files glint uses to recognize a
device. If your device is missing, see [Add a device](contributing/add-a-device.md).

> [!IMPORTANT]
> A data file does not mean that the driver behind it is finished. See the
> [project status](index.md#project-status).

";

const LEGEND: &str = "
## How to read this page

| Verification | Meaning |
|---|---|
| `hardware` | The author ran glint on the device, with a recording in the repository |
| `community` | A user reported that it works, with a link |
| `unverified` | Nobody has run glint on it. glint sends it nothing until you enable it by name |

| Release | What happens when glint stops |
|---|---|
| `command` | A fixed sequence returns the device to its own stored behavior |
| `snapshot` | The state read before the first write is written back |
| `none` | No way back is known. Lights and panels keep their last state until power off |
| `unneeded` | Nothing. The device always runs by itself, and glint only changes its settings |

| Probe | What it takes to find out whether the device answers |
|---|---|
| `passive` | Nothing is sent |
| `read` | A read, which changes nothing |
| `writes` | At least one write, sent only after an exact match |

";

pub fn render(entries: &[Entry]) -> String {
    let mut entries: Vec<_> = entries.iter().collect();
    entries.sort_by_key(|e| &e.info.name);

    let mut page = INTRO.to_string();
    page += "| Device | Type | Protocol | Verification | Release |\n|---|---|---|---|---|\n";
    for e in &entries {
        let info = &e.info;
        page += &format!(
            "| [{}](#{}) | {} | `{}` | `{}` | `{}` |\n",
            info.name,
            info.id,
            kind(info.r#type),
            info.protocol,
            info.verification.as_str(),
            e.driver.release.as_str(),
        );
    }
    page += LEGEND;
    page += "## Devices\n";
    for e in &entries {
        device(&mut page, e);
    }
    page
}

fn device(page: &mut String, e: &Entry) {
    let info = &e.info;
    *page += &format!("\n### {} {{#{}}}\n\n", info.name, info.id);
    if let Some(risk) = e.driver.risk {
        *page += &format!("> [!WARNING]\n> {risk}\n\n");
    }
    *page += "| | |\n|---|---|\n";
    let mut row = |key: &str, value: String| {
        // Writing to a string cannot fail.
        let _ = writeln!(page, "| **{key}** | {value} |");
    };
    row("Id", format!("`{}`", info.id));
    row("Found by", found_by(&info.r#match));
    row("Protocol", format!("`{}`", info.protocol));
    row("Verification", format!("`{}`", info.verification.as_str()));
    row("Release", format!("`{}`", e.driver.release.as_str()));
    row("Probe", format!("`{}`", probe(e.driver.probe)));

    if !info.cooling.is_empty() {
        *page += "\n| Channel | Name | Role | Lowest speed |\n|---|---|---|---|\n";
        for rule in &info.cooling {
            *page += &format!(
                "| {} | {} | {} | {} |\n",
                rule.channel,
                rule.name,
                role(rule),
                lowest(rule)
            );
        }
    }
    list(page, "Sources", &info.sources);
    list(page, "Evidence", &info.evidence);
}

fn list(page: &mut String, title: &str, items: &[String]) {
    if items.is_empty() {
        return;
    }
    *page += &format!("\n{title}:\n\n");
    for item in items {
        if item.starts_with("https://") {
            *page += &format!("- <{item}>\n");
        } else {
            *page += &format!("- `{item}`\n");
        }
    }
}

fn found_by(m: &Match) -> String {
    match m {
        Match::Hid(m) => {
            let mut text = format!("USB `{:04x}:{:04x}`", m.vendor, m.product);
            if let Some(interface) = m.interface {
                text += &format!(", interface {interface}");
            }
            text
        }
        Match::GpuI2c(m) => format!(
            "PCI `{:04x}:{:04x}`, subsystem `{:04x}:{:04x}`, `{}`, address `{:#04x}`",
            m.vendor, m.device, m.subvendor, m.subdevice, m.adapter, m.address
        ),
        Match::Memory(m) => format!("Part number starting with `{}`", m.part_prefix),
    }
}

fn role(rule: &CoolingRule) -> &'static str {
    match rule.role {
        Role::Pump => "pump",
        Role::Fan if rule.ask => "fan, a pump until you confirm it",
        Role::Fan => "fan",
    }
}

fn lowest(rule: &CoolingRule) -> String {
    let floor = match rule.role {
        Role::Pump => PUMP_FLOOR,
        Role::Fan => FAN_FLOOR,
    };
    let floor = rule.min_percent.unwrap_or(floor);
    if rule.zero_rpm {
        format!("{floor} percent, or stopped")
    } else {
        format!("{floor} percent")
    }
}

fn kind(t: DeviceType) -> &'static str {
    match t {
        DeviceType::Hub => "hub",
        DeviceType::Screen => "screen",
        DeviceType::Memory => "memory",
        DeviceType::Gpu => "graphics card",
        DeviceType::Motherboard => "motherboard",
        DeviceType::Keyboard => "keyboard",
        DeviceType::Mouse => "mouse",
    }
}

fn probe(p: Probe) -> &'static str {
    match p {
        Probe::Passive => "passive",
        Probe::Read => "read",
        Probe::Writes => "writes",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two pages that are written by hand.
    #[test]
    fn every_protocol_is_explained() {
        let protocols = include_str!("../../../docs/src/reference/protocols.md");
        let files = include_str!("../../../docs/src/reference/data-files.md");
        for driver in glint_drivers::DRIVERS {
            let name = driver.protocol;
            assert!(protocols.contains(&format!("\n## `{name}`\n")), "{name}");
            assert!(files.contains(&format!("\n### `{name}`\n")), "{name}");
        }
    }

    #[test]
    fn every_shipped_device_is_on_the_page() {
        let catalog = glint_drivers::catalog().unwrap_or_else(|e| panic!("{e:?}"));
        let page = render(catalog.entries());
        assert_eq!(catalog.entries().len(), glint_drivers::shipped().count());
        for e in catalog.entries() {
            let id = &e.info.id;
            let trust = e.info.verification.as_str();
            let back = e.driver.release.as_str();

            let row = page
                .lines()
                .find(|l| l.contains(&format!("](#{id}) |")))
                .unwrap_or_else(|| panic!("{id} is not in the table"));
            assert!(row.ends_with(&format!("| `{trust}` | `{back}` |")), "{row}");

            let section = page
                .split("\n### ")
                .find(|s| s.contains(&format!("{{#{id}}}")))
                .unwrap_or_else(|| panic!("{id} has no section"));
            assert!(
                section.contains(&format!("| **Verification** | `{trust}` |")),
                "{id}"
            );
            assert!(
                section.contains(&format!("| **Release** | `{back}` |")),
                "{id}"
            );
            if let Some(risk) = e.driver.risk {
                assert!(section.contains(risk), "{id} hides its risk");
            }
            for rule in &e.info.cooling {
                assert!(
                    section.contains(&format!("| {} | {} |", rule.channel, rule.name)),
                    "{id}"
                );
            }
        }
    }
}
