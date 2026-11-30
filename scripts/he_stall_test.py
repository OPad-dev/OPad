#!/usr/bin/env python3
"""Does a flash write make a Hall Effect pad let go of its keys?

While the pad writes its flash (settings, counters) it reads no key for the
length of the write: a few hundred microseconds for most, tens of
milliseconds when a flash page is erased. The HE input declares its ADC
stalled after 5 ms without a reading (HE_STALL_US, he_health.h), releases
every key and restarts it. A pause the whole chip took must not count as one.

This forces settings writes (the screen brightness, one step down and back)
and compares the pad's own HE health counters (opadctl status, "HE Readings")
before and after:

    pauses over 5 ms seen, no stall, no key fault   -> PASS
    a stall or a key fault                           -> FAIL
    no pause over 5 ms happened                      -> INCONCLUSIVE, run longer

    scripts/he_stall_test.py [--writes 300] [--gaps 3] [--opadctl PATH]

It stops once --gaps pauses over 5 ms were seen. Whether a pause becomes a
stall depends on which task runs first after it, so a higher --gaps is a
stronger answer.

Needs the daemon running, the pad connected, calibrated and idle (no map),
and firmware that reports HE health. Leave the pad alone while it runs.
Linux only. Plain Python 3, no deps.
"""

import argparse
import json
import os
import socket
import struct
import subprocess
import sys
import time

def socket_path():
    xdg = os.environ.get("XDG_RUNTIME_DIR")
    if xdg:
        return os.path.join(xdg, "opad", "daemon.sock")
    uid = os.getuid()
    run_user = f"/run/user/{uid}"
    return f"{run_user}/opad/daemon.sock" if os.path.isdir(run_user) else f"/tmp/opad-{uid}/daemon.sock"


class Daemon:
    """The daemon's IPC: 4-byte little-endian length, then JSON."""

    def __init__(self, version):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(10.0)
        self.sock.connect(socket_path())
        # The daemon only talks to a client of its own version
        ack = self.ask({"Handshake": {"client_version": version, "client_protocol": 1}})
        if "HandshakeAck" not in ack:
            raise SystemExit(f"The daemon refused the connection: {ack}")

    def ask(self, req):
        data = json.dumps(req).encode()
        self.sock.sendall(struct.pack("<I", len(data)) + data)
        (n,) = struct.unpack("<I", self._read(4))
        return json.loads(self._read(n))

    def _read(self, n):
        buf = bytearray()
        while len(buf) < n:
            chunk = self.sock.recv(n - len(buf))
            if not chunk:
                raise SystemExit("The daemon closed the connection")
            buf.extend(chunk)
        return bytes(buf)

    def status(self):
        resp = self.ask("GetStatus")
        if not isinstance(resp, dict) or "Status" not in resp:
            raise SystemExit(f"Unexpected answer to GetStatus: {resp}")
        return resp["Status"]


def health_of(status):
    if not status.get("device_connected"):
        raise SystemExit("No pad connected.")
    cal = status.get("he_calibration")
    if not cal:
        raise SystemExit("This pad has no Hall Effect module (or the daemon has not read it yet).")
    if not cal.get("health"):
        raise SystemExit("This firmware does not report HE health: flash a newer one.")
    return cal["health"]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--writes", type=int, default=300, help="settings writes to force at most")
    ap.add_argument("--gaps", type=int, default=3, help="stop after this many pauses over 5 ms")
    ap.add_argument("--opadctl", default="opadctl", help="the opadctl that matches the running daemon")
    args = ap.parse_args()

    version = subprocess.check_output([args.opadctl, "--version"], text=True).split()[-1]
    d = Daemon(version)
    st = d.status()
    before = health_of(st)
    if st.get("mode") != "idle":
        raise SystemExit(f"The pad is not idle ({st.get('mode')}): it writes nothing during a map.")
    if before["faulted_keys"]:
        raise SystemExit("A key has no readings right now: fix that first (opadctl status).")

    cfg = st["config"]
    bright = cfg["brightness"]
    other = bright - 1 if bright > 1 else bright + 1
    print(f"Pad health before: {before['frames']} readings, {before['long_gaps']} pauses over 5 ms, "
          f"{before['stalls']} stalls, {before['key_faults']} key faults")
    print(f"Forcing up to {args.writes} settings writes. Leave the pad alone.")

    now = before
    done = 0
    try:
        for i in range(args.writes):
            cfg["brightness"] = other if i % 2 == 0 else bright
            resp = d.ask({"UpdateConfig": cfg})
            if not (isinstance(resp, dict) and "ConfigUpdated" in resp):
                raise SystemExit(f"The daemon refused the settings change: {resp}")
            done += 1
            time.sleep(0.4)  # the pad writes within 100 ms of going idle (runtime.c)
            if done % 10 == 0:
                now = health_of(d.status())
                gaps = now["long_gaps"] - before["long_gaps"]
                print(f"  {done:4d} writes: {gaps} pauses over 5 ms, longest so far "
                      f"{now['max_gap_us'] / 1000:.1f} ms, stalls +{now['stalls'] - before['stalls']}")
                if gaps >= args.gaps and done >= 20:
                    break
    finally:
        cfg["brightness"] = bright
        d.ask({"UpdateConfig": cfg})
        time.sleep(0.5)

    after = health_of(d.status())
    delta = {k: after[k] - before[k] for k in
             ("frames", "late_frames", "long_gaps", "stalls", "key_faults", "restarts", "crc_errors", "spi_errors")}
    print()
    print(f"Settings writes forced:        {done}")
    print(f"Readings taken meanwhile:      {delta['frames']}")
    print(f"Late readings (over 0.1 ms):   {delta['late_frames']}")
    print(f"Pauses over 5 ms:              {delta['long_gaps']}")
    print(f"Longest pause since boot:      {after['max_gap_us'] / 1000:.1f} ms")
    print(f"Stalls declared:               {delta['stalls']}")
    print(f"Key faults:                    {delta['key_faults']}")
    print(f"ADC restarts:                  {delta['restarts']}")
    print(f"Damaged readings (CRC/SPI):    {delta['crc_errors'] + delta['spi_errors']}")
    print()
    if delta["stalls"] or delta["key_faults"] or delta["restarts"]:
        print("FAIL: a flash write was taken for a dead ADC. A key held at that moment was released.")
        return 1
    if delta["long_gaps"] == 0:
        print("INCONCLUSIVE: no pause over 5 ms happened, so the stall check was never put to the test.")
        print("Run it again with a higher --writes.")
        return 2
    print(f"PASS: {delta['long_gaps']} pauses over 5 ms and none was taken for a stall.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
