//! Temperature sources of the computer. Device sensors reach the controller from their drivers.

use std::collections::HashMap;
#[cfg(unix)]
use std::fs;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;

use glint_core::device::SensorInfo;
use glint_core::{Celsius, TempKind};
use nvml_wrapper::enum_wrappers::device::TemperatureSensor;
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::{Device, Nvml};
use serde::{Deserialize, Serialize};

/// Where a temperature comes from, as written in the configuration.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub enum SourceId {
    /// A sensor of a glint device.
    Device { device: String, sensor: SensorKey },
    /// A sensor of the kernel, by driver name and label. A sensor without a label is called after
    /// its file, such as `temp1`. If several sensors match, the hottest counts.
    Hwmon {
        driver: String,
        label: String,
        kind: TempKind,
    },
    /// An NVIDIA graphics card, by index.
    Nvidia { index: u32 },
}

/// A sensor by its name, as in a look, or by its number.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged, expecting = "a sensor is a name or a number")]
pub enum SensorKey {
    Name(String),
    Number(u8),
}

impl SensorKey {
    pub fn means(&self, sensor: &SensorInfo) -> bool {
        match self {
            Self::Name(name) => *name == sensor.name,
            Self::Number(number) => *number == sensor.id,
        }
    }
}

/// Intel processors, as kernel driver and label.
const INTEL: (&str, &str) = ("coretemp", "Package id 0");
/// AMD processors.
const AMD: (&str, &str) = ("k10temp", "Tctl");

/// The sensors of the processors glint knows. A computer has one of them.
pub fn processors() -> impl Iterator<Item = SourceId> {
    [INTEL, AMD]
        .into_iter()
        .map(|(driver, label)| SourceId::Hwmon {
            driver: driver.into(),
            label: label.into(),
            kind: TempKind::Cpu,
        })
}

/// Reads hwmon and NVIDIA sources. Blocks, so only the cooling and lights threads use it, never
/// a client thread.
pub struct Reader {
    #[cfg_attr(windows, expect(dead_code, reason = "Windows has no sysfs"))]
    sys: PathBuf,
    nvml: Option<Nvml>,
    /// The most sensors that ever matched a source.
    matched: HashMap<SourceId, usize>,
}

impl Default for Reader {
    fn default() -> Self {
        Self::new("/sys")
    }
}

impl Reader {
    /// `sys` is `/sys` outside of tests.
    pub fn new(sys: impl Into<PathBuf>) -> Self {
        Self {
            sys: sys.into(),
            nvml: None,
            matched: HashMap::new(),
        }
    }

    /// A missing sensor, a read error and an implausible value are all errors.
    pub fn read(&mut self, source: &SourceId) -> Result<Celsius, String> {
        match source {
            SourceId::Device { device, .. } => Err(format!("`{device}` is read by its own thread")),
            SourceId::Hwmon {
                driver,
                label,
                kind,
            } => {
                let found = self.hwmon(driver, label, *kind)?;
                let most = self.matched.entry(source.clone()).or_default();
                *most = found.len().max(*most);
                if found.len() < *most {
                    // The lost one may be the hottest.
                    let (found, most) = (found.len(), *most);
                    return Err(format!("{found} of {most} sensors `{label}` of `{driver}`"));
                }
                hottest(found).ok_or_else(|| format!("no sensor `{label}` of driver `{driver}`"))
            }
            SourceId::Nvidia { index } => self.nvidia(*index),
        }
    }

    /// Looks the sensor up every time, because hwmon numbers change when drivers load.
    #[cfg(unix)]
    fn hwmon(&self, driver: &str, label: &str, kind: TempKind) -> Result<Vec<Celsius>, String> {
        let mut found = Vec::new();
        for chip in list(&self.sys.join("class/hwmon"))? {
            if text(&chip.join("name")).is_ok_and(|name| name == driver) {
                for file in list(&chip)? {
                    let Some(sensor) = sensor_name(&file) else {
                        continue;
                    };
                    let own = text(&chip.join(format!("{sensor}_label")));
                    if own.as_deref().unwrap_or(sensor) == label {
                        found.push(read_sensor(&chip, sensor, kind)?);
                    }
                }
            }
        }
        Ok(found)
    }

