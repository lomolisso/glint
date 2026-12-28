# Lighting

glint computes every frame on the computer and sends plain colors. It never uses the effects stored
in a device, and never saves colors to it.

Lights and screens together are a **look**. It is a TOML file that you keep where you like:

```toml
[[lights]]
effect = "rainbow"
speed = 4
order = [
    { device = "corsair-commander-core", zone = "pump" },
    { device = "corsair-dominator-platinum-ddr5-slot0", zone = "module", leds = [11, 0] },
]
```

`glint look apply file.toml` shows it. The daemon stores the last look, so it returns after a restart.
LEDs that no light mentions are off. Until you set a first look, most devices show a dim white, because
their own effects end when glint takes control. Memory and graphics card keep what they show.

## Zones

Each device reports its LEDs as zones, such as a pump ring, one fan or one motherboard header.

| Device | Control |
|---|---|
| Corsair hubs | Every LED |
| Corsair Dominator memory | Every LED: five above the logo, two in it, five below |
| MSI motherboard | Every LED on the addressable headers |
| Keyboard with Vial firmware | Every LED, from left to right: `keys`, and `underglow` for those not under a key. `flow` can also go in a `direction` |
| Gigabyte graphics card | 8 colors on each fan ring, one each for front, side and back. Cards without these in their data file have one color |

The rings of a graphics card are visible only while its fans spin, and most cards stop them when they
are cool. On an RTX 4090 MASTER a pattern stands still in the ring, but each time the fans start it can
be turned by half a circle. The card decides that, not glint. A pattern that repeats after 4 LEDs always
looks the same.

## LED order

An effect runs over one line of LEDs. You decide which LEDs form that line, from any devices, in any
order. The line is a list of segments:

| Field | Meaning |
|---|---|
| `device` | Name of the device, as the scan reports it |
| `zone` | Name of the zone |
| `leds` | First and last LED, counted from 0. The whole zone if left out, backwards if the first is larger |

An unplugged device is skipped and the others go on. An unknown zone or LED is an error, and the old
look stays.

## Effects

| Field | Meaning |
|---|---|
| `effect` | Name of the effect |
| `colors` | Colors, written as `"#8c1625"`. As many as the effect has by default, or none |
| `speed` | Seconds per cycle in most effects, so larger is slower. Limited to 0.1 to 10, but `gradient` and `flow` may be slower |
| `brightness` | 0 to 100, which is the default |
| `stops` | Colors at places from 0 to 1 for `gradient` and `flow`, at temperatures in °C for the temperature effects. Two or more, other effects take none |
| `direction` | `right`, `left`, `down` or `up`, for `flow` on a device that says where its LEDs are |
| `sensor` | Device and sensor name for a temperature effect, such as `{ device = "corsair-commander-core", sensor = "coolant" }` |

Without `sensor`, a temperature effect follows the processor, the first NVIDIA card, the hottest
coolant or the hottest probe, as its name says. If the sensor fails, it shows its hottest color.

The formulas come from OpenLinkHub, so an effect should look the same in both programs. `flow` is the
exception, it is glint's own:

| Group | Effects |
|---|---|
| One color at a time | `static`, `off`, `colorpulse`, `colorshift`, `colorwarp`, `gradient` |
| Rainbows | `rainbow`, `spiralrainbow`, `pastelrainbow`, `pastelspiralrainbow`, `watercolor` |
| Moving | `flow`, `circle`, `circleshift`, `spinner`, `wave`, `marquee`, `rotator`, `sequential`, `rotarystack`, `visor` |
| Random and layered | `storm`, `flickering`, `nebula`, `arc`, `rain` |
| Temperature | `cpu-temperature`, `gpu-temperature`, `liquid-temperature`, `probe-temperature` |

These are the defaults for what a light leaves out. `off` is black, and the other effects without
colors here have their own:

