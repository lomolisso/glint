//! Corsair DDR5 memory lighting.
//!
//! Ported from OpenRGB (GPL-2.0-or-later), `CorsairDRAMController`, and OpenLinkHub (GPL-3.0-or-later), `src/devices/memory`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::time::{Duration, Instant};

use glint_core::data;
use glint_core::device::{Lighting, Zone};
use glint_core::transport::I2cIo;
use glint_core::{Device, DeviceError, Driver, Info, Open, Probe, ReleaseKind, Rgb};

use wire::Access;

type Result<T> = std::result::Result<T, DeviceError>;

/// A single read of the ID registers can fail on a busy bus (OpenRGB issue #6028).
const ID_ATTEMPTS: usize = 3;
const ID_PAUSE: Duration = Duration::from_millis(10);
const BLOCK_PAUSE: Duration = Duration::from_millis(1);
/// An unchanged frame is sent again after this time, in case the module lost it.
const REFRESH: Duration = Duration::from_secs(10);

pub const DRIVER: Driver = Driver {
    protocol: "corsair-ddr5",
    probe: Probe::Writes,
    release: ReleaseKind::None,
    cooling: false,
    risk: None,
    // One module takes two blocks on a slow bus that all modules share.
    max_fps: 15,
    open: Open::I2c(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    pub leds: u8,
    /// Whether the first color on the wire belongs to the last LED.
    pub reversed: bool,
    /// Product numbers the module may report. Any other module is left alone.
    pub product_ids: Vec<u16>,
}

impl data::Params for Params {
    fn validate(&self) -> std::result::Result<(), String> {
        // Two blocks of 32 bytes hold the count, the colors and a checksum.
        if !(1..=20).contains(&self.leds) {
            return Err(format!("`leds` is {}, expected 1 to 20", self.leds));
        }
        if self.product_ids.is_empty() {
            return Err("`product-ids` is empty".into());
        }
        Ok(())
    }
}

/// The only way to the bus.
struct Bus(Box<dyn I2cIo>);

impl Bus {
    /// Refuses every access that is not on the allowlist. Returns the byte of a read, else 0.
    fn run(&mut self, access: Access) -> Result<u8> {
        if !access.allowed() {
            return Err(DeviceError::Invalid(format!("{access:02x?} is forbidden")));
        }
        match access {
            Access::Read(register) => return Ok(self.0.read_byte(register)?),
            Access::Write(register, value) => self.0.write_byte(register, value)?,
            Access::Block(register, data) => self.0.write_block(register, data)?,
        }
        Ok(0)
    }

    fn pause(&mut self, time: Duration) {
        self.0.pause(time);
    }
}

/// One memory module.
struct Module {
    bus: Bus,
    params: Params,
    identified: bool,
    /// The packet the module shows and when it was sent.
    shown: Option<(Vec<u8>, Instant)>,
}

fn open(io: Box<dyn I2cIo>, file: &str) -> Result<Box<dyn Device>> {
    Ok(Box::new(Module::new(io, file)?))
}

impl Module {
    fn new(io: Box<dyn I2cIo>, file: &str) -> Result<Self> {
        Ok(Self {
            bus: Bus(io),
            params: data::params(file).map_err(DeviceError::Invalid)?,
            identified: false,
            shown: None,
        })
    }

    fn check_ids(&mut self) -> Result<()> {
        let ids = [
            self.bus.run(Access::Read(wire::ID_A))?,
            self.bus.run(Access::Read(wire::ID_B))?,
        ];
        if !wire::is_controller(ids) {
            return Err(DeviceError::BadReply {
                command: "identification",
                got: ids.into(),
            });
        }
        Ok(())
    }

    /// Makes sure this is the expected module and returns its firmware version.
    fn identify(&mut self) -> Result<String> {
        let mut result = self.check_ids();
        for _ in 1..ID_ATTEMPTS {
            let Err(e) = &result else { break };
            tracing::debug!("identification failed, trying again: {e}");
            self.bus.pause(ID_PAUSE);
            result = self.check_ids();
        }
        result?;

        self.bus.run(Access::Write(wire::SELECT_INFO, 0))?;
        self.bus.run(Access::Write(wire::START, 0))?;
        let mut block = [0; 32];
        for byte in &mut block {
            *byte = self.bus.run(Access::Read(wire::INFO_DATA))?;
        }
        let checksum = self.bus.run(Access::Read(wire::INFO_CHECKSUM))?;
        tracing::debug!("module information {block:02x?}, checksum {checksum:02x}");
        wire::check_info(&block, checksum, &self.params.product_ids).map_err(DeviceError::Invalid)
    }

    fn show(&mut self, leds: &[Rgb], now: Instant) -> Result<()> {
        if !self.identified {
            return Err(DeviceError::Invalid("the module is not identified".into()));
        }
        let expected = self.params.leds;
        if leds.len() != usize::from(expected) {
            return Err(DeviceError::Invalid(format!(
                "{} colors for {expected} LEDs",
                leds.len()
            )));
        }
        let packet = wire::packet(leds, self.params.reversed);
        if let Some((shown, sent)) = &self.shown
            && *shown == packet
            && now.duration_since(*sent) < REFRESH
        {
            return Ok(());
        }
        // Stays empty if a block fails, so the next frame is always sent.
        self.shown = None;
        for (register, block) in wire::COLORS.into_iter().zip(packet.chunks(wire::BLOCK)) {
            self.bus.run(Access::Block(register, block))?;
            self.bus.pause(BLOCK_PAUSE);
        }
        self.shown = Some((packet, now));
        Ok(())
    }
}

impl Device for Module {
    fn init(&mut self) -> Result<Info> {
        self.identified = false;
        self.shown = None;
        let firmware = self.identify()?;
        self.identified = true;
        Ok(Info {
            firmware: Some(firmware),
            zones: vec![Zone {
                name: "module".into(),
                leds: self.params.leds.into(),
            }],
            ..Info::default()
        })
    }

    /// No command back to the stored effect is known without a permanent write.
    fn release(&mut self, _snapshot: Option<&[u8]>) -> Result<()> {
        Ok(())
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }
}

impl Lighting for Module {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()> {
        self.show(leds, Instant::now())
    }
}
