# Settings of a device

Some devices have more to choose than lights, speeds and pictures: the resolution of a mouse, what its
buttons do, or the effect of a keyboard. `glint settings` shows and changes that.

```console
$ glint settings logitech-g502-hero                       # everything, as a file
$ glint settings logitech-g502-hero profile-1.dpi         # one setting, and what it accepts
$ glint settings logitech-g502-hero dpi=1600              # change it
```

## Two kinds

| Kind | Lasts | Needs |
|---|---|---|
| Live, such as `dpi` | Until glint gives the device back | Access to the daemon |
| Stored, such as everything in `profile-1` | Until you change it. The device keeps it without power, also on another computer | root and a yes |

The memory for stored settings wears out, so change it when you need to, not from a script that runs
often. glint writes only the parts that differ and reads them back. The daemon never stores
anything by itself.

## Files

The output is a file that `--file` takes back. So this is a backup, and the way to restore it:

```console
$ glint settings logitech-g502-hero > mouse.toml
$ sudo glint settings logitech-g502-hero --file mouse.toml
```

A file may have only some of the settings. glint shows each old and new value, then asks. If one value
is wrong, nothing changes.

Before glint stores something in a device for the first time, it also writes the stored settings it
found to `/var/lib/glint/original-settings`, in the same format. That file is never replaced.

A value such as `raw 01020304` is something the device has and glint does not know. It stays as
it is, but you cannot enter one.

## If a change is cut off

Do not unplug a device while it stores. If it happens, or if glint reports an error, run the same command
again, or restore your backup.

## Logitech G502 HERO

glint leaves the mouse in its own mode and takes only the lights. Buttons, resolution and macros run in
the mouse, so they work the same without glint. G HUB instead runs most of it on the computer.

| Setting | Meaning |
|---|---|
| `dpi` | The resolution now |
| `startup-effect` | Whether the lights play an effect when the mouse gets power |
| `profile-1.enabled` | Whether the button `next-profile` stops here. One profile stays enabled |
| `profile-1.name` | At most 23 letters |
| `profile-1.polling-rate` | Reports per second: 125, 250, 500 or 1000 |
| `profile-1.dpi` | Up to 5 resolutions for the DPI buttons, such as `"400 800 1600"` |
| `profile-1.default-dpi`, `profile-1.shift-dpi` | The one to start with, and the one while `dpi-shift` is held. Both must be in the list |
| `profile-1.button.back` | What a button does |
| `profile-1.g-shift.back` | What it does while a `g-shift` button is held |
| `profile-1.light.logo` | What the light does while glint does not control it |

There are five profiles. Buttons are `left`, `right`, `middle`, `back`, `forward`, `sniper`, `dpi-down`,
`dpi-up`, `profile`, `wheel-left` and `wheel-right`.

| Action | Example |
|---|---|
| Mouse button | `mouse-left`, `mouse-right`, `mouse-middle`, `mouse-back`, `mouse-forward` |
| Key, with modifiers | `key a`, `key shift`, `key ctrl+shift+esc`, `key super+d`, `key f13` |
| Media function | `media volume-up`, `media play-pause`, `media mute` |
| Function of the mouse | `scroll-left`, `scroll-right`, `dpi-up`, `dpi-down`, `dpi-shift`, `next-profile`, `g-shift` |
| Macro | `macro +shift +h -h -shift 50ms +i -i` |
| Nothing | `none`. An unused place of the mouse is `unset` |

In a macro `+` presses a key, `-` releases it, and a time waits. It runs once per press. Every key must be
released again. Keys are named by their place on a US keyboard, so with another layout `key z` can
type another letter. One button of each profile must stay `mouse-left`.

G HUB empties all macros in the mouse when a profile is turned off there, its own included. Keep a backup of your
settings if you use both.

| Light | Example |
|---|---|
| One color | `fixed #ff0000` |
| Breathing | `breathing #ff0000 5000ms 100%` |
| All colors in turn | `cycle 8000ms 100%` |
| Dark | `off` |

