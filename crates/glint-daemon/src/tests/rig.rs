//! A computer with a made-up hub, a screen, a board light and a graphics card light.
//!
//! Requests: `01 <mode>`, `02 <channel> <percent>...`, `03 <r g b>...`, `04` speeds,
//! `05` temperature, `06 <brightness> <rotation>`, `07 <first pixel>`, `08 <on> <layout> <interval>
//! <shown>...`, `09 <temperature>`, `0a <picture>`, `0d` settings, `0e <setting> <value>`. The reply is the command
//! and its data, or nothing from a broken device.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glint_client::types::{self, State};
use glint_core::bus::{DISPLAY_CLASS, Found, PciId};
use glint_core::data::Catalog;
use glint_core::device::{
    Cooling, Lighting, Panel, PanelSettings, PanelSpec, PanelStats, Picture, Progress, Reading,
    Rpm, Screen, ScreenSettings, SensorInfo, Sensors, Setting, Settings, Upload, Values, Zone,
};
use glint_core::session::Markers;
use glint_core::testing::Fake;
use glint_core::transport::{HidIo, I2cIo, Io};
use glint_core::{
    Area, Celsius, Device, DeviceError, Driver, Duty, Info, Open, ReleaseKind, Rgb, TempKind,
    TransportError,
};

use crate::device::{Member, Worker};
use crate::mailbox::{Duties, Mailbox};
use crate::shared::{Event, Protected, Shared, System};

type Result<T> = std::result::Result<T, DeviceError>;

const WAIT: Duration = Duration::from_secs(10);

