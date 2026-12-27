# Recordings

Traffic between a program and real devices, cut into named operations. Tests compare the
bytes glint sends with these files. The format is described in [the architecture](../docs/src/architecture.md#recordings).

| File | Contents |
|---|---|
| `corsair-commander-core.rec` | Start, colors, effects, speeds at 50, 75 and 100 percent, release |
| `corsair-commander-core-xt.rec` | The same on the Commander Core XT |
| `corsair-elite-lcd-cap.rec` | Backlight, one picture, rotation, release |
| `corsair-dominator-platinum-ddr5.rec` | Identification and frames sent by glint itself, with what a person saw |
| `logitech-g502-hero.rec` | Lights of a look, saving profiles and a macro, sent by glint itself |

- A note such as ``after `static 255,0,0` `` names the last request the program had finished.
- The `release` operations of the hubs end without a reply, because OpenLinkHub does not read it.

## Adding one

`cargo run -p glint-convert-log -- --help` converts a log of hidraw calls. It asks for the serial
numbers of your devices and masks them. Read the result before you share it.
Set `--keep` low: a few operations of each kind are enough.