Not supported, with the reason:

| Feature of G HUB | Reason |
|---|---|
| Macros that repeat | G HUB runs them on the computer. How the mouse would store them is not confirmed |
| Actions of G HUB, such as starting a program | They run on the computer. Use a key such as `key f13` and your desktop |
| Light of the DPI display | Not yet |
| Choosing the profile from the computer | Not yet. Use the button `next-profile` |
| Firmware updates | glint never changes firmware |

## Glorious GMMK PRO

This is for the keyboard with the firmware it is sold with. It plays its effects by itself, so you
choose one, glint stores it once, and it goes on without the computer. The keyboard has no command for
colors that are not stored. That is why it has settings but no zones for a [look](lighting.md): an
animation from the computer would wear out its memory.

With the open [Vial](https://get.vial.today) firmware, it is the other way round: the keyboard takes part in
a look, and the Vial app sets the keys. glint does not change firmware.

It has three profiles with three layers each. The names below begin with the place, such as
`profile-1.layer-1.effect`.

| Setting | Meaning |
|---|---|
| `active-profile`, `active-layer` | The place in use, 1 to 3. The Fn keys change it too |
| `polling-rate` | Reports per second: 125, 250, 500 or 1000. For all places |
| `effect` | What the lights do |
| `show-colors` | Whether the colors of single keys cover the effect |
| `color.a`, `color.side-left-1` | The color of one light |
| `key.a`, `key.knob` | What a key, or a press of the knob, does |
| `latency` | The input latency: `2ms`, `8ms` or `16ms` |

Keys have the names of a US keyboard, such as `caps-lock`, `right-shift` or `print-screen`. The side lights
are `side-left-1` to `side-left-8` and `side-right-1` to `side-right-8`, from the back to the front.

| Light | Example |
|---|---|
| Effect with one color | `wave-1 #ff0000 speed 50% brightness 100%` |
| Effect with all colors | `wave-1 rainbow speed 50% brightness 100%` |
| Effect without a choice of color | `glorious speed 50% brightness 100%` |
| Dark | `off` |
| Color of one light | `#ff0000`, `breathing #ff0000`, or `none` to show the effect |

Effects with a color are `wave-1`, `wave-2`, `spiral`, `breathing`, `fixed`, `ripple`,
`pass-without-trace`, `fast-run`, `matrix-1`, `matrix-2`, `digital`, `kamehameha`, `ping-pong` and
`surmount`. Without: `glorious`, `acid`, `rainbow` and `heartbeat`.

| Action | Example |
|---|---|
| Key, also with the left ctrl, shift, alt and super | `key a`, `key ctrl+c`, `key right-alt` |
| Media function | `media play-pause`, `media calculator` |
| Mouse | `mouse-left`, `mouse-back`, `scroll-up`, `scroll-down` |
| Function of the keyboard | `next-profile`, `previous-profile`, `next-layer`, `previous-layer`, `fn` |
| Macro, once per press | `macro +shift +h -h -shift 50ms +i -i` |
| Macro that repeats | `macro-while-held +a 50ms -a 50ms`, or `macro-toggle` until the next press |
| Nothing | `none` |

> [!WARNING]
> Keep at least one key with `fn`, and do not take away keys you need to type the command that brings
> them back. The original settings are in `/var/lib/glint/original-settings`.

Changes to a place that is not in use do not switch to it. Each effect has its own speed, brightness and
color, but glint shows and backs up only those of the effect in use.

Not supported, with the reason:

| Feature | Reason |
|---|---|
| Animations from glint, such as a gradient that flows | Every color would be stored. The effects of the keyboard take one color or all |
| Turning the knob | It is always the volume. The vendor software has no other choice for this keyboard |
| Keys that start a program | The vendor software does that on the computer. Use a key such as `key f13` and your desktop |
| Resetting everything | One wrong step would erase all settings. Restore your backup instead |
| Firmware updates | glint never changes firmware |
