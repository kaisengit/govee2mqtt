#!/usr/bin/env python3
"""Building blocks for probing a Govee lamp over the LAN API.

A probe sends candidate packets to a lamp, one step at a time, and asks
the person in front of the lamp what it did. The answers are saved to a
new file on every run. This is how the packets for the H16B0 and the
zones of the H60B0 were found; see docs/PROBING.md for the method.

This file is a library. Write one small script per round of questions
that imports it, as scripts/probe-example.py does:

    python3 scripts/probe-example.py --ip 192.168.1.50 --dry-run
    python3 scripts/probe-example.py --ip 192.168.1.50
    python3 scripts/probe-example.py --ip 192.168.1.50 --from 4

It talks to the lamp directly, so govee2mqtt need not be stopped, but
the lamp must not be controlled from elsewhere while a probe runs.
Only the Python standard library is needed.
"""
import argparse
import base64
import json
import os
import socket
import time
import urllib.request

LAN_PORT = 4003


def finish(packet):
    """Pads a packet to 19 bytes and appends the XOR checksum"""
    packet = bytes(packet).ljust(19, b"\x00")
    if len(packet) != 19:
        raise ValueError(f"packet of {len(packet)} bytes: {packet.hex()}")
    check = 0
    for b in packet:
        check ^= b
    return packet + bytes([check])


def upload(kind, body, marker=0xA3):
    """The lines of a multi-packet upload, as used for the data of a
    scene (kind None: the data follows the header directly) and for a
    painting (kind 0x03). The same framing as govee2mqtt uses."""
    data = [marker, 0x00, 0x01, 0x00]
    if kind is not None:
        data.append(kind)
    lines, last = 0, 1
    for b in body:
        if len(data) % 19 == 0:
            lines += 1
            data.append(marker)
            last = len(data)
            data.append(lines)
        data.append(b)
    data[last] = 0xFF
    data[3] = lines + 1
    return [data[i:i + 19] for i in range(0, len(data), 19)]


def scene_packets(code, params=b"", marker=0xA3):
    """The upload of the data of a scene, if any, then its selection"""
    select = [0x33, 0x05, 0x04, code & 0xFF, code >> 8]
    return (upload(None, params, marker) if params else []) + [select]


def bits(first, last):
    """A mask with the bits first..last set, counted from 0"""
    return sum(1 << n for n in range(first, last + 1))


def segment_color(mask, r, g, b, mask_bytes=3):
    """Color for the segments in the mask (H7025: 2 mask bytes, H16B0: 3)"""
    return [0x33, 0x05, 0x15, 0x01, r, g, b, 0, 0, 0, 0, 0,
            *mask.to_bytes(mask_bytes, "little")]


def segment_brightness(mask, percent, mask_bytes=3):
    """Brightness of the segments in the mask, relative to the lamp"""
    return [0x33, 0x05, 0x15, 0x02, percent, *mask.to_bytes(mask_bytes, "little")]


def part_power(part, on):
    """Switches a part of a lamp (a zone, a ring, ...) on or off"""
    return [0x33, 0x30, part, 1 if on else 0]


def catalog_scene(sku, name):
    """(code, data) of a scene from Govee's public scene catalog"""
    req = urllib.request.Request(
        f"https://app2.govee.com/appsku/v1/light-effect-libraries?sku={sku}",
        headers={"AppVersion": "5.6.01", "User-Agent": "GoveeHome/5.6.01"})
    data = json.load(urllib.request.urlopen(req, timeout=15))
    for category in data["data"]["categories"]:
        for scene in category["scenes"]:
            if scene["sceneName"] == name:
                effect = scene["lightEffects"][0]
                return effect["sceneCode"], base64.b64decode(effect["scenceParam"])
    raise KeyError(f"no scene named {name} for {sku}")


