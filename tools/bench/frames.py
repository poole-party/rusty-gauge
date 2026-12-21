"""Frame layouts for the bench scripts.

These repeat the hub design's byte tables (the link, and the polled mixture) on purpose, rather
than calling gauge-core, so a mistake made the same way in gauge-core's encoder and decoder still
shows up. A protocol change must change gauge-core's link.rs and this file together.

Every builder returns exactly 8 bytes. Multi-byte values are big-endian.
"""

# CAN IDs
HEARTBEAT_ID = 0x600
ENGINE_ID = 0x602
REQUEST_ID = 0x620
OBD_REQUEST_ID = 0x7E0
OBD_REPLY_ID = 0x7E8
CAR_FOREIGN_ID = 0x200  # a car ID the displays never see on the hub's bus

# Car frame IDs (gauge-core's can.rs)
RPM_ID = 0x202
MAP_ID = 0x0FD
BARO_ID = 0x166
COOLANT_ID = 0x420
INTAKE_ID = 0x4FA

MAGIC = bytes([0x52, 0x47])  # "RG"
VERSION = 1

# A display's mixture request to the hub: fixed, the same bytes from every display.
REQUEST = MAGIC + bytes([VERSION, 0x01, 0, 0, 0, 0])
# The hub's OBD-II request for PID 0x34 (wide-band lambda), service 01.
MIXTURE_REQUEST = bytes([0x02, 0x01, 0x34, 0, 0, 0, 0, 0])

# OBDb's 2016 MX-5 replies to PID 0x34 (7E8 06 41 34 A B C D), lambda 0.685, 0.841, 0.891, 1.993, 2.000.
OBDB_REPLIES = [
    bytes([0x06, 0x41, 0x34, 0x57, 0xA2, 0x7D, 0xB4, 0x00]),
    bytes([0x06, 0x41, 0x34, 0x6B, 0xA7, 0x7F, 0x00, 0x00]),
    bytes([0x06, 0x41, 0x34, 0x72, 0x00, 0x7F, 0x51, 0x00]),
    bytes([0x06, 0x41, 0x34, 0xFF, 0x1A, 0x81, 0xE4, 0x00]),
    bytes([0x06, 0x41, 0x34, 0xFF, 0xFF, 0x84, 0x00, 0x00]),
]


def _clamp(v, lo, hi):
    return max(lo, min(hi, v))


def heartbeat(counter, status):
    """0x600: magic, version, rolling counter, status bits, three zero bytes."""
    return MAGIC + bytes([VERSION, counter & 0xFF, status & 0xFF, 0, 0, 0])


def engine(oil_temp_f, afr):
    """0x602: oil temperature (signed, 0.1 F, 7F FF = none), AFR (0.01, FF FF = none), rest FF."""
    if oil_temp_f is None:
        oil = bytes([0x7F, 0xFF])
    else:
        oil = (_clamp(round(oil_temp_f * 10), -32768, 0x7FFE) & 0xFFFF).to_bytes(2, "big")
    if afr is None:
        a = bytes([0xFF, 0xFF])
    else:
        a = _clamp(round(afr * 100), 0, 0xFFFE).to_bytes(2, "big")
    return oil + a + bytes([0xFF] * 4)


def mixture_reply(lam):
    """A 0x7E8 reply to PID 0x34 for this lambda: (A*256 + B) * 2 / 65536."""
    raw = _clamp(round(lam * 65536 / 2), 0, 0xFFFF)
    return bytes([0x06, 0x41, 0x34]) + raw.to_bytes(2, "big") + bytes([0, 0, 0])


def f_to_c(f):
    return (f - 32.0) * 5.0 / 9.0


def rpm(rpm_value):
    """0x202 bytes 0-1: 0.25 rpm per count."""
    return _clamp(round(rpm_value * 4), 0, 0xFFFE).to_bytes(2, "big") + bytes(6)


def coolant(f):
    """0x420 byte 0: whole C + 40."""
    return bytes([_clamp(round(f_to_c(f)) + 40, 0, 0xFE)]) + bytes(7)


def map_kpa(kpa):
    """0x0FD byte 6: whole kPa - 2."""
    return bytes(6) + bytes([_clamp(round(kpa) - 2, 0, 0xFE)]) + bytes(1)


def baro(kpa):
    """0x166: 12 bits (low nibble of byte 4, then byte 5), 0.1 kPa per count - 267 kPa."""
    raw = _clamp(round((kpa + 267.0) * 10), 0, 0xFFF)
    return bytes(4) + bytes([raw >> 8, raw & 0xFF]) + bytes(2)


def intake(f):
    """0x4FA byte 4: whole C + 40."""
    return bytes(4) + bytes([_clamp(round(f_to_c(f)) + 40, 0, 0xFE)]) + bytes(3)
