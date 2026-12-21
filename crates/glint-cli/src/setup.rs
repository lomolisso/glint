//! Asks what to enable and turns the answers into the text of a configuration.

use std::fmt::Write as _;
#[cfg(any(unix, test))]
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use glint_core::ReleaseKind;
use glint_core::data::{self, Detected, Entry};
use glint_drivers::corsair_hub;

use crate::scan::verification;

/// Sensors of the processor, as kernel driver and label.
#[cfg(any(unix, test))]
const CPU_SENSORS: [(&str, &str); 2] = [("coretemp", "Package id 0"), ("k10temp", "Tctl")];

const COOLANT_CURVE: &str = "[[25, 30], [35, 60], [40, 100]]";
/// A processor gets hot within a second, so this one starts later.
const CPU_CURVE: &str = "[[50, 30], [70, 60], [85, 100]]";

#[cfg(unix)]
const HEADER: &str = "\
# Written by `glint setup`. After a change, run `sudo glint reload`.
# A channel without a cooling policy runs at 100 percent. For a constant speed, use `fixed = 80`.
";
#[cfg(windows)]
const HEADER: &str = "\
# Written by `glint setup`. After a change, run `glint reload` as administrator.
# A channel without a cooling policy runs at 100 percent. For a constant speed, use `fixed = 80`.
";

pub struct Machine<'a> {
    /// Devices with a data file.
    devices: Vec<(&'a str, &'a Entry)>,
    cpu: Option<(&'static str, &'static str)>,
}

impl<'a> Machine<'a> {
    pub fn is_empty(&self) -> bool {
        self.devices.is_empty()
    }

    #[cfg_attr(windows, expect(unused_variables, reason = "Windows has no sysfs"))]
    pub fn new(devices: &'a [Detected<'a>], sysfs: &Path) -> Self {
        let supported = devices
            .iter()
            .filter_map(|d| Some((d.name.as_str(), d.entry?)));
        Self {
            devices: supported.collect(),
            #[cfg(unix)]
            cpu: cpu_sensor(sysfs),
            // Read through PawnIO under its Linux name, see `glint_cooling::source`.
            #[cfg(windows)]
            cpu: glint_core::windows::pawnio::package_temperature()
                .is_ok()
                .then_some(("coretemp", "Package id 0")),
        }
    }
}

#[cfg(any(unix, test))]
fn cpu_sensor(sysfs: &Path) -> Option<(&'static str, &'static str)> {
    let is = |file: &Path, text: &str| fs::read_to_string(file).is_ok_and(|t| t.trim() == text);
    let files = |dir: &Path| fs::read_dir(dir).into_iter().flatten().flatten();
    let chips: Vec<_> = files(&sysfs.join("class/hwmon"))
        .map(|chip| chip.path())
        .collect();
    CPU_SENSORS.into_iter().find(|(driver, label)| {
        let mut own = chips.iter().filter(|chip| is(&chip.join("name"), driver));
        own.any(|chip| {
            files(chip).any(|file| {
                file.file_name().to_string_lossy().ends_with("_label") && is(&file.path(), label)
            })
        })
    })
}

/// A temperature that fans can follow.
struct Source {
    name: String,
    toml: String,
    curve: &'static str,
}

struct Choice<'a> {
    device: &'a str,
    enabled: bool,
    /// Ports by name, and whether a fan is connected, else a pump.
    ports: Vec<(&'a str, bool)>,
}