    /// Windows has no hwmon. The sensors that glint can read there keep their Linux names, so a
    /// configuration works on both: `coretemp` `Package id 0` is read from the processor through
    /// PawnIO. Any other sensor is missing.
    #[cfg(windows)]
    #[expect(clippy::unused_self, reason = "the same signature as on Linux")]
    fn hwmon(&self, driver: &str, label: &str, kind: TempKind) -> Result<Vec<Celsius>, String> {
        if (driver, label) != INTEL {
            return Ok(Vec::new());
        }
        let value = glint_core::windows::pawnio::package_temperature()?;
        Ok(vec![Celsius::new(kind, value).map_err(|e| e.to_string())?])
    }

    fn nvidia(&mut self, index: u32) -> Result<Celsius, String> {
        let value = self.ask_nvidia(index, |gpu| gpu.temperature(TemperatureSensor::Gpu))?;
        Celsius::new(TempKind::Gpu, f64::from(value)).map_err(|e| e.to_string())
    }

    /// How busy an NVIDIA graphics card is, in percent.
    pub fn nvidia_load(&mut self, index: u32) -> Result<u32, String> {
        self.ask_nvidia(index, |gpu| gpu.utilization_rates().map(|u| u.gpu))
    }

    fn ask_nvidia(
        &mut self,
        index: u32,
        question: impl Fn(&Device<'_>) -> Result<u32, NvmlError>,
    ) -> Result<u32, String> {
        let nvml = match &mut self.nvml {
            Some(nvml) => nvml,
            none => none.insert(Nvml::init().map_err(|e| e.to_string())?),
        };
        let value = nvml.device_by_index(index).and_then(|gpu| question(&gpu));
        if value.is_err() {
            // Start over next time, the driver may have been reloaded.
            self.nvml = None;
        }
        value.map_err(|e| e.to_string())
    }
}

pub(crate) fn hottest(temperatures: impl IntoIterator<Item = Celsius>) -> Option<Celsius> {
    temperatures
        .into_iter()
        .reduce(|a, b| if b > a { b } else { a })
}

/// `temp1` for the file `temp1_input`.
#[cfg(unix)]
fn sensor_name(file: &Path) -> Option<&str> {
    let sensor = file.file_name()?.to_str()?.strip_suffix("_input")?;
    sensor.starts_with("temp").then_some(sensor)
}

#[cfg(unix)]
fn read_sensor(chip: &Path, sensor: &str, kind: TempKind) -> Result<Celsius, String> {
    if text(&chip.join(format!("{sensor}_fault"))).is_ok_and(|fault| fault != "0") {
        return Err(format!("{}: {sensor} reports a fault", chip.display()));
    }
    let input = chip.join(format!("{sensor}_input"));
    let millidegrees: f64 = text(&input)?
        .parse()
        .map_err(|e| format!("{}: {e}", input.display()))?;
    Celsius::new(kind, millidegrees / 1000.0).map_err(|e| e.to_string())
}

#[cfg(unix)]
fn list(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(entries.flatten().map(|e| e.path()).collect())
}

#[cfg(unix)]
fn text(path: &Path) -> Result<String, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(text.trim().into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    struct Sys(tempfile::TempDir);

    impl Sys {
        fn new() -> Self {
            Self(tempfile::tempdir().unwrap())
        }

        fn write(&self, chip: &str, file: &str, value: &str) {
            let dir = self.0.path().join("class/hwmon").join(chip);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(file), format!("{value}\n")).unwrap();
        }

        fn read(&self, driver: &str, label: &str, kind: TempKind) -> Result<f64, String> {
            let source = SourceId::Hwmon {
                driver: driver.into(),
                label: label.into(),
                kind,
            };
            let value = Reader::new(self.0.path()).read(&source);
            value.map(Celsius::get)
        }
    }

