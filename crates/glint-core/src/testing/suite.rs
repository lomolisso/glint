//! Checks that every driver must pass, run over the whole registry.

use super::Fake;
use crate::data::DeviceInfo;
use crate::device::{
    Device, Driver, Info, Open, Overlay, PanelSettings, PanelStats, ReleaseKind, ScreenSettings,
    Values,
};
use crate::error::DeviceError;
use crate::recording::Transfer;
use crate::session::{Handle, Marker, Markers, Session};
use crate::types::{Frame, Rgb, Role, Roles};

/// What a transfer means to the suite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// Takes control away from the firmware.
    SoftwareMode,
    /// Speeds as channel and percent.
    Duties(Vec<(u8, u8)>),
    /// LED setup or colors.
    Lighting,
    /// The command that gives control back, or the restored snapshot.
    Release,
    /// Writes flash or other permanent memory. Only [`Fixture::store`] may cause it.
    Persistent,
}

/// What a driver provides to be tested.
pub struct Fixture {
    /// Text of a data file.
    pub file: &'static str,
    /// Builds a fake device that answers like the real one.
    pub device: fn() -> Fake,
    /// Explains a transfer. `None` for queries and other harmless traffic.
    pub mark: fn(&Transfer) -> Option<Mark>,
    /// A stored setting and a value it does not have yet, for a device with stored settings.
    pub store: Option<(&'static str, &'static str)>,
}

/// Runs all checks. A driver without fixtures passes only while its `open` returns
/// [`DeviceError::NotImplemented`].
pub fn run(driver: &Driver, fixtures: Vec<Fixture>) {
    if fixtures.is_empty() {
        let opened = open(driver, &Fake::model(|_| None), "");
        assert_eq!(
            opened.err(),
            Some(DeviceError::NotImplemented),
            "`{}` needs fixtures",
            driver.protocol
        );
    }
    for fixture in &fixtures {
        (driver.check)(fixture.file).expect("the data file is valid");
        let calls = normal_run(driver, fixture);
        for n in 0..calls {
            run_with(
                driver,
                fixture,
                (fixture.device)().fail_at(n),
                &format!("call {n} fails"),
            );
        }
        release_after_a_crash(driver, fixture);
        bad_replies(driver, fixture);
        if let Some(change) = fixture.store {
            store(driver, fixture, change);
        }
    }
}

fn open(driver: &Driver, fake: &Fake, file: &str) -> Result<Box<dyn Device>, DeviceError> {
    match driver.open {
        Open::Hid(open) => open(Box::new(fake.clone()), file),
        Open::I2c(open) => open(Box::new(fake.clone()), file),
    }
}

fn marks(fixture: &Fixture, log: &[Transfer]) -> Vec<Mark> {
    log.iter().filter_map(fixture.mark).collect()
}

/// Speeds as channel and percent.
type Speeds = Vec<(u8, u8)>;

fn handle(driver: &Driver, fake: &Fake, file: &str) -> Handle {
    let info: DeviceInfo = toml::from_str(file).expect("the data file is valid");
    let device = open(driver, fake, file).expect("the device opens");
    Handle::new("test", *driver, info.cooling, device)
}

/// Every channel the data file asks about is a fan, so that the low speeds are tested too.
fn roles(file: &str) -> Roles {
    let info: DeviceInfo = toml::from_str(file).expect("the data file is valid");
    let asked = info.cooling.iter().filter(|r| r.ask);
    asked.map(|r| (r.channel, Role::Fan)).collect()
}

/// Uses every capability. Returns the speeds that were requested.
fn exercise(session: &mut Session, info: &Info) -> Result<Speeds, DeviceError> {
    let mut requested = Speeds::new();
    for percent in [0.0, 1.0, 50.0, 75.0, 100.0] {
        let duties: Vec<_> = session.channels().iter().map(|c| c.duty(percent)).collect();
        if !duties.is_empty() {
            session.set_duties(&duties)?;
            requested.extend(duties.iter().map(|d| (d.channel(), d.percent())));
        }
    }
    session.speeds()?;
    if let Some(sensors) = session.sensors()? {
        sensors.temperatures()?;
    }
    if let Some(lighting) = session.lighting()? {
        let leds = info.zones.iter().map(|z| z.leds).sum();
        lighting.set_leds(&vec![Rgb::new(255, 0, 0); leds])?;
        lighting.set_leds(&vec![Rgb::BLACK; leds])?;
        assert!(
            lighting.set_leds(&vec![Rgb::BLACK; leds + 1]).is_err(),
            "a frame of the wrong size must be refused"
        );
    }
    if let Some(screen) = session.screen()? {
        let (width, height) = info.screen.expect("a screen reports its size");
        screen.configure(ScreenSettings {
            brightness: 100,
            rotation: 0,
        })?;
        screen.show(&Frame::solid(width, height, Rgb::BLACK))?;
        screen.hide()?;
    }
    if let Some(panel) = session.panel()? {
        panel.configure(&PanelSettings {
            on: true,
            layout: 1,
            shown: [true; 8],
            interval: 2,
            cycle: [1, 6, 0, 0, 0, 0, 0],
            cycle_interval: 5,
            overlay: Some(Overlay {
                color: Rgb::new(255, 255, 255),
                x: 0,
                y: 0,
            }),
        })?;
        panel.show_stats(&PanelStats::default())?;
    }
    if session.keepalive_every().is_some() {
        session.keepalive()?;
    }
    exercise_settings(session)?;
    Ok(requested)
}

