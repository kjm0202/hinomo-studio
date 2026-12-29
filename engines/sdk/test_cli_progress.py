import io
import os
import threading
import unittest
from collections import deque
from unittest.mock import Mock, call, patch

from cli_progress import (
    MAX_LINE_BYTES,
    ProgressThrottle,
    drain_cli_progress,
    iter_cr_lines,
    parse_cli_progress,
)


class StreamTests(unittest.TestCase):
    def test_cr_before_eof(self):
        reader, writer = os.pipe()
        with os.fdopen(reader, "rb", buffering=0) as stream, os.fdopen(writer, "wb", buffering=0) as output:
            ready = threading.Event()
            lines = []

            def consume():
                for line in iter_cr_lines(stream):
                    lines.append(line)
                    ready.set()

            thread = threading.Thread(target=consume, daemon=True)
            thread.start()
            output.write("24%|██▍|\r".encode())
            delivered = ready.wait(2)
            output.write(b"25%\r")
            output.close()
            thread.join(2)
            self.assertTrue(delivered)
            self.assertEqual(lines, ["24%|██▍|", "25%"])

    def test_mixed_boundaries_and_final_fragment(self):
        text = "a\r\nb\rc\nd"
        for stream in (io.StringIO(text), io.BytesIO(text.encode())):
            self.assertEqual(list(iter_cr_lines(stream)), ["a", "b", "c", "d"])

    def test_long_line_is_bounded_and_next_line_survives(self):
        stream = io.BytesIO(b"x" * (MAX_LINE_BYTES * 3) + b"\rnext\n")
        self.assertEqual(list(iter_cr_lines(stream)), ["x" * MAX_LINE_BYTES, "next"])


class ProgressTests(unittest.TestCase):
    def parse(self, line, **kwargs):
        return parse_cli_progress(line, 60, (0, "restoring"), **kwargs)

    def test_huggingface_file_and_ansi(self):
        line = (
            "\x1b[2K\x1b[32mmodel-00001-of-00004.safetensors\x1b[0m: "
            "24%|██▍       | 1.20G/4.98G [01:40<05:18, 12.1MB/s]"
        )
        self.assertEqual(self.parse(line), (
            0, "downloading model-00001-of-00004.safetensors (file 24%, 1.20G/4.98G, 12.1MB/s, ETA 05:18)"
        ))

    def test_fetching_files(self):
        line = "Fetching 12 files: 25%|██▌       | 3/12 [02:10<06:30, 43.3s/it]"
        self.assertEqual(self.parse(line), (0, "downloading (3/12 files, 25%, ETA 06:30)"))

    def test_urllib_and_unknown_total(self):
        line = "Downloading model.safetensors: 45% 450M/1.00G 11.5MB/s eta 00:48"
        self.assertEqual(self.parse(line), (
            0, "downloading model.safetensors (file 45%, 450M/1.00G, 11.5MB/s, ETA 00:48)"
        ))
        self.assertEqual(self.parse("Downloading weights..."), (0, "downloading"))
        self.assertEqual(self.parse("Downloading 450M"), (0, "downloading (450M)"))
        self.assertEqual(self.parse("Downloading 45%"), (0, "downloading (file 45%)"))
        self.assertEqual(self.parse("1.20G/4.98G"), (0, "downloading (1.20G/4.98G)"))

    def test_inference_and_noise(self):
        self.assertEqual(self.parse("restoring 45%"), (40, "restoring"))
        self.assertEqual(self.parse("45%"), (40, "restoring"))
        self.assertEqual(self.parse("frame 12/60"), (18, "restoring"))
        self.assertEqual(self.parse("frame 12"), (18, "restoring"))
        self.assertEqual(self.parse("encoding 100%"), (90, "encoding"))
        for line in ("", "unrelated output", "model.safetensors missing", "restoring 1%"):
            self.assertEqual(parse_cli_progress(line, 60, (40, "restoring")), (40, "restoring"))
        for stage in ("loading", "detecting", "processing", "pass"):
            self.assertEqual(self.parse(stage), (0, stage))

    def test_path_and_private_filename(self):
        for path in (r"C:\Users\Alice\private folder\secret.bin", "/home/alice/secret.bin"):
            line = f"Downloading {path}: 25%"
            self.assertEqual(self.parse(line), (0, "downloading secret.bin (file 25%)"))
            self.assertEqual(self.parse(line, private_mode=True), (0, "downloading (file 25%)"))

    def test_check_and_health_are_not_progress(self):
        check = self.parse("check: mosaic on 62.6% of keyframes, uncensored on 0.4% (6199 keyframes, 36 s)")
        self.assertEqual(check, (0, "checking"))
        previous = (4, "remaster")
        for line in ("the GPU: part 6 of 11: health: restoring frame 2088 of 12571 | card 8.4/15.9 GB | RAM free 1.3/31.2 GB",
                     "health: restoring frame 2088", "setup: 90%", "input: 95%", "log file: 100%",
                     "watch it 75%", "resuming: 40%", "done: 100%", "noise 80%"):
            self.assertEqual(parse_cli_progress(line, 12571, previous), previous, line)

    def test_download_does_not_pin_remaster(self):
        self.assertEqual(self.parse("\rdownload: 100.0%"), (0, "downloading (file 100.0%)"))
        for stage in ("preparing", "detect", "detecting", "ltx", "remaster", "restoring", "processing", "remux", "encoding"):
            self.assertEqual(self.parse(f"{stage}: 12.5%"), (11, stage))
        session = Mock(cancelled=threading.Event())
        stream = io.BytesIO(b"check: mosaic on 62.6% of keyframes\rdownload: 100.0%\rremaster: 12.5%\r")
        drain_cli_progress(stream, session, 60, deque(), private_mode=False)
        self.assertEqual(session.progress.call_args_list[-1], call(11, 100, "kukkiri remaster"))

    def test_throttle(self):
        throttle = ProgressThrottle()
        with patch("cli_progress.time.monotonic", side_effect=[0, 0.1, 0.5, 0.6]):
            self.assertTrue(throttle.should_send("file A"))
            self.assertFalse(throttle.should_send("file A"))
            self.assertTrue(throttle.should_send("file A"))
            self.assertTrue(throttle.should_send("file B"))

    def test_private_drain_preserves_tail_and_inference(self):
        session = Mock(cancelled=threading.Event())
        tail = deque(maxlen=64)
        log = io.StringIO()
        stream = io.BytesIO(
            b"restoring 45%\rDownloading C:\\private\\secret.bin: 99%\r"
            b"Downloading secret.bin: 100%\rprocessing 10%\nOOM\n"
        )
        with patch("cli_progress.time.monotonic", return_value=1):
            drain_cli_progress(stream, session, 60, tail, private_mode=True, log=log)
        self.assertEqual(session.progress.call_args_list, [
            call(40, 100, "kukkiri restoring"),
            call(0, 100, "downloading (file 99%)"),
            call(40, 100, "kukkiri processing"),
        ])
        self.assertEqual(tail[-1], "OOM")
        self.assertEqual(log.getvalue(), "")

    def test_cancelled_drain_keeps_diagnostics(self):
        session = Mock(cancelled=threading.Event())
        session.cancelled.set()
        tail = deque(maxlen=64)
        drain_cli_progress(io.BytesIO(b"Downloading 20%\rout of memory\n"), session, 60, tail, private_mode=False)
        session.progress.assert_not_called()
        self.assertEqual(tail[-1], "out of memory")


if __name__ == "__main__":
    unittest.main()
