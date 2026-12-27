//! Corsair Commander Core and Commander Core XT: fans, pump, LEDs and temperatures.
//!
//! Ported from OpenLinkHub (GPL-3.0-or-later), `src/devices/cc` and `src/devices/ccxt`.

#[cfg(test)]
pub(crate) mod tests;
pub mod wire;

use std::collections::BTreeMap;
use std::time::Duration;

use glint_core::data;
use glint_core::device::{Cooling, Lighting, Reading, Rpm, SensorInfo, Sensors, Zone};
use glint_core::transport::HidIo;
use glint_core::{
    Celsius, Device, DeviceError, Driver, Duty, Info, Open, Probe, ReleaseKind, Rgb, TempKind,
    TransportError,
};
use wire::Endpoint;

type Result<T> = std::result::Result<T, DeviceError>;

/// Except for a mode change, the slowest recorded reply took 66 ms.
const REPLY_TIMEOUT: Duration = Duration::from_millis(500);
/// A Core takes longer to leave software mode every time. After 60 times it needed 500 ms.
const MODE_TIMEOUT: Duration = Duration::from_secs(2);
/// Wait after a failed request. A late reply arrives in this time and is dropped.
const RETRY_PAUSE: Duration = Duration::from_millis(100);
const SPEED_ATTEMPTS: usize = 3;
/// The hub needs this long to find the devices on its LED ports.
const LED_START: Duration = Duration::from_millis(500);
/// A hub that has just changed its mode refuses to start its LED ports for a while.
const BUSY_PAUSE: Duration = Duration::from_millis(250);
const BUSY_ATTEMPTS: usize = 10;
/// The Core XT leaves software mode after about 30 s of silence, the Core within 60 s.
const KEEPALIVE: Duration = Duration::from_secs(5);

