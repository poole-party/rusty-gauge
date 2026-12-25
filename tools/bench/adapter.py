"""What the bench scripts share: printing, sending and receiving frames, and listening before sending."""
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


def send(bus, can_id, data):
    """Sends a standard data frame (python-can's own default is an extended ID)."""
    import can  # python-can: imported here so --help runs without it

    bus.send(can.Message(arbitration_id=can_id, data=data, is_extended_id=False))


def receive(bus, due, t0):
    """The next frame before `due` (waiting 10 ms at most), printed with its time since `t0`. None if
    there was none, or for an error frame or one of our own."""
    msg = bus.recv(timeout=max(0.0, min(0.01, due - time.monotonic())))
    if msg is None or msg.is_error_frame or msg.is_rx is False:
        return None
    print(f"{time.monotonic() - t0:8.3f} rx {fmt(msg)}")
    return msg