/// A device that the user refuses is in the text too, because tested ones are used by default.
pub fn ask(
    machine: &Machine,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> io::Result<String> {
    let mut ask = |question: &str| -> io::Result<String> {
        write!(output, "{question} ")?;
        output.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the answers ended early, so nothing was written. Run `glint setup` in a terminal.",
            ));
        }
        Ok(line.trim().to_lowercase())
    };

    let mut choices = Vec::new();
    for &(device, entry) in &machine.devices {
        let question = describe(device, entry) + "Let glint control it? [y/N]";
        let enabled = matches!(ask(&question)?.as_str(), "y" | "yes");
        let mut ports = Vec::new();
        for rule in entry.info.cooling.iter().filter(|r| enabled && r.ask) {
            let question = format!(
                "  What is connected to `{}`: fan, pump, or nothing? [nothing]",
                rule.name
            );
            loop {
                match ask(&question)?.as_str() {
                    "fan" | "f" => ports.push((rule.name.as_str(), true)),
                    "pump" | "p" => ports.push((rule.name.as_str(), false)),
                    "nothing" | "n" | "" => {}
                    _ => continue,
                }
                break;
            }
        }
        choices.push(Choice {
            device,
            enabled,
            ports,
        });
    }

    let mut source = None;
    let sources = sources(machine, &choices);
    if choices.iter().flat_map(|c| &c.ports).any(|(_, fan)| *fan) && !sources.is_empty() {
        let mut question = String::from("\nWhich temperature should the fans follow?\n");
        for (number, source) in (1..).zip(&sources) {
            let Source { name, curve, .. } = source;
            let _ = writeln!(question, "  {number}: {name}, with the curve {curve}");
        }
        question += "  0: none, they run at 100 percent\nNumber? [0]";
        source = loop {
            match ask(&question)?.as_str() {
                "" | "0" => break None,
                answer => {
                    let index = answer.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
                    if let Some(source) = index.and_then(|i| sources.get(i)) {
                        break Some(source);
                    }
                }
            }
        };
    }
    Ok(config(&choices, source))
}

fn describe(device: &str, entry: &Entry) -> String {
    let mut text = format!(
        "\n{}\n  Name: {device}, data file: {}\n",
        entry.info.name,
        verification(entry.info.verification)
    );
    if entry.info.cooling.iter().any(|r| r.ask) {
        text += "  A port without an answer counts as a pump and runs at 100 percent.\n";
    }
    text += match entry.driver.release {
        ReleaseKind::Command => "  When glint stops, it controls itself again.\n",
        ReleaseKind::Snapshot => "  When glint stops, it gets its earlier state back.\n",
        ReleaseKind::None => {
            "  When glint stops, it keeps its last state until the power is off.\n"
        }
    };
    if let Some(risk) = entry.driver.risk {
        let _ = writeln!(text, "  RISK: {risk}");
    }
    text
}

fn sources(machine: &Machine, choices: &[Choice]) -> Vec<Source> {
    let mut sources = Vec::new();
    for ((device, entry), choice) in machine.devices.iter().zip(choices) {
        // Only the hub of a cooler has a coolant sensor, and it is always the first one.
        let params = data::params::<corsair_hub::Params>(&entry.text);
        if choice.enabled && params.is_ok_and(|p| p.cooler_info) {
            sources.push(Source {
                name: format!("coolant of {device}"),
                toml: format!(
                    "{{ device = {{ device = {}, sensor = 0 }} }}",
                    quote(device)
                ),
                curve: COOLANT_CURVE,
            });
        }
    }
    sources.extend(machine.cpu.map(|(driver, label)| Source {
        name: format!("processor, {driver}"),
        toml: format!(
            "{{ hwmon = {{ driver = {}, label = {}, kind = \"cpu\" }} }}",
            quote(driver),
            quote(label)
        ),
        curve: CPU_CURVE,
    }));
    sources
}

fn config(choices: &[Choice], source: Option<&Source>) -> String {
    let mut text = HEADER.to_string();
    for choice in choices {
        let device = key(choice.device);
        let _ = write!(text, "\n[devices.{device}]\nenabled = {}\n", choice.enabled);
        if !choice.ports.is_empty() {
            let _ = write!(text, "\n[devices.{device}.roles]\n");
        }
        for (port, fan) in &choice.ports {
            let role = if *fan { "fan" } else { "pump" };
            let _ = writeln!(text, "{} = \"{role}\"", key(port));
        }
        let Some(Source { toml, curve, .. }) = source else {
            continue;
        };
        for (port, _) in choice.ports.iter().filter(|(_, fan)| *fan) {
            let _ = write!(
                text,
                "\n[devices.{device}.cooling.{}]\ncurve = {{ curve = {curve}, sources = [{toml}] }}\n",
                key(port)
            );
        }
    }
    text
}

