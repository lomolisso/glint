//! Device data files: format, checks and lookup.
//!
//! A file names a protocol and fills in the parameters of its driver. It is read twice: once
//! without the parameters to learn the protocol, once with the driver's own type.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use schemars::JsonSchema;
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};

use crate::bus::{Found, Match};
use crate::device::Driver;
use crate::types::{CoolingChannel, FAN_FLOOR, PUMP_FLOOR, Role, Roles};

/// Who may change the system: what [`protected`] checks for.
#[cfg(unix)]
pub const ADMIN: &str = "root";
#[cfg(windows)]
pub const ADMIN: &str = "administrators";

/// Whether only `owner` (root in the daemon) can change a file: it belongs to `owner` and nobody
/// else may write it. On Windows only SYSTEM and administrators own it and may change it, and
/// `owner` has no meaning.
#[cfg(unix)]
pub fn protected(path: &Path, owner: u32) -> Result<bool, String> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(path).map_err(|e| e.to_string())?;
    Ok(meta.uid() == owner && meta.mode() & 0o022 == 0)
}

#[cfg(windows)]
pub fn protected(path: &Path, _owner: u32) -> Result<bool, String> {
    crate::windows::security::protected(path)
}

/// The format version this glint reads.
pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceType {
    Hub,
    Screen,
    Memory,
    Gpu,
    Motherboard,
    Keyboard,
    Mouse,
}

/// How far the file can be trusted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Verification {
    /// The author ran it, with a recording as evidence.
    Hardware,
    /// A user reported it, with a link as evidence.
    Community,
    /// glint sends the device nothing until the user enables it.
    #[default]
    Unverified,
}

impl Verification {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hardware => "hardware",
            Self::Community => "community",
            Self::Unverified => "unverified",
        }
    }
}

/// Role and limits of one cooling channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct CoolingRule {
    pub channel: u8,
    pub name: String,
    #[serde(default)]
    pub role: Role,
    /// Anything can be plugged in here. It counts as a pump until the user says what it is.
    #[serde(default)]
    pub ask: bool,
    /// Raises the floor of the role. It cannot lower it.
    pub min_percent: Option<u8>,
    /// The fan may stop. Needs evidence.
    #[serde(default)]
    pub zero_rpm: bool,
    pub evidence: Option<String>,
}

/// A device data file. `P` holds the parameters of its driver.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct DeviceFile<P> {
    /// Format version, 1.
    pub schema: u32,
    /// Stable name in kebab case, equal to the file name.
    pub id: String,
    pub name: String,
    pub r#type: DeviceType,
    pub protocol: String,
    #[serde(default)]
    pub verification: Verification,
    /// Recordings in this repo, or links.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// Where the IDs and parameters come from.
    pub sources: Vec<String>,
    pub r#match: Match,
    #[serde(default)]
    pub cooling: Vec<CoolingRule>,
    pub protocol_params: P,
}

/// A file without its parameters.
pub type DeviceInfo = DeviceFile<IgnoredAny>;

/// Parameters of a driver.
pub trait Params: DeserializeOwned + JsonSchema {
    /// Checks ranges and rules between fields.
    fn validate(&self) -> Result<(), String> {
        Ok(())
    }
}

/// Reads the parameters of a driver from the text of a data file.
pub fn params<P: Params>(text: &str) -> Result<P, String> {
    let file: DeviceFile<P> = toml::from_str(text).map_err(|e| e.to_string())?;
    file.protocol_params.validate()?;
    Ok(file.protocol_params)
}

/// For [`Driver::check`].
pub fn check<P: Params>(text: &str) -> Result<(), String> {
    params::<P>(text).map(drop)
}

/// For [`Driver::check`] of a protocol whose chip always has the same I2C address. A file with
/// another address would send the protocol to a different chip.
pub fn check_at<P: Params, const ADDRESS: u8>(text: &str) -> Result<(), String> {
    check::<P>(text)?;
    let info: DeviceInfo = toml::from_str(text).map_err(|e| e.to_string())?;
    match info.r#match {
        Match::GpuI2c(m) if m.address != ADDRESS => Err(format!(
            "`{}` is at address {ADDRESS:#04x}, not {:#04x}",
            info.protocol, m.address
        )),
        _ => Ok(()),
    }
}

