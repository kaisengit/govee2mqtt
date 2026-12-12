# Frequently asked Questions

## Why can't I turn off a Segment?

The Govee API for segments can only specify brightness and color, rather than
power state for the segment.

However, Home Assistant's Light entity assumes that there is a power state
control for all lights, so when the entity is made available to Home Assistant
it shows up with a power control.

Consequently, the power control for a segment does nothing and cannot be
removed from the Home Assistant UI for the light entity.

## Why is my control over a Segment limited?

Govee to MQTT merely passes your control requests on to the Govee device,
and what happens next depends upon Govee. Some devices are more flexible
than others.  For example, some devices cannot set a segment brightness to 0,
while others have their individual brightness bound to the brightness of
the overall light entity.

Govee to MQTT has no way to control this device-specific behavior.

## How do I enable Video Effects for a Light?

The Govee API doesn't support returning video effects, so they are not made
available in the list of effects for a light.

What you can do to make video effects available in Home Assistant is to use the
Govee Home App to create either a "Tap-to-Run" shortcut or a saved "Snapshot"
that activates the desired mode for the device.

Then, go to the "Govee to MQTT" device in the MQTT integration in Home
Assistant and click the "Purge Caches" button.

* Tap-to-Run will be mapped into Home Assistant as a Scene entity.
* Snapshots will appear in the list of Effects on the device itself.

## My Device(s) appear as Greyed Out and Unavailable in Home Assistant

This suggests that there is a problem with (re)registering the entity
in Home Assistant.

There may be more information available in the Home Assistant logs.  Look for
log entries that reference `gv2mqtt` or `mqtt`.  Please make a point of
collecting that and reporting an issue.

You may also wish to try deleting the device(s) from the MQTT integration
in Home Assistant, then going to the "Govee to MQTT" device and clicking
the "Purge Caches" button to see how the situation evolves.

<img src="https://github.com/wez/govee2mqtt/assets/117777/565d8580-f068-4ec3-8c16-11d2808688bf" width="50%">

## Is my device supported?

Check out [this page](SKUS.md) for more details on supported devices.

## Please add support for HXXXX

As is explained in [this page](SKUS.md), there is little direct knowledge of
specific devices in this software, which acts as a bridge into Govee's
documented and undocumented APIs. There isn't anything practical that can be
done here to directly control a device that isn't supported by Govee's APIs.

## How do I control the speed of a Light Effect?

Some Govee lights support a speed control for some of their effects.
For those devices, govee2mqtt will create an "Effect Speed" number entity
alongside the light entity in Home Assistant.  Set it to a percentage
while an effect is active to change its speed:

* 50% is the effect's default speed.
* 0% is slower than the slowest speed that the Govee app offers for the
  effect, and 100% is faster than its fastest.  Govee's own speed options
  often cover only part of what the device can do (for some effects the
  default is already the slowest option), so the range is extended past
  them on both sides.
* Values in between are interpolated, so any percentage works with any
  effect, whatever its number of speed options in the app.

Newly selected effects start at their default speed, 50%. To have them
start at another speed, set the "Default Effect Speed" entity of the
light, found under its configuration entities. It uses the same scale
as "Effect Speed", applies to effects selected via the LAN API, and is
kept across restarts in `govee2mqtt-settings.json` next to the cache.

A few things to be aware of:

* The Govee Platform API has no way to set effect speed, so speed changes
  are sent via the LAN API when the device is reachable on your local
  network, falling back to the IoT API.
* Speed support is determined by the scene catalog that Govee publishes
  for each device model; if none of the scenes for your device advertise
  speed control, no "Effect Speed" entity will be created for it.
* Changing the speed re-sends the effect to the device, so its animation
  restarts from the beginning.
* Not all device models use a scene parameter format that this feature
  understands. Strip-style lights, the two-engine H60B0 and the H6022 are
  covered; panels won't expose the entity even if their scenes have a
  speed setting in the Govee app.
* The H6022 has no speed options to extend: 0% and 100% are the ends of
  the range that the Govee app offers for the effect.

## Can I control the segments or the separate lights of a device without an API key?

For a few models, yes; govee2mqtt then sends the same commands that the
Govee app sends over bluetooth via the LAN API:

* H7025: a `Segment 00X` light entity for each of its 15 bulbs.
* H16B0: a light entity for each of its 17 sections (`Bar 1`-`8`,
  `Upper Ring 1`-`4`, `Lower Ring 1`-`5`), and `Bar`, `Upper Ring` and
  `Lower Ring` entities that switch those parts and set them as a whole.
  A `Gradient` switch blends the colors of neighbouring sections into
  one another. The `Vibrant` effect paints the whole lamp with a blend
  of up to five colors, as the "Vibrant" mode of the Govee app does;
  the colors are those of the `Vibrant Color 1`-`5` lights, from the
  top of the bar down to the lower ring, and switching one of those off
  leaves it out of the blend.
* H60B0: `Ripple Light`, `Side Light` and `Lower Light` entities, and a
  `Ripple Flow Rate` number entity.

The LAN API doesn't report the state of these, so the entities show what
Home Assistant last asked for, rather than changes that you make in the
Govee app. On the H60B0, switching on the Ripple Light switches off the
Lower Light and vice versa, as it does in the Govee app.

A single segment can't be switched off: its lowest brightness is 1%.
Switching a segment off in Home Assistant sets that, and switching it on
again restores the brightness that it had.

The brightness of a segment is relative to that of the device as a
whole, so a segment that was dimmed stays dimmer than the others when
the brightness of the device changes. Giving the whole device a color
applies to all of its segments: they are set to that color, and back to
full relative brightness. The segment entities show what govee2mqtt last set them to,
"off" while the device is off, and "unknown" while a scene is running or
after govee2mqtt has been restarted.

Switching off a segment or one of the lights of the H60B0 is ignored
while the device as a whole is off or is being switched off. Otherwise,
turning off all the lights of a room would leave them off the next time
that the device is switched on.

Likewise, switching one of them on without a color or brightness is
ignored when it arrives together with a command for the device itself,
as it does when the lights of a room are switched on or toggled as a
group: the device then comes back as it was.

## The device MAC addresses shown in the logs don't match the MACs on my network!?

Govee device IDs are not network MAC addresses. For some devices the device ID
is a superset of the BLE MAC for the device, but if you look carefully you'll
see that the device ID is too large to be a MAC.

## This device should be available via the LAN API, but didn't respond to probing yet

Look at [this page](LAN.md) for more details on the LAN API and things you can try.

## "devices not belong you" error in logs

This error appears to be returned from Govee when trying to use the Platform
API with devices that are BLE-only and have no WiFi support.  Please file an
issue about this so that we can add an entry to the quirks database.



