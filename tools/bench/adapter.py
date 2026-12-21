"""What the bench scripts share: printing a frame, and listening before sending anything."""
import time

LISTEN_S = 1.0


def fmt(msg):
    return f"{msg.arbitration_id:03X} [{len(msg.data)}] " + " ".join(f"{b:02X}" for b in msg.data)


def listen_first(bus):
    """Whether the bus stays silent for LISTEN_S. The scripts send nothing if it doesn't."""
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
