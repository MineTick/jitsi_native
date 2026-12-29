import io
import os
import runpy
import shutil
import subprocess
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import mock_open, patch

ROOT = Path(__file__).resolve().parents[1]
dev = runpy.run_path(str(ROOT / "jitsi-dev"))
SCRIPTS = {
    "diagnose.sh": "connection",
    "diagnose-audio.sh": "audio",
    "diagnose-video.sh": "video",
}


class ScriptTest(unittest.TestCase):
    def setUp(self) -> None:
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)
        self.folder = self.home / "release files"
        self.folder.mkdir()
        self.client = self.folder / "target/release/jitsi-native"
        self.client.parent.mkdir(parents=True)
        self.client.write_text("#!/bin/sh\ncat\n")
        self.client.chmod(0o700)
        self.fallback = self.home / "jitsi-native"
        shutil.copy(self.client, self.fallback)
        self.path = str(self.home) + os.pathsep + os.environ["PATH"]

    def diagnose(
        self, name: str, *args: str, data: str = "", path: str = "",
    ) -> str:
        script = self.folder / name
        shutil.copyfile(ROOT / name, script)
        result = subprocess.run(
            ["bash", str(script), *args],
            cwd=self.home,
            env=dict(os.environ, HOME=str(self.home), PATH=path or self.path),
            input=data, capture_output=True, text=True, timeout=10,
        )
        self.assertNotIn("secret", result.stdout + result.stderr)
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stderr, "")
        return result.stdout

    def test_self_checks(self) -> None:
        for awk in ("awk", "mawk", "gawk"):
            executable = shutil.which(awk)
            if not executable:
                continue
            tools = self.home / awk
            tools.mkdir()
            (tools / "awk").symlink_to(executable)
            path = str(tools) + os.pathsep + self.path
            for name in SCRIPTS:
                with self.subTest(awk=awk, script=name):
                    output = self.diagnose(name, "--check", path=path)
                    self.assertEqual(output, "")
        self.assertFalse(list(self.home.glob("*.log")))

    def test_client_order(self) -> None:
        script = "diagnose-video.sh"
        local = self.home / ".local/bin/jitsi-native"
        local.parent.mkdir(parents=True)
        shutil.copy(self.client, local)
        self.assertIn(str(self.client), self.diagnose(script))
        rel = str(local.relative_to(self.home))
        self.assertIn(rel, self.diagnose(script, rel))
        self.client.chmod(0o600)
        self.assertIn(str(local), self.diagnose(script))
        local.chmod(0o600)
        self.assertIn(str(self.fallback), self.diagnose(script))

    @unittest.skipUnless(shutil.which("jq"), "jq нужен для --live")
    def test_audio_live(self) -> None:
        for name, sample in [
            ("pactl", """[{
                "properties": {"application.process.binary": "jitsi-native"},
                "sample_specification": "float32le 2ch 48000Hz",
                "buffer_latency_usec": 321, "sink_latency_usec": 123,
                "volume": [{"value_percent":"80%"},{"value_percent":"secret"}]
            }]"""),
            ("pw-top", """S ID QUANT RATE WAIT BUSY W/Q B/Q ERR NAME
R 77 512 48000 1.5us 2us 0.1 0.2 0 jitsi-secret
R 71 512 48000 secret 2us 0.1 0.2 0 jitsi"""),
        ]:
            tool = self.home / name
            tool.write_text(f"#!/bin/sh\necho '{sample}'\n")
            tool.chmod(0o700)
        output = self.diagnose("diagnose-audio.sh", "--live")
        self.assertIn('"levels":["80%"]', output)
        self.assertIn("1 stream 77 512", output)
        log, = self.home.glob("jitsi-audio-live-*.log")
        self.assertNotIn("secret", log.read_text())

    def test_release(self) -> None:
        for script, kind in SCRIPTS.items():
            with self.subTest(script=script):
                data = "ICE connection state change from secret(1) to new(0)"
                output = self.diagnose(script, data=data)
                logs = list(self.home.glob(f"jitsi-{kind}-*.log"))
                self.assertEqual(len(logs), 1)
                self.assertIn(str(logs[0]), output)
                self.assertEqual(logs[0].stat().st_mode & 0o777, 0o600)
                self.assertNotIn("secret", logs[0].read_text())

    def test_video_events(self) -> None:
        (self.folder / "Cargo.toml").touch()
        events = [
            "offered h264 pt 107", "negotiated h264 pt 107",
            "negotiated vp8 pt 100", "negotiated vp9 pt 0",
            "offered h265 pt 127", "h264 decoder avdec_h264",
            "h264 decoder openh264dec", "h264 decoder unavailable",
            "h264 encoder unavailable 1", "screen import glupload",
            "screen encoder openh264enc",
        ]
        gst = {
            "pipewiresrc stream error: no more input formats":
                "PipeWire format negotiation failed",
            "rtpbin new SSRC pad": "new source pad",
            "webrtcbin incoming buffer does not contain a valid ssrc":
                "invalid source id",
            "webrtcbin skipping pt 97 without caps": "unknown payload type",
            "rtpjitterbuffer No clock-rate in caps":
                "invalid jitter buffer payload",
            "rtph264depay waiting for a keyframe":
                "H26x waiting for keyframe",
            "rtph265depay missing FU start bit": "H26x incomplete frame",
        }
        for decoder, codec in [
            ("avdec_h264", "H264"), ("openh264dec", "H264"),
            ("avdec_h265", "H265"), ("vp8dec", "VP8"),
        ]:
            marker = f"videodecoder <{decoder}1> First buffer since flush"
            gst[marker] = f"{codec} decoder input"
        lines = [f"video: {event}" for event in events]
        lines.extend(f"{line} secret 192.0.2.1" for line in lines.copy())
        lines.extend(f"{marker} secret 192.0.2.1" for marker in gst)
        lines.extend([
            "video: offered vp8 pt 128", "video: negotiated h264 pt -1",
            "video: negotiated av1 pt 98", "video: h264 decoder secret",
            "video: h264 encoder unavailable 0",
        ])
        self.diagnose("diagnose-video.sh", data="\n".join(lines))
        log = (self.folder / "target/video.log").read_text()
        found = [
            line.split(" ", 1)[1].rsplit(" ", 1)[0]
            for line in log.splitlines()
        ]
        self.assertEqual(found, ["start", *events, *gst.values(), "end"])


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
