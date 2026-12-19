# Command line

```console
glint <COMMAND>
```

| Command | State | Purpose |
|---|---|---|
| [`check`](#glint-check) | Works | Checks a data file |
| [`scan`](#glint-scan) | Planned | Lists devices and whether glint supports them |
| [`release`](#glint-release) | Planned | Returns devices to their own control after a crash |

A planned command exists, but exits with an error that says it is not implemented. Commands for
lights, curves and screens do not exist yet.

`glint --help` and `glint --version` do what you expect.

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

It exits with 0 if the file is good. Otherwise it prints the mistake and exits with an error.

`check` looks at one file. Whether two files match the same device, and whether the file name equals
the `id`, is checked when all files are loaded, for example by `cargo test`.

## glint scan

> [!NOTE]
> Planned.

Will list every device with its name, its data file, its verification, its release kind and whether
you enabled it. It will send nothing to unverified devices.

## glint release

> [!NOTE]
> Planned.

Will return the devices that a crashed daemon left behind. It finds them through the files the daemon
stores before it takes control. It will refuse to run while the daemon is alive.
