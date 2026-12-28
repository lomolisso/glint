# glint

Control the lights, fans, pumps and screens in your PC from Linux or Windows, without vendor software.

glint aims to be one small, safe tool for every brand:

- Per-LED color and animations, ordered across all your devices.
- Fan and pump curves driven by any temperature source.
- Images and animations on cooler and GPU screens.
- A hardware scan, a CLI, and a system-level API for themes and scripts.

**Status: early development.** The daemon, the command line and nine drivers exist. The Corsair
hubs, cooler screen and memory, the AORUS RTX 4090 MASTER, the Logitech G502 HERO and a keyboard with
Vial firmware work on real hardware. The Glorious GMMK PRO with its own firmware and the MSI board are
only tested with a simulated device. The [documentation](docs/src/index.md) starts with how to build it, and the
[architecture](docs/src/architecture.md) explains how it fits together.
On Windows, glint reaches the same devices through the HID driver of Windows, NVAPI and
[PawnIO](https://pawnio.eu), see [Windows](docs/src/start/windows.md).

## Adding your hardware

A device that speaks a protocol glint already knows needs only a data file. A new protocol
needs one driver. See [CONTRIBUTING.md](CONTRIBUTING.md).

## Safety

glint touches cooling hardware, so a few rules are fixed in the design: the pump never drops
below a safe minimum, cooling goes to full speed when a temperature can't be read, and devices
return to their own stored behavior when glint exits or crashes.

## Credits

glint stands on the work of these projects:

- [OpenLinkHub](https://github.com/jurkovic-nikola/OpenLinkHub) (GPL-3.0-or-later): the
  reference for Corsair hubs, LCD caps and memory. glint ports its working drivers.
- [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB) (GPL-2.0-or-later): the reference
  for GPU, motherboard and memory lighting protocols.
- [liquidctl](https://github.com/liquidctl/liquidctl) (GPL-3.0-or-later): cooling
  protocols and safety practice.
- [PawnIO](https://github.com/namazso/PawnIO.Modules) (LGPL-2.1 for its modules): the
  signed way to the memory SMBus and processor sensors on Windows.

### Why not contribute to OpenLinkHub instead?

OpenLinkHub is excellent Corsair software, and its scope is deliberately narrow. Its
contributing guide keeps other brands out of scope and asks for one dedicated driver per
device, without a shared framework. glint needs the opposite: many brands, and a shared
driver interface so a new device is often just a data file. So glint ports what OpenLinkHub
learned into a different structure, and tests that its ported drivers send the same bytes.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