/// For [`Driver::schema`].
pub fn schema<P: Params>() -> schemars::Schema {
    schemars::schema_for!(DeviceFile<P>)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{file}: {message}")]
pub struct DataError {
    pub file: String,
    pub message: String,
}

/// Final roles and limits of the channels that are present.
///
/// `roles` comes from the user. It can turn any channel into a pump, but never a pump into a fan.
/// Channels that the file does not describe, or must ask about, are pumps until then.
pub fn channels(rules: &[CoolingRule], present: &[u8], roles: &Roles) -> Vec<CoolingChannel> {
    let channel = |&id: &u8| {
        let Some(rule) = rules.iter().find(|r| r.channel == id) else {
            return CoolingChannel::new(id, format!("channel {id}"), Role::Pump, None, false);
        };
        let role = match (rule.role, roles.get(&id)) {
            (Role::Pump, _) | (_, Some(Role::Pump)) => Role::Pump,
            (Role::Fan, None) if rule.ask => Role::Pump,
            (Role::Fan, _) => Role::Fan,
        };
        CoolingChannel::new(id, rule.name.clone(), role, rule.min_percent, rule.zero_rpm)
    };
    present.iter().map(channel).collect()
}

fn lint_cooling(rules: &[CoolingRule]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for rule in rules {
        let id = rule.channel;
        if !seen.insert(id) {
            return Err(format!("cooling channel {id} is listed twice"));
        }
        let floor = match rule.role {
            Role::Pump => PUMP_FLOOR,
            Role::Fan => FAN_FLOOR,
        };
        if rule
            .min_percent
            .is_some_and(|min| !(floor..=100).contains(&min))
        {
            return Err(format!(
                "cooling channel {id}: `min-percent` must be {floor} to 100"
            ));
        }
        if rule.ask && rule.role == Role::Pump {
            return Err(format!(
                "cooling channel {id}: `ask` is for fans only, a pump stays a pump"
            ));
        }
        if rule.zero_rpm && (rule.role == Role::Pump || rule.evidence.is_none()) {
            return Err(format!(
                "cooling channel {id}: `zero-rpm` is for fans only and needs `evidence`"
            ));
        }
    }
    Ok(())
}

/// A local file must not weaken what the shipped file for the same device says about pumps.
fn lint_replacement(local: &DeviceInfo, shipped: &DeviceInfo) -> Result<(), String> {
    for old in &shipped.cooling {
        let new = local.cooling.iter().find(|r| r.channel == old.channel);
        let weaker = new.is_some_and(|new| {
            new.role == Role::Fan && (old.role == Role::Pump || old.ask && !new.ask)
        });
        if weaker {
            return Err(format!(
                "cooling channel {}: `{}` ships it as {}, a local file cannot make it a fan",
                old.channel,
                shipped.id,
                if old.ask {
                    "one to ask about"
                } else {
                    "a pump"
                },
            ));
        }
    }
    Ok(())
}

/// Reads one file and checks it against its driver and the safety rules.
pub fn lint(
    text: &str,
    drivers: &'static [Driver],
) -> Result<(DeviceInfo, &'static Driver), String> {
    #[derive(Deserialize)]
    struct Version {
        schema: u32,
    }
    // First, so that a newer file gives a clear error instead of unknown fields.
    let version: Version = toml::from_str(text).map_err(|e| e.to_string())?;
    if version.schema != SCHEMA {
        return Err(format!(
            "`schema` is {}, this glint reads {SCHEMA}",
            version.schema
        ));
    }
    let info: DeviceInfo = toml::from_str(text).map_err(|e| e.to_string())?;
    // The id becomes part of file names.
    let kebab = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    if info.id.is_empty() || !info.id.bytes().all(kebab) {
        return Err("`id` must be in kebab case".into());
    }
    let driver = drivers
        .iter()
        .find(|d| d.protocol == info.protocol)
        .ok_or_else(|| format!("unknown protocol `{}`", info.protocol))?;
    (driver.check)(text)?;
    info.r#match.lint()?;
    if !driver.cooling && !info.cooling.is_empty() {
        return Err(format!("`{}` has no cooling", info.protocol));
    }
    lint_cooling(&info.cooling)?;
    if info.sources.is_empty() {
        return Err("`sources` is empty".into());
    }
    if info.verification != Verification::Unverified && info.evidence.is_empty() {
        return Err("`evidence` is required unless the device is unverified".into());
    }
    Ok((info, driver))
}

/// A data file that passed [`lint`].
#[derive(Clone)]
pub struct Entry {
    pub info: DeviceInfo,
    pub driver: &'static Driver,
    /// The whole file, for the driver.
    pub text: String,
    pub local: bool,
}

impl Entry {
    fn new(
        file: &str,
        text: &str,
        local: bool,
        drivers: &'static [Driver],
    ) -> Result<Self, DataError> {
        let error = |message| DataError {
            file: file.into(),
            message,
        };
        let (info, driver) = lint(text, drivers).map_err(error)?;
        if file.strip_suffix(".toml") != Some(&info.id) {
            return Err(error(format!("the file must be named `{}.toml`", info.id)));
        }
        Ok(Self {
            info,
            driver,
            text: text.into(),
            local,
        })
    }

    /// Whether [`Catalog::detect`] can give a device of this file the name.
    pub fn gives_name(&self, name: &str) -> bool {
        let Some(rest) = name.strip_prefix(&self.info.id) else {
            return false;
        };
        let number = rest.strip_prefix("-slot").or(rest.strip_prefix('-'));
        rest.is_empty()
            || number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
    }
}

/// A found device with its data file, if there is one.
#[derive(Clone)]
pub struct Detected<'a> {
    /// Unique name for configuration, logs and crash markers.
    pub name: String,
    pub found: Found,
    pub entry: Option<&'a Entry>,
}