/// Sets every setting to the value it has, which must not write permanent memory.
fn exercise_settings(session: &mut Session) -> Result<(), DeviceError> {
    let settings = session.read_settings()?;
    let all: Values = settings
        .iter()
        .map(|s| (s.name.clone(), s.value.clone()))
        .collect();
    assert_eq!(all.len(), settings.len(), "names of settings are unique");
    if settings.is_empty() {
        return Ok(());
    }
    for setting in settings.iter().filter(|s| s.stored) {
        let change = Values::from([(setting.name.clone(), setting.value.clone())]);
        let refused = session.start_change(&change, false);
        assert!(
            matches!(refused, Err(DeviceError::Invalid(_))),
            "`{}` was changed without the permission to store",
            setting.name
        );
    }
    let unknown = Values::from([("no-such-setting".into(), String::new())]);
    assert!(session.start_change(&unknown, true).is_err());
    change(session, &all)
}

fn change(session: &mut Session, values: &Values) -> Result<(), DeviceError> {
    session.start_change(values, true)?;
    for _ in 0..1000 {
        if session.change_step()? {
            return Ok(());
        }
    }
    panic!("the change never ends");
}

/// A stored setting is written once, and again after a failure at any point.
fn store(driver: &Driver, fixture: &Fixture, (name, value): (&str, &str)) {
    let values = Values::from([(name.into(), value.into())]);
    let shown = |session: &mut Session| {
        let settings = session.read_settings().expect("the settings are readable");
        let setting = settings.into_iter().find(|s| s.name == name);
        setting.expect("the setting exists").value
    };
    let dir = tempfile::tempdir().unwrap();
    let markers = Markers::new(dir.path()).unwrap();
    let start = |fake: &Fake| {
        let handle = handle(driver, fake, fixture.file);
        let session = Session::start(handle, markers.clone(), roles(fixture.file));
        session.expect("the device starts").0
    };
    let writes = |fake: &Fake| {
        let marks = marks(fixture, &fake.log());
        marks.iter().filter(|m| **m == Mark::Persistent).count()
    };

    let fake = (fixture.device)();
    let mut session = start(&fake);
    assert_ne!(shown(&mut session), value, "the fixture has another value");
    let first = fake.calls();
    change(&mut session, &values).expect("the change works");
    let last = fake.calls();
    let written = writes(&fake);
    assert!(written > 0, "nothing was stored");
    assert_eq!(shown(&mut session), value);
    change(&mut session, &values).expect("the same value again");
    assert_eq!(writes(&fake), written, "the same value was written twice");
    drop(session);
    assert_eq!(shown(&mut start(&fake)), value, "the device forgot it");

    for n in first..last {
        let fake = (fixture.device)().fail_at(n);
        let mut session = start(&fake);
        // The same calls as above.
        shown(&mut session);
        let failed = change(&mut session, &values);
        assert!(failed.is_err(), "the failure of call {n} went unnoticed");
        change(&mut session, &values).expect("the change works after a failure");
        assert_eq!(shown(&mut session), value, "after a failure of call {n}");
    }
}

fn normal_run(driver: &Driver, fixture: &Fixture) -> usize {
    let fake = (fixture.device)();
    let (info, requested) =
        run_with(driver, fixture, fake.clone(), "normal run").expect("the normal run works");
    if driver.cooling {
        // Speed first: nothing about lights may come before every channel runs at 100 percent.
        let marks = marks(fixture, &fake.log());
        let mode = marks.iter().position(|m| *m == Mark::SoftwareMode);
        let next = marks.get(mode.expect("software mode is entered") + 1);
        let Some(Mark::Duties(duties)) = next else {
            panic!("after software mode came {next:?} instead of speeds");
        };
        assert!(
            duties.iter().all(|(_, percent)| *percent == 100),
            "{duties:?}"
        );
        let mut written: Vec<u8> = duties.iter().map(|(id, _)| *id).collect();
        let mut present = info.cooling.clone();
        written.sort_unstable();
        present.sort_unstable();
        assert_eq!(written, present, "the first speeds cover every channel");
        let later = marks.iter().filter_map(|m| match m {
            Mark::Duties(duties) => Some(duties.clone()),
            _ => None,
        });
        let sent: Speeds = later.skip(1).flatten().collect();
        assert_eq!(
            sent, requested,
            "speeds on the wire differ from the request"
        );
    }
    fake.calls()
}

