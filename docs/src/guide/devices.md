# Devices and control

This page explains how glint finds a device, when it takes control, and how it gives control back.

## Terms

| Term | Meaning |
|---|---|
| Data file | Describes one device: how to recognize it, which protocol it speaks, its limits |
| Protocol | The language a device speaks. One driver per protocol |
| Software mode | The device does what a program says |
| Hardware mode | The device follows its own stored behavior |
| Session | The time between taking control and giving it back |
| Channel | One output for a fan or pump |
| Zone | One run of LEDs, such as a fan or a header |
| Duty | The speed of a fan or pump in percent |

## Finding a device

glint reads what the kernel lists in sysfs. It sends nothing and scans no bus.

| Bus | Recognized by |
|---|---|
| USB (HID) | Vendor and product ID, and the interface if needed |
| Graphics card (I2C) | All four PCI IDs, the name of the adapter and one address |
| Memory (SMBus) | Start of the part number, from the kernel driver `spd5118` |

Some boards protect the memory from writes, and the kernel then cannot read the part number. Leave the
protection on: glint uses the memory list of the firmware instead. That list does not say which module
is which, so it only helps if all modules are the same.

IDs must match exactly. The part number is the only one that can be given by its start. glint does
not try other adapters or addresses if the device does not answer.

## Enabling a device

A matching ID does not prove that writing is safe. So glint does not open a device until you enable
it by name in the [configuration](cooling.md), if either is true:

- Its data file is `unverified`.
- Its driver names a known risk, even if the device is verified.

[Supported hardware](../hardware.md) shows both.

## Taking control

1. The way back is stored in a file: the name of the device and, where needed, its current state.
2. The device enters software mode.
3. Every fan and pump is set to 100 percent.
4. Lights and the rest are set up.

If any step fails, glint gives the device back.

## Giving control back

| Release | What happens | Used for |
|---|---|---|
| `command` | A fixed sequence, with the reply checked | Every driver with cooling, and the LCD cap |
| `snapshot` | The state read before the first write is written back | MSI motherboard lights, keyboards with Vial firmware |
| `none` | Nothing. The last state stays until power off | Memory, graphics card lights and panel |

A driver that controls cooling without a `command` release does not compile.

## One owner

Two programs that talk to the same device disturb each other. Stop OpenLinkHub, OpenRGB or similar
tools before you run glint on a device they control.

The daemon refuses to start twice. It also takes no device while OpenLinkHub, OpenRGB,
CoolerControl or liquidctl runs. Stop that program, then run `sudo glint reload`.

glint does not notice the Vial app. While you use it, turn the keyboard off for glint: set
`enabled = false` for it in the [configuration](cooling.md), then run `sudo glint reload`.

## When a device disappears

A USB device that is unplugged is looked for every 3 seconds and starts again by itself, at 100
percent. A device without a serial number is recognized by its USB port, so plug it in where it was. After
a move to another port, or for a device that is neither in the configuration nor was there at the start,
restart the daemon.

A graphics card light that failed once is left alone until the daemon starts again.

## Sleep

`glint-sleep.service` gives all devices back before the computer sleeps and takes them again when it
wakes up. `sudo glint suspend` and `sudo glint resume` do the same by hand.
