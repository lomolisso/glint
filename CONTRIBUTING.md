# Contributing to glint

The most useful contribution is a device glint does not know yet. Often that is one data file and no
code.

| You want to | Guide |
|---|---|
| Add a device with a known protocol | [Add a device](docs/src/contributing/add-a-device.md) |
| Add a new protocol | [Add a protocol](docs/src/contributing/add-a-protocol.md) |
| Show that a driver sends the right bytes | [Record traffic](docs/src/contributing/recordings.md) |
| Know the rules and how reviews work | [How to contribute](docs/src/contributing/index.md) |

Before a pull request:

```console
$ cargo fmt --all --check
$ cargo clippy --workspace --all-targets -- -D warnings
$ cargo test --workspace
```

The tests need no hardware and open no device.

**Never send unknown commands to a device to see what happens.** Some controllers do not recover.
