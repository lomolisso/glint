# Command line

```console
glint <COMMAND>
```

| Command | Needs the daemon | Purpose |
|---|---|---|
| [`scan`](#glint-scan) | No | Lists devices and whether glint supports them |
| [`setup`](#glint-setup) | No | Asks what to use and writes a first configuration |
| [`status`](#glint-status) | Yes | Shows devices, speeds, temperatures and alarms |
| [`color`](#glint-color) | Yes | Shows one color on every LED |
| [`look`](#glint-look) | Yes | Shows or sets what lights and screens do |
| [`suspend`, `resume`](#glint-suspend-and-glint-resume) | Yes | Gives all devices back, takes them again |
| [`store`](#glint-store) | Yes | Writes a picture into the memory of a panel |
| [`settings`](#glint-settings) | Yes | Shows and changes buttons, resolution and other settings of a device |
| [`reload`](#glint-reload) | Yes | Makes the daemon read its configuration again |
| [`check`](#glint-check) | No | Checks a data file |
| [`release`](#glint-release) | No, it must be stopped | Returns devices to their own control after a crash |

Commands that need the daemon work for root and members of the group `glint`, except `suspend`,
`resume`, `reload`, `store` and stored `settings`, which need root. They use the socket in
the environment variable `GLINT_SOCKET` if it is set, else `/run/glint/glint.sock`.

A command exits with 0 if it worked. Otherwise it prints what went wrong and what to do next.

## glint scan

```console
glint scan [--all]
```

Lists every device that the kernel knows. It opens no device, sends nothing and needs no root.

| Column | Meaning |
|---|---|
| `DEVICE` | The name to use in the configuration and in looks |
| `DATA FILE` | `shipped` with glint, `local` from `/etc/glint/devices`, or `none` if not supported |
| `VERIFICATION` | How well the [data file](data-files.md) was tested |
| `RELEASE` | How the device gets back to its own control, see [Giving control back](../guide/devices.md#giving-control-back) |

Known risks follow below the table. Graphics cards have many adapters that carry no device for glint.
They are hidden unless you add `--all`.

Some devices have a second interface that glint does not use. It is listed as `unknown`, next to the
supported one.

## glint setup

```console
sudo glint setup [--config <FILE>]
```

Goes through the supported devices and asks:

1. Whether glint may control the device. It shows known risks first, and the default is no.
2. What is connected to each port of a hub: a fan, a pump or nothing. A port without an answer counts
   as a pump.
3. Which temperature the fans should follow, with a starting curve. Without one they run at 100
   percent.

The result goes to `/etc/glint/config.toml`. An existing file is never changed: the new text is
printed instead, so you can copy what you need. Questions and results are separate, so
`glint setup > new.toml` works too once you have a configuration.

## glint status

```console
glint status [--watch] [--json]
```

Shows alarms first, then devices, speeds and temperatures. `--watch` repeats it every second. `--json`
prints the list of devices as in the [API](api.md), with `--watch` one line per second.

| State | Meaning |
|---|---|
| `running` | glint controls it |
| `disabled` | You have not enabled it. It gets no data |
| `released` | It controls itself |
| `failed` | glint gave up, the error is shown |

`pump?` marks a port that counts as a pump because the configuration does not say what is connected.

## glint color

```console
$ glint color 8c1625
```

Shows one color on every LED, and leaves screens as they are. With a leading `#` the color needs
quotes, because a shell reads `#` as the start of a comment.

## glint look

```console
$ glint look show > look.toml
$ glint look apply look.toml
```

`show` prints the current look in the format of a look file. `apply` replaces it. It stays after a
restart. If the file has a mistake, nothing changes.

The daemon keeps its own copy of each picture until another look is set, and `show` prints the path of
that copy. Put the path of your own file back before you keep the output.

### Look files

```toml
[[lights]]
effect = "colorshift"
colors = ["#750017", "#cb4d66"]
speed = 4
order = [
    { device = "corsair-commander-core", zone = "pump" },
    { device = "corsair-commander-core", zone = "port 1", leds = [33, 0] },
]

[[screens]]
device = "corsair-elite-lcd-cap"
picture = "cat.gif"
brightness = 60
rotation = 90

[[panels]]
device = "gigabyte-aorus-rtx-4090-master-lcd"
layout = 1
```

| Key in `lights` | Meaning |
|---|---|
| `effect` | Name of the [effect](../guide/lighting.md#effects) |
| `colors`, `speed`, `brightness` | Settings of the effect. Its defaults if left out |
| `stops` | Colors of `gradient`, `flow` and the temperature effects, such as `{ at = 40, color = "#cb4d66" }`, or the name of an entry in `[gradients]` |
| `sensor` | For temperature effects, such as `{ device = "corsair-commander-core", sensor = "coolant" }` |
| `order` | The LEDs, as in [LED order](../guide/lighting.md#led-order) |

| Key in `screens` | Meaning |
|---|---|
| `device` | Name of the screen |
| `picture` | A PNG, JPEG or GIF file. A relative path starts at the folder of the look file |
| `brightness` | 0 to 100 |
| `rotation` | 0, 90, 180 or 270 |

The keys in `panels` are in [Screens](../guide/screens.md#aorus-lcd-edge-view).

LEDs that no light mentions are off. A device with a known risk, such as graphics card lights, gets
nothing then and keeps its colors. A missing device is skipped. An unknown effect, or an unknown
zone of a present device, is an error.

## glint suspend and glint resume

`suspend` gives all devices back to their own control while the daemon keeps running, for example
before the computer sleeps. `resume` takes control again. Both need root.

Memory modules and graphics card lights cannot be released. They keep their last colors.

## glint store

```console
$ sudo glint store gigabyte-aorus-rtx-4090-master-lcd wave.gif
```

Writes a picture into the memory of a panel and waits for the end. Asks first, `--yes` skips the
question. That memory wears out, see [Store a picture](../guide/screens.md#store-a-picture).

## glint settings

```console
glint settings <DEVICE> [NAME[=VALUE]]... [--file <FILE>] [--yes]
```

| Call | Result |
|---|---|
| Only the device | Prints all settings as TOML, for `--file` |
| With names | Shows these settings, or all of a group such as `profile-1`, and what they accept |
| With `NAME=VALUE` or `--file` | Changes what differs, and shows old and new values |

Settings that the device keeps without power need root. glint asks first, `--yes` skips the question.
See [Settings of a device](../guide/settings.md).

## glint reload

Makes the daemon read `/etc/glint/config.toml` again. Needs root. A device that was given up gets
another chance, except on a graphics card. If the file has a mistake, the old configuration
stays in use and the mistake is printed.

## glint check

```console
glint check <FILE>
```

Reads a [data file](data-files.md) the way the daemon does: syntax, unknown keys, parameters of the
driver and safety rules. It opens no device, and needs no root.

```console
$ glint check devices/corsair-commander-core.toml
devices/corsair-commander-core.toml: good, describes Corsair iCUE Commander Core
```

`check` looks at one file. Whether two files match the same device, and whether the file name equals
the `id`, is checked when all files are loaded, for example by `glint scan`.

## glint release

```console
sudo glint release
```

Returns the devices that a crashed daemon left behind. It finds them through the files the daemon
stores before it takes control. While the daemon runs, use `sudo glint suspend` instead.
