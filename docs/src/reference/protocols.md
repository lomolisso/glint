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
| [`logitech-hidpp`](#logitech-hidpp) | Logitech mice | Per light | | | |
| [`glorious-gmmk`](#glorious-gmmk) | Glorious GMMK PRO | Built-in effects, stored colors per key | | | |
| [`vialrgb`](#vialrgb) | Keyboards with Vial firmware | Per LED | | | |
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

References: OpenRGB and OpenLinkHub.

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

- Pictures and animations go to flash memory, so glint uploads one only on request, with `glint store`.
- glint chooses a built-in layout and sends the values it shows.
- Release: `none`.

## `logitech-hidpp`

References: libratbag and OpenRGB. Recordings of G HUB for macros, stored lights and the order of a save.

- HID++ 2.0: a packet names a feature by a number that differs per model, so glint asks for it first.
- Answers share a channel with reports of keys. glint takes only answers to its own requests, drops
  the rest unread and never logs it.
- glint sends a fixed list of commands. Firmware updates and hidden features are not on it.
- glint takes only the lights. The mouse stays in the mode in which its stored profile is active.
- The memory has sectors of 256 bytes with a checksum: a list of profiles, the profiles, and macros. If a
  profile is broken, the factory copy is used, as in libratbag.
- A change writes macros into free sectors first, then profiles, then the list, and reads each
  back. So if it is cut off, at most one profile is damaged, and glint can write it again.
- Lights are stored in another order than they are controlled, so the data file names both.
- Release: the command that gives the lights back, with its answer checked.

## `glorious-gmmk`

References: the messages of Glorious CORE, and the firmware v0045 of the keyboard. Not tried on a real
keyboard yet.

- One feature report of 256 bytes: the command, up to six bytes that say what it is about, then data. The
  firmware ignores a report of any other length.
- A read is the command plus `80`, and the answer replaces the request. The firmware clears byte 7
  last, so glint sets it in the request and asks until it is 0.
- Writes get no answer, and one that comes too early replaces the one before. glint waits as long as the
  vendor software does, then reads the data back.
- Every command stores. There is none for colors that are only shown, so the driver has no lights.
- The colors of a layer are three pages. The first one erases all three, so all are always sent.
- An effect goes to the place that was named last, so the properties of the place are sent right before it.
- A change writes macros first, then the tables that use them. The last command makes the keyboard load
  everything, and names the place in use, so that it does not change.
- glint sends commands 1 to 8 only. The one that starts a firmware update and the one that erases all
  settings are not in the driver.
- Release: `unneeded`. The keyboard always runs by itself.

## `vialrgb`

References: the source of the Vial firmware, and OpenRGB. Not tried on a real keyboard yet.

- Reports have 32 bytes. The keyboard sends each one back, with the values filled in if it was a question.
  It answers `ff` to a command that it does not know.
- The keyboard says how many lights it has, where they are, and which are not under a key. So one driver
  fits every keyboard with this protocol.
- In mode 1 the keyboard shows the colors it is sent, 9 per report. glint sends only reports that changed.
  Colors and mode stay in memory, because saving needs a command that glint never sends.
- Colors are sent as hue, saturation and brightness with 256 steps each. A color can be off by 5 of 255.
- Every program that has the keyboard open sees all answers, so glint skips those it did not ask for.
- glint sends five questions about the lights, and the two commands for mode and colors. Commands for keys,
  macros, saving, resetting and the bootloader are not in the driver.
- Release: the mode read before the first write is written back.

## `msi-mystic-185`

Reference: OpenRGB.

- Two reports are used: one of 185 bytes with the settings of all zones, one of 725 bytes with colors.
- The last byte of the settings report asks the board to save to flash. glint always sends 0 there,
  also when it writes back a stored state.
- 13 ms pass between color reports, as in OpenRGB.
- A board that answers with another length is refused.
- Release: the settings read before the first write are written back. Whether this brings back the
  stored effect has not been tried on hardware.
