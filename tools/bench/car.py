#!/usr/bin/env python3
"""Bench tool: plays the car on a USB-CAN adapter (SocketCAN), for the hub's car port.

Sends the five gauge frames at about the car's rates with values sweeping over 30 s, and answers
each mixture request (0x7E0, 02 01 34) with OBDb's replies in turn. Frame layouts are in
frames.py, which repeats the hub design's tables.

Needs: pip install python-can

Listens for 1 s before sending anything and refuses to start if it hears any frame, so it won't
start on an awake car's bus. A sleeping car (key off) is as silent as the bench, so this can't
catch it: keep the adapter listen-only whenever it is on the OBD-II port.
"""
import argparse
import sys
import time

import frames

LISTEN_S = 1.0
SWEEP_S = 30.0


def tri(t, lo, hi):
    """Triangle wave from lo to hi and back over SWEEP_S."""
    p = (t % SWEEP_S) / SWEEP_S
    p = 2 * p if p < 0.5 else 2 * (1 - p)
    return lo + (hi - lo) * p


def c_to_f(c):
    return c * 9.0 / 5.0 + 32.0


def fmt(msg):
    return f"{msg.arbitration_id:03X} [{len(msg.data)}] " + " ".join(f"{b:02X}" for b in msg.data)


def listen_first(bus):
    """Exit non-zero, having sent nothing, if anything is heard for LISTEN_S."""
    end = time.monotonic() + LISTEN_S
    heard = []
    while time.monotonic() < end:
        msg = bus.recv(timeout=max(0.0, end - time.monotonic()))
        if msg is not None:
            heard.append(msg)
    if heard:
        print(f"REFUSING TO START: heard {len(heard)} frame(s) in {LISTEN_S:.0f} s; this looks like a live bus. First: {fmt(heard[0])}")
        return False
    return True


def main():
    ap = argparse.ArgumentParser(description="Play the car for the hub's car port.")
    ap.add_argument("--channel", default="can0")
    ap.add_argument("--engine-silent", action="store_true", help="send no frames and no replies")
    ap.add_argument("--no-mixture", action="store_true", help="send the gauge frames but never reply to PID 0x34")
    ap.add_argument("--scan-tool", action="store_true", help="also send a non-mixture 0x7E8 reply every 2 s")
    args = ap.parse_args()

    import can  # python-can: imported here so the frame tests run without it

    bus = can.Bus(interface="socketcan", channel=args.channel)
    try:
        if not listen_first(bus):
            return 1
        print("bus silent; playing the car")

        t0 = time.monotonic()
        # (id, period s, builder of the payload at sweep time t)
        schedule = [
            (frames.RPM_ID, 0.010, lambda t: frames.rpm(tri(t, 800, 7000))),
            (frames.MAP_ID, 0.020, lambda t: frames.map_kpa(tri(t, 30, 170))),
            (frames.BARO_ID, 0.050, lambda t: frames.baro(101.3)),
            (frames.COOLANT_ID, 0.100, lambda t: frames.coolant(c_to_f(tri(t, 80, 110)))),
            (frames.INTAKE_ID, 0.100, lambda t: frames.intake(c_to_f(tri(t, 20, 60)))),
        ]
        if args.scan_tool:
            # Service 09 PID 02 (VIN) reply start: anything that is not a mixture reply.
            schedule.append((frames.OBD_REPLY_ID, 2.0, lambda t: bytes([0x10, 0x14, 0x49, 0x02, 0x01, 0x4A, 0x4D, 0x31])))
        next_at = [t0] * len(schedule)
        reply_i = 0

        while True:
            now = time.monotonic()
            if not args.engine_silent:
                for i, (cid, period, build) in enumerate(schedule):
                    if now >= next_at[i]:
                        bus.send(can.Message(arbitration_id=cid, data=build(now - t0), is_extended_id=False))
                        next_at[i] = max(next_at[i] + period, now - period)
            due = min(next_at) if not args.engine_silent else now + 0.05
            msg = bus.recv(timeout=max(0.0, min(0.01, due - time.monotonic())))
            if msg is None or msg.is_error_frame:
                continue
            if msg.is_rx is False:
                continue
            print(f"{time.monotonic() - t0:8.3f} rx {fmt(msg)}")
            if msg.arbitration_id == frames.OBD_REQUEST_ID and bytes(msg.data) == frames.MIXTURE_REQUEST:
                if not (args.engine_silent or args.no_mixture):
                    bus.send(can.Message(arbitration_id=frames.OBD_REPLY_ID, data=frames.OBDB_REPLIES[reply_i], is_extended_id=False))
                    reply_i = (reply_i + 1) % len(frames.OBDB_REPLIES)
            else:
                print("          UNEXPECTED: not a mixture request on 0x7E0")
    except KeyboardInterrupt:
        print("\nstopped")
        return 0
    finally:
        bus.shutdown()


if __name__ == "__main__":
    sys.exit(main())
