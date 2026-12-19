# Add a device

A device that speaks a protocol glint knows needs one data file. You write no code.

## 1. Find out which protocol it speaks

Look at the [protocols](../reference/protocols.md) and at the devices that use them. Good signs that
your device speaks one of them:

- OpenRGB, OpenLinkHub or liquidctl handles it with the same code as a device that is listed here.
- It is a sibling of a listed device, and one of these projects confirms it.

A similar name is not enough. If no protocol fits, see [Add a protocol](add-a-protocol.md), or open an
issue with the IDs of your device.

## 2. Collect the IDs

These commands only read what the kernel knows.

| Bus | Command | Gives |
|---|---|---|
| USB | `lsusb` | Vendor and product |
| USB | `lsusb -t` | Interfaces |
| Graphics card | `lspci -nn -v -d ::0300` | Device and subsystem |
| Graphics card | `grep . /sys/bus/i2c/devices/i2c-*/name` | Adapter names |
| Memory | `sudo dmidecode -t memory` | Part number |

> [!CAUTION]
> Do not run `i2cdetect` or other bus scanners. A scan sends bytes to every address, and on these
> buses some of them change memory or monitor settings.

## 3. Write the file

Copy the file of a device with the same protocol, for example:

```console
$ cp devices/corsair-commander-core-xt.toml devices/my-hub.toml
```

Then change it:

1. Set `id` to the file name without `.toml`, and `name` to the product name.
2. Set the IDs in the `match` section.
3. Set `verification = "unverified"` and remove `evidence`.
4. List in `sources` where each ID and parameter comes from.
5. Adjust `[protocol-params]`. Every key is in the [reference](../reference/data-files.md#parameters).
6. For a hub, describe each channel. Use `role = "pump"` for a fixed pump, and `role = "fan"` with
   `ask = true` for a port where anything can be connected.

Include only what the device cannot report by itself.

## 4. Check it

```console
$ cargo run -p glint-cli -- check devices/my-hub.toml
$ cargo test -p glint-drivers
```

The first command checks the file by itself. The second also finds another file that matches the same
device.

## 5. Try it on your hardware

Put the file in `/etc/glint/devices`, enable the device in `/etc/glint/config.toml` and start the
daemon. See [first steps](../start/first-steps.md). Stay at the computer, watch speeds and
temperatures with `glint status --watch`, and stop the daemon if anything looks wrong.

An `unverified` file is a welcome contribution too.

Once it works for you, raise `verification`:

| Value | Evidence |
|---|---|
| `hardware` | A [recording](recordings.md) in `recordings/` |
| `community` | A link to your report |

## 6. Open a pull request

The template asks for the output of `glint check` and for your sources. A pull request with only data
files and recordings gets no code review.
