# Installation

There are no packages yet. glint is built from source.

## Requirements

| Requirement | Detail |
|---|---|
| System | Linux with systemd, which handles [crash recovery](../guide/safety.md#after-a-crash). For Windows, see [Windows](windows.md) |
| Kernel modules | `i2c-dev` for graphics cards and memory, `spd5118` to recognize DDR5 memory |
| Rust | 1.99 or later, from [rustup](https://rustup.rs) |
| Hardware | None, to build and test |

## Build

```console
$ git clone https://github.com/lomolisso/glint
$ cd glint
$ cargo build --release
```

This gives two programs in `target/release`:

| Program | Purpose |
|---|---|
| `glint` | Command line |
| `glintd` | Daemon, the only program that controls devices |

`glint scan` and `glint check` work right away, without the daemon and without root.

## Test

```console
$ cargo test --workspace
```

The tests use fake devices and recordings. They never open a real device, so they are safe to run on
any machine.

## Install

```console
$ sudo dist/install.sh
```

This copies both programs to `/usr/bin`, installs the systemd units, creates the group `glint` and
loads `i2c-dev`. It starts nothing. The daemon runs as root, so no udev rules are needed.
`sudo dist/install.sh remove` takes it away again, except your configuration, the last look and the
group. To update, build and install again, then run `sudo systemctl restart glintd`.

To set lights without root, join the group `glint`, then log out and in again:

```console
$ sudo usermod -aG glint $USER
```

## Next

[First steps](first-steps.md)
