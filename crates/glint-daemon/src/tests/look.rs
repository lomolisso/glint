//! Looks and frames, from the request to the device.

use std::collections::HashSet;
use std::fs;
use std::time::{Duration, Instant};

use glint_client::types::{
    Direction, Gauge, Light, Look, Orbit, Overlay, Panel, Screen, Segment, SensorRef, State,
};
use glint_core::device::Picture;
use glint_core::{Area, Rgb};

use super::rig::{Bench, Rig};
use crate::lights::Lights;
use crate::look::User;
use crate::mailbox::Mode;
use crate::panels::{self, Panels};

fn light(effect: &str, colors: &[&str], order: &[(&str, &str)]) -> Light {
    Light {
        effect: effect.into(),
        colors: colors.iter().map(|c| c.to_string()).collect(),
        speed: None,
        brightness: None,
        sensor: None,
        direction: None,
        stops: vec![],
        order: order
            .iter()
            .map(|(device, zone)| Segment {
                device: device.to_string(),
                zone: zone.to_string(),
                leds: None,
            })
            .collect(),
    }
}

fn lights(light: Light) -> Look {
    Look {
        lights: vec![light],
        screens: vec![],
        panels: vec![],
    }
}

fn picture(path: &str) -> Look {
    Look {
        lights: vec![],
        screens: vec![Screen {
            device: "toy-screen".into(),
            picture: Some(path.into()),
            brightness: Some(40),
            rotation: Some(90),
            orbit: None,
            gauges: vec![],
        }],
        panels: vec![],
    }
}

/// A 1x1 PNG of `#ff0000`.
const RED_DOT: &[u8] = include_bytes!("red.png");

fn started(rig: &Rig) -> (Bench, Lights) {
    let mut bench = rig.bench();
    bench.settle();
    let lights = Lights::new(bench.shared.clone());
    (bench, lights)
}

fn paint(bench: &mut Bench, lights: &mut Lights) {
    bench.now += Duration::from_millis(100);
    lights.paint(bench.now);
    bench.settle();
}

#[test]
fn a_look_lights_what_it_names_and_darkens_the_rest() {
    let rig = Rig::new(&["toy-hub", "toy-light", "toy-card"]);
    let (mut bench, mut lights_loop) = started(&rig);
    rig.hardware("toy-card").leds = vec![9];
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-light").leds, [64; 3], "a first light");
    assert_eq!(rig.hardware("toy-hub").leds, [64; 9]);
    assert_eq!(rig.hardware("toy-card").leds, [9], "keeps its own");

    let order = [("toy-hub", "fan"), ("missing", "zone")];
    let look = lights(light("static", &["#010203"], &order));
    bench
        .shared
        .scene
        .set(look.clone(), &bench.shared.board)
        .unwrap();
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-hub").leds, [0, 0, 0, 0, 0, 0, 1, 2, 3]);
    assert_eq!(rig.hardware("toy-light").leds, [0, 0, 0]);
    assert_eq!(
        rig.hardware("toy-card").leds,
        [9],
        "a risk is not worth darkness"
    );
    assert_eq!(bench.shared.scene.look(), look);

    // It is back after a restart.
    let next = rig.bench();
    next.shared.scene.restore(&next.shared.board);
    assert_eq!(next.shared.scene.look(), look);
}

