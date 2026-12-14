# Finding out what a lamp understands

Govee's LAN API officially only switches a lamp on and off and sets its
brightness and color. Many lamps also accept, through the same API, the
packets that the Govee app sends over bluetooth (`ptReal`). That is how
this fork controls scenes, segments and the separate lights of some
models without an API key or the cloud.

Which packets a model accepts isn't documented anywhere, and the lamp
doesn't answer them: the only way to know is to send a packet and look
at the lamp. This page describes how the support for the H16B0 and for
the zones of the H60B0 was worked out, so that the same can be done for
other models.

## The idea

A *probe* is a small script that sends one candidate packet at a time
and asks the person in front of the lamp what it did. The answers are
written to a file, and the next round of questions is based on them.
Three or four rounds of ten to twenty steps were enough for each feature.

`scripts/lanprobe.py` has the building blocks, and
`scripts/probe-example.py` is a round to copy:

```console
$ python3 scripts/probe-example.py --ip 192.168.1.50 --dry-run   # shows the packets, sends nothing
$ python3 scripts/probe-example.py --ip 192.168.1.50             # asks after every step
$ python3 scripts/probe-example.py --ip 192.168.1.50 --from 4    # repeats from step 4
```

It needs Python 3 and nothing else. govee2mqtt can keep running, but
don't control the lamp from Home Assistant or the app during a round.

## Where candidates come from

* **Packets of other models.** Govee reuses them. `src/lan_parts.rs`
  has those that this fork sends; the segment packets of the H7025 turned
  out to work on the H16B0 with one more mask byte.
* **Govee's scene catalog.** It is public and has the data of every
  scene of a model:
  `https://app2.govee.com/appsku/v1/light-effect-libraries?sku=<SKU>`.
  What differs between models is how that data is wrapped; see
  `ScenePrefixRules` in `src/ble.rs`.
* **Other projects**, for example
  [ha-govee-led-ble](https://github.com/teh-hippo/ha-govee-led-ble) and
  [AlgoClaw's notes](https://github.com/AlgoClaw/Govee). Much of what
  they list is marked as a guess, or is for another model. Treat it as a
  candidate, never as a fact.
* **The app.** What it offers for the lamp says what must exist: if it
  can switch a ring off, there is a packet for that.

## Rules that made the answers usable

1. **One change per step.** If a step differs from a known one in two
   ways, the answer doesn't say which of them mattered.
2. **Start every step from the same look.** The example sets the lamp to
   white at 60 % and undoes segment brightness before each step. Steps
   that build on the one before say so (`reset=False`).
3. **Begin with a step that must work**, such as a plain color. If it
   does nothing, the lamp isn't reachable and the rest means nothing.
4. **Ask what is visible, not whether it worked.** "Which part is red,
   counted from where?" gets a better answer than "Is the bar red?", and
   it catches the cases nobody thought of.
5. **"Nothing happened" needs repeating.** The LAN API is UDP without an
   answer, and about 3 of 90 sends were lost during our probes. A packet
   that did nothing once was sent three more times before it was ruled
   out; one of them then worked every time.
6. **Find the layout with distinct colors.** One bit, then blocks of
   bits, each in its own color, tell which bit is which segment and in
   which direction they count. On the H16B0 the numbering doesn't follow
   the shape of the lamp.
7. **Compare with the app.** Set the same thing in the app and by packet;
   "looks like the app" is the goal, and differences are clues.
8. **Keep every run.** Each run writes a new file with the time in its
   name. Answers that only exist in a terminal are lost.
9. **Stay with packets that set a look.** Don't probe packets whose
   purpose is unknown and that might change settings of the lamp, such as
   its WiFi setup or firmware.

## From answers to code

* A packet goes into `src/lan_parts.rs` as a function with a unit test
  that has the exact bytes that the lamp reacted to.
* The model is added where its capabilities are listed there
  (`segment_count`, `zones`, ...), and the entities follow from that in
  `src/hass_mqtt/`.
* How scenes are wrapped goes into `ScenePrefixRules` in `src/ble.rs`.
* `docs/FAQ.md` lists the models and what they got.

The lamp reports only whether it is on, its brightness and its color.
Whatever else was set is known only because govee2mqtt set it: entities
for segments and zones show what was last asked for, and read "unknown"
when that can't be known, such as during a scene or after a restart.

## What is known so far

All of these were confirmed on the device named; "relative" brightness
is that of a part relative to the lamp as a whole.

| Packet (`ptReal`) | Meaning | Confirmed on |
|---|---|---|
| `33 05 15 01 r g b 00 00 00 00 00 <mask>` | color of the segments in the mask | H7025 (2 mask bytes), H16B0 (3) |
| `33 05 15 02 <percent> <mask>` | relative brightness of segments | H7025, H16B0 |
| `33 05 15 01 ff ff ff <kelvin, 2 bytes> <r g b> <mask>` | color temperature of segments | H16B0 |
| `33 30 <part> <0/1>` | switch a part off or on | H60B0, H16B0 |
| `33 05 2c <part> 01 r g b 00 00 [mask]` | color of a part | H60B0 |
| `33 05 2c <part> 01 ff ff ff <kelvin, 2 bytes> [mask]` | color temperature of a part, 2700-6500 K | H60B0 |
| `33 05 2c <part> 02 <percent> [mask]` | relative brightness of a part | H60B0 |
| `33 05 2c 03 01 <kelvin, 2 bytes>` | color temperature of the lower light, which is white only | H60B0 |
| `33 a3 <0/1>` | blend neighbouring segments ("Gradient") | H16B0 |
| `a3 ...` lines, then `33 05 04 <code, 2 bytes>` | scene data, then its selection; the H16B0 takes the catalog's data as it is, other models need it wrapped (`src/ble.rs`) | H16B0 |
| `a3 ...` lines of kind `03`, then `33 05 0a 84 03` | a painting ("Vibrant") | H16B0 |

Masks have the lowest bit first. Parts of the H60B0: 1 ripple light,
2 side light (with the mask `ff 00`), 3 lower light. Parts of the H16B0: 0 bar, 1 both rings,
2 lower ring; its segments are bits 0-7 for the bar, 8-11 for the upper
ring and 12-16 for the lower ring.
