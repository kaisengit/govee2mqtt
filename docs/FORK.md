# About this fork

This is a fork of [wez/govee2mqtt](https://github.com/wez/govee2mqtt)
for running Govee lamps **without an API key and without the cloud**:
everything here goes through the LAN API. It adds what the Govee app can
do with four lamps and Home Assistant couldn't.

It is based on upstream as of April 2026 (`6f5a844`).

**This is a reference, not a maintained project.** It is what runs in
one household, published so that the findings aren't lost: the aim is
for them to end up upstream or in a maintained fork such as
[govee2mqtt-revived](https://github.com/fleshinachair/govee2mqtt-revived).
It won't follow upstream, and issues may go unanswered.

## What it adds

**For LAN-controlled lights in general**

* Home Assistant's `transition` fades the brightness in steps, and a
  newer command stops a running fade.
* An `Effect Speed` number (0-100 %) for effects that have a speed, and
  a `Default Effect Speed` that newly chosen effects start with.
* Switching on and off is sent again, up to three times, until the lamp
  confirms it. A single lost packet no longer leaves a lamp on.
* The "online" state of the bridge is retained on the MQTT broker, so
  that lamps don't stay unavailable when Home Assistant starts slowly.

**Per model**

| Model | Added |
|---|---|
| H6022 table lamp | Effects, including their speed |
| H7025 outdoor string lights | A light for each of the 15 bulbs |
| H60B0 uplighter floor lamp | Effects; `Ripple Light`, `Side Light` and `Lower Light` as lights of their own, with color or color temperature; `Ripple Flow Rate` |
| H16B0 floor lamp | Effects; a light for each of the 17 sections and for the bar and the two rings; color temperature for all of them; the `Gradient` switch; the app's "Vibrant" mode as an effect with five colors |

`docs/FAQ.md` has the details. Entities for bulbs, sections and separate
lights show what Home Assistant last set: the lamps don't report these,
so changes made in the Govee app aren't picked up.

## How well it is tested

Everything listed was tried on the lamps named, in one household, with
LAN control only and no Govee account configured. Combinations with the
Platform API or the IoT API were not tried, and neither were other
models: the code only takes its new paths for the models above.

## Where the code comes from

Three pieces started as pull requests by others to upstream and were
extended here: per-model scene data (#716), transitions (#726) and
effect speed (#724). The rest was written for this fork.

The code in this fork was written with AI coding assistants (GitHub
Copilot and Claude), directed, reviewed and tested by the owner of the
lamps. How a lamp behaves was never assumed: every packet was first
sent to the real device by a probe and described by a person watching
it, and only then built in. `docs/PROBING.md` describes that method, and
`.claude/skills/add-govee-lamp` has it as instructions for an AI
assistant, for anyone who wants to add their own lamp the same way.

## Building it

There are no prebuilt images. `scripts/build-local.sh image` builds one
with Docker and nothing else installed; see the top of that script. Then
use it as `docs/DOCKER.md` describes for the upstream image.

## Feedback

If you have probed another model, or one of these lamps behaves
differently for you, the most useful place for that is a project that is
maintained; see above.
