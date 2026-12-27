# Data files

A data file tells glint how to recognize one device, which protocol it speaks and which limits apply.
It is a TOML file in `devices/`, and its name equals its `id`.

To write one, follow [Add a device](../contributing/add-a-device.md). This page is the reference.

## Example

```toml
{{#include ../../../devices/corsair-elite-lcd-cap.toml}}
```

## Device

| Key | Required | Meaning |
|---|---|---|
| `schema` | Yes | Format version, `1` |
| `id` | Yes | Stable name in lower case letters, digits and hyphens. Equals the file name without `.toml` |
| `name` | Yes | Name for people |
| `type` | Yes | `hub`, `screen`, `memory`, `gpu`, `motherboard`, `keyboard` or `mouse` |
| `protocol` | Yes | Name of the driver, see [Protocols](protocols.md) |
| `verification` | No | `hardware`, `community` or `unverified`, which is the default |
| `evidence` | Unless unverified | List of recordings in the repository, or links |
| `sources` | Yes | List of where the IDs and parameters come from |

## Match

Exactly one of these sections. All values are exact unless noted.

### `[match.hid]`

| Key | Required | Meaning |
|---|---|---|
| `vendor`, `product` | Yes | USB IDs, such as `0x1b1c` |
| `interface` | No | Interface number, if the device has several |
| `usage-page`, `usage` | No | Usage page and usage of one of the top-level collections in the report descriptor |

### `[match.gpu-i2c]`

| Key | Required | Meaning |
|---|---|---|
| `vendor`, `device`, `subvendor`, `subdevice` | Yes | PCI IDs of the card |
| `adapter` | Yes | Name of the adapter without its PCI location, such as `NVIDIA i2c adapter 1` |
| `address` | Yes | 7-bit I2C address |

### `[match.memory]`

| Key | Required | Meaning |
|---|---|---|
| `part-prefix` | Yes | Start of the part number, at least 5 characters |
| `base-address` | Yes | Address of the light controller in slot 0. The slot number is added to it |

### Blocked addresses

No data file can reach these. They hold memory contents, memory power and monitor control.

| Bus | Addresses |
|---|---|
| Memory | `0x30` to `0x37`, `0x48` to `0x57` |
| Graphics card | `0x30`, `0x37`, `0x50` to `0x57` |

## Cooling

One `[[cooling]]` section per channel, only for protocols with cooling.

| Key | Required | Meaning |
|---|---|---|
| `channel` | Yes | Number of the channel |
| `name` | Yes | Name for people |
| `role` | No | `pump` or `fan`. A missing role means `pump` |
| `ask` | No | For fans: anything can be connected here, so it counts as a pump until the user answers |
| `min-percent` | No | Raises the lowest speed. Under 50 for a pump or 20 for a fan is an error |
| `zero-rpm` | No | The fan may stop. Needs `evidence` |
| `evidence` | With `zero-rpm` | Why stopping is safe |

## Parameters

`[protocol-params]` is always present, even if it is empty. Each driver defines its own keys.

### `corsair-hub`

| Key | Meaning |
|---|---|
| `packet-size` | Report size without the report number, `64` or `384` |
| `first-led-port` | What the first LED record describes: `pump` or `external` |
| `cooler-info` | Whether the hub knows its pump version and radiator size |
| `restart-led-ports` | Whether the LED ports must be started again after their types are set |

### `corsair-lcd`

| Key | Meaning |
|---|---|
| `size` | Width and height in pixels |

### `corsair-ddr5`

| Key | Meaning |
|---|---|
| `leds` | LEDs per module, 1 to 20 |
| `reversed` | Whether the first color sent belongs to the last LED |
| `product-ids` | Product numbers the module may report. glint leaves any other module alone |

### `msi-mystic-185`

| Key | Meaning |
|---|---|
| `onboard-leds` | LEDs on the board itself, at most 10 |
| `jrgb-slot` | Position of the 12 V header in the onboard color packet, 0 to 10, if the board has one |
| `headers` | Addressable headers: `jrainbow1`, `jrainbow2`, `jrainbow3` |

### `gigabyte-gpu`

| Key | Meaning |
|---|---|
| `rings` | Fan rings with 8 colors each, at most 3. Without it the whole card has one color |
| `areas` | Lights with one color each, as `{ id = 3, name = "Front" }`. The protocol knows the areas 3, 5 and 6 |

### `aorus-lcd`

No parameters.

### `logitech-hidpp`

| Key | Meaning |
|---|---|
| `lights` | Names of the lights, in the order in which glint controls them |
| `stored-lights` | The same names in the order in which a stored profile has them, at most 2 |
| `buttons` | Names of the buttons, in the order of a stored profile, at most 16 |

### `glorious-gmmk`

| Key | Meaning |
|---|---|
| `keys` | Names of the keys with their place in the tables of the keyboard, 0 to 119 |
| `other-lights` | The same for lights that are not under a key |
| `dark-keys` | Keys without a light, such as a knob |

### `vialrgb`

No parameters. The keyboard says where its lights are. A data file for another keyboard only needs its
name and USB numbers. Interface 1, usage page `0xff60` and usage `0x61` are the same for all.

## Local files

> [!NOTE]
> The rules below are built into the core. The daemon applies them.

Files in `/etc/glint/devices` add devices or replace shipped ones with the same `id`. No rebuild is
needed.

- They must belong to root and be writable by nobody else.
- They follow the same rules as shipped files. They also cannot turn a channel into a fan if the
  shipped file calls it a pump or asks about it.
- A file with a mistake is reported and skipped. The others still load.

## Editor support

`schemas/` holds a JSON schema per protocol. Editors with a TOML language server can use it to
complete and check keys.