/// All known data files.
pub struct Catalog {
    drivers: &'static [Driver],
    /// Local files come first, so they win.
    entries: Vec<Entry>,
    /// Every shipped device, replaced or not. Local files are always checked against these.
    shipped: Vec<DeviceInfo>,
}

impl Catalog {
    /// Checks the shipped files, given as file name and text. Any mistake is an error.
    pub fn new<'a>(
        drivers: &'static [Driver],
        shipped: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<Self, Vec<DataError>> {
        let mut catalog = Self {
            drivers,
            entries: Vec::new(),
            shipped: Vec::new(),
        };
        let mut errors = Vec::new();
        for (file, text) in shipped {
            if let Err(e) = catalog.add(file, text, false) {
                errors.push(e);
            }
        }
        if errors.is_empty() {
            Ok(catalog)
        } else {
            Err(errors)
        }
    }

    /// Adds the files of a local directory. Good ones are used, the mistakes are returned.
    /// Files must belong to `owner` (root in the daemon) and be writable by nobody else.
    pub fn add_local(&mut self, dir: &Path, owner: u32) -> Vec<DataError> {
        let mut paths: Vec<_> = match fs::read_dir(dir) {
            Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
            Err(_) => return Vec::new(),
        };
        paths.retain(|p| p.extension().is_some_and(|e| e == "toml"));
        paths.sort();
        let mut errors = Vec::new();
        for path in paths {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let text = protected(&path, owner)
                .and_then(|safe| {
                    if !safe {
                        return Err(format!("must be writable by {ADMIN} only"));
                    }
                    fs::read_to_string(&path).map_err(|e| e.to_string())
                })
                .map_err(|message| DataError {
                    file: file.to_string(),
                    message,
                });
            if let Err(e) = text.and_then(|text| self.add(&file, &text, true)) {
                errors.push(e);
            }
        }
        errors
    }