#[test]
fn a_flow_can_go_over_the_rows_of_a_device() {
    let rig = Rig::new(&["toy-hub"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let mut shown = |direction, zone| {
        let mut flow = light("flow", &[], &[("toy-hub", zone)]);
        flow.direction = Some(direction);
        shared.scene.set(lights(flow), &shared.board)?;
        paint(&mut bench, &mut lights_loop);
        let leds = rig.hardware("toy-hub").leds.clone();
        Ok::<_, String>((leds[..3].to_vec(), leds[3..6].to_vec()))
    };
    let (top, bottom) = shown(Direction::Right, "ring").unwrap();
    assert_eq!(top, bottom, "one column");
    let (top, bottom) = shown(Direction::Down, "ring").unwrap();
    assert!(top[0] > 200 && bottom[2] > 200, "{top:?} {bottom:?}");
    let error = shown(Direction::Down, "fan").unwrap_err();
    assert!(error.contains("does not say where"), "{error}");
}

#[test]
fn lights_that_do_not_move_let_the_thread_sleep() {
    let rig = Rig::new(&["toy-light"]);
    let (bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let order = [("toy-light", "light")];
    let mut pause = |effect, colors: &[&str]| {
        let look = lights(light(effect, colors, &order));
        shared.scene.set(look, &shared.board).unwrap();
        lights_loop.paint(bench.now) - bench.now
    };
    assert!(pause("static", &["#010203"]) > Duration::from_millis(400));
    assert!(pause("rainbow", &[]) < Duration::from_millis(40));
}

#[test]
fn frames_from_a_client_end_with_it() {
    let rig = Rig::new(&["toy-light"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let order = [("toy-light", "light")];
    let look = lights(light("static", &["#010203"], &order));
    shared.scene.set(look.clone(), &shared.board).unwrap();
    for (end, what) in [("close", "connection"), ("look", "new look")] {
        shared
            .scene
            .set_frame(7, "toy-light", vec![Rgb::new(5, 5, 5)]);
        paint(&mut bench, &mut lights_loop);
        assert_eq!(rig.hardware("toy-light").leds, [5, 5, 5]);
        match end {
            "close" => shared.scene.end_connection(7),
            _ => shared.scene.set(look.clone(), &shared.board).unwrap(),
        }
        paint(&mut bench, &mut lights_loop);
        assert_eq!(rig.hardware("toy-light").leds, [1, 2, 3], "{what}");
    }
}

#[test]
fn a_failed_sensor_shows_the_hottest_color() {
    let rig = Rig::new(&["toy-hub", "toy-light"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let mut heat = light("liquid-temperature", &[], &[("toy-light", "light")]);
    heat.sensor = Some(SensorRef {
        device: "toy-hub".into(),
        sensor: "coolant".into(),
    });
    let board = &bench.shared.board;
    bench.shared.scene.set(lights(heat.clone()), board).unwrap();
    paint(&mut bench, &mut lights_loop);
    let shown = rig.hardware("toy-light").leds.clone();
    assert!(shown[0] < 255 && shown[1] > 0, "between: {shown:?}");
    rig.hardware("toy-hub").celsius = 0;
    bench.pass(Duration::from_secs(2));
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-light").leds, [255, 0, 0]);

    heat.sensor.as_mut().unwrap().sensor = "nothing".into();
    let board = &bench.shared.board;
    let error = bench.shared.scene.set(lights(heat), board).unwrap_err();
    assert!(error.contains("no sensor `nothing`"), "{error}");
}

#[test]
fn pictures_are_copied_and_shown() {
    let rig = Rig::new(&["toy-screen"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let file = rig.path("dot.png");
    fs::write(&file, RED_DOT).unwrap();
    let look = picture(&file.to_string_lossy());
    bench.shared.scene.set(look, &bench.shared.board).unwrap();
    fs::remove_file(&file).unwrap();
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").settings, [40, 1]);
    assert_eq!(rig.hardware("toy-screen").pictures, [255]);
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").pictures.len(), 1);
    bench.now += Duration::from_secs(1);
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").pictures.len(), 2, "shown again");

    // The next run finds the copy, and an empty look removes it.
    let copies = || fs::read_dir(rig.path("state/pictures")).unwrap().count();
    assert_eq!(copies(), 1);
    let (mut next, mut lights_loop) = started(&rig);
    next.shared.scene.restore(&next.shared.board);
    paint(&mut next, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").pictures.len(), 3);
    let board = &next.shared.board;
    next.shared.scene.set(Look::default(), board).unwrap();
    assert_eq!(copies(), 0);
}

#[test]
fn a_screen_that_leaves_the_look_shows_its_own_picture() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let mut brighter = gauges(vec![gauge("cpu-load")]);
    brighter.screens[0].brightness = Some(90);
    for look in [gauges(vec![gauge("cpu-load")]), brighter] {
        shared.scene.set(look, &shared.board).unwrap();
        paint(&mut bench, &mut lights_loop);
    }
    assert_eq!(rig.hardware("toy-screen").hidden, 0);
    assert_eq!(rig.hardware("toy-screen").settings, [90, 1]);

    let plain = lights(light("static", &["#010203"], &[("toy-hub", "ring")]));
    shared.scene.set(plain, &shared.board).unwrap();
    for _ in 0..30 {
        paint(&mut bench, &mut lights_loop);
    }
    assert_eq!(rig.hardware("toy-screen").hidden, 1);
    let shown = rig.hardware("toy-screen").pictures.len();
    assert_eq!(shown, 2, "nothing after it");

    // The way back also resets brightness and rotation, so both are sent again.
    rig.hardware("toy-screen").settings.clear();
    let again = gauges(vec![gauge("cpu-load")]);
    shared.scene.set(again, &shared.board).unwrap();
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").settings, [40, 1]);
    assert_eq!(rig.hardware("toy-screen").pictures.len(), 3);
}

fn gauges(gauges: Vec<Gauge>) -> Look {
    let mut look = picture("");
    look.screens[0].picture = None;
    look.screens[0].gauges = gauges;
    look
}

fn gauge(value: &str) -> Gauge {
    Gauge {
        value: value.into(),
        ..Gauge::default()
    }
}

/// The made-up screen keeps the first byte of a picture: the red of a corner, which the ring barely
/// touches.
#[test]
fn gauges_are_shown_with_and_without_a_picture() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let mut coolant = gauge("liquid-temperature");
    coolant.sensor = Some(SensorRef {
        device: "toy-hub".into(),
        sensor: "coolant".into(),
    });
    let mut look = gauges(vec![coolant, gauge("cpu-load")]);
    let shared = bench.shared.clone();
    shared.scene.set(look.clone(), &shared.board).unwrap();
    paint(&mut bench, &mut lights_loop);
    let dark = rig.hardware("toy-screen").pictures.clone();
    assert!(dark.len() == 1 && dark[0] < 64, "over black: {dark:?}");
    bench.now += Duration::from_secs(1);
    paint(&mut bench, &mut lights_loop);
    assert_eq!(
        rig.hardware("toy-screen").pictures.len(),
        2,
        "once a second"
    );
    let copies = rig.path("state/pictures");
    assert!(fs::read_dir(copies).map_or(0, Iterator::count) == 0);

    let file = rig.path("dot.png");
    fs::write(&file, RED_DOT).unwrap();
    look.screens[0].picture = Some(file.to_string_lossy().into());
    shared.scene.set(look, &shared.board).unwrap();
    paint(&mut bench, &mut lights_loop);
    let red = rig.hardware("toy-screen").pictures[2];
    assert!(red > 128, "over the picture: {red}");

    let mut next = rig.bench();
    next.settle();
    next.shared.scene.restore(&next.shared.board);
    assert_eq!(next.shared.scene.look().screens[0].gauges.len(), 2);
}

#[test]
fn an_orbit_moves_with_every_frame() {
    let rig = Rig::new(&["toy-screen"]);
    let (mut bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let mut look = gauges(vec![gauge("cpu-load")]);
    let orbit = |speed| Orbit {
        colors: vec!["#ff0000".into(), "#0000ff".into()],
        speed: Some(speed),
    };
    look.screens[0].orbit = Some(orbit(0));
    let error = shared.scene.set(look.clone(), &shared.board).unwrap_err();
    assert!(error.contains("1 to 3600"), "{error}");
    look.screens[0].orbit = Some(orbit(8));
    shared.scene.set(look.clone(), &shared.board).unwrap();
    for shown in 1..=3 {
        paint(&mut bench, &mut lights_loop);
        assert_eq!(rig.hardware("toy-screen").pictures.len(), shown);
    }
    look.screens[0].gauges.clear();
    shared.scene.set(look, &shared.board).unwrap();
    paint(&mut bench, &mut lights_loop);
    assert_eq!(rig.hardware("toy-screen").pictures.len(), 4);
}

/// The screen can then show every round but the first one from its memory.
#[test]
fn an_orbit_comes_back_with_every_round() {
    let rig = Rig::new(&["toy-screen"]);
    let (bench, mut lights_loop) = started(&rig);
    let shared = bench.shared.clone();
    let mut look = gauges(vec![gauge("liquid-temperature")]);
    look.screens[0].orbit = Some(Orbit {
        colors: vec!["#ff0000".into(), "#0000ff".into()],
        speed: Some(2),
    });
    shared.scene.set(look, &shared.board).unwrap();
    let mailbox = shared.board.get("toy-screen").unwrap().mailbox.unwrap();
    let mut now = Instant::now();
    let mut pictures = Vec::new();
    while pictures.len() < 180 {
        now = lights_loop.paint(now);
        if let Some(Some(picture)) = mailbox.take().1.pictures.remove("toy-screen") {
            pictures.push(picture.canvas);
        }
    }
    let round: HashSet<_> = pictures.iter().map(|c| c.key().unwrap()).collect();
    assert_eq!(round.len(), 61, "2 seconds, no step left out");
    for (a, b) in pictures.iter().zip(&pictures[61..]) {
        assert_eq!(a.key(), b.key());
        let all = Area::all(a.size);
        assert!(a.draw(all) == b.draw(all));
    }
}

#[test]
fn mistakes_in_gauges_are_errors() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let (bench, _) = started(&rig);
    let with = |change: &dyn Fn(&mut Gauge), value| {
        let mut wrong = gauge(value);
        change(&mut wrong);
        gauges(vec![wrong])
    };
    let sensor = |g: &mut Gauge| {
        g.sensor = Some(SensorRef {
            device: "toy-hub".into(),
            sensor: "nothing".into(),
        });
    };
    for (look, problem) in [
        (gauges(vec![]), "a picture, gauges or an orbit"),
        (gauges(vec![gauge("cpu-load"); 3]), "room for 2"),
        (gauges(vec![gauge("mood")]), "cannot show `mood`"),
        (with(&sensor, "cpu-load"), "takes no sensor"),
        (with(&sensor, "liquid-temperature"), "no sensor `nothing`"),
        (with(&|g| g.max = Some(0), "cpu-load"), "at least 1"),
        (with(&|g| g.label = Some("x".repeat(17)), "cpu-load"), "16"),
        (
            with(&|g| g.text = Some("red".into()), "cpu-load"),
            "not a color",
        ),
    ] {
        let error = bench
            .shared
            .scene
            .set(look, &bench.shared.board)
            .unwrap_err();
        assert!(error.contains(problem), "{problem}: {error}");
    }
}

#[cfg(unix)]
fn fifo(rig: &Rig) -> std::path::PathBuf {
    let pipe = rig.path("pipe");
    nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRWXU).unwrap();
    pipe
}

#[test]
fn mistakes_change_nothing() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let (bench, _) = started(&rig);
    let scene = &bench.shared.scene;
    let good = lights(light("static", &["#010203"], &[("toy-hub", "ring")]));
    scene.set(good.clone(), &bench.shared.board).unwrap();

    fs::write(rig.path("secret"), "password").unwrap();
    let mut no_screen = picture("/x");
    let dot = rig.path("dot.png");
    fs::write(&dot, RED_DOT).unwrap();
    no_screen.screens[0].picture = Some(dot.to_string_lossy().into());
    no_screen.screens[0].device = "toy-hub".into();
    let mut sensor = light("static", &[], &[]);
    sensor.sensor = Some(SensorRef {
        device: "toy-hub".into(),
        sensor: "coolant".into(),
    });
    let mut direction = light("rainbow", &[], &[]);
    direction.direction = Some(Direction::Up);
    #[cfg_attr(windows, expect(unused_mut, reason = "more cases follow on Linux"))]
    let mut cases = vec![
        (lights(light("nope", &[], &[])), "unknown name"),
        (lights(light("static", &["red"], &[])), "not a color"),
        (
            lights(light("static", &[], &[("toy-hub", "nope")])),
            "no such zone",
        ),
        (lights(sensor), "takes no sensor"),
        (lights(direction), "takes no direction"),
        (no_screen, "no screen"),
        (picture("relative.png"), "absolute"),
        (
            picture(&rig.path("secret").to_string_lossy()),
            "secret: The image format",
        ),
    ];
    #[cfg(unix)]
    cases.extend([
        (picture(&rig.dir.path().to_string_lossy()), "regular file"),
        (picture(&fifo(&rig).to_string_lossy()), "regular file"),
        (picture("/nonexistent.png"), "No such file"),
    ]);
    for (look, problem) in cases {
        let error = scene.set(look, &bench.shared.board).unwrap_err();
        assert!(error.contains(problem), "{problem}: {error}");
        assert!(!error.contains("password"), "{error}");
        assert_eq!(scene.look(), good);
    }
    let pictures = fs::read_dir(rig.path("state/pictures")).unwrap();
    assert_eq!(pictures.count(), 0, "no copy is left");
}

fn values(panel: Panel) -> Look {
    Look {
        lights: vec![],
        screens: vec![],
        panels: vec![panel],
    }
}

fn panel() -> Panel {
    Panel {
        device: "toy-panel".into(),
        ..Panel::default()
    }
}

#[cfg(unix)]
#[test]
fn a_panel_gets_the_values_of_its_card() {
    use glint_core::device::PanelStats;

    let rig = Rig::new(&["toy-panel"]);
    rig.insert_card("toy-panel");
    let (mut bench, _) = started(&rig);
    let shared = bench.shared.clone();
    let mut panels = Panels::new(shared.clone());
    let mut step = |bench: &mut Bench| {
        panels.step();
        bench.settle();
    };
    let calls = rig.calls("toy-panel");
    step(&mut bench);
    assert_eq!(rig.calls("toy-panel"), calls, "nothing without a look");

    let read = |temperature| {
        Ok(PanelStats {
            temperature,
            ..PanelStats::default()
        })
    };
    *rig.card.lock().unwrap() = read(41);
    shared.scene.set(values(panel()), &shared.board).unwrap();
    step(&mut bench);
    let all_but_frames = [1, 1, 5, 1, 1, 1, 1, 1, 1, 0, 1];
    assert_eq!(rig.hardware("toy-panel").panel, all_but_frames);
    *rig.card.lock().unwrap() = read(42);
    step(&mut bench);
    *rig.card.lock().unwrap() = Err("no driver".into());
    step(&mut bench);
    assert_eq!(
        rig.hardware("toy-panel").stats,
        [41, 42, 0],
        "no old values"
    );

    let off = Panel {
        layout: Some(7),
        values: Some(vec!["power".into()]),
        interval: Some(2),
        on: Some(false),
        ..panel()
    };
    shared.scene.set(values(off), &shared.board).unwrap();
    step(&mut bench);
    step(&mut bench);
    let hardware = rig.hardware("toy-panel");
    assert_eq!(hardware.panel, [0, 7, 2, 0, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(hardware.stats.len(), 3, "a dark panel needs no values");
}

#[cfg(unix)]
#[test]
fn a_stored_picture_needs_no_values_also_after_a_restart() {
    let rig = Rig::new(&["toy-panel"]);
    rig.insert_card("toy-panel");
    let (bench, _) = started(&rig);
    let picture = Panel {
        layout: Some(6),
        ..panel()
    };
    let shared = bench.shared.clone();
    shared.scene.set(values(picture), &shared.board).unwrap();
    drop(bench);

    // The look is back before the panel runs.
    let mut next = rig.bench();
    let shared = next.shared.clone();
    shared.scene.restore(&shared.board);
    let mut panels = Panels::new(shared);
    next.settle();
    for _ in 0..3 {
        panels.step();
        next.settle();
    }
    let hardware = rig.hardware("toy-panel");
    assert_eq!(hardware.panel, [1, 6, 5, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(hardware.stats.is_empty(), "nobody would see them");
}

#[cfg(unix)]
#[test]
fn a_failed_panel_is_left_alone() {
    let mut rig = Rig::new(&["toy-panel"]);
    rig.insert_card("toy-panel");
    let (mut bench, _) = started(&rig);
    let shared = bench.shared.clone();
    shared.scene.set(values(panel()), &shared.board).unwrap();
    let mut panels = Panels::new(shared);
    panels.step();
    rig.unplug("toy-panel");
    bench.settle();
    assert_eq!(bench.state("toy-panel"), State::Failed);
    rig.plug("toy-panel", "/fake/toy-panel");
    let calls = rig.calls("toy-panel");
    for _ in 0..5 {
        panels.step();
        bench.pass(Duration::from_secs(1));
    }
    assert_eq!(rig.calls("toy-panel"), calls);
}

#[test]
fn mistakes_in_a_panel_are_errors() {
    let rig = Rig::new(&["toy-panel", "toy-light"]);
    let (bench, _) = started(&rig);
    let wrong = |change: fn(&mut Panel)| {
        let mut panel = panel();
        change(&mut panel);
        let result = bench.shared.scene.set(values(panel), &bench.shared.board);
        result.unwrap_err()
    };
    for (error, problem) in [
        (wrong(|p| p.layout = Some(4)), "use one of [1, 6, 7]"),
        (wrong(|p| p.interval = Some(0)), "at least 1 second"),
        (
            wrong(|p| p.values = Some(vec!["frame-rate".into()])),
            "cannot read the frame rate",
        ),
        (
            wrong(|p| p.values = Some(vec!["speed".into()])),
            "not a value of a panel",
        ),
        (wrong(|p| p.device = "toy-light".into()), "has no panel"),
    ] {
        assert!(error.contains(problem), "{error}");
    }
    let twice = Look {
        panels: vec![panel(), panel()],
        ..Look::default()
    };
    let error = bench.shared.scene.set(twice, &bench.shared.board);
    assert!(error.unwrap_err().contains("twice"));
}

#[cfg(unix)]
#[test]
fn a_picture_is_stored_while_values_wait() {
    let rig = Rig::new(&["toy-panel", "toy-light"]);
    rig.insert_card("toy-panel");
    let (mut bench, _) = started(&rig);
    let shared = bench.shared.clone();
    let mut feed = Panels::new(shared.clone());
    shared.scene.set(values(panel()), &shared.board).unwrap();
    feed.step();
    bench.settle();
    let shown = rig.hardware("toy-panel").stats.len();

    let picture = rig.path("red.png");
    fs::write(&picture, RED_DOT).unwrap();
    let store = |device: &str, file: &str| {
        let path = rig.path(file);
        panels::store(&shared, User::me(), device, path.to_str().unwrap())
    };
    fs::write(rig.path("text"), "no picture").unwrap();
    for (device, file, problem) in [
        ("toy-light", "red.png", "stores no pictures"),
        ("missing", "red.png", "not running"),
        ("toy-panel", "missing", "No such file"),
        ("toy-panel", "text", "text: "),
    ] {
        let error = store(device, file).unwrap_err();
        assert!(error.contains(problem), "{error}");
    }
    assert_eq!(bench.status("toy-panel").storing, None);

    store("toy-panel", "red.png").unwrap();
    assert_eq!(bench.status("toy-panel").storing, Some(0));
    assert!(
        store("toy-panel", "red.png")
            .unwrap_err()
            .contains("already")
    );
    rig.hardware("toy-panel").panel.clear();
    feed.step();
    bench.settle();
    assert_eq!(rig.hardware("toy-panel").stored, [255]);
    assert_eq!(rig.hardware("toy-panel").stats.len(), shown);
    assert_eq!(bench.status("toy-panel").storing, Some(50));
    bench.pass(Duration::from_secs(2));
    let status = bench.status("toy-panel");
    assert_eq!((status.storing, status.error), (None, None));
    let hardware = rig.hardware("toy-panel");
    assert!(!hardware.panel.is_empty(), "the look is back");
    assert_eq!(hardware.stats.len(), shown + 1);
}

#[test]
fn lights_on_the_bus_wait_while_a_picture_is_stored() {
    let rig = Rig::new(&["toy-panel", "toy-light"]);
    let (mut bench, _) = started(&rig);
    fs::write(rig.path("red.png"), RED_DOT).unwrap();
    let path = rig.path("red.png");
    let store = panels::store(
        &bench.shared,
        User::me(),
        "toy-panel",
        path.to_str().unwrap(),
    );
    store.unwrap();
    bench.settle();
    assert_eq!(bench.status("toy-panel").storing, Some(50));

    let leds = rig.hardware("toy-light").leds.len();
    let frame = vec![Rgb::new(9, 9, 9); bench.status("toy-light").zones[0].leds as usize];
    bench.mailbox.post_frame("toy-light", frame.clone());
    bench.settle();
    assert_eq!(rig.hardware("toy-light").leds.len(), leds);

    bench.pass(Duration::from_secs(2));
    assert_eq!(bench.status("toy-panel").storing, None);
    bench.mailbox.post_frame("toy-light", frame);
    bench.settle();
    assert_ne!(rig.hardware("toy-light").leds.len(), leds);
}

#[test]
fn lights_on_the_bus_go_on_after_a_panel_is_disabled_while_it_stores() {
    let rig = Rig::new(&["toy-panel", "toy-light"]);
    let (mut bench, _) = started(&rig);
    let picture = rig.path("red.png");
    fs::write(&picture, RED_DOT).unwrap();
    let path = picture.to_str().unwrap();
    panels::store(&bench.shared, User::me(), "toy-panel", path).unwrap();
    bench.settle();
    assert_eq!(bench.status("toy-panel").storing, Some(50));

    rig.configure("[devices.toy-panel]\nenabled = false\n[devices.toy-light]\nenabled = true");
    bench.shared.reload().unwrap();
    bench.pass(Duration::from_secs(1));
    assert_eq!(bench.state("toy-panel"), State::Disabled);
    let frame = vec![Rgb::new(9, 9, 9); bench.status("toy-light").zones[0].leds as usize];
    bench.mailbox.post_frame("toy-light", frame);
    bench.settle();
    assert_eq!(rig.hardware("toy-light").leds.first(), Some(&9));
}

#[test]
fn a_picture_that_fails_is_reported() {
    let rig = Rig::new(&["toy-panel"]);
    let (mut bench, _) = started(&rig);
    let picture = rig.path("red.png");
    fs::write(&picture, RED_DOT).unwrap();
    let path = picture.to_str().unwrap();
    panels::store(&bench.shared, User::me(), "toy-panel", path).unwrap();
    rig.unplug("toy-panel");
    bench.settle();
    let status = bench.status("toy-panel");
    assert_eq!((status.state, status.storing), (State::Failed, None));
    assert!(status.error.is_some());
}

#[test]
fn a_picture_interrupted_by_sleep_stays_reported() {
    let rig = Rig::new(&["toy-panel"]);
    let (mut bench, _) = started(&rig);
    let picture = rig.path("red.png");
    fs::write(&picture, RED_DOT).unwrap();
    let path = picture.to_str().unwrap();
    let store = |bench: &Bench| panels::store(&bench.shared, User::me(), "toy-panel", path);
    store(&bench).unwrap();
    bench.settle();
    assert_eq!(bench.status("toy-panel").storing, Some(50));

    bench.mailbox.set_mode(Mode::Released);
    bench.settle();
    bench.mailbox.set_mode(Mode::Run);
    bench.settle();
    let status = bench.status("toy-panel");
    assert_eq!((status.state, status.storing), (State::Running, None));
    assert!(status.error.unwrap().contains("incomplete"));

    store(&bench).unwrap();
    bench.settle();
    bench.pass(Duration::from_secs(2));
    let status = bench.status("toy-panel");
    assert_eq!((status.storing, status.error), (None, None));
}

#[test]
fn a_stored_picture_is_shown_without_values() {
    let rig = Rig::new(&["toy-panel"]);
    let (mut bench, _) = started(&rig);
    let shared = bench.shared.clone();
    let mut feed = Panels::new(shared.clone());
    let picture = Panel {
        layout: Some(6),
        ..panel()
    };
    shared.scene.set(values(picture), &shared.board).unwrap();
    feed.step();
    bench.settle();
    let plain = [1, 6, 5, 0, 0, 0, 0, 0, 0, 0, 0];
    assert_eq!(rig.hardware("toy-panel").panel, plain);
    assert!(rig.hardware("toy-panel").stats.is_empty());
}

/// Reads the card of this computer, and changes nothing on it.
#[test]
#[ignore = "needs an NVIDIA card"]
fn a_real_card_can_be_read() {
    let card = std::env::var("GLINT_TEST_CARD").unwrap_or(super::rig::CARD.into());
    let stats = crate::panels::Cards::default().read(&card).unwrap();
    println!("{stats:?}");
    assert!(stats.temperature > 0 && stats.watts > 0);
}

#[test]
fn layouts_take_turns_and_values_lie_over_the_animation() {
    let rig = Rig::new(&["toy-panel"]);
    let (mut bench, _) = started(&rig);
    let shared = bench.shared.clone();
    let over = |x| Overlay {
        color: Some("#ff0000".into()),
        x: Some(x),
        y: None,
    };
    let plain = panel();
    let set = |panel: Panel| shared.scene.set(values(panel), &shared.board);
    let wrong = |change: fn(&mut Panel)| {
        let mut panel = plain.clone();
        change(&mut panel);
        set(panel).unwrap_err()
    };
    for (error, problem) in [
        (wrong(|p| p.cycle = Some(vec![1])), "2 to 7"),
        (wrong(|p| p.cycle = Some(vec![1, 1])), "2 to 7"),
        (wrong(|p| p.cycle = Some(vec![1, 0])), "2 to 7"),
        (wrong(|p| p.cycle = Some(vec![1, 9])), "no layout 9"),
        (wrong(|p| p.cycle_interval = Some(5)), "needs `cycle`"),
        (
            wrong(|p| (p.cycle, p.layout) = (Some(vec![1, 6]), Some(1))),
            "not both",
        ),
        (
            wrong(|p| (p.cycle, p.cycle_interval) = (Some(vec![1, 6]), Some(0))),
            "at least 1",
        ),
        (
            wrong(|p| p.overlay = Some(Overlay::default())),
            "no stored picture",
        ),
    ] {
        assert!(error.contains(problem), "{error}");
    }
    let animation = |x| Panel {
        layout: Some(6),
        overlay: Some(over(x)),
        ..panel()
    };
    assert!(set(animation(4)).unwrap_err().contains("inside of 4x4"));
    let inside = Panel {
        overlay: Some(Overlay {
            y: Some(3),
            ..over(3)
        }),
        ..animation(3)
    };
    set(inside).unwrap();
    set(Panel {
        cycle: Some(vec![1, 6]),
        ..plain.clone()
    })
    .unwrap();
    bench.settle();
    assert_eq!(bench.status("toy-panel").error, None);
}
