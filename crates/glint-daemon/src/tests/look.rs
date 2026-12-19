//! Looks and frames, from the request to the device.

use std::fs;
use std::time::Duration;

use glint_client::types::{Light, Look, Screen, Segment, SensorRef};
use glint_core::Rgb;

use super::rig::{Bench, Rig};
use crate::lights::Lights;

fn light(effect: &str, colors: &[&str], order: &[(&str, &str)]) -> Light {
    Light {
        effect: effect.into(),
        colors: colors.iter().map(|c| c.to_string()).collect(),
        speed: None,
        brightness: None,
        sensor: None,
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
    }
}

fn picture(path: &str) -> Look {
    Look {
        lights: vec![],
        screens: vec![Screen {
            device: "toy-screen".into(),
            picture: path.into(),
            brightness: Some(40),
            rotation: Some(90),
        }],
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
    assert_eq!(bench.shared.scene.look(), look);

    // It is back after a restart.
    let next = rig.bench();
    next.shared.scene.restore(&next.shared.board);
    assert_eq!(next.shared.scene.look(), look);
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
fn mistakes_change_nothing() {
    let rig = Rig::new(&["toy-hub", "toy-screen"]);
    let (bench, _) = started(&rig);
    let scene = &bench.shared.scene;
    let good = lights(light("static", &["#010203"], &[("toy-hub", "ring")]));
    scene.set(good.clone(), &bench.shared.board).unwrap();

    fs::write(rig.path("secret"), "password").unwrap();
    let pipe = rig.path("pipe");
    nix::unistd::mkfifo(&pipe, nix::sys::stat::Mode::S_IRWXU).unwrap();
    let mut no_screen = picture("/x");
    let dot = rig.path("dot.png");
    fs::write(&dot, RED_DOT).unwrap();
    no_screen.screens[0].picture = dot.to_string_lossy().into();
    no_screen.screens[0].device = "toy-hub".into();
    let mut sensor = light("static", &[], &[]);
    sensor.sensor = Some(SensorRef {
        device: "toy-hub".into(),
        sensor: "coolant".into(),
    });
    for (look, problem) in [
        (lights(light("nope", &[], &[])), "unknown name"),
        (lights(light("static", &["red"], &[])), "not a color"),
        (
            lights(light("static", &[], &[("toy-hub", "nope")])),
            "no such zone",
        ),
        (lights(sensor), "takes no sensor"),
        (no_screen, "no screen"),
        (picture("relative.png"), "absolute"),
        (picture(&rig.dir.path().to_string_lossy()), "regular file"),
        (picture(&pipe.to_string_lossy()), "regular file"),
        (
            picture(&rig.path("secret").to_string_lossy()),
            "secret: The image format",
        ),
        (picture("/nonexistent.png"), "No such file"),
    ] {
        let error = scene.set(look, &bench.shared.board).unwrap_err();
        assert!(error.contains(problem), "{problem}: {error}");
        assert!(!error.contains("password"), "{error}");
        assert_eq!(scene.look(), good);
    }
    let pictures = fs::read_dir(rig.path("state/pictures")).unwrap();
    assert_eq!(pictures.count(), 0, "no copy is left");
}
