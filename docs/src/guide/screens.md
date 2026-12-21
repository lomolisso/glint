# Screens

Two kinds of screen need to be told apart, because one of them stores every picture permanently. What they show is part of the [look](lighting.md):

```toml
[[screens]]
device = "corsair-elite-lcd-cap"
picture = "/home/me/pictures/wave.gif"
brightness = 80
rotation = 90

[[panels]]
device = "gigabyte-aorus-rtx-4090-master-lcd"
layout = 1
values = ["temperature", "core-load", "power"]
interval = 5
```

| Screen | Pictures | What glint shows |
|---|---|---|
| Corsair LCD cap, 480x480 | Sent live, nothing is stored | Pictures, animations, live gauges, moving lines |
| AORUS LCD Edge View, 320x170 | Each one is written to flash memory | Live values, a clock, or the stored picture |

## Corsair LCD cap

glint reads PNG, JPEG and GIF files, also animated PNG, scales them to the screen and sends them as JPEG. An
animation keeps the delays of its file and repeats.

The cap stores nothing, so glint sends it every frame. It keeps the JPEG of a frame that comes back,
so a repeating animation or a still picture is encoded only once. An orbit changes with every frame
and is encoded each time: it costs the most processor time of all looks.

A picture may have up to 64 MiB, 4096 pixels per side and 300 frames. The daemon keeps its own copy, so
the file can be moved or deleted afterwards.

Brightness is 0 to 100, rotation 0, 90, 180 or 270 degrees. On exit, and with a look
that does not mention it, the screen returns to its own picture.

### Gauges

A gauge shows a live number with a ring. One gauge takes the whole ring, two share it. The first is on
the left:

```toml
[[screens]]
device = "corsair-elite-lcd-cap"

[[screens.gauges]]
value = "liquid-temperature"
colors = ["#750017", "#ff0000"]

[[screens.gauges]]
value = "cpu-load"
label = "LOAD %"
```

| `value` | Shows | Full ring |
|---|---|---|
| `cpu-temperature` | Processor, °C | 100 |
| `gpu-temperature` | First NVIDIA card, °C | 90 |
| `liquid-temperature` | Hottest coolant sensor, °C | 60 |
| `probe-temperature` | Hottest probe, °C | 60 |
| `cpu-load`, `gpu-load` | Percent | 100 |
| `pump-speed` | The first pump, turns per minute | 5000 |

Everything else is optional. `colors` run along the ring, `text` is the color of number and label, `label`
has up to 16 characters, and `max` is the value that fills the ring. `sensor` names another sensor for a
temperature, as for [lights](lighting.md).

Values change once per second. One that cannot be read is shown as `--`. With a `picture`, the gauges are
drawn over it.

### Orbit

An orbit is a set of lines that circle the center all the time. The gauges are then shown without their
ring, as a number in the middle:

```toml
[[screens]]
device = "corsair-elite-lcd-cap"

[screens.orbit]
colors = ["#e8001c", "#2060c8"]
speed = 16

[[screens.gauges]]
value = "cpu-temperature"
```

`colors` run around the circle, and the last one runs back into the first. They are white if left out.
`speed` is the time of one round in seconds, 1 to 3600, or 16 if left out. Some lines go two or three
times as fast. An orbit also works without gauges, and over a `picture`.

The screen is a USB device of its own. A problem with it cannot delay the pump.

## AORUS LCD Edge View

The panel draws the values by itself. glint reads them from the NVIDIA driver and sends them once per
second.

| Field | Meaning |
|---|---|
| `layout` | 1, 2 or 3 for live values, 4, 5 or 6 for the stored picture, text or animation, 7 for a clock. 1 if left out |
| `values` | `temperature`, `core-clock`, `core-load`, `fan-speed`, `memory-clock`, `memory-load`, `power`. If left out: none on layouts 4 to 6 without `overlay`, else all |
| `interval` | Seconds until the next value, 1 to 255. 5 if left out |
| `on` | `false` turns the panel off |
| `cycle` | 2 to 7 layouts that take turns, such as `[1, 6]`. Replaces `layout` |
| `cycle_interval` | Seconds per layout of `cycle`, 1 to 255. 10 if left out |
| `overlay` | Draws the values over the stored picture or animation, see below |

```toml
[[panels]]
device = "gigabyte-aorus-rtx-4090-master-lcd"
layout = 6
values = ["temperature"]
overlay = { color = "#ff0000", x = 146, y = 64 }
```

`x` and `y` say where the values start, in pixels from the top left. Every part of `overlay` can be left
out. The numbers above are the defaults, except for the color, which is white.

- The panel also knows a frame rate, but glint has no source for it.
- Values that cannot be read show as 0.
- When glint stops, the panel keeps the last values until glint or a power cycle changes them.
- Without an entry in the look, glint only asks the panel for its version and state.
- Changing the layout erases nothing. With `layout = 6` a stored animation is back.

### Store a picture

```console
$ sudo glint store gigabyte-aorus-rtx-4090-master-lcd wave.gif
```

This replaces the stored picture, or for an animation the stored animation. **Keep the file**, because
no way is known to read a picture back from the panel.

- It takes about half a minute for a picture and several minutes for an animation.
- Do not suspend or switch off the computer meanwhile. After a break the picture is incomplete. Wait a
  minute, restart `glintd` and store it again.
- The panel takes 2 to 255 frames and 4 MiB for an animation, with one delay of at most 255 ms for all
  frames. glint uses the average.
- The picture is stretched to 320x170. A GIF has only 256 colors per frame, an animated PNG keeps all
  that the panel can show.
- A look with a `[[panels]]` entry for this panel takes over again after the writing.

> [!WARNING]
> The driver was tested on one card only, so the panel needs `enabled = true` in the
> [configuration](devices.md). After the first failure glint leaves the card alone until the daemon
> starts again.

> [!CAUTION]
> Flash memory wears out with every write. glint writes a picture only with
> [`glint store`](#store-a-picture), never because of a look, and does not save settings.