pub const DRIVER: Driver = Driver {
    protocol: "corsair-hub",
    probe: Probe::Writes,
    release: ReleaseKind::Command,
    cooling: true,
    risk: None,
    max_fps: 30,
    open: Open::Hid(open),
    check: data::check::<Params>,
    schema: data::schema::<Params>,
};

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
pub struct Params {
    /// Report size without the report number: 64 or 384.
    pub packet_size: u16,
    /// What the first LED record describes.
    pub first_led_port: FirstLedPort,
    /// Whether the hub belongs to a cooler. It then knows the pump version and radiator size, and
    /// its first sensor measures the coolant.
    pub cooler_info: bool,
    /// Whether the LED ports must be started again after their types are set.
    pub restart_led_ports: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum FirstLedPort {
    Pump,
    /// The header for strips and other accessories.
    External,
}

impl data::Params for Params {
    fn validate(&self) -> std::result::Result<(), String> {
        match self.packet_size {
            64 | 384 => Ok(()),
            other => Err(format!("`packet-size` is {other}, expected 64 or 384")),
        }
    }
}

fn open(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>> {
    let params = data::params(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(Hub::new(io, params)))
}

struct Hub {
    io: Box<dyn HidIo>,
    params: Params,
    /// The last request failed, so its reply may still be on the way.
    out_of_step: bool,
    /// Speed channels with something connected, or that may have.
    channels: Vec<u8>,
    channel_status: Vec<u8>,
    /// The hub still looks for its fans.
    searching: bool,
    sensors: Vec<SensorInfo>,
    leds: usize,
}

impl Hub {
    fn new(io: Box<dyn HidIo>, params: Params) -> Self {
        Self {
            io,
            params,
            out_of_step: false,
            channels: Vec::new(),
            channel_status: Vec::new(),
            searching: false,
            sensors: Vec::new(),
            leds: 0,
        }
    }

    /// Sends one packet and returns its reply, with echo and status checked.
    fn request(&mut self, name: &'static str, command: &[u8], data: &[u8]) -> Result<Vec<u8>> {
        let size = usize::from(self.params.packet_size);
        let packet = wire::packet(size, command, data)
            .ok_or_else(|| DeviceError::Invalid(format!("{name}: too much data")))?;
        if self.out_of_step {
            self.io.pause(RETRY_PAUSE);
        }
        self.out_of_step = true;
        self.io.drain()?;
        self.io.write(&packet)?;
        let mut reply = vec![0; size];
        let timeout = match command {
            wire::SOFTWARE_MODE | wire::HARDWARE_MODE => MODE_TIMEOUT,
            _ => REPLY_TIMEOUT,
        };
        let length = self.io.read(&mut reply, timeout)?;
        reply.truncate(length);
        if !wire::accepted(&reply, command) {
            return Err(bad_reply(name, &reply));
        }
        self.out_of_step = false;
        Ok(reply)
    }

    fn query<T>(
        &mut self,
        name: &'static str,
        command: &[u8],
        parse: fn(&[u8]) -> Option<T>,
    ) -> Result<T> {
        let reply = self.request(name, command, &[])?;
        parse(&reply).ok_or_else(|| bad_reply(name, &reply))
    }

    /// Only the reply to `READ` holds data. The Core XT repeats old data in all others.
    fn read<T>(&mut self, from: Endpoint, parse: fn(&[u8]) -> Option<T>) -> Result<T> {
        self.request(from.name, wire::CLOSE, &[from.id])?;
        self.request(from.name, wire::OPEN, &[from.id])?;
        let reply = self.request(from.name, wire::READ, &[from.id])?;
        self.request(from.name, wire::CLOSE, &[from.id])?;
        parse(&reply).ok_or_else(|| bad_reply(from.name, &reply))
    }

    fn write(&mut self, to: Endpoint, data: &[u8]) -> Result<()> {
        self.request(to.name, wire::CLOSE, &[to.id])?;
        self.request(to.name, wire::OPEN, &[to.id])?;
        self.request(to.name, wire::WRITE, &wire::frame(to.data_type, data))?;
        self.request(to.name, wire::CLOSE, &[to.id])?;
        Ok(())
    }

    fn note_channels(&mut self, status: Vec<u8>) {
        if status != self.channel_status {
            tracing::info!("status of the speed channels: {status:02x?}");
        }
        self.searching = status.contains(&wire::SEARCHING);
        self.channels = wire::connected(&status);
        self.channel_status = status;
    }

    fn start_led_ports(&mut self) -> Result<()> {
        let first = match self.params.first_led_port {
            FirstLedPort::Pump => 0,
            FirstLedPort::External => 1,
        };
        let mut attempts = 1;
        for port in first..=6 {
            while let Err(e) = self.request("start LED port", wire::START_LED_PORT, &[port, 1]) {
                let busy = matches!(&e, DeviceError::BadReply { got, .. } if wire::busy(got));
                if !busy || attempts == BUSY_ATTEMPTS {
                    return Err(e);
                }
                attempts += 1;
                self.io.pause(BUSY_PAUSE);
            }
        }
        self.io.pause(LED_START);
        Ok(())
    }

    /// Colors have an endpoint of their own that stays open.
    fn open_colors(&mut self) -> Result<()> {
        let colors = wire::COLORS;
        self.request(colors.name, wire::CLOSE, &[colors.id])?;
        self.request(colors.name, wire::OPEN_COLORS, &[colors.id])?;
        Ok(())
    }

    /// The type to set for a port, `None` if it has to stay dark.
    fn led_type(&self, port: usize, leds: u16) -> Option<u8> {
        let pump = self.params.first_led_port == FirstLedPort::Pump;
        // The number of LEDs does not tell what hangs on the external header.
        let known = wire::led_type(leds)
            .filter(|led_type| pump || (port != 0 && *led_type != wire::PUMP_LEDS));
        if known.is_none() {
            tracing::warn!("LED port {port} has an unknown device with {leds} LEDs, it stays dark");
        }
        known
    }

    /// Tells the hub what it found itself on its LED ports. Wrong types can leave LEDs stuck, so
    /// this runs once per `init` and takes nothing from the user.
    fn set_led_port_types(&mut self, ports: &[Option<u16>]) -> Result<Vec<Zone>> {
        let mut types = Vec::new();
        let mut zones = Vec::new();
        for (port, leds) in ports.iter().enumerate() {
            let known = leds.and_then(|leds| Some((leds, self.led_type(port, leds)?)));
            types.push(known.map(|(_, led_type)| led_type));
            if let Some((leds, _)) = known {
                let name = match port {
                    0 => "pump".into(),
                    _ => format!("port {port}"),
                };
                let leds = leds.into();
                zones.push(Zone::new(name, leds));
            }
        }
        let types: Vec<_> = types.iter().map(Option::as_slice).collect();
        self.write(wire::LED_PORT_TYPES, &wire::led_port_types(&types))?;
        Ok(zones)
    }

    fn sensor(&self, id: u8) -> SensorInfo {
        let (name, kind) = match (self.params.cooler_info, id) {
            (true, 0) => ("coolant".into(), TempKind::Coolant),
            (true, _) => (format!("probe {id}"), TempKind::Probe),
            (false, _) => (format!("probe {}", id + 1), TempKind::Probe),
        };
        SensorInfo { id, name, kind }
    }
}

/// The start of a reply says enough.
fn bad_reply(command: &'static str, reply: &[u8]) -> DeviceError {
    let got = reply.iter().take(16).copied().collect();
    DeviceError::BadReply { command, got }
}

impl Device for Hub {
    /// Speeds come first. OpenLinkHub starts the LED ports before, and leaves the pump without a
    /// speed for half a second.
    fn init(&mut self) -> Result<Info> {
        let firmware = self.query("firmware", wire::FIRMWARE, wire::firmware)?;
        self.request("software mode", wire::SOFTWARE_MODE, &[])?;
        let status = self.read(wire::CHANNELS, wire::channels)?;
        self.note_channels(status);
        let full: Vec<_> = self.channels.iter().map(|id| Duty::full(*id)).collect();
        self.set_duties(&full)?;

        self.start_led_ports()?;
        if self.params.cooler_info {
            let pump = self.query("pump version", wire::PUMP_VERSION, wire::pump_version)?;
            let radiator = self.query("radiator size", wire::RADIATOR_SIZE, wire::radiator_size)?;
            tracing::info!("pump version {pump}, radiator {radiator} mm");
        }
        let ports = self.read(wire::LED_PORTS, wire::led_ports)?;
        let temperatures = self.read(wire::TEMPERATURES, wire::temperatures)?;
        let present = (0..=u8::MAX).zip(&temperatures).filter(|(_, t)| t.is_some());
        self.sensors = present.map(|(id, _)| self.sensor(id)).collect();
        self.open_colors()?;
        let zones = self.set_led_port_types(&ports)?;
        if self.params.restart_led_ports {
            self.request("restart LED ports", wire::RESTART_LED_PORTS, &[])?;
        }
        self.leds = zones.iter().map(|z| z.leds).sum();
        Ok(Info {
            firmware: Some(firmware),
            zones,
            cooling: self.channels.clone(),
            sensors: self.sensors.clone(),
            screen: None,
        })
    }

    fn release(&mut self, _: Option<&[u8]>) -> Result<()> {
        self.request("hardware mode", wire::HARDWARE_MODE, &[])?;
        Ok(())
    }

    fn keepalive_every(&self) -> Option<Duration> {
        Some(KEEPALIVE)
    }

    /// Reads the speeds, because that fails if the hub has left software mode.
    fn keepalive(&mut self) -> Result<()> {
        self.speeds().map(drop)
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }

    fn cooling(&mut self) -> Option<&mut dyn Cooling> {
        Some(self)
    }

    fn sensors(&mut self) -> Option<&mut dyn Sensors> {
        Some(self)
    }
}

impl Lighting for Hub {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()> {
        if leds.len() != self.leds {
            let (got, expected) = (leds.len(), self.leds);
            return Err(DeviceError::Invalid(format!(
                "{got} colors for {expected} LEDs"
            )));
        }
        if leds.is_empty() {
            return Ok(());
        }
        let colors: Vec<_> = leds.iter().flat_map(|c| [c.r, c.g, c.b]).collect();
        let frame = wire::frame(wire::COLORS.data_type, &colors);
        let mut command = wire::FIRST_COLORS;
        for chunk in frame.chunks(wire::capacity(self.params.packet_size.into())) {
            self.request(wire::COLORS.name, command, chunk)?;
            command = wire::MORE_COLORS;
        }
        Ok(())
    }
}

impl Cooling for Hub {
    fn set_duties(&mut self, duties: &[Duty]) -> Result<()> {
        if duties.is_empty() {
            return Ok(());
        }
        // One record per channel, in ascending order.
        let duties: BTreeMap<_, _> = duties.iter().map(|d| (d.channel(), d.percent())).collect();
        let data = wire::duties(duties.into_iter());
        let mut attempt = 1;
        loop {
            match self.write(wire::DUTIES, &data) {
                Err(e) if attempt < SPEED_ATTEMPTS && e != TransportError::Gone.into() => {
                    tracing::warn!("speeds not written, attempt {attempt}: {e}");
                    attempt += 1;
                }
                result => return result,
            }
        }
    }

    fn speeds(&mut self) -> Result<Vec<Rpm>> {
        let speeds = (0..=u8::MAX).zip(self.read(wire::SPEEDS, wire::speeds)?);
        let present = speeds.filter(|(channel, _)| self.channels.contains(channel));
        Ok(present.map(|(channel, rpm)| Rpm { channel, rpm }).collect())
    }

    /// A channel that turned once stays, whatever the hub says later.
    fn found(&mut self) -> Result<Option<Vec<u8>>> {
        if !self.searching {
            return Ok(None);
        }
        let mut status = self.read(wire::CHANNELS, wire::channels)?;
        for (status, last) in status.iter_mut().zip(&self.channel_status) {
            if *last == wire::TURNING {
                *status = wire::TURNING;
            }
        }
        let before = std::mem::take(&mut self.channels);
        self.note_channels(status);
        let new = self.channels.iter().filter(|id| !before.contains(id));
        let full: Vec<_> = new.map(|id| Duty::full(*id)).collect();
        self.set_duties(&full)?;
        Ok((!self.searching).then(|| self.channels.clone()))
    }
}

impl Sensors for Hub {
    /// A sensor that was unplugged since `init` gives an error, not its last value.
    fn temperatures(&mut self) -> Result<Vec<Reading>> {
        let temperatures = self.read(wire::TEMPERATURES, wire::temperatures)?;
        let reading = |sensor: &SensorInfo| {
            let celsius = temperatures.get(usize::from(sensor.id)).copied().flatten();
            Reading {
                sensor: sensor.id,
                value: Celsius::new(sensor.kind, celsius.unwrap_or(f64::NAN)),
            }
        };
        Ok(self.sensors.iter().map(reading).collect())
    }
}
