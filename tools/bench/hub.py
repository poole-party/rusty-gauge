#!/usr/bin/env python3
"""Bench tool: plays the hub on a USB-CAN adapter (SocketCAN), for a display on its own.

Sends heartbeats (0x600, every 100 ms) and the engine frame (0x602, every 50 ms: oil 212 F, and
AFR 14.7 only while a mixture request arrived in the last 300 ms). Prints the requests it hears.
Frame layouts are in frames.py, which repeats the hub design's tables.

Needs: pip install python-can

Listens for 1 s before sending anything and refuses to start if it hears any frame, so it won't
start on an awake car's bus. A sleeping car (key off) is as silent as the bench, so this can't
catch it: keep the adapter listen-only whenever it is on the OBD-II port.
"""
import argparse
import sys
import time

import frames
from adapter import listen_first, receive, send

REQUEST_WINDOW_S = 0.3
GAP_EVERY_S = 10.0


def main():
    ap = argparse.ArgumentParser(description="Play the hub for a display.")
    ap.add_argument("--channel", default="can0")
    ap.add_argument("--bad-magic", action="store_true", help="heartbeats with the wrong magic")
    ap.add_argument("--version", type=int, default=frames.VERSION, help="protocol version in the heartbeat")
    ap.add_argument("--gap-ms", type=int, default=0, help="stop all sending for this long, every 10 s")
    ap.add_argument("--car-id", action="store_true", help="send one foreign car frame (0x200) after 5 s")
    args = ap.parse_args()

    import can  # python-can: imported here so the frame tests run without it

    bus = can.Bus(interface="socketcan", channel=args.channel)
    try:
        if not listen_first(bus):
            return 1
        print("bus silent; playing the hub")

        t0 = time.monotonic()
        next_hb = next_eng = t0
        counter = 0
        last_request = None
        car_id_at = t0 + 5.0 if args.car_id else None

        while True:
            now = time.monotonic()
            gap = args.gap_ms > 0 and (now - t0) % GAP_EVERY_S < args.gap_ms / 1000.0 and now - t0 >= GAP_EVERY_S
            asking = last_request is not None and now - last_request <= REQUEST_WINDOW_S
            if gap:
                next_hb = max(next_hb, now)
                next_eng = max(next_eng, now)
            else:
                if now >= next_hb:
                    hb = bytearray(frames.heartbeat(counter, 0x01 | (0x02 if asking else 0)))
                    if args.bad_magic:
                        hb[0:2] = b"XX"
                    hb[2] = args.version & 0xFF
                    send(bus, frames.HEARTBEAT_ID, bytes(hb))
                    counter = (counter + 1) & 0xFF
                    next_hb = max(next_hb + 0.100, now - 0.100)
                if now >= next_eng:
                    send(bus, frames.ENGINE_ID, frames.engine(212.0, 14.7 if asking else None))
                    next_eng = max(next_eng + 0.050, now - 0.050)
                if car_id_at is not None and now >= car_id_at:
                    send(bus, frames.CAR_FOREIGN_ID, bytes(8))
                    print("sent one 0x200 car frame")
                    car_id_at = None
            due = now + 0.01 if gap else min(next_hb, next_eng)
            msg = receive(bus, due, t0)
            if msg is None:
                continue
            if msg.arbitration_id == frames.REQUEST_ID and bytes(msg.data) == frames.REQUEST:
                last_request = time.monotonic()
            else:
                print("          UNEXPECTED: not a mixture request on 0x620")
    except KeyboardInterrupt:
        print("\nstopped")
        return 0
    finally:
        bus.shutdown()


if __name__ == "__main__":
    sys.exit(main())
