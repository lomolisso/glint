//! Live values for panels that draw them by themselves.
//!
//! A thread of its own, so a graphics driver that hangs holds up nothing else.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use glint_core::bus::Found;
use glint_core::device::{PanelStats, Upload};
use glint_core::{DeviceError, Frame};
use glint_effects::screen::Clip;
use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::{Device, Nvml};

use crate::lock;
use crate::look::User;
use crate::shared::Shared;

/// As often as the software of the vendor.
const PERIOD: Duration = Duration::from_secs(1);

pub struct Panels {
    shared: Arc<Shared>,
    /// The last problem, so it is logged once.
    problem: Option<String>,
}

impl Panels {
    pub fn new(shared: Arc<Shared>) -> Self {
        Self {
            shared,
            problem: None,
        }
    }

    pub fn run(mut self) {
        while !self.shared.stopping() {
            self.step();
            self.shared.sleep(PERIOD);
        }
    }

    /// Posts the values of each panel in the look. Values that cannot be read are 0, because old
    /// ones would look like real ones.
    pub fn step(&mut self) {
        let (_, Some(show), _) = self.shared.scene.current() else {
            return;
        };
        let mut problem = None;
        for (device, settings) in &show.panels {
            let Some(status) = self.shared.board.get(device).filter(|s| s.running()) else {
                continue;
            };
            let (Some(mailbox), Some(panel)) = (status.mailbox, status.panel) else {
                continue;
            };
            let stats = match &panel.card {
                Some(card) => (self.shared.system.card)(card),
                None => Err("its graphics card was not found".into()),
            };
            let stats = stats.unwrap_or_else(|error| {
                problem = Some(format!("no values for `{device}`: {error}"));
                PanelStats::default()
            });
            mailbox.post_stats(device, (*settings, stats));
        }
        if problem != self.problem {
            if let Some(problem) = &problem {
                tracing::warn!("{problem}");
            }
            self.problem = problem;
        }
    }
}

/// Starts to write a picture into the memory of a panel. The device thread goes on with it.
pub fn store(shared: &Shared, user: User, device: &str, path: &str) -> Result<(), String> {
    let status = shared.board.get(device).filter(|s| s.running());
    let status = status.ok_or_else(|| format!("`{device}` is not running"))?;
    let (Some(mailbox), Some(panel)) = (status.mailbox, status.panel) else {
        return Err(format!("`{device}` stores no pictures"));
    };
    let file = user.read_picture(Path::new(path));
    let file = file.map_err(|e| format!("{path}: {e}"))?;
    // A picture that breaks a decoder does not stop the daemon.
    let encoded = catch_unwind(AssertUnwindSafe(|| {
        let (width, height) = panel.spec.size;
        let clip = Clip::from_bytes(&file, width, height).map_err(|e| e.to_string())?;
        encode(&clip, panel.spec.encode)
    }));
    let encoded = encoded.unwrap_or_else(|_| Err("this picture cannot be read".into()));
    let upload = encoded.map_err(|e| format!("{path}: {e}"))?;
    let mut free = false;
    shared.board.update(device, |status| {
        free = status.running() && status.device.storing.is_none();
        if free {
            status.device.storing = Some(0);
            status.device.error = None;
        }
    });
    if !free {
        return Err(format!("`{device}` is storing a picture already"));
    }
    mailbox.post_upload(device, upload);
    Ok(())
}

type Encode = fn(&[Frame], Duration) -> Result<Upload, DeviceError>;

/// The panel has one delay for all frames, so the whole animation keeps its length.
fn encode(clip: &Clip, encode: Encode) -> Result<Upload, String> {
    let frames: Vec<_> = clip.frames().iter().map(|(f, _)| f.clone()).collect();
    let total: Duration = clip.frames().iter().map(|(_, delay)| *delay).sum();
    let delay = total / u32::try_from(frames.len().max(1)).unwrap_or(u32::MAX);
    encode(&frames, delay).map_err(|e| e.to_string())
}

/// The PCI address of the graphics card behind an I2C node, such as `0000:01:00.0`.
#[cfg(unix)]
pub fn card(sys: &Path, found: &Found) -> Option<String> {
    let bus = found.node().file_name()?;
    let adapter = sys.join("class/i2c-dev").join(bus).join("device");
    let adapter = adapter.canonicalize().ok()?;
    Some(adapter.parent()?.file_name()?.to_str()?.into())
}

/// The PCI address of the graphics card behind an NVAPI node, which names it.
#[cfg(windows)]
pub fn card(_: &Path, found: &Found) -> Option<String> {
    glint_core::windows::nvapi::parse_node(found.node()).map(|(card, _)| card)
}

/// Reads NVIDIA cards by PCI address.
#[derive(Default)]
pub struct Cards(Mutex<Option<Nvml>>);

impl Cards {
    pub fn read(&self, card: &str) -> Result<PanelStats, String> {
        let mut library = lock(&self.0);
        let nvml = match &mut *library {
            Some(nvml) => nvml,
            none => none.insert(Nvml::init().map_err(|e| e.to_string())?),
        };
        let stats = nvml.device_by_pci_bus_id(card).and_then(|gpu| stats(&gpu));
        if stats.is_err() {
            // Start over next time, the driver may have been reloaded.
            *library = None;
        }
        stats.map_err(|e| e.to_string())
    }
}

/// Without a temperature the card counts as unreadable. Any other missing value is 0.
fn stats(gpu: &Device<'_>) -> Result<PanelStats, nvml_wrapper::error::NvmlError> {
    let temperature = gpu.temperature(TemperatureSensor::Gpu)?;
    let memory = gpu.memory_info().ok();
    Ok(PanelStats {
        temperature: small(temperature),
        core_mhz: large(gpu.clock_info(Clock::Graphics).unwrap_or(0)),
        core_load: small(gpu.utilization_rates().map_or(0, |u| u.gpu)),
        fan_rpm: large(gpu.fan_speed_rpm(0).unwrap_or(0)),
        memory_mhz: large(gpu.clock_info(Clock::Memory).unwrap_or(0)),
        memory_load: memory.map_or(0, |m| percent(m.used, m.total)),
        fps: 0,
        watts: large(gpu.power_usage().unwrap_or(0) / 1000),
    })
}

fn small(value: u32) -> u8 {
    value.try_into().unwrap_or(u8::MAX)
}

fn large(value: u32) -> u16 {
    value.try_into().unwrap_or(u16::MAX)
}

fn percent(part: u64, whole: u64) -> u8 {
    let percent = (u128::from(part) * 100).checked_div(whole.into());
    percent.unwrap_or(0).min(100) as u8
}
