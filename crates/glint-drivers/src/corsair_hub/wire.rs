//! Packets of the Commander hubs.
//! Pure functions, bytes in and out.

pub const FIRMWARE: &[u8] = &[0x02, 0x13];
pub const PUMP_VERSION: &[u8] = &[0x02, 0x57];
pub const RADIATOR_SIZE: &[u8] = &[0x02, 0x58];
pub const SOFTWARE_MODE: &[u8] = &[0x01, 0x03, 0x00, 0x02];
pub const HARDWARE_MODE: &[u8] = &[0x01, 0x03, 0x00, 0x01];
pub const START_LED_PORT: &[u8] = &[0x14];
pub const RESTART_LED_PORTS: &[u8] = &[0x15, 0x01];
pub const OPEN: &[u8] = &[0x0d, 0x01];
pub const OPEN_COLORS: &[u8] = &[0x0d, 0x00];
pub const CLOSE: &[u8] = &[0x05, 0x01, 0x01];
pub const READ: &[u8] = &[0x08, 0x01];
pub const WRITE: &[u8] = &[0x06, 0x01];
pub const FIRST_COLORS: &[u8] = &[0x06, 0x00];
pub const MORE_COLORS: &[u8] = &[0x07, 0x00];

/// A place to read from or write to, and the type of its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Endpoint {
    pub name: &'static str,
    pub id: u8,
    pub data_type: u8,
}

const fn endpoint(name: &'static str, id: u8, data_type: u8) -> Endpoint {
    Endpoint {
        name,
        id,
        data_type,
    }
}

// Never add 60 6d, 61 6d or 62 6d: they change what the hub stores for its hardware mode.
pub const SPEEDS: Endpoint = endpoint("read speeds", 0x17, 0x06);
pub const DUTIES: Endpoint = endpoint("write speeds", 0x18, 0x07);
pub const CHANNELS: Endpoint = endpoint("read channels", 0x1a, 0x09);
pub const LED_PORT_TYPES: Endpoint = endpoint("write LED port types", 0x1e, 0x0d);
pub const LED_PORTS: Endpoint = endpoint("read LED ports", 0x20, 0x0f);
pub const TEMPERATURES: Endpoint = endpoint("read temperatures", 0x21, 0x10);
pub const COLORS: Endpoint = endpoint("write colors", 0x22, 0x12);

/// Type of an LED port with a pump.
pub const PUMP_LEDS: u8 = 0x08;

/// How many bytes follow a two byte command.
pub fn capacity(packet_size: usize) -> usize {
    packet_size.saturating_sub(3)
}

/// An output report with its report number, filled up with zeros. `None` if it does not fit.
pub fn packet(packet_size: usize, command: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    let mut packet = [&[0x00, 0x08], command, data].concat();
    if packet.len() > packet_size + 1 {
        return None;
    }
    packet.resize(packet_size + 1, 0);
    Some(packet)
}

/// Whether a reply belongs to the command and reports success. Status 03 means that the hub left
/// software mode by itself, and its data is stale then. Mode and firmware commands work in both
/// modes, so 03 must not stop the way back. The next command after a mode change demands 00.
pub fn accepted(reply: &[u8], command: &[u8]) -> bool {
    match reply {
        [0, echo, status, ..] if command.first() == Some(echo) => match command {
            [0x01 | 0x02, ..] => matches!(status, 0 | 3),
            _ => *status == 0,
        },
        _ => false,
    }
}

/// Whether the hub cannot start an LED port yet.
pub fn busy(reply: &[u8]) -> bool {
    matches!(reply, [0, echo, 1, ..] if START_LED_PORT.first() == Some(echo))
}

/// Puts length and type in front of data that is written to an endpoint.
pub fn frame(data_type: u8, data: &[u8]) -> Vec<u8> {
    let [low, high, ..] = (data.len() + 2).to_le_bytes();
    [&[low, high, 0, 0, data_type, 0], data].concat()
}