| Effect | Default colors or stops | Default speed |
|---|---|---|
| `off` | | |
| `static` | `#00ffff` | |
| `colorpulse` | `#ff0000`, `#000000` | 1 |
| `colorshift` | `#ff0000`, `#ff6400` | 4 |
| `colorwarp` | | 1 |
| `gradient` | `#ff0000` at 0, `#00ff00` at 0.33, `#0000ff` at 0.66, `#ffff00` at 1 | 10 |
| `flow` | `#ff0000` at 0, `#0000ff` at 0.5 | 8 |
| `cpu-temperature` | `#00ff00` at 20, `#ffff00` at 50, `#ff0000` at 95 | |
| `gpu-temperature` | `#00ff00` at 20, `#ffff00` at 50, `#ff0000` at 80 | |
| `liquid-temperature` | `#00ff00` at 20, `#ffff00` at 40, `#ff0000` at 60 | |
| `probe-temperature` | `#00ff00` at 0, `#000000` at 0, `#ff0000` at 60 | |
| `rainbow` | | 4 |
| `spiralrainbow` | | 2 |
| `pastelrainbow` | | 4 |
| `pastelspiralrainbow` | | 2 |
| `watercolor` | | 8 |
| `circle` | `#ff0000`, `#ff0000` | 1 |
| `circleshift` | `#ff0000`, `#00ff00` | 5 |
| `spinner` | `#ff0000`, `#ff6400` | 1 |
| `wave` | `#418fe8`, `#828282` | 5 |
| `marquee` | `#00ffff`, `#00ffff` | 5 |
| `rotator` | `#ff6495` | 5 |
| `sequential` | `#00ffff`, `#00ffff` | 5 |
| `rotarystack` | `#00ffff`, `#00ffff` | 5 |
| `storm` | `#203e4d`, `#ffffff` | |
| `flickering` | `#ff0000`, `#ff6400` | 1 |
| `nebula` | | 5 |
| `arc` | `#00ffff`, `#00ffff` | 2 |
| `rain` | `#00ffff`, `#00ffff` | 2 |
| `visor` | `#00ffff` | 2 |

Two colors are the start and the end. If both are equal, `arc`, `rain` and `sequential` pick changing
colors, so they do that by default. Effects without a speed here ignore it. A larger speed makes
`flickering` rarer. `rain` knows only the speeds 1, 2 and 3, with the fewest drops at 3. Any other speed
gives the most drops.

`flow` lays the colors of `stops` along the line and moves them towards its last LED. No LED
goes dark, unlike in most other moving effects. The last color runs into the first one, so for a
smooth way back, end with the colors in reverse:

```toml
[[lights]]
effect = "flow"
speed = 8
stops = [
    { at = 0.0, color = "#0000ff" },
    { at = 0.25, color = "#7d00ff" },
    { at = 0.5, color = "#ff0000" },
    { at = 0.75, color = "#7d00ff" },
]
order = [{ device = "corsair-commander-core", zone = "pump" }]
```

If several lights share their colors, define them once and use the name as `stops`:

```toml
[gradients]
sunset = [{ at = 0.0, color = "#ff0000" }, { at = 0.5, color = "#0000ff" }]

[[lights]]
effect = "flow"
stops = "sunset"
order = [{ device = "corsair-commander-core", zone = "pump" }]
```

On a keyboard, `direction = "down"` moves the colors from the top row to the bottom one, and every key in a
row has the same color. The order of the LEDs does not matter then. All devices in this light have to
say where their LEDs are, which only keyboards with Vial firmware do.

## Frames from other programs

A program can draw by itself with `SetFrame` of the [API](../reference/api.md). Its colors replace the
look on that device until it disconnects or a look is set. Frames that come too fast are skipped:

| Device | Frames per second, at most |
|---|---|
| Corsair hubs | 30 |
| Gigabyte graphics card | 5, only the parts that change |
| MSI motherboard | 18 |
| Keyboard with Vial firmware | 30, only the parts that change |
| Corsair memory | 15 |

A look follows the same limits: each device gets a frame only as often as it takes one.

On the Gigabyte graphics card, an effect from the first group above sends one message per change
for the whole card. Any other effect sends each area by itself, about 20 messages per frame, until
the daemon restarts. On Linux each message keeps the processor busy for about 2.5 ms in the
graphics driver, so one color at a time costs far less there.

## When glint stops

Hubs, the MSI board and keyboards return to their own colors. Memory and the graphics card have no known way
back, and keep the last colors until power off. See
[Giving control back](devices.md#giving-control-back).