fn quote(text: &str) -> String {
    toml::Value::from(text).to_string()
}

fn key(text: &str) -> String {
    let bare = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if !text.is_empty() && text.bytes().all(bare) {
        text.into()
    } else {
        quote(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::tests::{adapter, hid};

    /// Both hubs and the graphics card, with and without a known processor.
    fn run(answers: &str, cpu: bool) -> io::Result<(String, String)> {
        let catalog = glint_drivers::catalog().unwrap();
        let mut found = vec![hid(0x0c32, 0), hid(0x0c2a, 0)];
        found.extend(cpu.then(|| adapter(1)));
        let devices = catalog.detect(found);
        let mut machine = Machine::new(&devices, Path::new("/does/not/exist"));
        assert_eq!(machine.cpu, None);
        machine.cpu = cpu.then_some(CPU_SENSORS[0]);
        let mut output = Vec::new();
        let config = ask(&machine, &mut answers.as_bytes(), &mut output)?;
        Ok((config, String::from_utf8(output).unwrap()))
    }

    // Pins Linux paths and messages.
    #[cfg(unix)]
    #[test]
    fn a_whole_setup() {
        let core = "y\nfan\npump\nwhat\nnothing\n\n\n\n";
        let xt = "yes\nf\n\n\n\n\n\n";
        let gpu = "n\nn\n";
        let (config, questions) = run(&format!("{core}{xt}{gpu}7\n1\n"), true).unwrap();
        let catalog = glint_drivers::catalog().unwrap();
        let parsed = glint_daemon::config::parse(&config, &catalog).unwrap();
        let hub = &parsed.devices["corsair-commander-core"];
        assert_eq!(hub.enabled, Some(true));
        assert_eq!((hub.roles.len(), hub.policies.len()), (2, 1), "{hub:?}");
        insta::assert_snapshot!("setup_questions", questions);
        insta::assert_snapshot!("setup_config", config);
    }

    /// The example that the daemon's configuration was defined with.
    #[test]
    fn the_format_is_the_agreed_one() {
        let agreed = r#"
            [devices.corsair-commander-core]
            enabled = true
            [devices.corsair-commander-core.roles]
            "fan 1" = "fan"
            [devices.corsair-commander-core.cooling."fan 1"]
            curve = { curve = [[25, 30], [35, 60], [40, 100]], sources = [{ device = { device = "corsair-commander-core", sensor = 0 } }] }
            [devices.corsair-commander-core-xt]
            enabled = false
        "#;
        let (config, _) = run("y\nfan\n\n\n\n\n\nn\n1\n", false).unwrap();
        let read = |text: &str| toml::from_str::<toml::Table>(text).unwrap();
        assert_eq!(read(&config), read(agreed));
    }

    #[test]
    fn nothing_is_enabled_by_default() {
        let (config, _) = run("\n\n", false).unwrap();
        let catalog = glint_drivers::catalog().unwrap();
        let parsed = glint_daemon::config::parse(&config, &catalog).unwrap();
        let enabled: Vec<_> = parsed.devices.values().map(|d| d.enabled).collect();
        assert_eq!(
            enabled,
            [Some(false); 2],
            "tested hubs would be used otherwise"
        );
    }

    #[test]
    fn missing_answers_are_an_error() {
        let error = run("y\nfan\n", false).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }

    #[test]
    fn the_processor_is_found_by_driver_and_label() {
        let sysfs = tempfile::tempdir().unwrap();
        let chip = sysfs.path().join("class/hwmon/hwmon3");
        fs::create_dir_all(&chip).unwrap();
        fs::write(chip.join("name"), "k10temp\n").unwrap();
        assert_eq!(cpu_sensor(sysfs.path()), None);
        fs::write(chip.join("temp1_label"), "Tctl\n").unwrap();
        assert_eq!(cpu_sensor(sysfs.path()), Some(("k10temp", "Tctl")));
    }
}