/// Data for [`DUTIES`]: channel and percent. The zero after the channel selects percent, not RPM.
pub fn duties(duties: impl ExactSizeIterator<Item = (u8, u8)>) -> Vec<u8> {
    let count = duties.len() as u8;
    let records = duties.flat_map(|(channel, percent)| [channel, 0, percent, 0]);
    std::iter::once(count).chain(records).collect()
}

/// Data for [`LED_PORT_TYPES`]: what hangs on each port, nothing for an empty one.
pub fn led_port_types<T: AsRef<[u8]>>(ports: &[T]) -> Vec<u8> {
    let mut data = vec![ports.len() as u8];
    for devices in ports.iter().map(T::as_ref) {
        data.push(devices.len() as u8);
        data.extend(devices);
    }
    data
}

/// The type of an LED device, which the hub reports only as a number of LEDs.
pub fn led_type(leds: u16) -> Option<u8> {
    Some(match leds {
        4 => 0x03,
        8 => 0x05,
        10 => 0x01,
        12 => 0x04,
        16 => 0x02,
        34 => 0x06,
        21 | 24 | 29 => PUMP_LEDS,
        _ => return None,
    })
}

/// Data of a reply to a command that starts with `02`.
fn info<const N: usize>(reply: &[u8]) -> Option<&[u8; N]> {
    reply.get(3..)?.first_chunk()
}

pub fn firmware(reply: &[u8]) -> Option<String> {
    let [major, minor, low, high] = *info(reply)?;
    let patch = u16::from_le_bytes([low, high]);
    Some(format!("{major}.{minor}.{patch}"))
}

pub fn pump_version(reply: &[u8]) -> Option<u8> {
    info(reply).map(|[version]| *version)
}

/// Length in mm.
pub fn radiator_size(reply: &[u8]) -> Option<u16> {
    info(reply).copied().map(u16::from_le_bytes)
}

/// The records in a reply to [`READ`]. `None` if it is cut off or holds data of another endpoint.
fn records<const N: usize>(endpoint: Endpoint, reply: &[u8]) -> Option<&[[u8; N]]> {
    let [_, _, _, data_type, 0, count, data @ ..] = reply else {
        return None;
    };
    if *data_type != endpoint.data_type {
        return None;
    }
    data.as_chunks().0.get(..usize::from(*count))
}

/// Status of a speed channel whose speed the hub can read.
pub const TURNING: u8 = 0x07;
/// Status of a speed channel after power on, also at the end of a sleep, until the hub knows more.
pub const SEARCHING: u8 = 0x04;
/// Status of a speed channel with nothing connected. No other status says that.
pub const EMPTY: u8 = 0x01;

/// The status of every speed channel.
pub fn channels(reply: &[u8]) -> Option<Vec<u8>> {
    let status = records(CHANNELS, reply)?.iter();
    Some(status.map(|[status]| *status).collect())
}

/// The speed channels that may have something connected.
pub fn connected(status: &[u8]) -> Vec<u8> {
    let channels = (0..=u8::MAX).zip(status);
    let connected = channels.filter(|(_, status)| **status != EMPTY);
    connected.map(|(channel, _)| channel).collect()
}

/// RPM of every channel, 0 for an empty one.
pub fn speeds(reply: &[u8]) -> Option<Vec<u16>> {
    let records = records(SPEEDS, reply)?;
    Some(records.iter().map(|r| u16::from_le_bytes(*r)).collect())
}

/// Every sensor in degrees, `None` for an absent one.
pub fn temperatures(reply: &[u8]) -> Option<Vec<Option<f64>>> {
    let celsius = |[status, low, high]: &[u8; 3]| {
        (*status == 0).then(|| f64::from(i16::from_le_bytes([*low, *high])) / 10.0)
    };
    Some(records(TEMPERATURES, reply)?.iter().map(celsius).collect())
}

/// Number of LEDs on every port, `None` for an empty one.
pub fn led_ports(reply: &[u8]) -> Option<Vec<Option<u16>>> {
    // The meaning of the second byte is not known. It is 03 for a pump.
    let leds = |[status, _, low, high]: &[u8; 4]| {
        (*status == 0x02).then(|| u16::from_le_bytes([*low, *high]))
    };
    Some(records(LED_PORTS, reply)?.iter().map(leds).collect())
}