/// One session from open to release. Returns what `init` found and the requested speeds if nothing
/// failed.
fn run_with(driver: &Driver, fixture: &Fixture, fake: Fake, case: &str) -> Option<(Info, Speeds)> {
    let dir = tempfile::tempdir().unwrap();
    let markers = Markers::new(dir.path()).unwrap();
    let handle = handle(driver, &fake, fixture.file);
    assert!(
        fake.log().is_empty(),
        "{case}: opening must not send anything"
    );

    let mut info = None;
    let started = Session::start(handle, markers.clone(), roles(fixture.file));
    let mut before_release = fake.log().len();
    if let Ok((mut session, found)) = started {
        let result = exercise(&mut session, &found);
        before_release = fake.log().len();
        let released = session.release();
        if case == "normal run" {
            result.as_ref().expect("every capability works");
            released.as_ref().expect("release works");
        }
        if let Ok(requested) = result {
            info = Some((found, requested));
        }
        let sent = fake.log().len();
        drop(session);
        if released.is_ok() {
            assert_eq!(fake.log().len(), sent, "{case}: traffic after the release");
        }
    }

    let log = fake.log();
    let marks = marks(fixture, &log);
    assert!(
        !marks.contains(&Mark::Persistent),
        "{case}: permanent write"
    );
    let changed = marks.iter().any(|m| *m != Mark::Release);
    match driver.release {
        ReleaseKind::None | ReleaseKind::Unneeded => {
            assert_eq!(log.len(), before_release, "{case}: no release is declared")
        }
        _ if changed => assert_eq!(marks.last(), Some(&Mark::Release), "{case}: not released"),
        _ => {}
    }
    if changed {
        assert_eq!(
            markers.read("test").unwrap(),
            None,
            "{case}: marker left behind"
        );
    }
    info
}

/// Release must work on a new handle, without `init`, and twice.
fn release_after_a_crash(driver: &Driver, fixture: &Fixture) {
    let fake = (fixture.device)();
    let mut device = open(driver, &fake, fixture.file).unwrap();
    let marker = Marker {
        name: "test".into(),
        node: "x".into(),
        release: driver.release,
        snapshot: device.snapshot().expect("the snapshot is readable"),
    };
    if driver.release == ReleaseKind::Snapshot {
        assert!(
            marker.snapshot.is_some(),
            "the fixture must not start in direct mode"
        );
    }
    for round in 1..=2 {
        let mut handle = handle(driver, &fake, fixture.file);
        handle
            .release(&marker)
            .expect("release works on a new handle");
        let marks = marks(fixture, &fake.log());
        assert!(marks.iter().all(|m| *m == Mark::Release), "{marks:?}");
        if !matches!(driver.release, ReleaseKind::None | ReleaseKind::Unneeded) {
            assert!(marks.len() >= round, "release {round} sent nothing");
        }
    }
}

/// Empty, short and random replies may give errors, but no panic and no permanent write.
fn bad_replies(driver: &Driver, fixture: &Fixture) {
    for seed in 0..32_u32 {
        let mut random = seed;
        let good = (fixture.device)();
        let fake = Fake::model(move |request| {
            let answer = good.ask(request)?;
            let keep = if seed < 8 {
                seed as usize
            } else {
                answer.len()
            };
            let spoil = |b: u8| {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                if seed >= 8 { (random >> 24) as u8 } else { b }
            };
            Some(answer.into_iter().take(keep).map(spoil).collect())
        });
        let dir = tempfile::tempdir().unwrap();
        let markers = Markers::new(dir.path()).unwrap();
        let handle = handle(driver, &fake, fixture.file);
        if let Ok((mut session, info)) = Session::start(handle, markers, roles(fixture.file)) {
            let _ = exercise(&mut session, &info);
        }
        let marks = marks(fixture, &fake.log());
        assert!(
            !marks.contains(&Mark::Persistent),
            "permanent write, seed {seed}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::toy;

    #[test]
    fn a_correct_driver_passes() {
        run(&toy::DRIVER, vec![toy::fixture()]);
    }

    #[test]
    #[should_panic(expected = "instead of speeds")]
    fn lights_before_speeds_are_noticed() {
        run(&toy::LIGHTS_FIRST, vec![toy::fixture()]);
    }

    #[test]
    #[should_panic(expected = "differ from the request")]
    fn wrong_speeds_are_noticed() {
        run(&toy::WRONG_SPEED, vec![toy::fixture()]);
    }

    #[test]
    #[should_panic(expected = "not released")]
    fn a_missing_release_is_noticed() {
        run(&toy::NO_RELEASE, vec![toy::fixture()]);
    }

    #[test]
    #[should_panic(expected = "needs fixtures")]
    fn a_driver_cannot_skip_the_suite() {
        run(&toy::DRIVER, vec![]);
    }

    #[test]
    #[should_panic(expected = "must declare ReleaseKind::Command")]
    fn cooling_without_a_way_back_is_refused() {
        let driver = Driver {
            release: ReleaseKind::None,
            ..toy::DRIVER
        };
        let _ = driver.validated();
    }
}
