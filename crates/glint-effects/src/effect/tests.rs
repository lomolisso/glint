use glint_core::TempKind;
use proptest::prelude::*;

use super::*;

fn config(effect: &str) -> EffectConfig {
    EffectConfig {
        effect: effect.into(),
        colors: vec![],
        stops: vec![],
        speed: None,
        brightness: None,
    }
}

/// With as many of the colors as the effect takes.
fn colored(effect: &str, start: Rgb, end: Rgb) -> EffectConfig {
    let count = defaults(effect).unwrap().3.len();
    EffectConfig {
        colors: [start, end][..count].to_vec(),
        ..config(effect)
    }
}

fn render(config: &EffectConfig, millis: u64, degrees: Option<f64>, count: usize) -> Vec<Rgb> {
    let mut leds = vec![Rgb::new(1, 2, 3); count];
    let temperature = degrees.map(|d| Celsius::new(TempKind::Cpu, d).unwrap());
    let mut effect = Effect::new(config, 0).unwrap();
    effect.render(Duration::from_millis(millis), temperature, &mut leds);
    leds
}

fn parse(hex: &str) -> Vec<Rgb> {
    let bytes: Vec<u8> = (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect();
    bytes
        .chunks(3)
        .map(|c| Rgb::new(c[0], c[1], c[2]))
        .collect()
}

/// Renders as many LEDs as `hex` holds and compares. Sine, cosine, powers and exponents may
/// differ by 1 between the languages.
fn check(config: &EffectConfig, millis: u64, degrees: Option<f64>, hex: &str) {
    let name = config.effect.as_str();
    let inexact = [
        "arc",
        "rain",
        "nebula",
        "circle",
        "circleshift",
        "wave",
        "visor",
    ];
    let tolerance = u8::from(inexact.contains(&name));
    let expected = parse(hex);
    let got = render(config, millis, degrees, expected.len());
    let close = got.iter().zip(&expected).all(|(a, b)| {
        a.r.abs_diff(b.r) <= tolerance
            && a.g.abs_diff(b.g) <= tolerance
            && a.b.abs_diff(b.b) <= tolerance
    });
    assert!(close, "{name} at {millis} ms\n{got:?}\n{expected:?}");
}

/// Bytes OpenLinkHub sent to a fan of 8 LEDs, with its default settings.
#[test]
fn matches_recorded_traffic() {
    for (effect, millis, hex) in [
        (
            "rainbow",
            0,
            "ff0000ff9f00bfff001fff0000ff7f00dfff003fff5f009f",
        ),
        (
            "sequential",
            0,
            "fa12f9000000000000000000000000000000000000000000",
        ),
        (
            "wave",
            39,
            "364a607f80815564740c1723020509364a607f8081556474",
        ),
        (
            "wave",
            61,
            "3a4d638081815160720a141f03070c3a4d63808181516072",
        ),
    ] {
        check(&config(effect), millis, None, hex);
    }
}

/// Output of OpenLinkHub's own code for 6 LEDs and a speed of 4.
#[rustfmt::skip]
const GENERATED: [(&str, [&str; 4]); 21] = [
    ("rainbow", ["ff0000ffd40055ff0000ff7f00aaff2a00d4", "bfff0000ff1500ffe9003fff94006aff6a00", "00dfff000affc90035ff9f008aff0000ff4a", "5fff0000ff7400b4ff1f00dff4000affc900"]),
    ("spiralrainbow", ["ff000000ff7fff000000ff7fff000000ff7f", "bfff00003fffbfff00003fffbfff00003fff", "00dfffff9f0000dfffff9f0000dfffff9f00", "5fff001f00df5fff001f00df5fff001f00df"]),
    ("pastelrainbow", ["f4fdfffe45d6ff9debffff9bc5f84a1dd1fd", "fe1cceffeee9ffff3069edb980e5feffa5eb", "ebfc2a1dd4efadedfdfe76e0fe5cddffffc2", "ff90e9ffffa2cef93f19d1fce5fafefe52d8"]),
    ("pastelspiralrainbow", ["f4fdff1dd1fdc5f84affff9bff9eebfe45d6", "fe76e0adeefd1dd4efebfc2affffc2fe5ddd", "ff7de5fe63dbd0f5fe13d0fbdbfa32ffffae", "caf844ffff9eff97eafe4cd7ecfbfe1bd1fc"]),
    ("watercolor", ["ff9999ffff9999ff9999ffff9999ffff99ff", "ff9999feff9999ff9999ffff9999ffff99fe", "99ffff9999ffff99feff9999fffe9999ff99", "adff9999ffea99adffea99ffff99adffea99"]),
    ("arc", ["80328003012e0000040201020401002e1203", "0100030000b9240e95030101050200040101", "000004000004020002692909e3590c050204", "0000041e0b1fed5d12240e02020102000004"]),
    ("rain", ["000000000000000000000000000000000000", "000000000000682800000000622600000000", "000000000000000000000030642700612600", "8d3700000005000000de57009038008e3700"]),
    ("gradient", ["ff0000ff0000ff0000ff0000ff0000ff0000", "3dc1003dc1003dc1003dc1003dc1003dc100", "001be3001be3001be3001be3001be3001be3", "03fb0003fb0003fb0003fb0003fb0003fb00"]),
    ("static", ["ff6400ff6400ff6400ff6400ff6400ff6400", "ff6400ff6400ff6400ff6400ff6400ff6400", "ff6400ff6400ff6400ff6400ff6400ff6400", "ff6400ff6400ff6400ff6400ff6400ff6400"]),
    ("colorpulse", ["ff6400ff6400ff6400ff6400ff6400ff6400", "bf4b3fbf4b3fbf4b3fbf4b3fbf4b3fbf4b3f", "5f259f5f259f5f259f5f259f5f259f5f259f", "ac4352ac4352ac4352ac4352ac4352ac4352"]),
    ("colorshift", ["ff6400ff6400ff6400ff6400ff6400ff6400", "bf4b3fbf4b3fbf4b3fbf4b3fbf4b3fbf4b3f", "5f259f5f259f5f259f5f259f5f259f5f259f", "5220ac5220ac5220ac5220ac5220ac5220ac"]),
    ("circle", ["ff6400000000aa42550000005521aa000000", "000000000000000000000000000000000000", "b44600000000782e3c0000003c1778000000", "fb6200000000a741530000005320a7000000"]),
    ("circleshift", ["ff6400000000aa42550000005521aa000000", "000000000000000000000000000000000000", "b44600000000782e3c0000003c1778000000", "fb6200000000a741530000005320a7000000"]),
    ("rotator", ["000000000000000000000000000000000000", "17a5002cad0041b50057be006cc60081ce00", "3785004d8d00629500779d008ca600a2ae00", "0d7400227c003785004d8d00629500779d00"]),
    ("wave", ["3f193f0000ff3f183f0000003f183f0000ff", "1f0c051f0c051f0bb91f0bb91f0c051f0c05", "3615180903003514790802eb361518090300", "0802eb3615180903003514790802eb361518"]),
    ("spinner", ["ff6400000000000000000000000000000000", "000000f86106000000000000000000000000", "000000000000000000eb5c13000000000000", "000000f86106000000000000000000000000"]),
    ("marquee", ["ff6400ff6400000000000000ff6400ff6400", "7f327f0000000000007f327f7f327f000000", "0000000000003f19bf3f19bf000000000000", "5923a50000000000005923a55923a5000000"]),
    ("sequential", ["ff64000000ff0000ff0000ff0000ff0000ff", "ff6400ff64000000ff0000ff0000ff0000ff", "ff6400ff6400ff6400ff64000000ff0000ff", "0000ff0000ffff6400ff6400ff6400ff6400"]),
    ("rotarystack", ["ff6400000000000000000000000000000000", "ff6400ff6400000000000000000000000000", "ff6400ff6400ff6400ff6400000000000000", "ff6400ff64000000000000000000000000ff"]),
    ("nebula", ["40095b072a4c072a4c40095b060e42060e42", "09275b07204c073c4c3f085706173e110749", "07394c07214c09195b0d074806163e460859", "071f4c09445b1b074d06183d30085307454c"]),
    ("visor", ["ff6400f15e00cc50009a3c006829003f1800", "b44600e15800fb6200fb6200e15800b44600", "742d00a74100d75400f76000fe6300e95b00", "8d3700c04b00e95b00fe6300f76000d75400"]),
];

#[test]
fn matches_the_reference() {
    for (effect, frames) in GENERATED {
        for (millis, hex) in [0, 1000, 2500, 5300].into_iter().zip(frames) {
            let config = EffectConfig {
                speed: Some(4.0),
                ..colored(effect, ORANGE, BLUE)
            };
            check(&config, millis, None, hex);
        }
    }
}

#[test]
fn matches_the_reference_in_special_cases() {
    // Effect, speed, milliseconds, equal colors, bytes.
    #[rustfmt::skip]
    let cases = [
        ("rain", 1.0, 1300, false, "000000000000000000000000000000000000000000000000000000000000000000000000"),
        ("rain", 2.0, 1300, false, "0000004019000000380000000000000000003c1700000000000000000000481c004a1d00"),
        ("rain", 3.0, 1300, false, "000000c14c00000000000000000000000000000012000014000014000000000000000000"),
        ("arc", 4.0, 1300, false, "01000300000400000400000f00003d02017f0c04ba220dd43e18c15420935521573e18261d0b0a060201040100050100050200050100040100040100030101030101020102010003"),
        ("arc", 4.0, 1300, false, "01000300000400000400000f00003d02017f0c04ba220dd43e18c15420935521573e18261d0b0a06020104010005010005020005010004010004010003010103010102010201000300000500000407020c481c20c24b0fff6400c14b19471c2c070311000004"),
        ("sequential", 4.0, 5300, true, "210fc7210fc7fa12f9fa12f9fa12f9fa12f9"),
        ("arc", 4.0, 5300, true, "000500043d1514ff9e032723000405000205"),
        ("rain", 2.0, 5300, true, "021005000000000000000000000000021003"),
    ];
    for (effect, speed, millis, equal, hex) in cases {
        let end = if equal { ORANGE } else { BLUE };
        let config = EffectConfig {
            speed: Some(speed),
            ..colored(effect, ORANGE, end)
        };
        check(&config, millis, None, hex);
    }
    let dimmed = EffectConfig {
        brightness: Some(50),
        ..config("rainbow")
    };
    check(&dimmed, 1300, None, "2f7f00007f3a005a7f0f006f7a00057f6400");
}

#[test]
fn temperatures_match_the_reference() {
    for (effect, degrees, hex) in [
        ("cpu-temperature", 10.0, "00ff00"),
        ("cpu-temperature", 35.0, "7fff00"),
        ("cpu-temperature", 50.0, "ffff00"),
        ("cpu-temperature", 72.5, "ff7f00"),
        ("cpu-temperature", 99.0, "ff0000"),
        ("probe-temperature", 20.0, "550000"),
        ("probe-temperature", 30.0, "7f0000"),
        ("probe-temperature", 60.0, "ff0000"),
    ] {
        check(&config(effect), 0, Some(degrees), hex);
    }
    assert_eq!(render(&config("cpu-temperature"), 0, None, 2), [RED; 2]);
}

#[test]
fn rotary_stack_starts_again_when_full() {
    let mut effect = Effect::new(&config("rotarystack"), 0).unwrap();
    let mut lit = |seconds| {
        let mut leds = [Rgb::BLACK; 3];
        effect.render(Duration::from_secs(seconds), None, &mut leds);
        leds.map(|c| c == CYAN)
    };
    assert_eq!(lit(0), [true, false, false]);
    assert_eq!(lit(10), [true, true, true]);
    assert_eq!(lit(15), [true, true, true]);
    assert_eq!(lit(16), [true, false, false]);
}

#[test]
fn gradient_wraps_around_both_ends() {
    let stop = |at, color| Stop { at, color };
    let config = EffectConfig {
        stops: vec![stop(0.75, BLUE), stop(0.25, RED)],
        speed: Some(10.0),
        ..config("gradient")
    };
    for (millis, color) in [
        (0, Rgb::new(127, 0, 127)),
        (2500, RED),
        (5000, Rgb::new(127, 0, 127)),
        (7500, BLUE),
    ] {
        assert_eq!(render(&config, millis, None, 1), [color], "{millis}");
    }
}

#[test]
fn a_gradient_between_equal_colors_stands_still() {
    let violet = Rgb::new(125, 0, 255);
    let config = EffectConfig {
        stops: [0.0, 0.3332, 0.99999]
            .map(|at| Stop { at, color: violet })
            .into(),
        speed: Some(9.0),
        ..config("gradient")
    };
    for millis in (0..9000).step_by(50) {
        assert_eq!(render(&config, millis, None, 1), [violet], "{millis}");
    }
}

#[test]
fn flow_moves_the_gradient_towards_the_last_led() {
    let stop = |at, color| Stop { at, color };
    let config = EffectConfig {
        stops: vec![stop(0.0, RED), stop(0.5, BLUE)],
        speed: Some(4.0),
        ..config("flow")
    };
    let half = Rgb::new(127, 0, 127);
    assert_eq!(render(&config, 0, None, 4), [RED, half, BLUE, half]);
    assert_eq!(render(&config, 1000, None, 4), [half, RED, half, BLUE]);
    assert_eq!(render(&config, 4000, None, 4), [RED, half, BLUE, half]);
}

#[test]
fn flow_follows_the_places_of_the_leds() {
    let mut effect = Effect::new(&config("flow"), 0).unwrap();
    effect.set_places(vec![0.5, 0.0, 0.5, 0.0]);
    let mut leds = [Rgb::BLACK; 4];
    effect.render(Duration::ZERO, None, &mut leds);
    assert_eq!(leds, [BLUE, RED, BLUE, RED]);
}

/// The lighting guide names every effect in a group, and once more with its defaults.
#[test]
fn the_guide_shows_every_effect_and_its_defaults() {
    let guide = include_str!("../../../../docs/src/guide/lighting.md");
    let table = |head: &'static str| {
        let rows = guide.lines().skip_while(move |line| *line != head).skip(2);
        rows.take_while(|line| line.starts_with('|'))
    };
    let mut grouped: Vec<_> = table("| Group | Effects |")
        .flat_map(|row| row.split('`').skip(1).step_by(2))
        .collect();
    grouped.sort_unstable();
    let mut all: Vec<_> = names().collect();
    all.sort_unstable();
    assert_eq!(grouped, all);

    let row = |&(name, kind, speed, colors, stops): &Defaults| {
        let hex = |color: Rgb| format!("`{}`", String::from(color));
        let colors = colors.iter().map(|c| hex(*c));
        let stops = stops.iter().map(|(at, c)| format!("{} at {at}", hex(*c)));
        let shown: Vec<_> = colors.chain(stops).collect();
        // These do not move.
        let still = matches!(kind, Kind::Solid | Kind::Storm | Kind::Temperature);
        let speed = if still { "".into() } else { speed.to_string() };
        let cells = [format!("`{name}`"), shown.join(", "), speed];
        let cells = cells.map(|c| if c.is_empty() { c } else { format!(" {c}") });
        format!("|{} |", cells.join(" |"))
    };
    let expected: Vec<_> = EFFECTS.iter().map(row).collect();
    let shown: Vec<_> = table("| Effect | Default colors or stops | Default speed |").collect();
    assert!(shown == expected, "expected:\n{}", expected.join("\n"));
}

