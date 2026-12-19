# Screens

Two kinds of screen need to be told apart, because one of them stores every picture permanently.

What the LCD cap shows is part of the [look](lighting.md):

```toml
[[screens]]
device = "corsair-elite-lcd-cap"
picture = "/home/me/pictures/wave.gif"
brightness = 80
rotation = 90
```

> [!NOTE]
> The AORUS panel is planned.

| Screen | Pictures | What glint shows |
|---|---|---|
| Corsair LCD cap, 480x480 | Sent live, nothing is stored | Pictures and animations |
| AORUS LCD Edge View | Each one is written to flash memory | Built-in layouts with live values |

## Corsair LCD cap

glint reads PNG, JPEG and GIF files, scales them to the screen and sends them as JPEG. An
animation keeps the delays of its file and repeats.

A picture may have up to 64 MiB, 4096 pixels per side and 300 frames. The daemon keeps its own copy, so
the file can be moved or deleted afterwards.

Brightness is 0 to 100, rotation 0, 90, 180 or 270 degrees. On exit the screen returns
to its own picture.

The screen is a USB device of its own. A problem with it cannot delay the pump.

## AORUS LCD Edge View

The panel can draw temperature, clock, load, fan speed, memory, frame rate and power by itself.
glint only sends the numbers.

> [!CAUTION]
> Flash memory wears out with every write. glint has no code to upload pictures to this panel, and
> does not send the command that saves settings.
