---
name: add-govee-lamp
description: Add or extend LAN-only support for a Govee lamp model in govee2mqtt (scenes, segments, separate lights or zones, color temperature, app-only modes) by probing the real device together with the person who owns it. Use when a lamp's effects, segments or parts don't work or aren't exposed, or when asked to support a new Govee model without the cloud API.
---

# Adding support for a Govee lamp

The lamp is the only source of truth. Nothing about what a model accepts
is documented, the lamp doesn't answer the packets that matter, and what
other projects list is often a guess. Every packet that ends up in the
code must have been seen to work on the device, by the person who owns
it. Read `docs/PROBING.md` first: it has the method, the rules for a
probe, and the packets that are known.

## 1. Find out what is missing

* Ask what the Govee app offers for the lamp: its parts and how many
  sections each has, what can be switched or colored separately, and
  which modes exist. Ask what already works in Home Assistant.
* Read the startup log of govee2mqtt for the model, and
  `src/lan_parts.rs`, `src/ble.rs` (`ScenePrefixRules`) and
  `src/service/quirks.rs` for what the model already has.
* Fetch the scene catalog of the model (see `docs/PROBING.md`) and look
  at how the data of a scene starts; compare with models that work.

## 2. Probe, in rounds

Write one script per round that imports `scripts/lanprobe.py`, modelled
on `scripts/probe-example.py`, outside of the repository or in a
scratch directory. Check it with `--dry-run`, then ask the person to run
it in a terminal while they can see the lamp, and to tell you when they
are done. Read the answers from the file that the run wrote.

* Follow the rules in `docs/PROBING.md`: one change per step, a known
  look before each step, a first step that must work, open questions,
  distinct colors for the layout.
* Keep a round to about 10-20 steps; it takes the person's time.
* Say in the question what was sent, in plain words, so that the answer
  file can be read on its own later.
* A step that did nothing is not a result until it has been repeated:
  packets get lost. Put it into the next round three times.
* Base each round on the answers of the one before, and ask the person
  about anything in their answers that surprises you instead of
  explaining it away.
* Never send packets whose purpose you don't know and that might change
  more than the look of the lamp.

Stop probing a feature when the app's behaviour can be reproduced, or
say plainly that it couldn't be found.

## 3. Write the code

* Packets: functions in `src/lan_parts.rs`, each with a unit test that
  has the bytes the lamp reacted to, and a comment saying that they were
  found on the device. Scene wrapping: `ScenePrefixRules` in
  `src/ble.rs`.
* Entities: `src/hass_mqtt/` (`light.rs` for segments, `zone.rs` for
  parts, `paint.rs` for the Gradient switch and painting). Prefer what
  Home Assistant already has, such as a light, a switch, a number or an
  entry in the effect list, over a text field or a new kind of control.
* State: the lamp reports only power, brightness and color. Publish what
  was last set, publish `null` when it can't be known (a scene is
  running, or nothing was set since the start), and never guess.
* A group in Home Assistant sends the same command to the lamp and to
  each of its parts, in no particular order. See
  `resolve_device_for_part_off`, `part_on_belongs_to_device_command` and
  `resolve_device_for_part_control` in `src/service/state.rs` before
  adding a new kind of part.
* Add the model to `docs/FAQ.md` and the packets to the table in
  `docs/PROBING.md`.

## 4. Check, then let the owner test

* `scripts/build-local.sh fmt`, then `test`, then `image`. On a small
  machine use `BUILD_JOBS=1`; the build takes a while.
* Before the image goes anywhere near the lamps, run it against a
  stand-in: a UDP listener that plays the lamp, and an MQTT broker of
  its own. Check the entities it announces and the exact packets it
  sends for each command.
* Ask before replacing the running bridge. Then give the person a short
  list of what to try on the real lamp and what should happen, and treat
  their report as the result. What the unit tests and the stand-in show
  is that the code does what was intended; only the lamp shows that the
  intention was right.

## Reporting

Say what was confirmed on the device and what wasn't, in those words.
When a change is offered upstream, the description names the model, what
was tried on it and what was seen, and that the code was written with
the help of an AI model.
