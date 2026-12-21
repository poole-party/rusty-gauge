import unittest

import frames


class Frames(unittest.TestCase):
    def test_heartbeat(self):
        self.assertEqual(frames.heartbeat(5, 0x03), bytes([0x52, 0x47, 0x01, 0x05, 0x03, 0, 0, 0]))

    def test_heartbeat_counter_wraps(self):
        self.assertEqual(frames.heartbeat(256, 0)[3], 0)

    def test_engine(self):
        self.assertEqual(frames.engine(212.0, 14.7), bytes([0x08, 0x48, 0x05, 0xBE, 0xFF, 0xFF, 0xFF, 0xFF]))
        self.assertEqual(frames.engine(-20.5, None)[:4], bytes([0xFF, 0x33, 0xFF, 0xFF]))
        self.assertEqual(frames.engine(None, None)[:4], bytes([0x7F, 0xFF, 0xFF, 0xFF]))

    def test_requests(self):
        self.assertEqual(frames.REQUEST, bytes([0x52, 0x47, 0x01, 0x01, 0, 0, 0, 0]))
        self.assertEqual(frames.MIXTURE_REQUEST, bytes([0x02, 0x01, 0x34, 0, 0, 0, 0, 0]))

    def test_mixture_reply(self):
        # OBDb: A=0x57, B=0xA2 is lambda 0.685
        self.assertEqual(frames.mixture_reply(0x57A2 * 2 / 65536)[:5], bytes([0x06, 0x41, 0x34, 0x57, 0xA2]))
        self.assertEqual(len(frames.mixture_reply(1.0)), 8)

    def test_obdb_replies(self):
        self.assertEqual(len(frames.OBDB_REPLIES), 5)
        self.assertEqual(frames.OBDB_REPLIES[0], bytes([0x06, 0x41, 0x34, 0x57, 0xA2, 0x7D, 0xB4, 0x00]))
        self.assertEqual(frames.OBDB_REPLIES[4][3:7], bytes([0xFF, 0xFF, 0x84, 0x00]))
        for r in frames.OBDB_REPLIES:
            self.assertEqual(len(r), 8)

    def test_car_frames(self):
        self.assertEqual(frames.rpm(875)[:2], bytes([0x0D, 0xAC]))
        self.assertEqual(frames.rpm(7000)[:2], bytes([0x6D, 0x60]))
        self.assertEqual(frames.coolant(194.0)[0], 130)
        self.assertEqual(frames.map_kpa(99.0)[6], 0x61)
        self.assertEqual(frames.baro(101.5)[4:6], bytes([0x0E, 0x65]))
        self.assertEqual(frames.intake(95.0)[4], 75)
        for f in (frames.rpm(875), frames.coolant(194.0), frames.map_kpa(99.0), frames.baro(101.5), frames.intake(95.0)):
            self.assertEqual(len(f), 8)


if __name__ == "__main__":
    unittest.main()
