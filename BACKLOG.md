# Backlog

Ideas that are wanted, but that nobody is working on. Contributions are welcome:
start with the [contributor guide](CONTRIBUTING.md).

## Storing settings in the devices

Today glint controls most devices live, and they return to their own stored behavior when it stops.
These would change that stored behavior:

- Corsair cooler screen: stored pictures and animations, and the other built-in screens.
- Corsair hubs: stored lights and fan curves, with the pump at 50% or more.
- Corsair memory: built-in and stored effects.
- Gigabyte graphics cards: built-in light effects, and saving them. Owners of similar cards lost
  their light control after changes to the lights, so this needs research first.

## More control

- Fan curves for graphics cards. The card's own control has to return after every exit or crash.
- The remaining modes of the AORUS graphics card screen, such as custom text.
- Keys, layers and macros of keyboards with Vial firmware. Today glint controls their lights only.
- Lights of keyboards with other QMK firmware. VIA alone has no command for single lights.
- REST API, interactive configuration editor, preview of the lights in the terminal.

## Known problems

- After waking from sleep, a fan that is still starting can be reported as not turning.
- On Windows, the lights of the AORUS RTX 4090 MASTER stop responding after 10 to 60 seconds.
- The Commander Core answers more slowly after each change of mode.
