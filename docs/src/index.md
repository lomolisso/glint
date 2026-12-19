# glint

glint controls the lights, fans, pumps and screens in a PC from Linux, without vendor software. One
daemon owns the devices, and a command line, themes and scripts talk to it.

> [!IMPORTANT]
> glint is in early development. The parts below exist and are tested with simulated devices, but no
> glint driver has run on real hardware yet. See [Project status](#project-status).

<div class="cards">
<a href="start/installation.html"><strong>Installation</strong>Build glint from source.</a>
<a href="hardware.html"><strong>Supported hardware</strong>Every device glint has a data file for.</a>
<a href="guide/safety.html"><strong>Safety</strong>What glint guarantees for your cooling.</a>
<a href="contributing/add-a-device.html"><strong>Add a device</strong>Often one data file, no code.</a>
<a href="reference/data-files.html"><strong>Data files</strong>Every key, with its rules.</a>
<a href="credits.html"><strong>Credits</strong>The projects glint builds on, and where it differs.</a>
</div>

## What glint is for

- **One tool for every brand.** A device is a data file, a protocol is a driver. Devices that share a
  protocol share its driver.
- **Cooling that fails safe.** Any doubt about a temperature means full speed. Limits sit above the
  drivers, so neither a driver nor a data file can lower them.
- **Lights in your order.** An effect runs over LEDs of several devices, in the order you choose.
- **Open to other programs.** The command line uses the same local API that themes and scripts use.

## Project status

| Part | State |
|---|---|
| Data files, their checks and `glint check` | Works |
| Shared core: limits, sessions, recordings, test suite | Works, tested without hardware |
| Drivers, effects, curves, device discovery | Work, tested without hardware |
| Daemon, API, command line | Work, tested without hardware |
| Values on the AORUS panel | Planned, the driver exists |
| REST API, interactive editor, terminal preview | Planned, after the first release |

All shipped data files are `unverified`: nobody has run a glint driver on the hardware yet.

## How these pages are organized

| Section | Read it to |
|---|---|
| Get started | Build glint and find your hardware |
| User guide | Understand what glint does with your devices, and why |
| Reference | Look up a command, a key or a protocol |
| Contribute | Add a device or a protocol |
