# Architecture

glint is one daemon that owns the devices, a client library and a command line. This page explains
how the parts fit together and which rules hold everywhere.

## Parts

| Crate | Contents |
|---|---|
| `glint-core` | Safe value types, device traits, data files, transports, sessions, recordings, test doubles |
| `glint-drivers` | One directory per protocol, and the registry |
| `glint-effects` | Effects, LED order across devices, pictures and gauges for screens |
| `glint-cooling` | Temperature sources, curves, failsafes |
| `glint-client` | The public API: Varlink on a Unix socket |
| `glint-daemon` | `glintd`, which owns the devices and runs the threads |
| `glint-cli` | The `glint` command |

Two tools help with development: `tools/convert-log` makes recordings from logs, and
`tools/docs-gen` writes the supported hardware page.

Besides the code, `devices/` holds one data file per device, `recordings/` holds traffic of
reference programs, and `schemas/` holds a JSON schema per protocol for editors.

```text
glint (CLI), themes, scripts
        | Varlink
     glintd ---- cooling thread: temperatures -> curves -> duties
        |  |---- effects thread: effects -> colors per device
        |  \---- panels thread: values for screens that draw by themselves
        | newest value wins
  device threads, one per HID device or I2C bus
        | session: marker, init, release
     driver -> transport -> hardware
```

## From a device to a driver

1. Discovery reads sysfs. It opens no device and sends nothing.
2. The catalog looks for a data file that matches. Files in `/etc/glint/devices` win over shipped ones.
3. An **unverified** device, or one whose driver names a `risk`, is only listed. glint opens it once the user enables it by name.
4. The core checks the address against its deny list, opens the transport and hands it to the driver.
5. A session stores a crash marker, then lets the driver take control.

## Safety rules

These are enforced by the core, above the drivers and the data files.

| Rule | Where |
|---|---|
| A pump never runs below 50 percent, a fan never below 20. A fan may stop only if its data file allows it, with evidence | `types::Duty` cannot hold another value, and `session::Session` applies the limits of its own device to every write |
| A channel nobody described is a pump, and so is one the data file must `ask` about, until the user answers. Nobody can turn a pump into a fan, also not with a local data file | `data::channels`, `data::Catalog` |
| A pump that is missing at the start ends the session, so the device cools by itself | `session::Session` |
| A pump that reads 0 RPM for several seconds runs at 100 percent and raises an alarm | `glint-cooling::keeper` |
| A failed speed write is repeated, then the device is started again, then given back | `glint-cooling::keeper` |
| Zero, negative and extreme temperatures are errors, not readings | `types::Celsius` |
| A failed or old reading means 100 percent | `glint-cooling` |
| Every channel starts at 100 percent, before any light is set up | shared driver suite |
| Without a fresh duty for 5 seconds, a device goes to 100 percent by itself | `glint-cooling::keeper` |
| A driver with cooling must have a command that gives control back | compile error in the registry |
| Addresses of memory contents, memory power and monitors are never touched. The bus decides which rules apply, not the data file | `transport::I2cAddress` |
| After the release nothing is sent until the session resumes | `session::Session` |
| A driver reaches only the chip it was opened for | the transport has one fixed address |
| Nothing writes flash or other permanent memory, except on an explicit request: `Panel::start_upload` (`glint store`), and stored settings (`glint settings`) | `Session::start_change`, shared driver suite. The suite does not run uploads |

### Giving control back

Every driver declares how its device returns to its own behavior:

| Kind | Meaning |
|---|---|
| `Command` | A fixed sequence, with the reply checked |
| `Snapshot` | The state read before the first write is written back |
| `None` | No way back is known. Lights only: they keep their last colors until power off |
| `Unneeded` | The device always runs by itself. glint only changes its settings, so nothing has to be given back |

A session releases its device when it is dropped, after an error and on a normal stop. A crash is
covered by the marker: it names the device and holds the snapshot, and `glint release` uses it on a
new handle.

## Data files

A data file says which devices it matches, which protocol they speak and how to fill in the
parameters of that protocol. It never contains packets. See `devices/` for examples.

| Key | Meaning |
|---|---|
| `schema` | Format version, 1 |
| `id` | Stable name, the same as the file name |
| `name`, `type` | For people: `hub`, `screen`, `memory`, `gpu`, `motherboard`, `keyboard` or `mouse` |
| `protocol` | Name of the driver |
| `verification` | `hardware`, `community` or `unverified` (default) |
| `evidence` | Recordings in this repo, or links. Required unless unverified |
| `sources` | Where the numbers come from |
| `[match.hid]` | `vendor`, `product`, optionally `interface`, `usage-page`, `usage` |
| `[match.gpu-i2c]` | The four PCI IDs, `adapter` and `address` |
| `[match.memory]` | `part-prefix` and `base-address`, the address in slot 0 |
| `[[cooling]]` | `channel`, `name`, `role`, optionally `ask`, `min-percent`, `zero-rpm` with `evidence` |
| `[protocol-params]` | Parameters, defined by the driver |

Unknown keys are errors. `glint check <file>` reads a file the way the daemon does.

## Drivers

A driver is a directory in `glint-drivers`:

- `wire.rs`: pure functions that build and read packets.
- `mod.rs`: the `DRIVER` entry, the parameters and the conversation with the device.
- `tests.rs`: test vectors, replayed recordings and the fixtures for the shared suite.

Add its name to the `drivers!` list in `lib.rs`. Nothing else changes. `cargo test` then runs the
shared suite on it, which makes every single transfer fail once and checks that the device is still
released, that bad replies cause no panic, and that the safety rules above hold.

## Recordings

A recording is a text file with the traffic between a program, mostly a reference one, and a device:

```text
# OpenLinkHub 0.9.7 driving a Commander Core, firmware 2.0.19
@ software-mode | after `start`
0.002642 out 65 00 08 01 03 00 02
0.017614 in 64 00 01
```

- `@` starts an operation, with a note after the bar.
- A transfer is the time in seconds, the kind, the length and the bytes. Trailing zeros are left out.
- Kinds are `out`, `in`, `set-feature` and `get-feature` for HID, `write-byte`, `read-byte` and
  `write-block` for SMBus (register first), `raw-write` and `raw-read` for plain I2C.

Tests compare bytes **inside** an operation, and they must be equal. The order of operations is
glint's own, because it differs on purpose: speeds come before lights, for example.

## Where glint differs from its references

| Topic | Reference | glint |
|---|---|---|
| Failed temperature | OpenLinkHub assumes 50 C or uses another sensor | 100 percent |
| First speed | OpenLinkHub sets 50 percent, after the lights | 100 percent, before the lights |
| Unchanged speeds | OpenLinkHub sends them when a temperature or step changes | Sent again every 5 seconds |
| Lowest pump speed | OpenLinkHub allows 20 percent on the Core XT | 50 percent on every hub |
| Release | OpenLinkHub does not read the reply, and does nothing after a crash | Reply checked, also after a crash |
| Last packet of a picture | OpenLinkHub leaves out the final flag if the size is a multiple of 1016 | Always flagged |
| Graphics card lights | OpenRGB probes every adapter and sets five zones | One adapter, and the areas that the vendor software uses |
| Memory identification | OpenRGB can read memory contents over the bus | Only through the kernel driver |
