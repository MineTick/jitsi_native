import io
import runpy
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from unittest.mock import mock_open, patch

dev = runpy.run_path(str(Path(__file__).resolve().parents[1] / "jitsi-dev"))


class DiagnosticsTest(unittest.TestCase):
    def report(self, log: str, last: int = 0) -> str:
        output = io.StringIO()
        with patch.object(Path, "open", mock_open(read_data=log)):
            with redirect_stdout(output):
                dev["report"](Path("test.log"), last)
        return output.getvalue()

    def test_routes(self) -> None:
        log = """0s start #1
1s ICE TURN 1 #1
2s audio RTP released #100
2s audio RTP lost #1
2s screen TCP acked kbps 235 #1
2s screen TCP retransmit percent 15 #1
2s ICE TCP fallback 1 #1
3s ICE TURN UDP 1 #1
4s audio RTP released #190
4s audio RTP lost #11
4s screen deferred 7 #2
4s screen TCP unsent bytes 128 #1
5s screen TCP unsent bytes 0 #1
5s audio uplink loss 7 secret #1
6s end #1
"""
        report = self.report(log)
        self.assertIn("1/101 (0.99%)", report)
        self.assertIn("10/100 (10.00%)", report)
        self.assertIn("~14", report)
        self.assertIn("0/128/128", report)
        self.assertIn("235/235/235", report)
        self.assertIn("15/15/15", report)
        self.assertIn("Попыток перейти на UDP 1", report)
        self.assertNotIn("secret", report)
        self.assertNotIn("audio uplink", report)
        recent = self.report(log, 2)
        self.assertIn("TURN UDP", recent)
        self.assertNotIn("1/101", recent)
        self.assertIn("10/100", recent)

    def test_audio_gaps(self) -> None:
        log = """0s start #1
1s ICE TURN UDP 1 #1
2s audio RTP lost #5
2s audio Opus PLC #4
3s audio PCM dropped #2
4s audio RTP lost #431
5s audio Opus skipped #3
6s audio Pulse underflow #1
7s end #1
"""
        report = self.report(log)
        self.assertIn("последняя PLC на 2 с", report)
        self.assertIn("пик за замер 426 на 4 с", report)
        self.assertIn("Opus skipped 3", report)
        self.assertIn("PCM dropped 2", report)
        self.assertIn("Pulse underflow 1", report)
        recent = self.report(log, 3)
        self.assertNotIn("последняя PLC", recent)
        self.assertNotIn("PCM dropped", recent)

    def test_restart(self) -> None:
        log = """0s start #1
2s audio RTP lost #100
3s end #1
0s start #1
1s STUN 403 #1
2s audio RTP released #50
3s screen uplink loss 5 #1
4s truncated
"""
        report = self.report(log)
        self.assertIn("0/50", report)
        self.assertIn("STUN 403 1", report)
        self.assertIn("5%", report)

    def test_sockets(self) -> None:
        sample = """ESTAB 0 0 users:(("other",pid=1,fd=5)) ino:111
   bytes_sent:44 notsent:99
ESTAB 0 0 users:(("jitsi-native",pid=2,fd=7)) ino:222 sk:4
   cubic bytes_sent:1083 bytes_retrans:7 notsent:4096
ESTAB 0 0 users:(("jitsi-native",pid=2,fd=8)) ino:333 sk:5
   cubic bytes_sent:201
"""
        self.assertEqual(list(dev["sockets"](sample)), [
            ("222", 1083, 7, 4096), ("333", 201, 0, 0),
        ])

    def test_udp(self) -> None:
        sample = """UNCONN 0 0 users:(("other",pid=1,fd=5)) ino:111
   skmem:(r0,rb1024,t0,tb4096,f0,w0,o0,bl0,d56)
UNCONN 0 0 users:(("jitsi-native",pid=2,fd=7)) ino:222 sk:4
   skmem:(r0,rb2097152,t0,tb212992,f4096,w0,o0,bl0,d2)
"""
        self.assertEqual(dict(dev["udp_drops"](sample)), {"222": 2})
