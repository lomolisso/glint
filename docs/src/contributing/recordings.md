# Record traffic

A recording is a text file with the bytes between a program and a device. glint replays it in tests
and compares its own bytes with it. That shows that a ported driver does the same as its source,
without the hardware.

The format is described in the [architecture](../architecture.md#recordings).

## What makes a good recording

- It comes from a program that is known to work with the device, such as OpenLinkHub.
- It is short. A few operations of each kind are enough.
- It covers the start, colors, speeds if the device has them, and the exit.
- Its first line names the program, its version, the device and the firmware.

## Make one from a log

`glint-convert-log` turns a log of hidraw calls into a recording. It cuts the log into operations,
keeps a few of each and masks serial numbers.

It knows the protocols `corsair-hub` and `corsair-lcd`. Each line of the log holds the time in
seconds, the node, the call and the bytes:

```text
12.000120 hidraw4 write 00 08 02 13
12.001090 hidraw4 read 00 02 00 02 00 13
```

The calls are `write`, `read`, `set-feature` and `get-feature`. A line that starts with `#` says what
the program was asked to do.

```console
$ cargo run -p glint-convert-log -- traffic.log \
    --node hidraw4 --protocol corsair-hub \
    --serial YOUR_SERIAL_NUMBER \
    --title "OpenLinkHub 0.9.7 driving a Commander Core, firmware 2.0.19" \
    --out recordings/my-hub.rec
```

`--serial` is required. Repeat it for every device in the log. `--keep` sets how many operations of
one kind are kept, 2 by default.

> [!CAUTION]
> Read the file before you share it. Masking only finds the serial numbers you name.

> [!NOTE]
> Planned: recording with glint itself, while it controls a device.

## What is compared

Bytes inside an operation must be equal. The order of operations is glint's own, because it differs
on purpose: speeds come before lights, for example. A difference inside an operation is listed next to
the test, with its reason.
