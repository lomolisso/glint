# Safety

glint controls the parts that keep a computer cool. This page lists what it guarantees, and what it
cannot.

## Guarantees

| Guarantee | How |
|---|---|
| A pump never runs below 50 percent | The type that holds a speed cannot hold less |
| A fan never runs below 20 percent | Same. It may stop only if its data file allows it, with evidence |
| An unknown channel is a pump | You can turn a fan into a pump, never a pump into a fan |
| A missing or implausible temperature means full speed | No substitute sensor, no assumed value |
| Nothing is stored permanently in a device, unless you ask for it with `glint store` or `glint settings` | The core refuses a stored setting without that permission, and the shared test suite fails on any other write to permanent memory |
| Stored settings can be restored | The daemon keeps a copy from before the first change, and the test suite interrupts a change at every step |
| Memory contents and memory power are never touched | Their addresses are blocked in the core |
| An unverified device gets no bytes | It is not even opened until you enable it |

The limits sit in the shared core, above drivers, data files and configuration. The
[architecture](../architecture.md#safety-rules) names the code behind each rule.

## When something fails

| Event | Reaction |
|---|---|
| A temperature source fails, or its last reading is older than 3 seconds | Every channel that uses it goes to 100 percent until it reads well for several periods |
| The cooling loop hangs | After 5 seconds without a fresh duty, each device goes to 100 percent by itself |
| A pump reads 0 RPM 5 times in a row | It is held at 100 percent and you are told |
| A speed write fails | Repeat. After 3 failures start the device again, after 6 give it back |
| The pump is missing at the start | The session ends and the device cools by itself |
| Lights of a hub cannot be written | The lights stay off, the pump and fans go on |
| A part of the daemon fails | All devices are given back, then the daemon starts again |
| A device hangs at the end | The others are given back without waiting for it |

## After a crash

A program that is killed cannot clean up, so the way back is stored in a file before a device is
touched. `glint release` uses it on a new connection.

The systemd unit runs `glint release` after every kind of exit, and ends a daemon whose cooling loop
or device threads hang for 15 seconds. After five failures in five minutes it is not started again, so
devices stay in their own control. The Windows service does the same, but gives the devices back when it
starts again. Without either of them, a killed or hanging daemon is not covered by this.

The two Corsair hubs also leave software mode by themselves when they hear nothing. On the recorded
firmware this took about 30 seconds on the Commander Core XT, and less than 60 on the Commander Core.
Other devices may not do this.

## What glint cannot do

- It cannot act after a kernel crash or a power cut. Only the firmware of the device can help there.
- It cannot restore devices with release `none`. After a crash they keep their last colors until
  power off.
- It cannot make an unverified device safe. The limits hold, but nobody has tried the driver on it.

## Known risks

Some drivers carry a risk that no limit removes. glint shows it before you enable the device, and it
is listed under [Supported hardware](../hardware.md).

> [!WARNING]
> **Gigabyte graphics cards.** Users of similar cards report that the light controller stopped
> answering after light changes from Linux, in one case for good
> ([5638](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/5638),
> [4024](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/4024)). The cause is not known. glint
> sends only the color commands of the vendor software for this card. It sends a failed packet
> twice more at most, then stops.
