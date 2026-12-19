# First steps

This page shows what you can do with glint today, and what the first run will look like.

## 1. Look for your hardware

Open [Supported hardware](../hardware.md) and compare the IDs with your machine.

For USB devices:

```console
$ lsusb
```

For graphics cards, with the subsystem ID that tells one board maker from another:

```console
$ lspci -nn -v -d ::0300
```

Both commands only list what the kernel already knows.

## 2. Check a data file

`glint check` reads a data file the way the daemon will. It opens no device.

```console
$ cargo run -p glint-cli -- check devices/corsair-commander-core.toml
devices/corsair-commander-core.toml: good, describes Corsair iCUE Commander Core
```

A mistake gives an error with the key, and the line where possible.

## 3. If your device is missing

If it speaks a [protocol glint knows](../reference/protocols.md), it needs one data file. See
[Add a device](../contributing/add-a-device.md).

## What the first run will look like

> [!NOTE]
> Planned. None of these steps work yet.

1. `glint scan` lists your devices and says which ones have a data file. It sends them nothing.
2. For each port of a fan hub, glint asks what is connected. Until you answer, it treats the port as
   a pump.
3. You enable each unverified device by name. If its driver has a known risk, glint shows it first.
4. The daemon takes control, starts every fan and pump at 100 percent, then follows your curves.