    #[test]
    fn hwmon_is_found_by_name_and_label() {
        let sys = Sys::new();
        let package = |sys: &Sys| sys.read("coretemp", "Package id 0", TempKind::Cpu);
        assert!(package(&sys).is_err(), "no hwmon at all");
        sys.write("hwmon0", "name", "nvme");
        sys.write("hwmon0", "temp1_input", "30850");
        assert!(package(&sys).unwrap_err().contains("coretemp"));
        sys.write("hwmon7", "name", "coretemp");
        sys.write("hwmon7", "temp1_label", "Package id 0");
        sys.write("hwmon7", "temp1_input", "51000");
        sys.write("hwmon7", "temp2_label", "Core 0");
        sys.write("hwmon7", "temp2_input", "48000");
        assert_eq!(package(&sys), Ok(51.0));

        // The same sensor under another number, as after a restart.
        let class = sys.0.path().join("class/hwmon");
        fs::rename(class.join("hwmon7"), class.join("hwmon3")).unwrap();
        assert_eq!(package(&sys), Ok(51.0));
        fs::remove_file(class.join("hwmon3/temp1_input")).unwrap();
        assert!(package(&sys).is_err());
    }

    #[test]
    fn the_hottest_of_equal_sensors_counts_and_all_must_read() {
        let sys = Sys::new();
        for (chip, value) in [
            ("hwmon2", "38250"),
            ("hwmon3", "41000"),
            ("hwmon4", "39000"),
        ] {
            sys.write(chip, "name", "spd5118");
            sys.write(chip, "temp1_input", value);
        }
        let memory = || sys.read("spd5118", "temp1", TempKind::Memory);
        assert_eq!(memory(), Ok(41.0));
        sys.write("hwmon4", "temp1_input", "0");
        assert!(memory().is_err());
    }

    /// Going on with the rest would lower the reading.
    #[test]
    fn a_vanished_sensor_is_an_error_until_it_is_back() {
        let sys = Sys::new();
        for (chip, value) in [("hwmon2", "85000"), ("hwmon3", "40000")] {
            sys.write(chip, "name", "spd5118");
            sys.write(chip, "temp1_input", value);
        }
        let source = SourceId::Hwmon {
            driver: "spd5118".into(),
            label: "temp1".into(),
            kind: TempKind::Memory,
        };
        let mut reader = Reader::new(sys.0.path());
        let mut read = || reader.read(&source).map(Celsius::get);
        assert_eq!(read(), Ok(85.0));
        let hot = sys.0.path().join("class/hwmon/hwmon2");
        fs::remove_dir_all(&hot).unwrap();
        assert!(read().is_err());
        assert!(read().is_err(), "still missing");
        sys.write("hwmon2", "name", "spd5118");
        sys.write("hwmon2", "temp1_input", "80000");
        assert_eq!(read(), Ok(80.0));
        fs::remove_file(hot.join("name")).unwrap();
        assert!(read().is_err());
    }

    #[test]
    fn bad_hwmon_values_are_errors() {
        let sys = Sys::new();
        sys.write("hwmon0", "name", "k10temp");
        for bad in ["", "hot", "nan", "0", "-5000", "121000"] {
            sys.write("hwmon0", "temp1_input", bad);
            let value = sys.read("k10temp", "temp1", TempKind::Cpu);
            assert!(value.is_err(), "{bad}");
        }
        sys.write("hwmon0", "temp1_input", "50000");
        sys.write("hwmon0", "temp1_fault", "0");
        assert_eq!(sys.read("k10temp", "temp1", TempKind::Cpu), Ok(50.0));
        sys.write("hwmon0", "temp1_fault", "1");
        assert!(sys.read("k10temp", "temp1", TempKind::Cpu).is_err());
    }
}
