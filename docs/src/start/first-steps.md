# First steps

> [!IMPORTANT]
> Nobody has tried glint on a device that `glint scan` calls `unverified`. Read
> [Safety](../guide/safety.md) before you enable one.

## 1. Look for your hardware

```console
$ glint scan
```

This lists your devices and says which ones have a data file. It sends them nothing. The columns are
explained under [glint scan](../reference/cli.md#glint-scan).

If your device has no data file but speaks a [protocol glint knows](../reference/protocols.md), it
needs only that file. See [Add a device](../contributing/add-a-device.md).

## 2. Stop other tools

Two programs that control the same device disturb each other. Stop OpenLinkHub, OpenRGB and similar
tools first, and keep them from starting again.

## 3. Choose what glint controls

```console
$ sudo glint setup
```

For each device, glint shows known risks and asks whether to enable it. For each port of a fan hub, it
asks what is connected. Until you answer, a port counts as a pump. At the end it offers a starting
curve for the fans.

The answers go to `/etc/glint/config.toml`. Nothing is sent to a device yet.

Do not skip this step. Without the file, glint uses every device that was tested on hardware and has no
known risk, with all fans and pumps at 100 percent.

## 4. Start the daemon

```console
$ sudo systemctl enable --now glintd
$ glint status --watch
```

The daemon takes control, starts every fan and pump at 100 percent, then follows your curves. Check
that the pump and all fans turn and that the temperatures look right.

If the daemon does not start, `journalctl -u glintd` says why. The devices then stay in their own
control. After five failed starts, systemd refuses more for five minutes. Once the mistake is fixed,
run `sudo systemctl reset-failed glintd` and start it again.

## 5. Set the lights

```console
$ glint color 8c1625
```

For effects, LED order and pictures, write a [look file](../reference/cli.md#look-files).

## Change the cooling

Edit `/etc/glint/config.toml` as root, then run:

```console
$ sudo glint reload
```

A file with a mistake changes nothing. [Cooling](../guide/cooling.md) explains curves and limits.

## Keep your setup in a repository

Two kinds of files make up a setup, and both work well in a dotfiles repository:

| File | Holds | Share it between computers? |
|---|---|---|
| `/etc/glint/config.toml` | Devices, what each port drives, fan and pump curves | No. Run `sudo glint setup` on each one |
| [Look files](../reference/cli.md#look-files) | Lights and screens | Only with the same devices |

On a fresh system, install glint, copy the configuration back, start `glintd` and apply a look. The
daemon shows the last look again after every restart.

## Give control back

`sudo glint suspend` returns all devices to their own control until `sudo glint resume`. To stop using glint:

```console
$ sudo systemctl disable --now glintd
```
