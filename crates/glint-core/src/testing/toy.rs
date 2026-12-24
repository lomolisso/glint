//! A made-up hub with one pump, one fan and four LEDs, to test the shared parts.
//!
//! Requests: `01 <mode>`, `02 <channel> <percent>...`, `03 <r g b>...`, `04` speeds.
//! Replies: the command, a status and any data.

use std::time::Duration;

use super::Fake;
use super::suite::{Fixture, Mark};
use crate::bus::Found;
use crate::data;
use crate::device::{Cooling, Device, Driver, Info, Lighting, Open, Probe, ReleaseKind, Rpm, Zone};
use crate::error::DeviceError;
use crate::recording::{Kind, Transfer};
use crate::transport::HidIo;
use crate::types::{Duty, Rgb};

pub const FILE: &str = r#"
schema = 1
id = "toy-hub"
name = "Toy hub"
type = "hub"
protocol = "toy"
verification = "hardware"
evidence = ["toy.rec"]
sources = ["made up"]

[match.hid]
vendor = 0x1234
product = 0x5678

[[cooling]]
channel = 0
name = "pump"
role = "pump"

[[cooling]]
channel = 1
name = "fan"
role = "fan"

[protocol-params]
leds = 4
"#;

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Params {
    leds: usize,
}

impl data::Params for Params {
    fn validate(&self) -> Result<(), String> {
        if self.leds == 0 {
            return Err("`leds` must not be 0".into());
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Flaw {
    None,
    LightsFirst,
    NoRelease,
    WrongSpeed,
}

const fn driver(open: Open) -> Driver {
    Driver {
        protocol: "toy",
        probe: Probe::Writes,
        release: ReleaseKind::Command,
        cooling: true,
        risk: None,
        max_fps: 30,
        open,
        check: data::check::<Params>,
        schema: data::schema::<Params>,
    }
}

pub const DRIVER: Driver = driver(Open::Hid(|io, file| build(io, file, Flaw::None))).validated();
pub const LIGHTS_FIRST: Driver = driver(Open::Hid(|io, file| build(io, file, Flaw::LightsFirst)));
pub const WRONG_SPEED: Driver = driver(Open::Hid(|io, file| build(io, file, Flaw::WrongSpeed)));
pub const NO_RELEASE: Driver = driver(Open::Hid(|io, file| build(io, file, Flaw::NoRelease)));

struct Toy {
    io: Box<dyn HidIo>,
    leds: usize,
    flaw: Flaw,
}

fn build(io: Box<dyn HidIo>, file: &str, flaw: Flaw) -> Result<Box<dyn Device>, DeviceError> {
    let params: Params = data::params(file).map_err(DeviceError::Invalid)?;
    Ok(Box::new(Toy {
        io,
        leds: params.leds,
        flaw,
    }))
}

pub fn open(fake: Fake) -> Box<dyn Device> {
    build(Box::new(fake), FILE, Flaw::None).unwrap()
}

impl Toy {
    fn request(&mut self, bytes: &[u8]) -> Result<Vec<u8>, DeviceError> {
        self.io.drain()?;
        self.io.write(bytes)?;
        let mut buf = [0; 16];
        let n = self.io.read(&mut buf, Duration::from_millis(500))?;
        let got = buf[..n].to_vec();
        if got.get(..2) != Some(&[bytes[0], 0]) {
            return Err(DeviceError::BadReply {
                command: "toy",
                got,
            });
        }
        Ok(got)
    }
}

impl Device for Toy {
    fn init(&mut self) -> Result<Info, DeviceError> {
        self.request(&[1, 2])?;
        if self.flaw == Flaw::LightsFirst {
            self.set_leds(&vec![Rgb::BLACK; self.leds])?;
        }
        self.set_duties(&[Duty::full(0), Duty::full(1)])?;
        Ok(Info {
            zones: vec![Zone {
                name: "ring".into(),
                leds: self.leds,
            }],
            cooling: vec![0, 1],
            ..Info::default()
        })
    }

    fn release(&mut self, _: Option<&[u8]>) -> Result<(), DeviceError> {
        if self.flaw != Flaw::NoRelease {
            self.request(&[1, 1])?;
        }
        Ok(())
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        Some(self)
    }

    fn cooling(&mut self) -> Option<&mut dyn Cooling> {
        Some(self)
    }
}

impl Lighting for Toy {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<(), DeviceError> {
        if leds.len() != self.leds {
            return Err(DeviceError::Invalid("wrong number of LEDs".into()));
        }
        let mut bytes = vec![3];
        bytes.extend(leds.iter().flat_map(|c| [c.r, c.g, c.b]));
        self.request(&bytes).map(drop)
    }
}

impl Cooling for Toy {
    fn set_duties(&mut self, duties: &[Duty]) -> Result<(), DeviceError> {
        let wrong = u8::from(self.flaw == Flaw::WrongSpeed);
        let percent = |d: &Duty| match d.percent() {
            100 => 100,
            other => other + wrong,
        };
        let mut bytes = vec![2];
        bytes.extend(duties.iter().flat_map(|d| [d.channel(), percent(d)]));
        self.request(&bytes).map(drop)
    }

    fn speeds(&mut self) -> Result<Vec<Rpm>, DeviceError> {
        let got = self.request(&[4])?;
        let speeds = (0..).zip(got[2..].iter());
        Ok(speeds
            .map(|(channel, rpm)| Rpm {
                channel,
                rpm: u16::from(*rpm) * 10,
            })
            .collect())
    }
}

pub fn fake() -> Fake {
    Fake::model(|t| match *t.data.first()? {
        4 => Some(vec![4, 0, 200, 90]),
        command => Some(vec![command, 0]),
    })
}

pub fn found() -> Found {
    Found::Hid {
        node: "/dev/null".into(),
        vendor: 0x1234,
        product: 0x5678,
        interface: Some(0),
        usage_page: 1,
        usage: 1,
        name: "Toy".into(),
        unique: "1".into(),
    }
}

pub fn fixture() -> Fixture {
    Fixture {
        file: FILE,
        device: fake,
        mark,
        store: None,
    }
}

fn mark(t: &Transfer) -> Option<Mark> {
    match (t.kind, t.data.as_slice()) {
        (Kind::Out, [1, 2]) => Some(Mark::SoftwareMode),
        (Kind::Out, [1, 1]) => Some(Mark::Release),
        (Kind::Out, [2, duties @ ..]) => {
            let pairs = duties.as_chunks::<2>().0.iter().map(|d| (d[0], d[1]));
            Some(Mark::Duties(pairs.collect()))
        }
        (Kind::Out, [3, ..]) => Some(Mark::Lighting),
        _ => None,
    }
}