#[test]
fn brightness_zero_is_dark() {
    for effect in names() {
        let dark = EffectConfig {
            brightness: Some(0),
            ..config(effect)
        };
        for millis in [0, 700, 5300] {
            assert_eq!(
                render(&dark, millis, Some(50.0), 20),
                [Rgb::BLACK; 20],
                "{effect}"
            );
        }
    }
}

#[test]
fn wrong_settings_are_errors() {
    let stop = |at| Stop { at, color: RED };
    for wrong in [
        config("rainbows"),
        EffectConfig {
            colors: vec![RED],
            ..config("wave")
        },
        EffectConfig {
            colors: vec![RED],
            ..config("rainbow")
        },
        EffectConfig {
            stops: vec![stop(0.0), stop(1.0)],
            ..config("wave")
        },
        EffectConfig {
            stops: vec![stop(0.0)],
            ..config("gradient")
        },
        EffectConfig {
            stops: vec![stop(0.0), stop(1.5)],
            ..config("gradient")
        },
        EffectConfig {
            stops: vec![stop(0.0), stop(f64::NAN)],
            ..config("cpu-temperature")
        },
        EffectConfig {
            speed: Some(f64::NAN),
            ..config("wave")
        },
        EffectConfig {
            brightness: Some(101),
            ..config("wave")
        },
    ] {
        assert!(
            matches!(Effect::new(&wrong, 0), Err(Error::Invalid(_))),
            "{wrong:?}"
        );
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn nothing_panics(
        effect in prop::sample::select(names().collect::<Vec<_>>()),
        speed in prop_oneof![any::<f64>(), -1.0..12.0, Just(0.0)],
        brightness: u8,
        counts in prop::collection::vec(0usize..=300, 1..4),
        times in prop::collection::vec(prop_oneof![any::<Duration>(), (0u64..100_000).prop_map(Duration::from_millis)], 3),
        degrees in prop::option::of(1.0..120.0),
        seed: u64,
    ) {
        let config = EffectConfig { speed: Some(speed), brightness: Some(brightness), ..config(effect) };
        let temperature = degrees.map(|d| Celsius::new(TempKind::Cpu, d).unwrap());
        let Ok(mut effect) = Effect::new(&config, seed) else {
            prop_assert!(!speed.is_finite() || brightness > 100);
            return Ok(());
        };
        for (count, time) in counts.into_iter().zip(times) {
            effect.render(time, temperature, &mut vec![Rgb::BLACK; count]);
        }
    }

    #[test]
    fn storm_shows_only_its_two_colors(seed: u64, brightness in 0u8..=100, count in 1usize..300) {
        let config = EffectConfig { brightness: Some(brightness), ..colored("storm", ORANGE, BLUE) };
        let dim = |c| scale(floats(c), f64::from(brightness) / 100.0);
        let mut leds = vec![Rgb::BLACK; count];
        Effect::new(&config, seed).unwrap().render(Duration::ZERO, None, &mut leds);
        prop_assert!(leds.iter().all(|&c| c == dim(ORANGE) || c == dim(BLUE)));
    }

    #[test]
    fn flickering_is_black_or_the_mix(seed: u64, speed in 0.1..10.0, count in 1usize..300) {
        let config = EffectConfig { speed: Some(speed), ..colored("flickering", ORANGE, BLUE) };
        let mut leds = vec![Rgb::BLACK; count];
        Effect::new(&config, seed).unwrap().render(Duration::ZERO, None, &mut leds);
        for (i, &led) in leds.iter().enumerate() {
            let color = mix(ORANGE, BLUE, i as f64 / count as f64, 1.0);
            prop_assert!(led == Rgb::BLACK || led == color);
        }
    }

    /// Between bright colors no LED goes dark, at any time.
    #[test]
    fn flow_keeps_every_led_lit(millis in 0u64..100_000, speed in 0.1..60.0, count in 1usize..300) {
        let config = EffectConfig { speed: Some(speed), ..config("flow") };
        for led in render(&config, millis, None, count) {
            prop_assert!(u16::from(led.r) + u16::from(led.g) + u16::from(led.b) >= 253, "{led:?}");
        }
    }

    #[test]
    fn colorwarp_has_no_jumps(seed: u64, cycle in 0u64..5) {
        let mut effect = Effect::new(&config("colorwarp"), seed).unwrap();
        let mut at = |millis| {
            let mut leds = [Rgb::BLACK; 5];
            effect.render(Duration::from_millis(millis), None, &mut leds);
            assert_eq!(leds, [leds[0]; 5]);
            leds[0]
        };
        let (start, end) = (cycle * 1000, cycle * 1000 + 1000);
        at(start);
        let (before, after) = (at(end - 1), at(end));
        for (a, b) in [(before.r, after.r), (before.g, after.g), (before.b, after.b)] {
            prop_assert!(a.abs_diff(b) <= 1);
        }
    }
}

/// Random effects must also show their rare color, not only avoid wrong ones.
#[test]
fn rare_events_happen() {
    let seen = |effect: &str, wanted: &dyn Fn(Rgb) -> bool| {
        let mut effect = Effect::new(&colored(effect, ORANGE, BLUE), 1).unwrap();
        let mut leds = [Rgb::BLACK; 100];
        (0..200).any(|frame| {
            effect.render(Duration::from_millis(frame * 20), None, &mut leds);
            leds.iter().any(|&c| wanted(c))
        })
    };
    assert!(seen("storm", &|c| c == BLUE));
    assert!(seen("flickering", &|c| c == Rgb::BLACK));
    // Only sparkles are brighter than 0.6.
    assert!(seen("nebula", &|c| c.r.max(c.g).max(c.b) > 153));
}
