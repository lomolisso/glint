# Screens

Two kinds of screen need to be told apart, because one of them stores every picture permanently.

> [!NOTE]
> In progress. Choosing what a screen shows is planned.

| Screen | Pictures | What glint shows |
|---|---|---|
| Corsair LCD cap, 480x480 | Sent live, nothing is stored | Pictures and animations |
| AORUS LCD Edge View | Each one is written to flash memory | Built-in layouts with live values |

## Corsair LCD cap

glint will read PNG, JPEG and GIF files, scale them to the screen and send them as JPEG. An
animation keeps the delays of its file and repeats.

Brightness and rotation in quarter turns are set when glint takes control. On exit the screen returns
to its own picture.

The screen is a USB device of its own. A problem with it cannot delay the pump.

## AORUS LCD Edge View

The panel can draw temperature, clock, load, fan speed, memory, frame rate and power by itself.
glint only sends the numbers.

> [!CAUTION]
> Flash memory wears out with every write. glint has no code to upload pictures to this panel, and
> does not send the command that saves settings.
