# Installation

There are no packages yet. glint is built from source.

## Requirements

| Requirement | Detail |
|---|---|
| System | Linux. The daemon will expect systemd for crash recovery, see [Safety](../guide/safety.md#after-a-crash) |
| Rust | 1.99 or later, from [rustup](https://rustup.rs) |
| Hardware | None, to build and test |

## Build

```console
$ git clone https://github.com/lomolisso/glint
$ cd glint
$ cargo build --release
```

This gives two programs in `target/release`:

| Program | Purpose | State |
|---|---|---|
| `glint` | Command line | `check` works, the rest is planned |
| `glintd` | Daemon that owns the devices | Planned, it exits with an error |

## Test

```console
$ cargo test --workspace
```

The tests use fake devices and recordings. They never open a real device, so they are safe to run on
any machine.

## Planned

The first release will add systemd units and an example configuration. The daemon will run as root
and be the only program that opens a device. No udev rules are needed for that.

## Next

[First steps](first-steps.md)
