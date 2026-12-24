# API

Programs talk to the daemon through [Varlink](https://varlink.org) on a Unix socket: JSON messages,
with an interface file that describes every method. The `glint` command uses nothing else.

> [!NOTE]
> Names may change before the first release.

| Item | Value |
|---|---|
| Socket | `/run/glint/glint.sock` |
| Access | root and the group `glint` |
| Interface | `dev.glint.Control` |
| Interface file | [`dev.glint.Control.varlink`](https://github.com/lomolisso/glint/blob/main/crates/glint-client/src/dev.glint.Control.varlink) |
| Rust library | `glint-client` |

## What it can change

| Through the API | Only in `/etc/glint/config.toml` |
|---|---|
| Lights, screens and settings of devices | Which devices glint uses |
| Giving control back, taking it again and reading the configuration again, for root only | What is connected to each port |
| | Curves and speeds |

So a theme or script can never slow a fan down, or accept the risk of a device for you. The API
reports speeds and temperatures, but has no method to set a speed. What writes
permanent memory is for root only, and no method names a raw register.

## From a shell

`varlinkctl` is part of systemd. It needs no glint library.

```console
$ varlinkctl call /run/glint/glint.sock dev.glint.Control.GetDevices '{}'
$ varlinkctl call --more /run/glint/glint.sock dev.glint.Control.Watch '{}'
```

`glint status --json` prints the same list of devices.

## From Rust

```rust,ignore
use glint_client::Client;

let mut glint = Client::connect()?;
for device in glint.devices()? {
    println!("{}: {:?}", device.name, device.state);
}

let mut look = glint.look()?;
look.lights.clear();
glint.set_look(&look)?;
```

| Method | Purpose |
|---|---|
| `devices`, `watch` | All devices with speeds and temperatures, once or every second |
| `look`, `set_look` | Lights and screens, as in a [look file](cli.md#look-files) |
| `set_frame` | One color per LED of a device, for your own animations |
| `release`, `resume` | Give control of all devices back, take it again. For root |
| `reload` | Read the configuration file again. For root |
| `store_picture` | Write a picture into the memory of a panel, see `storing` of the device for the end. For root |
| `settings`, `set_settings` | Everything else a device can do, see [Settings of a device](../guide/settings.md). Stored ones for root |

Every call except `set_frame` waits for its answer, at most 30 seconds.
`Client::connect` uses the path in the environment
variable `GLINT_SOCKET` if it is set. The messages of `glint_client::Error` say what to do next.

## Frames from outside

`SetFrame` shows colors at once and hides the look on that device. The look returns when the
connection closes or a look is set. So keep the connection open while your animation runs.

Call it with `oneway`. There is no answer then, also not for a mistake.

## Messages

Each message is a JSON object that ends with a zero byte, at most 1 MiB long.

```text
{"method":"dev.glint.Control.SetLook","parameters":{"look":{"lights":[],"screens":[],"panels":[]}}}
{"parameters":{}}
```

| Error | Meaning |
|---|---|
| `dev.glint.Control.Invalid` | The request has a mistake, see `message`. Nothing changed |
| `dev.glint.Control.NoSuchDevice` | No device has this name |
| `dev.glint.Control.NotAllowed` | Only root may do this |

New methods and optional fields may appear at any time. A breaking change gets a new interface name.

## Interface

```text
{{#include ../../../crates/glint-client/src/dev.glint.Control.varlink}}
```