class Probe:
    """A round of steps for one lamp.

    reset is called before every step that doesn't say reset=False; it
    defaults to plain white at 60 %, so that every step starts from the
    same, known look. Pass your own to also undo what earlier steps did
    to segments or parts.
    """

    def __init__(self, name, description=None, reset=None, restore=None):
        self.name = name
        self.steps = []
        self.reset = reset or self.white
        self.restore = restore or self.reset
        parser = argparse.ArgumentParser(description=description or name)
        parser.add_argument("--ip", required=True, help="address of the lamp")
        parser.add_argument("--from", dest="first", type=int, default=1, metavar="N",
                            help="start at step N, to repeat part of a round")
        parser.add_argument("--dry-run", action="store_true",
                            help="print the packets of every step; send nothing")
        parser.add_argument("--out", default=".", help="directory for the answers")
        self.args = parser.parse_args()
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)

    # --- sending

    def send(self, cmd, data):
        """One LAN API command: turn, brightness, colorwc, ptReal, ..."""
        if self.args.dry_run:
            print(f"      {cmd} {json.dumps(data)}")
            return
        message = json.dumps({"msg": {"cmd": cmd, "data": data}}).encode()
        self.sock.sendto(message, (self.args.ip, LAN_PORT))

    def pt_real(self, *packets):
        """Sends packets of the kind that the Govee app sends over
        bluetooth; they are padded and given their checksum here"""
        packets = [finish(p) for p in packets]
        if self.args.dry_run:
            for p in packets:
                print(f"      ptReal {p.hex()}")
            return
        self.send("ptReal", {"command": [base64.b64encode(p).decode() for p in packets]})

    def white(self):
        self.send("turn", {"value": 1})
        self.pause(0.3)
        self.send("colorwc", {"color": {"r": 255, "g": 255, "b": 255}, "colorTemInKelvin": 0})
        self.pause(0.3)
        self.send("brightness", {"value": 60})
        self.pause(1.5)

    def pause(self, seconds):
        if not self.args.dry_run:
            time.sleep(seconds)

    # --- steps

    def step(self, key, question, action, reset=True):
        """key names the step in the answers; question says what was
        sent and what to look for; action sends it"""
        self.steps.append((key, question, action, reset))

    def run(self):
        dry = self.args.dry_run
        path = os.path.join(self.args.out, time.strftime(f"{self.name}-%Y%m%d-%H%M%S.json"))
        results = {"probe": self.name, "started": time.strftime("%F %T"), "steps": []}
        if not dry:
            input("Lamp in view? Press Enter to start; it is set to a known look first. ")
        try:
            for n, (key, question, action, reset) in enumerate(self.steps, 1):
                if n < self.args.first:
                    continue
                if reset and not dry:
                    self.reset()
                print(f"\n[{n}/{len(self.steps)}] {question}")
                action()
                if dry:
                    continue
                answer = input("    What did the lamp do? (describe; Enter alone = nothing changed) ")
                results["steps"].append({"step": key, "sent": question, "at": time.strftime("%T"),
                                         "seen": answer.strip() or "nothing changed"})
                # After every step, so that stopping early loses nothing
                with open(path, "w") as f:
                    json.dump(results, f, indent=2)
        except (KeyboardInterrupt, EOFError):
            print("\nStopped.")
        if not dry:
            self.restore()
            print(f"\nLamp set back. Answers saved to {path}")


def selftest():
    # Packets that govee2mqtt is known to send, from its log
    assert base64.b64encode(finish(segment_brightness(0x7FFF, 100, 2))).decode() \
        == "MwUVAmT/fwAAAAAAAAAAAAAAAMU="
    assert base64.b64encode(finish(part_power(2, True))).decode() == "MzACAQAAAAAAAAAAAAAAAAAAAAA="
    # A painting that the H16B0 has shown; see lan_parts.rs
    body = [9, 0, 100, 0, 0, 0, 2, 10, 0xFF, 0, 0, *range(10), 10, 0, 0, 0xFF, *range(10, 20)]
    assert [bytes(line).hex() for line in upload(0x03, body)] == [
        "a300010303090064000000020aff0000000102",
        "a301030405060708090a0000ff0a0b0c0d0e0f",
        "a3ff10111213"]
    lines = scene_packets(16006, bytes(40))
    assert lines[0][:4] == [0xA3, 0, 1, len(lines) - 1] and lines[-2][:2] == [0xA3, 0xFF]
    assert lines[-1] == [0x33, 0x05, 0x04, 0x86, 0x3E]
    print("selftest ok")


if __name__ == "__main__":
    selftest()
