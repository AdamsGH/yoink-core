import os
import shutil
import subprocess
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import media_engine
from clip_preview import sidecar, write_preview


class ClipPreviewTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        old = Path.cwd()
        os.chdir(temp.name)
        self.addCleanup(os.chdir, old)
        self.path = Path(temp.name) / "fixture.mp4"
        self.ffmpeg, self.ffprobe, _ = media_engine._tools(self.path.parent)

    def fixture(self, black_only=False):
        command = ["ffmpeg", "-v", "error", "-f", "lavfi", "-i", "color=s=160x120:d=1.1"]
        if not black_only:
            command += [
                "-f", "lavfi", "-i", "testsrc2=s=160x90:d=0.5",
                "-filter_complex", "[1:v]pad=160:120:0:15[p];[0:v][p]concat=n=2:v=1:a=0",
            ]
        subprocess.run(command + ["-c:v", "libx264", "-movflags", "+faststart", str(self.path)],
                       check=True, timeout=5)

    def test_selects_picture_past_blank_frames_and_crops_black_bars(self):
        self.fixture()
        original = self.path.read_bytes()
        size = write_preview(self.path, 1.6, self.ffmpeg, media_engine._bounded_output,
                             time.monotonic() + 4, 200_000)
        self.assertGreater(size, 0)
        self.assertLess(size, 200_000)
        self.assertEqual(self.path.read_bytes(), original)
        self.assertEqual(sidecar(self.path).stat().st_size, size)
        parsed, _ = media_engine._probe(sidecar(self.path), self.ffprobe, 2)
        stream = parsed["streams"][0]
        self.assertEqual(stream["codec_name"], "mjpeg")
        self.assertEqual(stream["width"], 320)
        self.assertIn(stream["height"], range(178, 185))

    def test_omits_blank_expired_over_budget_and_symlink_previews(self):
        self.fixture(black_only=True)
        self.assertEqual(write_preview(self.path, 1.1, self.ffmpeg, media_engine._bounded_output,
                                       time.monotonic() + 4, 200_000), 0)
        self.assertFalse(sidecar(self.path).exists())
        self.path.unlink()
        self.fixture()
        for deadline, budget in ((time.monotonic() - 1, 200_000), (time.monotonic() + 4, 1)):
            self.assertEqual(write_preview(self.path, 1.6, self.ffmpeg, media_engine._bounded_output,
                                           deadline, budget), 0)
            self.assertFalse(sidecar(self.path).exists())
        target = self.path.with_name("untouched")
        sidecar(self.path).symlink_to(target)
        self.assertEqual(write_preview(self.path, 1.6, self.ffmpeg, media_engine._bounded_output,
                                       time.monotonic() + 4, 200_000), 0)
        self.assertFalse(target.exists())

    def test_media_result_includes_only_primary_video_for_regular_and_ranged_clips(self):
        self.fixture()
        fixture = self.path

        class FakeDownloader:
            def __init__(self, options): self.options = options
            def __enter__(self): return self
            def __exit__(self, *_): pass
            def download(self, _urls):
                shutil.copyfile(fixture, "source-001.mp4")
                self.options["match_filter"]({"title": "Fixture"})
                return 0
            def extract_info(self, *_args, **_kwargs):
                return {}

        def fake_hls_download(*_args):
            output = Path.cwd() / "source-range-000.mp4"
            shutil.copyfile(fixture, output)
            return [output]

        settings = SimpleNamespace(socket_timeout_secs=1, processing_timeout_secs=6,
                                   max_bytes=1024**2, total_max_bytes=1024**2, max_items=1)
        for url, prefix in (("https://example.org/video", "clip-"),
                            ("https://youtu.be/abcdefghijk", "source-range-")):
            request = {
                "source_url": url, "task": {"kind": "download", "media_mode": "video"},
                "options": {"clips": [{"start_seconds": 0.9, "end_seconds": 1.6}]},
            }
            with self.subTest(prefix=prefix), patch("network_guard.validate_source_url"), \
                    patch("clip_hls.download", side_effect=fake_hls_download):
                results = media_engine.download_media(request, settings, lambda _: None,
                                                     youtube_dl_factory=FakeDownloader)
                self.assertEqual(len(results), 1)
                artifact = results[0]
                self.assertEqual(artifact["media_type"], "video/mp4")
                self.assertTrue(artifact["video"]["streaming"])
                self.assertNotIn("preview", artifact)
                path = Path(artifact["path"])
                self.assertTrue(path.name.startswith(prefix))
                self.assertGreater(sidecar(path).stat().st_size, 0)

    def test_provider_attempt_moves_preview_with_its_primary_artifact(self):
        primary = Path("clip-001-01.mp4")

        def fake_download(*_args, **_kwargs):
            primary.write_bytes(b"clip")
            sidecar(primary).write_bytes(b"preview")
            return [{"path": primary.name}]

        with patch.object(media_engine, "download_media", side_effect=fake_download):
            self.assertEqual(media_engine._provider_fallback({}, None, None), [{"path": primary.name}])
        self.assertEqual(primary.read_bytes(), b"clip")
        self.assertEqual(sidecar(primary).read_bytes(), b"preview")
        self.assertEqual(set(Path.cwd().iterdir()), {primary.absolute(), sidecar(primary).absolute()})
