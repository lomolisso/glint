# Windows

glint runs on Windows 10 and 11 too, with the same drivers, data files, configuration and looks
as on Linux. Only the way it reaches the hardware differs, and that never changes what is sent.

## What it uses

| Linux | Windows |
|---|---|
| hidraw | The HID class driver of Windows, through SetupAPI |
| `i2c-dev` on a graphics card | NVAPI, the library of the NVIDIA driver. NVAPI port N is `NVIDIA i2c adapter N` |
| `i2c-dev` on the memory SMBus | [PawnIO](https://pawnio.eu) and its signed `SmbusI801` module, Intel chipsets only |
| `spd5118` to recognize DDR5 memory | The SMBIOS tables of the firmware. glint never reads an SPD |
| hwmon `coretemp` `Package id 0` | The same name, read through the `IntelMSR` module of PawnIO |
| NVML | NVML, which comes with the NVIDIA driver |
| A Unix socket guarded by its group | An AF_UNIX socket. The daemon checks the group itself |
| systemd | A Windows service, restarted after a failure |

PawnIO takes the same lock as other tools for the memory SMBus, so glint and a hardware monitor
can share it. Two tools that drive the same lights still cannot. glint refuses to start a device
while iCUE, OpenRGB, SignalRGB or FanControl runs.

## Build

With Rust 1.99 or later and the Visual Studio Build Tools:

```console
> git clone https://github.com/lomolisso/glint
> cd glint
> cargo build --release
```

`glint scan` works right away, without administrator rights. It lists memory too, but cannot use
it before PawnIO is installed.

## Install

From a PowerShell window, in the source folder:

```console
> powershell -ExecutionPolicy Bypass -File dist\windows\install.ps1
```

It asks for administrator rights, then:

- copies both programs to `C:\Program Files\glint` and puts them on the `PATH`,
- installs PawnIO with `winget` and its two modules next to the programs, checked against a fixed
  hash. `-NoPawnIO` leaves it out, along with memory lights and the processor temperature,
- creates the group `glint` and adds you to it,
- gives `C:\ProgramData\glint` to SYSTEM and administrators, readable by users,
- registers the service `glintd`, which starts at boot and again after a failure or a hang.

An existing configuration stays. `-Config <file>` copies one in. To update, build and run the
installer again. `-Uninstall` takes away the service and the programs, but keeps your
configuration, the group and PawnIO.

## Where things are

| Linux | Windows |
|---|---|
| `/etc/glint/config.toml` | `C:\ProgramData\glint\config.toml` |
| `/etc/glint/devices` | `C:\ProgramData\glint\devices` |
| `/var/lib/glint` | `C:\ProgramData\glint\state` |
| `/run/glint/glint.sock` | `C:\ProgramData\glint\run\glint.sock` |
| `journalctl -u glintd` | `C:\ProgramData\glint\glintd.log` |
| `sudo glint ...` | `glint ...` in a terminal opened with **Run as administrator** |
| `sudo systemctl restart glintd` | `Restart-Service glintd` in PowerShell, as administrator |

Only administrators may change the configuration and the local data files, as only root may on
Linux. The daemon refuses a file that someone else owns or may change.

## Differences

- Windows runs nothing after a service ends, so the daemon releases what a crashed run left behind
  when it starts again, instead of `glint release` right after the crash. After five failures in five
  minutes it does not start again. `glint release` then gives the devices back.
- The service gives the devices back before the computer sleeps, and takes them again after, as
  the unit `glint-sleep.service` does on Linux.
- `glintd` started in a terminal, outside the service, runs until Ctrl+C or until you close the
  window.
- A configuration from Linux works unchanged, unless it uses a hwmon sensor other than
  `coretemp` `Package id 0`.
