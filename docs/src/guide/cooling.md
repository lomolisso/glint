# Cooling

glint reads temperatures, turns them into speeds with curves, and writes the speeds to your fans and
pumps.

> [!NOTE]
> In progress. The rules on this page are decided. The configuration file that uses them is planned,
> so this page does not show its format.

## From temperature to speed

1. Every second, glint reads each temperature source.
2. Each channel looks up its curve. With several sources, the hottest result counts.
3. The result is rounded and raised to the lowest speed of the channel.
4. Changed speeds are written at once. Unchanged ones are written again every 5 seconds, so a lost
   write repairs itself.

A channel without a curve or fixed speed runs at 100 percent.

## Curves

A curve is a list of points, each a temperature and a speed in percent.

- Between two points the speed changes in a straight line.
- Below the first and above the last point it stays flat.
- The points must be in rising order of temperature. An empty or unsorted list is an error.

For example, with the points 30 C at 40 percent and 60 C at 100 percent:

| Temperature | Speed |
|---|---|
| 25 C | 40 percent |
| 45 C | 70 percent |
| 70 C | 100 percent |

A pump with the same curve runs at 50 percent at 25 C, because of its limit.

## Temperature sources

| Source | Identified by |
|---|---|
| A sensor of a glint device, such as the coolant | Device and sensor number |
| A sensor of the kernel (hwmon) | Driver name and label, never by number, since numbers change |
| An NVIDIA graphics card | Index |

A reading outside its range is an error, not a temperature:

| Kind | Plausible range |
|---|---|
| Coolant | 1 to 80 C |
| Probe | 1 to 100 C |
| CPU, GPU, memory | 1 to 120 C |

Zero is outside every range on purpose: it is what a missing sensor often reports.

## Roles and limits

| Role | Lowest speed |
|---|---|
| Pump | 50 percent |
| Fan | 20 percent |
| Fan that may stop | 0, or 20 and above |

A fan may stop only if its data file says so and cites evidence. A data file can raise the lowest
speed, not lower it.

A hub cannot tell a fan from a pump. Ports where either may be connected count as a pump until you
say otherwise. You can always turn a channel into a pump. A channel that the data file calls a pump
stays one.

## Errors

See [When something fails](safety.md#when-something-fails).
