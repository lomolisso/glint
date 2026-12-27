# Credits and differences

glint exists because others worked out these protocols and published their code. This page says what
glint takes from each project, and where and why it does something else.

## Projects

| Project | License | What glint uses |
|---|---|---|
| [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub) | GPL-3.0-or-later | Corsair hubs and LCD cap, part of the DDR5 driver, all effects but `flow`, the idea of the gauges and the orbit |
| [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) | GPL-2.0-or-later | Gigabyte graphics cards, MSI motherboards, identification of DDR5 modules, live lights of Logitech mice, keyboards with Vial firmware |
| [vial-qmk](https://github.com/vial-kb/vial-qmk) | GPL-2.0-or-later | Lights of keyboards with Vial firmware |
| [libratbag](https://github.com/libratbag/libratbag) | MIT | Stored profiles of Logitech mice |
| [liquidctl](https://github.com/liquidctl/liquidctl) | GPL-3.0-or-later | Protocol notes on the Commander Core, safety practice, tests with fake devices |
| [aorus-rtx30-lcd](https://github.com/whiwoon/aorus-rtx30-lcd) | MIT | Protocol of the LCD Edge View panel |
| [aorus-lcd](https://github.com/abdullahkavakli/aorus-lcd) | GPL-3.0-or-later | The same panel on newer cards |

Two ideas came from elsewhere. libratbag describes devices in data files that name a driver. [Hypercolor](https://github.com/hyperb1iss/hypercolor) runs a shared
test suite over its drivers.

## Why a separate project

**OpenLinkHub** is excellent Corsair software with a narrow scope. Its contributing guide keeps other
brands out and asks for one dedicated driver per device, without a shared framework. glint needs the
opposite: many brands, and a shared interface, so that a new device is often only a data file.

**OpenRGB** covers far more lighting hardware than glint. It controls lights, while glint puts cooling
first and builds its rules around that.

**liquidctl** is a command line tool and library for coolers. It sets a device and exits. glint keeps
running, because curves and animations need that.

If one of them does what you need, use it. glint supports few devices.

## Where glint behaves differently

### Compared with OpenLinkHub

| Topic | OpenLinkHub | glint | Why |
|---|---|---|---|
| Failed temperature | Assumes 50 C, or uses another sensor | 100 percent | A guess can hide a real problem |
| First speed | 50 percent, after the lights are set up | 100 percent, before the lights | Otherwise the hub waits about half a second in software mode without a speed |
| Unchanged speeds | Sent when a temperature or step changes | Sent again every 5 seconds | A lost write repairs itself |
| Lowest pump speed | Core XT allows 20 percent | 50 percent on every hub | The hub cannot tell a pump from a fan |
| Exit | Does not read the reply | Reply checked | A lost command would leave the hub in software mode |
| Crash | Nothing is sent | `glint release` gives the device back | The device should not stay at its last speed |
| Last packet of a picture | No final flag if the size is a multiple of 1016 | Always flagged | The screen needs the flag to show the picture, as OpenLinkHub's own code notes |
| LED order of DDR5 | First LED first | Reversed, as in OpenRGB | The two disagree. Seen on hardware: LED 0 is at the top then |

### Compared with OpenRGB

| Topic | OpenRGB | glint | Why |
|---|---|---|---|
| Graphics card detection | Sends the probe on every adapter of the card | Only the adapter in the data file | Other adapters carry monitors |
| Graphics card lights | Five zones, and effects of the card | One color for the card | It is the only command seen from the vendor software on this card, and the [known failures](guide/safety.md#known-risks) are unexplained |
| Memory detection | Can read memory contents over the bus | Reads the part number from the kernel driver | Those addresses also hold timing data, so glint never touches them |
| MSI exit | Sends nothing, so the board keeps the last colors | Writes back the state from before | Devices should return to their own behavior |

### Compared with libratbag

| Topic | libratbag | glint | Why |
|---|---|---|---|
| Macros of Logitech mice | Reads them | Also writes keys and delays, not repeats | G HUB was recorded with these only |
| After a save | Nothing is read back | Read back and compared | A broken profile should be noticed at once |

### Compared with liquidctl

| Topic | liquidctl | glint | Why |
|---|---|---|---|
| Curves of the hub | Can store fixed speeds and curves in the hub | Never writes them | glint makes no permanent changes |
| Packet size | 96 bytes for every model | 64 or 384, from the data file | Measured on the two supported hubs |

## Trademarks

Product names belong to their owners. glint is not affiliated with any hardware vendor.
