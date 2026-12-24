//! Packets of HID++ 2.0. Pure functions, bytes in and out.

/// Report number and length of the packets glint sends. The device answers with the same.
pub const LONG: u8 = 0x11;
pub const LENGTH: usize = 20;
/// A device on its own cable.
const WIRED: u8 = 0xff;
/// Marks the requests of glint. Answers repeat it, so those for the kernel are told apart.
const SOFTWARE: u8 = 0x0b;
const ERROR: u8 = 0xff;
const OLD_ERROR: u8 = 0x8f;

pub type Data = [u8; 16];

/// A function of a feature page. The constants below are everything that can be sent.
#[derive(Debug, PartialEq, Eq)]
pub struct Function {
    pub name: &'static str,
    pub page: u16,
    pub number: u8,
}

const fn function(name: &'static str, page: u16, number: u8) -> Function {
    Function { name, page, number }
}

/// Where the device keeps a page.
pub const FIND: Function = function("find feature", 0x0000, 0);
pub const FIRMWARE: Function = function("firmware", 0x0003, 1);
pub const DPI_RANGE: Function = function("DPI range", 0x2201, 1);
pub const GET_DPI: Function = function("read DPI", 0x2201, 2);
pub const SET_DPI: Function = function("set DPI", 0x2201, 3);
pub const LIGHTS: Function = function("lights", 0x8070, 0);
pub const LIGHT: Function = function("light", 0x8070, 1);
pub const EFFECT: Function = function("light effect", 0x8070, 2);
pub const SET_LIGHT: Function = function("set light", 0x8070, 3);
pub const GET_STARTUP: Function = function("read startup effect", 0x8070, 4);
pub const SET_STARTUP: Function = function("set startup effect", 0x8070, 5);
pub const CONTROL_LIGHTS: Function = function("control lights", 0x8070, 8);
pub const MEMORY: Function = function("memory", 0x8100, 0);
pub const CURRENT_PROFILE: Function = function("current profile", 0x8100, 4);
pub const READ: Function = function("read memory", 0x8100, 5);
pub const START_WRITE: Function = function("start to write memory", 0x8100, 6);
pub const WRITE: Function = function("write memory", 0x8100, 7);
pub const END_WRITE: Function = function("end of memory", 0x8100, 8);

/// The effect with one color, among those that [`EFFECT`] lists.
pub const FIXED: u16 = 0x0001;

/// A packet to the feature at `index`. Missing data is 0, and what is too much is left out.
pub fn packet(index: u8, function: &Function, data: &[u8]) -> [u8; LENGTH] {
    let mut packet = [0; LENGTH];
    let head = [LONG, WIRED, index, function.number << 4 | SOFTWARE];
    for (to, from) in packet.iter_mut().zip(head.iter().chain(data)) {
        *to = *from;
    }
    packet
}

#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    Data(Data),
    Refused,
    /// Something else, such as an answer for another program or a key.
    Other,
}

/// What a report means for the request that was sent.
pub fn answer(request: &[u8; LENGTH], report: &[u8]) -> Answer {
    let [_, _, index, function, ..] = request;
    match report {
        [LONG, WIRED, i, f, data @ ..] if (i, f) == (index, function) => {
            data.try_into().map_or(Answer::Other, Answer::Data)
        }
        [_, WIRED, ERROR | OLD_ERROR, i, f, ..] if (i, f) == (index, function) => Answer::Refused,
        _ => Answer::Other,
    }
}

/// Such as `U1 27.03 B0010`.
pub fn firmware(data: &Data) -> Option<String> {
    let [_, prefix @ .., number, revision, high, low] = data.first_chunk::<8>()?;
    let prefix = std::str::from_utf8(prefix).ok()?.trim();
    let good = prefix.bytes().all(|b| b.is_ascii_alphanumeric());
    good.then(|| format!("{prefix} {number:02x}.{revision:02x} B{high:02x}{low:02x}"))
}

/// Resolutions a sensor can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DpiRange {
    pub min: u16,
    pub max: u16,
    pub step: u16,
}

impl DpiRange {
    /// `None` for a sensor that lists single values, which is not supported.
    pub fn read(data: &Data) -> Option<Self> {
        let [_, a, b, c, d, e, f, ..] = *data;
        let [min, step, max] = [[a, b], [c, d], [e, f]].map(u16::from_be_bytes);
        let step = step.checked_sub(0xe000)?;
        (step > 0 && 0 < min && min < max).then_some(Self { min, max, step })
    }

    /// Reads a number that the sensor can have.
    pub fn parse(self, text: &str) -> Result<u16, String> {
        let number = text.parse().ok().filter(|dpi| {
            (self.min..=self.max).contains(dpi) && (dpi - self.min).is_multiple_of(self.step)
        });
        number.ok_or_else(|| format!("`{text}` is not {self}"))
    }
}

impl std::fmt::Display for DpiRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self { min, max, step } = self;
        write!(f, "{min} to {max} in steps of {step}")
    }
}

/// How the memory is divided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Geometry {
    pub profiles: u16,
    pub buttons: usize,
    pub sectors: u16,
    pub size: usize,
}

impl Geometry {
    /// `None` for a format that glint does not know.
    pub fn read(data: &Data) -> Option<Self> {
        let [1, 2, 1, profiles, factory, buttons, sectors, high, low, ..] = *data else {
            return None;
        };
        let geometry = Self {
            profiles: profiles.into(),
            buttons: buttons.into(),
            sectors: sectors.into(),
            size: u16::from_be_bytes([high, low]).into(),
        };
        let fits = geometry.size == 256 && geometry.sectors > geometry.profiles;
        let fits = fits && factory >= profiles && profiles > 0;
        (fits && geometry.buttons <= 16).then_some(geometry)
    }
}
