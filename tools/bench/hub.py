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

LISTEN_S = 1.0
REQUEST_WINDOW_S = 0.3
GAP_EVERY_S = 10.0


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
            if gap:
                next_hb = max(next_hb, now)
                next_eng = max(next_eng, now)
            else:
                if now >= next_hb:
                    polling = last_request is not None and now - last_request <= REQUEST_WINDOW_S
                    hb = bytearray(frames.heartbeat(counter, 0x01 | (0x02 if polling else 0)))
                    if args.bad_magic:
                        hb[0:2] = b"XX"
                    hb[2] = args.version & 0xFF
                    bus.send(can.Message(arbitration_id=frames.HEARTBEAT_ID, data=bytes(hb), is_extended_id=False))
                    counter = (counter + 1) & 0xFF
                    next_hb = max(next_hb + 0.100, now - 0.100)
                if now >= next_eng:
                    afr = 14.7 if last_request is not None and now - last_request <= REQUEST_WINDOW_S else None
                    bus.send(can.Message(arbitration_id=frames.ENGINE_ID, data=frames.engine(212.0, afr), is_extended_id=False))
                    next_eng = max(next_eng + 0.050, now - 0.050)
                if car_id_at is not None and now >= car_id_at:
                    bus.send(can.Message(arbitration_id=frames.CAR_FOREIGN_ID, data=bytes(8), is_extended_id=False))
                    print("sent one 0x200 car frame")
                    car_id_at = None
            due = min(next_hb, next_eng)
            msg = bus.recv(timeout=max(0.0, min(0.01, due - time.monotonic())))
            if msg is None or msg.is_error_frame or msg.is_rx is False:
                continue
            print(f"{time.monotonic() - t0:8.3f} rx {fmt(msg)}")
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
