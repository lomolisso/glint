//! `/etc/glint/config.toml`: which devices glint may use, what hangs on them and how they cool.

use std::collections::{BTreeMap, HashMap};

use glint_cooling::controller::Policy;
use glint_cooling::source::SourceId;
use glint_core::Role;
use glint_core::data::{Catalog, CoolingRule, Entry};
use glint_core::types::Roles;
use serde::Deserialize;

/// Settings by device name, as the scan reports it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Config {
    pub devices: BTreeMap<String, DeviceConfig>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DeviceConfig {
    /// `None` if the user said nothing. `Some(false)` keeps glint away from any device.
    pub enabled: Option<bool>,
    pub roles: Roles,
    /// By channel. A channel without one runs at 100 percent.
    pub policies: HashMap<u8, Policy>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(default)]
    devices: BTreeMap<String, Section>,
}

/// Channels by their name in the data file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Section {
    enabled: Option<bool>,
    #[serde(default)]
    roles: BTreeMap<String, Role>,
    #[serde(default)]
    cooling: BTreeMap<String, Policy>,
}

/// Reads a configuration. A device without a data file is only a warning, any other mistake is an
/// error.
pub fn parse(text: &str, catalog: &Catalog) -> Result<Config, String> {
    let file: File = toml::from_str(text).map_err(|e| e.to_string())?;
    let mut config = Config::default();
    for (name, section) in file.devices {
        let Some(entry) = entry(catalog, &name) else {
            tracing::warn!("configuration: no data file describes `{name}`, ignored");
            continue;
        };
        let device = device(section, &entry.info.cooling, catalog)
            .map_err(|problem| format!("device `{name}`: {problem}"))?;
        config.devices.insert(name, device);
    }
    Ok(config)
}

fn device(
    section: Section,
    rules: &[CoolingRule],
    catalog: &Catalog,
) -> Result<DeviceConfig, String> {
    let rule = |name: &str| {
        rules.iter().find(|r| r.name == name).ok_or_else(|| {
            let known: Vec<_> = rules.iter().map(|r| format!("`{}`", r.name)).collect();
            format!(
                "no cooling channel `{name}`, it has: {}",
                match known.as_slice() {
                    [] => "none".into(),
                    known => known.join(", "),
                }
            )
        })
    };
    let mut device = DeviceConfig {
        enabled: section.enabled,
        ..DeviceConfig::default()
    };
    for (name, role) in section.roles {
        let rule = rule(&name)?;
        if rule.role == Role::Pump && role == Role::Fan {
            return Err(format!("`{name}` is a pump and cannot become a fan"));
        }
        device.roles.insert(rule.channel, role);
    }
    for (name, policy) in section.cooling {
        check(&policy, catalog).map_err(|problem| format!("cooling of `{name}`: {problem}"))?;
        device.policies.insert(rule(&name)?.channel, policy);
    }
    Ok(device)
}

/// Finds mistakes that would silently mean 100 percent.
fn check(policy: &Policy, catalog: &Catalog) -> Result<(), String> {
    let sources = match policy {
        Policy::Fixed(percent) if (0.0..=100.0).contains(percent) => return Ok(()),
        Policy::Fixed(percent) => return Err(format!("{percent} is not 0 to 100 percent")),
        Policy::Curve { sources, .. } => sources,
    };
    if sources.is_empty() {
        return Err("the curve needs at least one source".into());
    }
    for source in sources {
        if let SourceId::Device { device, .. } = source
            && entry(catalog, device).is_none()
        {
            tracing::warn!("configuration: source `{device}` is unknown, so it means full speed");
        }
    }
    Ok(())
}

