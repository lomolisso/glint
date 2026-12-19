# Lighting

glint computes every frame on the computer and sends plain colors. It never uses the effects stored
in a device, and never saves colors to it.

> [!NOTE]
> In progress. Effects and LED order are being ported. Setting them from the configuration or the
> command line is planned.

## Zones

Each device reports its LEDs as zones, such as a pump ring, one fan or one motherboard header.

| Device | Control |
|---|---|
| Corsair hubs, Corsair memory | Every LED |
| MSI motherboard | Every LED on the addressable headers |
| Gigabyte graphics card | One color for the whole card |

## LED order

An effect runs over one line of LEDs. You decide which LEDs form that line, from any devices, in any
order. The line is a list of segments:

| Field | Meaning |
|---|---|
| `device` | Name of the device, as the scan will report it |
| `zone` | Name of the zone |
| `leds` | First and last LED, counted from 0. The whole zone if left out, backwards if the first is larger |

An unplugged device is skipped and the others go on. An unknown zone or LED is an error.

## Effects

| Field | Meaning |
|---|---|
| `effect` | Name of the effect |
| `colors` | Colors, written as `"#8c1625"` |
| `speed` | Seconds per cycle in most effects, so larger is slower |
| `brightness` | 0 to 100 |

The formulas come from OpenLinkHub, so an effect should look the same in both programs. These are
being ported:

| Group | Effects |
|---|---|
| One color at a time | `static`, `off`, `colorpulse`, `colorshift`, `colorwarp`, `gradient` |
| Rainbows | `rainbow`, `spiralrainbow`, `pastelrainbow`, `pastelspiralrainbow`, `watercolor` |
| Moving | `circle`, `circleshift`, `spinner`, `wave`, `marquee`, `rotator`, `sequential`, `rotarystack`, `visor` |
| Random and layered | `storm`, `flickering`, `nebula`, `arc`, `rain` |
| Temperature | `cpu-temperature`, `gpu-temperature`, `liquid-temperature`, `probe-temperature` |

## When glint stops

Hubs and the MSI board return to their own colors. Memory and the graphics card have no known way
back, and keep the last colors until power off. See
[Giving control back](devices.md#giving-control-back).
