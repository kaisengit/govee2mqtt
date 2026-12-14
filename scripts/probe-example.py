#!/usr/bin/env python3
"""An example round of questions for a lamp with segments; see
docs/PROBING.md. Copy it, and change the steps to what you want to know.

    python3 scripts/probe-example.py --ip 192.168.1.50 --dry-run
    python3 scripts/probe-example.py --ip 192.168.1.50
"""
from lanprobe import Probe, bits, part_power, segment_brightness, segment_color

SEGMENTS = 17  # as many as the model might have; too many does no harm


def reset():
    probe.white()
    # Undo the brightness that earlier steps gave to single segments
    probe.pt_real(segment_brightness(bits(0, SEGMENTS - 1), 100))
    probe.pause(1.0)


probe = Probe("example-round1", __doc__, reset=reset)

# A step that is known to work comes first: if this one does nothing,
# the lamp isn't reachable and the other answers mean nothing
probe.step("control", "The whole lamp red, with a plain LAN command (must work)",
           lambda: probe.send("colorwc", {"color": {"r": 255, "g": 0, "b": 0},
                                          "colorTemInKelvin": 0}))

# One thing per step, with a question that doesn't give the answer away
probe.step("seg_0", "One segment red. Which one, counted from where?",
           lambda: probe.pt_real(segment_color(bits(0, 0), 255, 0, 0)))
probe.step("seg_0_7", "Eight segments green. Which part of the lamp is that?",
           lambda: probe.pt_real(segment_color(bits(0, 7), 0, 255, 0)))
probe.step("seg_dim", "The same eight dimmed to 5 %. Dimmer, off, or unchanged?",
           lambda: probe.pt_real(segment_brightness(bits(0, 7), 5)), reset=False)

# Steps that build on one another keep the look of the one before
for part in range(3):
    probe.step(f"part_{part}_off", f"Part {part} off. What went dark, if anything?",
               lambda part=part: probe.pt_real(part_power(part, False)), reset=False)
    probe.step(f"part_{part}_on", f"Part {part} on again. Did it come back?",
               lambda part=part: probe.pt_real(part_power(part, True)), reset=False)

probe.run()