/// The data file behind a device name, which can end in a slot or the number of a copy.
fn entry<'a>(catalog: &'a Catalog, name: &str) -> Option<&'a Entry> {
    let matches = |entry: &&Entry| {
        name.strip_prefix(&entry.info.id).is_some_and(|rest| {
            let number = rest.strip_prefix("-slot").or(rest.strip_prefix('-'));
            rest.is_empty()
                || number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
        })
    };
    let entries = catalog.entries().iter().filter(matches);
    entries.max_by_key(|entry| entry.info.id.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const HUB: &str = "corsair-commander-core";

    fn read(text: &str) -> Result<Config, String> {
        parse(text, &glint_drivers::catalog().ok().unwrap())
    }

    #[test]
    fn a_whole_configuration() {
        let config = read(
            r#"
            [devices.corsair-commander-core]
            enabled = true
            [devices.corsair-commander-core.roles]
            "fan 1" = "fan"
            "fan 2" = "pump"
            [devices.corsair-commander-core.cooling."pump"]
            fixed = 80
            [devices.corsair-commander-core.cooling."fan 1"]
            curve = { curve = [[25, 30], [40, 100]], sources = [{ device = { device = "corsair-commander-core", sensor = 0 } }] }
            [devices.corsair-dominator-platinum-ddr5-slot2]
            enabled = false
            "#,
        )
        .unwrap();
        let hub = &config.devices[HUB];
        assert_eq!(hub.enabled, Some(true));
        assert_eq!(hub.roles, Roles::from([(1, Role::Fan), (2, Role::Pump)]));
        assert_eq!(hub.policies[&0], Policy::Fixed(80.0));
        assert!(matches!(&hub.policies[&1], Policy::Curve { sources, .. } if sources.len() == 1));
        let memory = &config.devices["corsair-dominator-platinum-ddr5-slot2"];
        assert_eq!(memory.enabled, Some(false));
        assert_eq!(read("").unwrap(), Config::default());
    }

    #[test]
    fn the_example_is_valid() {
        let text = include_str!("../../../dist/config.toml");
        assert_eq!(read(text).unwrap(), Config::default(), "all commented out");
        let used: String = text
            .lines()
            .map(|line| match line.strip_prefix("#") {
                Some(setting) if !setting.starts_with(' ') => setting,
                _ => line,
            })
            .flat_map(|line| [line, "\n"])
            .collect();
        let config = read(&used).unwrap();
        assert_eq!(config.devices[HUB].policies.len(), 3);
    }

    #[test]
    fn mistakes_are_errors_and_unknown_devices_are_not() {
        for (text, problem) in [
            ("enable = true", "unknown field `enable`"),
            ("roles.\"fan 9\" = \"fan\"", "no cooling channel `fan 9`"),
            ("roles.pump = \"fan\"", "cannot become a fan"),
            ("roles.pump = \"heater\"", "unknown variant"),
            ("cooling.\"fan 7\".fixed = 50", "no cooling channel `fan 7`"),
            ("cooling.pump.fixed = 120", "not 0 to 100"),
            ("cooling.pump.fixed = nan", "not 0 to 100"),
            (
                "cooling.pump.curve = { curve = [[30, 50]], sources = [] }",
                "source",
            ),
            (
                "cooling.pump.curve = { curve = [], sources = [] }",
                "one point",
            ),
        ] {
            let error = read(&format!("[devices.{HUB}]\n{text}")).unwrap_err();
            assert!(error.contains(problem), "{text}\n{error}");
        }
        assert!(read("[device.x]").unwrap_err().contains("unknown field"));
        assert_eq!(
            read("[devices.other]\nenabled = true"),
            Ok(Config::default())
        );
    }

    #[test]
    fn names_lead_to_the_right_data_file() {
        let catalog = glint_drivers::catalog().ok().unwrap();
        let id = |name| entry(&catalog, name).map(|e| e.info.id.as_str());
        assert_eq!(id("corsair-commander-core"), Some(HUB));
        assert_eq!(id("corsair-commander-core-2"), Some(HUB));
        assert_eq!(
            id("corsair-commander-core-xt"),
            Some("corsair-commander-core-xt")
        );
        assert_eq!(id("corsair-commander-core-x"), None);
        assert_eq!(
            id("corsair-dominator-platinum-ddr5-slot3"),
            Some("corsair-dominator-platinum-ddr5")
        );
    }
}
