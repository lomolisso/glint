# Protocols

Each protocol has one driver. This page says what a protocol can do and which facts shaped its driver.
The devices that use it are under [Supported hardware](../hardware.md).

| Protocol | Devices | Lights | Cooling | Sensors | Screen |
|---|---|---|---|---|---|
| [`corsair-hub`](#corsair-hub) | Commander Core, Core XT | Per LED | Yes | Coolant, probes | |
| [`corsair-lcd`](#corsair-lcd) | LCD cap | | | | Pictures |
| [`corsair-ddr5`](#corsair-ddr5) | Dominator DDR5 memory | Per LED | | | |
| [`gigabyte-gpu`](#gigabyte-gpu) | AORUS graphics cards | Per LED on fan rings, else per area | | | |
| [`aorus-lcd`](#aorus-lcd) | LCD Edge View | | | | Built-in layouts, stored pictures |
| [`msi-mystic-185`](#msi-mystic-185) | MSI motherboards | Per LED | | | |

> [!NOTE]
> The drivers are in progress. Sections below describe what they are built to do.

## `corsair-hub`

Reference: OpenLinkHub, and recordings of it on both hubs.

- Every request gets one reply, which repeats the command and carries a status. glint checks both.
  On the Core XT, replies to writes carry leftovers of the last read, which glint ignores.
- Packets hold 64 bytes on the Commander Core and 384 on the Core XT.
- Without traffic the hub returns to hardware mode by itself. Its replies then carry status `03` and
  old or empty data. glint sends something every 5 seconds.
- The hub stores its own curves behind separate endpoints. glint never opens them.
- Release: hardware mode, with the reply checked.

## `corsair-lcd`

Reference: OpenLinkHub, and a recording of it.

- A picture is one JPEG, cut into packets of 1024 bytes with 1016 bytes of data each.
- The packet counter has one byte, so a picture has at most 256 packets.
- The last packet carries a flag that shows the picture.
- Release: three fixed reports.

## `corsair-ddr5`

References: OpenRGB and OpenLinkHub. No recording yet.

- The light controller of slot 0 is at `0x18`. The next slots follow.
- On DDR4 systems the same addresses belong to temperature sensors. So glint identifies each module
  before the first color: fixed registers, then an information block with a valid checksum and a
  product number from the data file.
- 12 LEDs and their checksum need two blocks. If the first fails, glint does not send the second.
- The bus is shared with the memory temperature sensors, so glint sends each module at most 15 frames per second.
- Release: `none`.

## `gigabyte-gpu`

Reference: OpenRGB, and a log of the vendor software on an RTX 4090 MASTER, attached to
[OpenRGB issue 2959](https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/2959).

- Every check of this controller needs a write. glint does it only on the adapter and address in the
  data file, after all four PCI IDs match.
- glint sends the version query, the mode for a fixed color, and colors. It never sends effects or the
  command that saves.
- The mode goes out before the first color. Until then the card runs its own effect and ignores colors.
  The log starts after that command, so its bytes come from the vendor software itself.
- While all LEDs have the same color, glint sends one color for the whole card. After the first frame
  with different colors it sends each changed area by itself: the mode for this area, then its colors.
- The vendor software saves after it sets areas. glint leaves that out, and the colors show anyway.
- A failed color or mode packet is sent again after 10 ms and after 100 ms: on Windows the NVIDIA
  driver fails one now and then. After a wrong answer, or a packet that failed three times, it stops
  and does not try again.
- Read [Known risks](../guide/safety.md#known-risks) before you enable it.
- Release: `none`.

## `aorus-lcd`

References: aorus-rtx30-lcd and aorus-lcd.

- Every picture, text or animation is uploaded to flash memory, so glint does not support them.
- glint chooses a built-in layout and sends the values it shows.
- Release: `none`.

## `msi-mystic-185`

Reference: OpenRGB.

- Two reports are used: one of 185 bytes with the settings of all zones, one of 725 bytes with colors.
- The last byte of the settings report asks the board to save to flash. glint always sends 0 there,
  also when it writes back a stored state.
- 13 ms pass between color reports, as in OpenRGB.
- A board that answers with another length is refused.
- Release: the settings read before the first write are written back. Whether this brings back the
  stored effect has not been tried on hardware.