/// Waits for another thread. Only the failure takes long.
pub fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let end = Instant::now() + WAIT;
    while !check() {
        assert!(Instant::now() < end, "never happened: {what}");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// What the fake hardware does and shows.
#[derive(Debug, Default)]
pub struct Hardware {
    /// 2 is software mode, 1 its own control.
    pub mode: u8,
    pub duties: BTreeMap<u8, u8>,
    pub leds: Vec<u8>,
    /// Pump and fan, in units of 10 RPM.
    pub rpm: [u8; 2],
    pub celsius: u8,
    pub settings: Vec<u8>,
    pub pictures: Vec<u8>,
    /// How often the screen went back to its own picture.
    pub hidden: u32,
    pub panel: Vec<u8>,
    /// Temperatures on the panel.
    pub stats: Vec<u8>,
    /// First byte of every stored frame.
    pub stored: Vec<u8>,
    /// Commands that get no reply.
    pub broken: Vec<u8>,
    /// Takes no speed but 100, so it starts well and fails later.
    pub only_full_speed: bool,
    /// The device has found out that only the pump is connected.
    pub found: bool,
    /// A live setting and a stored one.
    pub chosen: [u8; 2],
    /// Commands that panic.
    pub panics: Vec<u8>,
}

impl Hardware {
    fn answer(&mut self, request: &[u8]) -> Option<Vec<u8>> {
        let (&command, data) = request.split_first()?;
        assert!(!self.panics.contains(&command), "a planned panic");
        let slower = command == 2 && data.as_chunks::<2>().0.iter().any(|d| d[1] != 100);
        if self.broken.contains(&command) || (slower && self.only_full_speed) {
            return None;
        }
        let mut reply = vec![command];
        match command {
            1 => self.mode = data[0],
            12 => reply.push(u8::from(self.found)),
            2 => self
                .duties
                .extend(data.as_chunks::<2>().0.iter().map(|d| (d[0], d[1]))),
            3 => self.leds = data.to_vec(),
            4 => reply.extend(self.rpm),
            5 => reply.push(self.celsius),
            6 => self.settings = data.to_vec(),
            7 => self.pictures.push(data[0]),
            8 => self.panel = data.to_vec(),
            9 => self.stats.push(data[0]),
            10 => self.stored.push(data[0]),
            11 => self.hidden += 1,
            13 => reply.extend(self.chosen),
            14 => self.chosen[usize::from(data[0])] = data[1],
            _ => panic!("unknown command {command}"),
        }
        Some(reply)
    }
}

struct Toy {
    io: Io,
    /// The hub has everything but a screen.
    hub: bool,
    screen: bool,
    panel: bool,
    upload: Option<Vec<u8>>,
    /// Settings and values to write.
    changes: Vec<(u8, u8)>,
}

impl Toy {
    fn request(&mut self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut reply = [0; 8];
        let length = match &mut self.io {
            Io::Hid(io) => {
                io.drain()?;
                io.write(bytes)?;
                io.read(&mut reply, Duration::ZERO)?
            }
            Io::I2c(io) => {
                io.write(bytes)?;
                return Ok(Vec::new());
            }
        };
        Ok(reply[1..length].to_vec())
    }
}

impl Device for Toy {
    fn snapshot(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(Some(Vec::new()))
    }

    fn init(&mut self) -> Result<Info> {
        self.request(&[1, 2])?;
        if self.hub {
            self.request(&[2, 0, 100, 1, 100])?;
        }
        let zone = |name: &str, leds| Zone::new(name, leds);
        Ok(Info {
            firmware: Some("1.0".into()),
            zones: match (self.hub, self.screen || self.panel) {
                (true, _) => {
                    let places = vec![(0, 0), (0, 9)];
                    vec![
                        Zone {
                            places,
                            ..zone("ring", 2)
                        },
                        zone("fan", 1),
                    ]
                }
                (_, true) => vec![],
                _ => vec![zone("light", 1)],
            },
            cooling: if self.hub { vec![0, 1] } else { vec![] },
            sensors: if self.hub {
                vec![SensorInfo {
                    id: 0,
                    name: "coolant".into(),
                    kind: TempKind::Coolant,
                }]
            } else {
                vec![]
            },
            screen: self.screen.then_some((4, 4)),
        })
    }

    fn release(&mut self, _: Option<&[u8]>) -> Result<()> {
        self.request(&[1, 1]).map(drop)
    }

    fn lighting(&mut self) -> Option<&mut dyn Lighting> {
        (!self.screen && !self.panel).then_some(self)
    }

    fn cooling(&mut self) -> Option<&mut dyn Cooling> {
        self.hub.then_some(self)
    }

    fn sensors(&mut self) -> Option<&mut dyn Sensors> {
        self.hub.then_some(self)
    }

    fn screen(&mut self) -> Option<&mut dyn Screen> {
        self.screen.then_some(self)
    }

    fn panel(&mut self) -> Option<&mut dyn Panel> {
        self.panel.then_some(self)
    }

    fn settings(&mut self) -> Option<&mut dyn Settings> {
        (!self.screen && !self.panel).then_some(self)
    }
}

const SETTINGS: [&str; 2] = ["now", "group.kept"];

impl Settings for Toy {
    fn read(&mut self) -> Result<Vec<Setting>> {
        let values = self.request(&[13])?;
        let settings = SETTINGS.iter().zip(values).map(|(name, value)| Setting {
            name: (*name).into(),
            value: value.to_string(),
            stored: *name == SETTINGS[1],
            accepts: "0 to 255".into(),
        });
        Ok(settings.collect())
    }

    fn is_stored(&self, name: &str) -> Option<bool> {
        SETTINGS.contains(&name).then_some(name == SETTINGS[1])
    }

    fn start_change(&mut self, values: &Values) -> Result<()> {
        self.changes.clear();
        for (n, name) in (0..).zip(SETTINGS) {
            if let Some(value) = values.get(name) {
                let value = value
                    .parse()
                    .map_err(|_| DeviceError::Invalid("no number".into()))?;
                self.changes.push((n, value));
            }
        }
        Ok(())
    }

    fn change_step(&mut self) -> Result<bool> {
        if let Some((setting, value)) = self.changes.pop() {
            self.request(&[14, setting, value])?;
        }
        Ok(self.changes.is_empty())
    }
}

impl Lighting for Toy {
    fn set_leds(&mut self, leds: &[Rgb]) -> Result<()> {
        let colors = leds.iter().flat_map(|c| [c.r, c.g, c.b]);
        self.request(&[3].into_iter().chain(colors).collect::<Vec<_>>())
            .map(drop)
    }
}

impl Cooling for Toy {
    fn set_duties(&mut self, duties: &[Duty]) -> Result<()> {
        let duties = duties.iter().flat_map(|d| [d.channel(), d.percent()]);
        self.request(&[2].into_iter().chain(duties).collect::<Vec<_>>())
            .map(drop)
    }

    fn speeds(&mut self) -> Result<Vec<Rpm>> {
        let speeds = (0..).zip(self.request(&[4])?);
        let rpm = |(channel, rpm)| Rpm {
            channel,
            rpm: u16::from(rpm) * 10,
        };
        Ok(speeds.map(rpm).collect())
    }

    fn found(&mut self) -> Result<Option<Vec<u8>>> {
        let found = self.request(&[12])?[0] == 1;
        Ok(found.then(|| vec![0]))
    }
}

impl Sensors for Toy {
    fn temperatures(&mut self) -> Result<Vec<Reading>> {
        let celsius = self.request(&[5])?[0];
        Ok(vec![Reading {
            sensor: 0,
            value: Celsius::new(TempKind::Coolant, celsius.into()),
        }])
    }
}

impl Screen for Toy {
    fn configure(&mut self, settings: ScreenSettings) -> Result<()> {
        self.request(&[6, settings.brightness, settings.rotation])
            .map(drop)
    }

    fn show(&mut self, picture: &dyn Picture) -> Result<()> {
        let frame = picture.draw(Area::all(picture.size()));
        if frame.rgb[0] == 13 {
            return Err(DeviceError::Invalid("too large as JPEG".into()));
        }
        self.request(&[7, frame.rgb[0]]).map(drop)
    }

    fn hide(&mut self) -> Result<()> {
        self.request(&[11]).map(drop)
    }
}

impl Panel for Toy {
    fn spec(&self) -> PanelSpec {
        PanelSpec {
            layouts: &[1, 6, 7],
            stored: &[6],
            size: (4, 4),
            encode: |frames, _| {
                Ok(Upload {
                    data: frames.iter().map(|f| f.rgb[0]).collect(),
                    frames: 0,
                    delay_ms: 0,
                })
            },
        }
    }

    fn start_upload(&mut self, upload: Upload) -> Result<()> {
        self.upload = Some(upload.data);
        Ok(())
    }

    /// One frame per second.
    fn upload_step(&mut self) -> Result<Progress> {
        match self.upload.take() {
            Some(data) if !data.is_empty() => {
                self.request(&[10, data[0]])?;
                self.upload = Some(data[1..].to_vec());
                Ok(Progress::Busy {
                    percent: 50,
                    wait: Duration::from_secs(1),
                })
            }
            _ => Ok(Progress::Done),
        }
    }

    fn configure(&mut self, settings: &PanelSettings) -> Result<()> {
        let mut request = vec![8, settings.on.into(), settings.layout, settings.interval];
        request.extend(settings.shown.map(u8::from));
        self.request(&request).map(drop)
    }

    fn show_stats(&mut self, stats: &PanelStats) -> Result<()> {
        self.request(&[9, stats.temperature]).map(drop)
    }
}

fn toy(io: Io, file: &str) -> Result<Box<dyn Device>> {
    Ok(Box::new(Toy {
        io,
        hub: file.contains("toy-hub"),
        screen: file.contains("toy-screen"),
        panel: file.contains("toy-panel"),
        upload: None,
        changes: Vec::new(),
    }))
}

fn open_hid(io: Box<dyn HidIo>, file: &str) -> Result<Box<dyn Device>> {
    toy(Io::Hid(io), file)
}

fn open_i2c(io: Box<dyn I2cIo>, file: &str) -> Result<Box<dyn Device>> {
    toy(Io::I2c(io), file)
}

/// The schema of another driver fills the gap, it is not used.
const HUB_DRIVER: Driver = Driver {
    protocol: "toy-hub",
    open: Open::Hid(open_hid),
    check: |_| Ok(()),
    ..glint_drivers::corsair_hub::DRIVER
};

static DRIVERS: &[Driver] = &[
    HUB_DRIVER,
    Driver {
        protocol: "toy-light",
        cooling: false,
        release: ReleaseKind::Snapshot,
        ..HUB_DRIVER
    },
    Driver {
        protocol: "toy-card",
        cooling: false,
        release: ReleaseKind::None,
        risk: Some("may break"),
        open: Open::I2c(open_i2c),
        ..HUB_DRIVER
    },
    Driver {
        protocol: "toy-panel",
        cooling: false,
        release: ReleaseKind::None,
        open: Open::I2c(open_i2c),
        ..HUB_DRIVER
    },
];

fn file(id: &str, protocol: &str, matches: &str) -> (String, String) {
    let text = format!(
        "schema = 1\nid = \"{id}\"\nname = \"The {id}\"\ntype = \"hub\"\nprotocol = \"{protocol}\"\n\
         sources = [\"made up\"]\n[match.{matches}\n[protocol-params]\n"
    );
    (format!("{id}.toml"), text)
}

const COOLING: &str = "
[[cooling]]
channel = 0
name = \"pump\"
role = \"pump\"
[[cooling]]
channel = 1
name = \"fan\"
role = \"fan\"
ask = true
";

fn catalog() -> Catalog {
    let hid = |product| format!("hid]\nvendor = 1\nproduct = {product}");
    let (hub, text) = file("toy-hub", "toy-hub", &hid(1));
    let card = |device, address| {
        format!(
            "gpu-i2c]\nvendor = 1\ndevice = {device}\nsubvendor = 3\nsubdevice = 4\n\
             adapter = \"card\"\naddress = {address}"
        )
    };
    let files = [
        (hub, text + COOLING),
        file("toy-screen", "toy-light", &hid(2)),
        file("toy-light", "toy-light", &hid(3)),
        file("toy-card", "toy-card", &card(2, 0x71)),
        file("toy-panel", "toy-panel", &card(5, 0x61)),
    ];
    let files = files
        .iter()
        .map(|(name, text)| (name.as_str(), text.as_str()));
    Catalog::new(DRIVERS, files).unwrap_or_else(|e| panic!("{e:?}"))
}

pub fn found(name: &str, node: &str) -> Found {
    let product = match name {
        "toy-hub" => 1,
        "toy-screen" => 2,
        "toy-light" => 3,
        "toy-card" | "toy-panel" => {
            return Found::GpuI2c {
                node: node.into(),
                adapter: "card".into(),
                pci: PciId {
                    vendor: 1,
                    device: if name == "toy-card" { 2 } else { 5 },
                    subvendor: 3,
                    subdevice: 4,
                },
                class: DISPLAY_CLASS,
            };
        }
        _ => 99,
    };
    Found::Hid {
        node: node.into(),
        vendor: 1,
        product,
        interface: Some(0),
        usages: vec![(1, 1)],
        name: name.into(),
        unique: name.into(),
    }
}

/// Every device enabled, the fan known, and a curve for it.
pub const CONFIG: &str = r#"
[devices.toy-hub]
enabled = true
roles.fan = "fan"
cooling.pump.fixed = 60
cooling.fan.curve = { curve = [[20, 30], [40, 70]], sources = [{ device = { device = "toy-hub", sensor = "coolant" } }] }
[devices.toy-screen]
enabled = true
[devices.toy-light]
enabled = true
[devices.toy-card]
enabled = true
[devices.toy-panel]
enabled = true
"#;

/// Where the graphics card is, see [`Rig::insert_card`].
pub const CARD: &str = "0000:01:00.0";

type Plugged = Arc<Mutex<Vec<(Found, Fake)>>>;

pub struct Rig {
    pub dir: tempfile::TempDir,
    pub hardware: HashMap<String, Arc<Mutex<Hardware>>>,
    plugged: Plugged,
    /// What can be read from the graphics card.
    pub card: Arc<Mutex<std::result::Result<PanelStats, String>>>,
}

impl Rig {
    /// `devices` are data file names, each on a node of its own.
    pub fn new(devices: &[&str]) -> Self {
        let mut rig = Self {
            dir: tempfile::tempdir().unwrap(),
            hardware: HashMap::new(),
            plugged: Arc::default(),
            card: Arc::new(Mutex::new(Ok(PanelStats::default()))),
        };
        for device in devices {
            rig.plug(device, &format!("/fake/{device}"));
        }
        rig.configure(CONFIG);
        rig
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Lets the system know the graphics card behind a node.
    #[cfg(unix)]
    pub fn insert_card(&self, node: &str) {
        let adapter = self.path("sys/devices").join(CARD).join(node);
        let entry = self.path("sys/class/i2c-dev").join(node);
        fs::create_dir_all(&adapter).unwrap();
        fs::create_dir_all(&entry).unwrap();
        std::os::unix::fs::symlink(adapter, entry.join("device")).unwrap();
    }

    pub fn configure(&self, text: &str) {
        fs::write(self.path("config.toml"), text).unwrap();
    }

    pub fn plug(&mut self, device: &str, node: &str) {
        let hardware = self.hardware.entry(device.into()).or_insert_with(|| {
            Arc::new(Mutex::new(Hardware {
                rpm: [200, 90],
                celsius: 30,
                ..Hardware::default()
            }))
        });
        let model = hardware.clone();
        // The lock is not poisoned by a planned panic.
        let fake = Fake::model(move |t| {
            let mut hardware = model.lock().unwrap_or_else(|e| e.into_inner());
            hardware.answer(&t.data)
        });
        let mut plugged = self.plugged.lock().unwrap();
        plugged.push((found(device, node), fake));
    }

    /// Takes the device off the bus.
    pub fn unplug(&self, device: &str) {
        self.plugged.lock().unwrap().retain(|(f, fake)| {
            let gone = *f == found(device, &f.node().to_string_lossy());
            if gone {
                fake.unplug();
            }
            !gone
        });
    }

    pub fn hardware(&self, device: &str) -> MutexGuard<'_, Hardware> {
        let hardware = self.hardware[device].lock();
        hardware.unwrap_or_else(|e| e.into_inner())
    }

    /// How many calls reached the bus, failed ones included.
    pub fn calls(&self, device: &str) -> usize {
        let plugged = self.plugged.lock().unwrap();
        let node = |f: &Found| f.node().to_string_lossy().into_owned();
        let fake = plugged.iter().find(|(f, _)| *f == found(device, &node(f)));
        fake.unwrap().1.calls()
    }

    pub fn system(&self) -> System {
        let (list, open) = (self.plugged.clone(), self.plugged.clone());
        let card = self.card.clone();
        for dir in ["state", "proc", "sys"] {
            fs::create_dir_all(self.path(dir)).unwrap();
        }
        System {
            config: self.path("config.toml"),
            state: self.path("state"),
            run: self.path("run"),
            sys: self.path("sys"),
            proc: self.path("proc"),
            protected: self.protected(),
            catalog: catalog(),
            discover: Box::new(move || {
                let list = list.lock().unwrap();
                Ok(list.iter().map(|(found, _)| found.clone()).collect())
            }),
            open: Box::new(move |found, address| {
                let plugged = open.lock().unwrap();
                let fake = plugged.iter().find(|(f, _)| f.node() == found.node());
                let fake = fake.ok_or(TransportError::Gone)?.1.clone();
                Ok(match address {
                    None => Io::Hid(Box::new(fake)),
                    Some(_) => Io::I2c(Box::new(fake)),
                })
            }),
            card: Box::new(move |address| {
                assert_eq!(address, CARD);
                card.lock().unwrap().clone()
            }),
        }
    }

    /// The files here belong to whoever runs the tests, not to an administrator.
    #[cfg(unix)]
    fn protected(&self) -> Box<Protected> {
        use std::os::unix::fs::MetadataExt;
        let owner = fs::metadata(self.dir.path()).unwrap().uid();
        Box::new(move |file| glint_core::data::protected(file, owner))
    }

    #[cfg(windows)]
    #[expect(clippy::unused_self, reason = "the same signature as on Linux")]
    fn protected(&self) -> Box<Protected> {
        Box::new(|_| Ok(true))
    }

    /// A device thread without the thread, so the test decides what time it is.
    pub fn bench(&self) -> Bench {
        let system = self.system();
        let config = system.read_config().unwrap();
        let markers = Markers::new(system.marker_dir()).unwrap();
        let (sender, events) = mpsc::channel();
        let shared = Arc::new(Shared::new(system, config, sender));
        let mailbox = Arc::new(Mailbox::default());
        let found = (shared.system.discover)().unwrap();
        let mut members = Vec::new();
        for detected in shared.system.catalog.detect(found) {
            let status = crate::board::Status::new(&detected, Some(mailbox.clone()));
            shared.board.add(status);
            members.push(Member {
                name: detected.name,
                found: detected.found,
                entry: detected.entry.unwrap().clone(),
            });
        }
        shared.add_thread(&mailbox);
        let now = Instant::now();
        Bench {
            worker: Worker::new(shared.clone(), mailbox.clone(), &markers, members, now),
            shared,
            mailbox,
            now,
            _events: events,
        }
    }
}

pub struct Bench {
    pub worker: Worker,
    pub shared: Arc<Shared>,
    pub mailbox: Arc<Mailbox>,
    pub now: Instant,
    _events: Receiver<Event>,
}

impl Bench {
    /// Works until there is nothing left to do at this time.
    pub fn settle(&mut self) {
        for _ in 0..100 {
            match self.worker.turn(self.now) {
                Some(next) if next <= self.now => {}
                _ => return,
            }
        }
        panic!("the worker never rests");
    }

    /// Lets time pass in small steps.
    pub fn pass(&mut self, time: Duration) {
        let end = self.now + time;
        while self.now < end {
            self.now = end.min(self.now + Duration::from_millis(100));
            self.settle();
        }
    }

    pub fn status(&self, device: &str) -> types::Device {
        self.shared.board.get(device).unwrap().device
    }

    pub fn state(&self, device: &str) -> State {
        self.status(device).state
    }

    /// Duties as the cooling loop posts them.
    pub fn post(&self, pump: f64, fan: f64) {
        let status = self.shared.board.get("toy-hub").unwrap();
        let duties = status.channels.iter().zip([pump, fan]);
        let duties = Duties {
            session: status.session,
            at: self.now,
            duties: duties.map(|(c, p)| c.duty(p)).collect(),
        };
        self.mailbox.post_duties("toy-hub", duties);
    }
}
