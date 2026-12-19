# Screens

Two kinds of screen need to be told apart, because one of them stores every picture permanently.

What they show is part of the [look](lighting.md):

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
| Corsair LCD cap, 480x480 | Sent live, nothing is stored | Pictures and animations |
| AORUS LCD Edge View | Each one is written to flash memory | Built-in layouts with live values |

## Corsair LCD cap

glint reads PNG, JPEG and GIF files, scales them to the screen and sends them as JPEG. An
animation keeps the delays of its file and repeats.

A picture may have up to 64 MiB, 4096 pixels per side and 300 frames. The daemon keeps its own copy, so
the file can be moved or deleted afterwards.

Brightness is 0 to 100, rotation 0, 90, 180 or 270 degrees. On exit the screen returns
to its own picture.

The screen is a USB device of its own. A problem with it cannot delay the pump.

## AORUS LCD Edge View

The panel draws the values by itself. glint reads them from the NVIDIA driver and sends them once per
second.

| Field | Meaning |
|---|---|
| `layout` | 1, 2 or 3 for live values, 7 for a clock. 1 if left out |
| `values` | `temperature`, `core-clock`, `core-load`, `fan-speed`, `memory-clock`, `memory-load`, `power`. All if left out |
| `interval` | Seconds until the next value, 1 to 255. 5 if left out |
| `on` | `false` turns the panel off |

- The panel also knows a frame rate, but glint has no source for it.
- Values that cannot be read show as 0.
- When glint stops, the panel keeps the last values until glint or a power cycle changes them.
- Without an entry in the look, glint only asks the panel for its version and state.

> [!WARNING]
> The driver was not tested on a card yet, so the panel needs `enabled = true` in the
> [configuration](devices.md). After the first failure glint leaves the card alone until the daemon
> starts again.

> [!CAUTION]
> Flash memory wears out with every write. glint has no code to upload pictures to this panel, and
> does not send the command that saves settings.
