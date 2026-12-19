//! Checks that every driver must pass, run over the whole registry.

use std::path::Path;

use super::Fake;
use crate::device::{Device, Driver, Info, Open, PanelStats, ReleaseKind, ScreenSettings};
use crate::error::DeviceError;
use crate::recording::Transfer;
use crate::session::{Marker, Markers, Session, release};
use crate::types::{Duty, Frame, Rgb};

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
    /// Writes flash or other permanent memory. Must never happen.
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

/// Uses every capability once.
fn exercise(device: &mut dyn Device, info: &Info) -> Result<(), DeviceError> {
    if let Some(cooling) = device.cooling() {
        let duties: Vec<_> = info.cooling.iter().map(|id| Duty::full(*id)).collect();
        cooling.set_duties(&duties)?;
        cooling.speeds()?;
    }
    if let Some(sensors) = device.sensors() {
        sensors.temperatures()?;
    }
    if let Some(lighting) = device.lighting() {
        let leds = info.zones.iter().map(|z| z.leds).sum();
        lighting.set_leds(&vec![Rgb::new(255, 0, 0); leds])?;
        lighting.set_leds(&vec![Rgb::BLACK; leds])?;
        assert!(
            lighting.set_leds(&vec![Rgb::BLACK; leds + 1]).is_err(),
            "a frame of the wrong size must be refused"
        );
    }
    if let Some(screen) = device.screen() {
        let (width, height) = info.screen.expect("a screen reports its size");
        screen.configure(ScreenSettings {
            brightness: 100,
            rotation: 0,
        })?;
        screen.show(&Frame::solid(width, height, Rgb::BLACK))?;
    }
    if let Some(panel) = device.panel() {
        panel.show_stats(&PanelStats::default())?;
    }
    if device.keepalive_every().is_some() {
        device.keepalive()?;
    }
    Ok(())
}

fn normal_run(driver: &Driver, fixture: &Fixture) -> usize {
    let fake = (fixture.device)();
    let info = run_with(driver, fixture, fake.clone(), "normal run").expect("the normal run works");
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
    }
    fake.calls()
}

/// One session from open to release. Returns what `init` found if nothing failed.
fn run_with(driver: &Driver, fixture: &Fixture, fake: Fake, case: &str) -> Option<Info> {
    let dir = tempfile::tempdir().unwrap();
    let markers = Markers::new(dir.path()).unwrap();
    let device = open(driver, &fake, fixture.file).expect("the device opens");
    assert!(
        fake.log().is_empty(),
        "{case}: opening must not send anything"
    );

    let mut info = None;
    let started = Session::start("test", Path::new("x"), driver, device, markers.clone());
    let mut before_release = fake.log().len();
    if let Ok((mut session, found)) = started {
        assert_eq!(session.device().cooling().is_some(), driver.cooling);
        let result = exercise(session.device(), &found);
        before_release = fake.log().len();
        let released = session.release();
        if case == "normal run" {
            result.as_ref().expect("every capability works");
            released.as_ref().expect("release works");
        }
        if result.is_ok() {
            info = Some(found);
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
        ReleaseKind::None => {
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
        let mut device = open(driver, &fake, fixture.file).unwrap();
        release(device.as_mut(), &marker).expect("release works on a new handle");
        let marks = marks(fixture, &fake.log());
        assert!(marks.iter().all(|m| *m == Mark::Release), "{marks:?}");
        if driver.release != ReleaseKind::None {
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
        let device = open(driver, &fake, fixture.file).unwrap();
        if let Ok((mut session, info)) =
            Session::start("test", Path::new("x"), driver, device, markers)
        {
            let _ = exercise(session.device(), &info);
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
