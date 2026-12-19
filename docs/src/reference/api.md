# API

Programs talk to the daemon through [Varlink](https://varlink.org) on a Unix socket: JSON messages,
with an interface file that describes every method.

> [!NOTE]
> Planned. The interface file exists, but no daemon answers it yet. Names may change before the first
> release.

| Item | Value |
|---|---|
| Socket | `/run/glint/glint.sock` |
| Interface | `dev.glint.Control` |
| Interface file | [`dev.glint.Control.varlink`](https://github.com/lomolisso/glint/blob/main/crates/glint-client/src/dev.glint.Control.varlink) |
| Rust library | `glint-client` |

## Interface

```text
{{#include ../../../crates/glint-client/src/dev.glint.Control.varlink}}
```

## Planned methods

| Group | Purpose |
|---|---|
| Devices | List, scan |
| Lighting | Fixed color, effect, colors per LED |
| Cooling | Curves, status, turning a channel into a pump |
| Screens | Pictures and settings |
| Readings | A stream of temperatures and speeds |

## Rules that will hold

- No method writes permanent memory or names a raw register.
- A speed under the limit of a channel is an error that states the limit.
- Access is limited to root and the group `glint`.
- New methods and optional fields may appear at any time. A breaking change gets a new interface name.