    fn add(&mut self, file: &str, text: &str, local: bool) -> Result<(), DataError> {
        let entry = Entry::new(file, text, local, self.drivers)?;
        let clash = self.entries.iter().find(|e| {
            e.local == local
                && (e.info.id == entry.info.id || e.info.r#match.overlaps(&entry.info.r#match))
        });
        if let Some(other) = clash {
            return Err(DataError {
                file: file.into(),
                message: format!("matches the same device as `{}`", other.info.id),
            });
        }
        if local {
            let replaced = self
                .shipped
                .iter()
                .filter(|s| s.id == entry.info.id || s.r#match.overlaps(&entry.info.r#match));
            for shipped in replaced {
                lint_replacement(&entry.info, shipped).map_err(|message| DataError {
                    file: file.into(),
                    message,
                })?;
                tracing::info!(
                    local = entry.info.id,
                    shipped = shipped.id,
                    "a local data file replaces the shipped one"
                );
            }
            self.entries.retain(|e| e.info.id != entry.info.id);
            self.entries.insert(0, entry);
        } else {
            self.shipped.push(entry.info.clone());
            self.entries.push(entry);
        }
        Ok(())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Pairs found devices with data files and gives each a unique name: the id of its file,
    /// with the slot for memory and a number for further copies of the same device.
    /// One adapter of a graphics card can carry several devices, one per address.
    pub fn detect(&self, found: Vec<Found>) -> Vec<Detected<'_>> {
        let mut names = HashSet::new();
        found
            .into_iter()
            .flat_map(|found| {
                let mut addresses = HashSet::new();
                let matching = self
                    .entries
                    .iter()
                    .filter(|e| e.info.r#match.matches(&found));
                // A local file replaces the shipped ones for this device, also at other addresses.
                let local = matching.clone().any(|e| e.local);
                let mut entries: Vec<_> = matching
                    .filter(|e| e.local || !local)
                    // Without an address all entries count as one, so the first one wins.
                    .filter(|e| addresses.insert(e.info.r#match.address(&found).ok().flatten()))
                    .map(Some)
                    .collect();
                if entries.is_empty() {
                    entries.push(None);
                }
                entries.into_iter().map(move |e| (found.clone(), e))
            })
            .map(|(found, entry)| {
                let id = entry.map_or("unknown", |e| e.info.id.as_str());
                let base = match &found {
                    Found::Memory { spd_address, .. } => format!("{id}-slot{}", spd_address & 7),
                    _ => id.to_string(),
                };
                let mut name = base.clone();
                let mut copy = 2;
                while !names.insert(name.clone()) {
                    name = format!("{base}-{copy}");
                    copy += 1;
                }
                Detected { name, found, entry }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::toy;

    const DRIVERS: &[Driver] = &[toy::DRIVER];

    fn error(text: &str) -> String {
        lint(text, DRIVERS).map(|_| ()).unwrap_err()
    }

    #[test]
    fn accepts_a_good_file() {
        let (info, driver) = lint(toy::FILE, DRIVERS).unwrap();
        assert_eq!((info.id.as_str(), driver.protocol), ("toy-hub", "toy"));
        assert_eq!(info.verification, Verification::Hardware);
    }

    #[test]
    fn errors_point_to_the_line() {
        let text = toy::FILE.replace("leds = 4", "lids = 4");
        let message = error(&text);
        assert!(message.contains("lids = 4"), "{message}");
        assert!(message.contains("unknown field `lids`"), "{message}");
    }

    #[test]
    fn rejects_unsafe_or_incomplete_files() {
        let cases = [
            ("leds = 4", "leds = 0", "leds"),
            ("schema = 1", "schema = 2", "schema"),
            ("\"toy\"", "\"nope\"", "unknown protocol"),
            ("id = \"toy-hub\"", "id = \"../toy\"", "kebab"),
            ("evidence = [\"toy.rec\"]", "", "evidence"),
            ("sources = [\"made up\"]", "sources = []", "sources"),
            (
                "role = \"fan\"",
                "role = \"fan\"\nmin-percent = 10",
                "min-percent",
            ),
            (
                "role = \"pump\"",
                "role = \"pump\"\nmin-percent = 40",
                "min-percent",
            ),
            (
                "role = \"pump\"",
                "role = \"pump\"\nzero-rpm = true\nevidence = \"x\"",
                "zero-rpm",
            ),
            (
                "role = \"fan\"",
                "role = \"fan\"\nzero-rpm = true",
                "zero-rpm",
            ),
            ("channel = 1", "channel = 0", "twice"),
            ("role = \"pump\"", "role = \"pump\"\nask = true", "ask"),
        ];
        for (from, to, expected) in cases {
            let text = toy::FILE.replacen(from, to, 1);
            assert_ne!(text, toy::FILE, "{from} not found");
            let message = error(&text);
            assert!(message.contains(expected), "{to}: {message}");
        }
    }

    #[test]
    fn roles_can_be_promoted_but_not_demoted() {
        let (info, _) = lint(toy::FILE, DRIVERS).unwrap();
        let roles = |rules: &[CoolingRule], user: &[(u8, Role)]| -> Vec<_> {
            channels(rules, &[0, 1, 7], &user.iter().copied().collect())
                .iter()
                .map(|c| (c.role(), c.duty(0.0).percent()))
                .collect()
        };
        let (pump, fan) = ((Role::Pump, 50), (Role::Fan, 20));
        let rules = &info.cooling;
        assert_eq!(roles(rules, &[]), [pump, fan, pump], "unknown is a pump");
        assert_eq!(roles(rules, &[(1, Role::Pump)]), [pump, pump, pump]);
        let demote = [(0, Role::Fan), (7, Role::Fan)];
        assert_eq!(roles(rules, &demote), [pump, fan, pump]);
        let mut ask = info.cooling.clone();
        ask[1].ask = true;
        assert_eq!(roles(&ask, &[]), [pump, pump, pump], "pump until answered");
        assert_eq!(roles(&ask, &[(1, Role::Fan)]), [pump, fan, pump]);
    }

    #[test]
    fn local_files_cannot_demote_a_pump() {
        let pump = "name = \"pump\"\nrole = \"pump\"";
        let fan = "name = \"pump\"\nrole = \"fan\"\nzero-rpm = true\nevidence = \"x\"";
        let demoted = toy::FILE.replace(pump, fan);
        assert_ne!(demoted, toy::FILE);
        let other_id = demoted.replace("toy-hub", "mine");
        for (file, text) in [("toy-hub.toml", &demoted), ("mine.toml", &other_id)] {
            let mut catalog = Catalog::new(DRIVERS, [("toy-hub.toml", toy::FILE)]).unwrap();
            let message = catalog.add(file, text, true).unwrap_err().message;
            assert!(message.contains("cannot make it a fan"), "{message}");
            assert!(!catalog.entries()[0].local);
        }
        // Not in two steps either: first take the id, then the device.
        let mut catalog = Catalog::new(DRIVERS, [("toy-hub.toml", toy::FILE)]).unwrap();
        let elsewhere = toy::FILE.replace("0x5678", "0x9999");
        catalog.add("toy-hub.toml", &elsewhere, true).unwrap();
        assert!(catalog.add("mine.toml", &other_id, true).is_err());
    }

    #[test]
    fn two_files_for_one_device_are_an_error() {
        let other = toy::FILE.replace("toy-hub", "toy-copy");
        let files = [("toy-hub.toml", toy::FILE), ("toy-copy.toml", &other)];
        let errors = Catalog::new(DRIVERS, files).err().unwrap();
        assert!(errors[0].message.contains("same device"));
        let misnamed = Catalog::new(DRIVERS, [("x.toml", toy::FILE)])
            .err()
            .unwrap();
        assert!(misnamed[0].message.contains("must be named"));
    }

    #[cfg(unix)]
    #[test]
    fn local_files_replace_shipped_ones() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("toy-hub.toml");
        fs::write(&path, toy::FILE.replace("Toy hub", "Mine")).unwrap();
        fs::write(dir.path().join("broken.toml"), "schema = 1").unwrap();
        let owner = fs::metadata(&path).unwrap().uid();
        let mode = |m| fs::set_permissions(&path, fs::Permissions::from_mode(m)).unwrap();
        let load = |owner| {
            let mut catalog = Catalog::new(DRIVERS, [("toy-hub.toml", toy::FILE)]).unwrap();
            let errors = catalog.add_local(dir.path(), owner);
            (catalog.entries()[0].info.name.clone(), errors.len())
        };
        mode(0o644);
        assert_eq!(
            load(owner),
            ("Mine".into(), 1),
            "the broken file is reported"
        );
        assert_eq!(load(owner + 1), ("Toy hub".into(), 2));
        mode(0o666);
        assert_eq!(load(owner), ("Toy hub".into(), 2));
    }

    #[test]
    fn detected_devices_get_unique_names() {
        let catalog = Catalog::new(DRIVERS, [("toy-hub.toml", toy::FILE)]).unwrap();
        let module = Found::Memory {
            node: "/dev/null".into(),
            spd_address: 0x52,
            part: "X".into(),
        };
        let detected = catalog.detect(vec![toy::found(), toy::found(), module]);
        let names: Vec<_> = detected.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["toy-hub", "toy-hub-2", "unknown-slot2"]);
        assert!(detected[0].entry.is_some() && detected[2].entry.is_none());

        let entry = detected[0].entry.unwrap();
        for name in ["toy-hub", "toy-hub-2", "toy-hub-slot2", "toy-hub-slot2-2"] {
            assert!(entry.gives_name(name), "{name}");
        }
        for name in ["toy", "toy-hubs", "toy-hub-xt", "unknown-slot2"] {
            assert!(!entry.gives_name(name), "{name}");
        }
    }
}
