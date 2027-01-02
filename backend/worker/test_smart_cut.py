"""Exercise the guarded Smart Cut path with real FFmpeg and synthetic media."""
from __future__ import annotations

from fractions import Fraction
import json
from pathlib import Path
import os
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import media_engine
from failures import MediaFailure
from smart_cut import try_smart_cut


class SmartCutTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.work = Path(temporary.name)
        self.ffmpeg, self.ffprobe, _ = media_engine._tools(self.work)
        self.dest = self.work / "clip.mp4"
        self.commands = []

    def run_tool(self, args, timeout, output_limit):
        self.commands.append(args)
        return media_engine._bounded_output(args, timeout, output_limit)

    def fixture(self, *args):
        # The lavfi source is test-generated. Production uses the guarded wrappers only.
        subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-y", *map(str, args)], check=True)

    def probe(self, path, *args):
        return json.loads(media_engine._bounded_output([self.ffprobe, "-v", "error", *args,
                                                        "-of", "json", str(path)], 15, 512 * 1024))

    def video(self, path, *, duration=8, extra=()):
        self.fixture("-f", "lavfi", "-i", f"testsrc2=s=160x96:r=60:d={duration}",
                     "-c:v", "libx264", "-g", 60, "-sc_threshold", 0, "-bf", 3, "-threads", 2,
                     *extra, path)

    def frames(self, path):
        crc = media_engine._bounded_output([self.ffmpeg, "-v", "error", "-xerror", "-err_detect", "explode",
                                           "-i", str(path), "-map", "0:v:0", "-fps_mode", "passthrough",
                                           "-f", "framemd5", "-"], 15)
        return [line.rsplit(b",", 1)[1].strip() for line in crc.splitlines() if not line.startswith(b"#")]

    def audio_hash(self, path):
        return media_engine._bounded_output([self.ffmpeg, "-v", "error", "-i", str(path), "-map", "0:a:0",
                                            "-af", "asetpts=PTS-STARTPTS,atrim=end=0.25", "-c:a", "pcm_s16le",
                                            "-f", "md5", "-"], 15)

    def command(self, src, start, end, *, options=None, audio=None, offset=0, hls=False):
        options = {"clip_60fps": True, **(options or {})}
        args = media_engine._ffmpeg_args(self.ffmpeg, src, self.dest, options, "video",
                                         {"start_seconds": start, "end_seconds": end}, hls_range=hls)
        if audio:
            at = args.index("-ss")
            args[at:at] = ["-itsoffset", str(offset), "-i", str(audio), "-map", "0:v:0", "-map", "1:a:0"]
        return args

    def assert_video(self, src, start, end):
        self.assertTrue(media_engine._fast_start(self.dest, self.dest.stat().st_size))
        streams = self.probe(self.dest, "-show_entries", "stream=codec_type,codec_tag_string,has_b_frames")
        video = streams["streams"][0]
        self.assertEqual(video["codec_tag_string"], "avc3")
        self.assertGreater(video["has_b_frames"], 0)
        samples = self.probe(self.dest, "-select_streams", "v:0", "-show_entries",
                             "packet=pts_time,dts_time,duration_time")["packets"]
        start, end = Fraction(str(start)), Fraction(str(end))
        pts = sorted(Fraction(p["pts_time"]) for p in samples)
        dts = [Fraction(p["dts_time"]) for p in samples]
        expected = [Fraction(n, 60) - start for n in range(480) if start <= Fraction(n, 60) < end]
        self.assertEqual(len(pts), len(expected))
        for actual, wanted in zip(pts, expected):
            self.assertAlmostEqual(float(actual), float(wanted), delta=0.00002)
        self.assertTrue(all(b > a for a, b in zip(dts, dts[1:])))
        source_hashes = self.frames(src)
        actual_hashes = self.frames(self.dest)
        self.assertEqual(len(actual_hashes), len(expected))
        first_frame = next(n for n in range(480) if Fraction(n, 60) >= start)
        left, right = 60, 360
        self.assertEqual(actual_hashes[left - first_frame:right - first_frame], source_hashes[left:right])
        # Both boundary GOPs were encoded, not just stream-copied from the previous keyframe.
        self.assertNotEqual(actual_hashes[0], source_hashes[first_frame])
        self.assertNotEqual(actual_hashes[-1], source_hashes[first_frame + len(actual_hashes) - 1])
        self.assertFalse(any(self.work.glob(".smart-cut-*")))

    def test_compact_clip_caps_fps_without_duplicating_slower_sources(self):
        for rate in (24, 60):
            with self.subTest(rate=rate):
                source = self.work / "source.mp4"
                self.fixture("-f", "lavfi", "-i", f"testsrc2=s=160x96:r={rate}:d=4",
                             "-f", "lavfi", "-i", "sine=d=4", "-c:v", "libx264",
                             "-g", rate, "-c:a", "libopus", source)
                command = media_engine._ffmpeg_args(self.ffmpeg, source, self.dest, {}, "video",
                                                     {"start_seconds": 0.25, "end_seconds": 3.25})
                with patch("vaapi._enabled", return_value=False):
                    self.assertEqual(media_engine._render_clip(command, 15, 65536), "cpu")
                streams = self.probe(self.dest, "-show_entries",
                                     "stream=codec_name,codec_tag_string,avg_frame_rate,duration")["streams"]
                self.assertEqual(streams[0]["codec_tag_string"], "avc1")
                self.assertEqual(Fraction(streams[0]["avg_frame_rate"]), min(rate, 30))
                self.assertAlmostEqual(float(streams[0]["duration"]), 3, delta=0.05)
                self.assertEqual(streams[1]["codec_name"], "aac")
                self.assertTrue(media_engine._fast_start(self.dest, self.dest.stat().st_size))

    def test_mp4_nonkey_b_frame_boundaries_copy_the_interior(self):
        source = self.work / "source.mp4"
        self.video(source)
        self.assertTrue(try_smart_cut(self.command(source, 0.273, 6.83, options={"max_height": 96}),
                                     15, 65536, self.run_tool))
        self.assert_video(source, 0.273, 6.83)
        edges = [cmd for cmd in self.commands if "libx264" in cmd]
        self.assertEqual(len(edges), 2)
        self.assertEqual(sum(int(cmd[cmd.index("-frames:v") + 1]) for cmd in edges), 93)

    def test_keyframe_aligned_mp4_never_invokes_an_encoder(self):
        source = self.work / "source.mp4"
        self.video(source, duration=12)
        original = self.frames(source)
        for start, end in ((0, 3), (7, 10)):
            with self.subTest(start=start):
                self.commands.clear()
                self.assertTrue(try_smart_cut(self.command(source, start, end), 15, 65536, self.run_tool))
                self.assertFalse(any("libx264" in cmd for cmd in self.commands))
                self.assertEqual(self.frames(self.dest), original[60 * start:60 * end])
        existing = self.dest.read_bytes()
        with patch.dict(os.environ, {"YOINK_WORKER_MAX_BYTES": "1000"}):
            self.assertFalse(try_smart_cut(self.command(source, 0, 3), 15, 65536, self.run_tool))
        self.assertEqual(self.dest.read_bytes(), existing)
        self.assertFalse(any(self.work.glob(".smart-cut-*")))

    def test_open_gop_recovery_point_is_not_used_for_a_join(self):
        source = self.work / "source.ts"
        self.video(source, extra=("-x264-params", "open-gop=1", "-forced-idr", 1,
                                  "-force_key_frames", "2,6"))
        command = self.command(source, 0.273, 6.83, hls=True)
        self.assertTrue(try_smart_cut(command, 15, 65536, self.run_tool))
        edges = [cmd for cmd in self.commands if "libx264" in cmd]
        self.assertEqual([cmd[cmd.index("-frames:v") + 1] for cmd in edges], ["103", "50"])
        self.assertEqual(self.frames(self.dest)[103:343], self.frames(source)[120:360])

    def test_hls_separate_audio_copy_and_encode_keep_the_input_offset(self):
        video, audio = self.work / "video.ts", self.work / "audio.ts"
        # Build a local sequence like the HLS downloader's selected TS fragments.
        self.video(self.work / "video-%d.ts", extra=("-f", "segment", "-segment_time", "2",
                   "-segment_format", "mpegts", "-segment_format_options", "mpegts_flags=+initial_discontinuity"))
        video.write_bytes(b"".join(part.read_bytes() for part in sorted(self.work.glob("video-*.ts"))))
        self.fixture("-f", "lavfi", "-i", "aevalsrc=sin(2*PI*(220*t+13*t*t)):s=48000:d=8",
                     "-c:a", "aac", "-output_ts_offset", "3.4", audio)
        for codec in ("aac", "best"):
            with self.subTest(codec=codec):
                command = self.command(video, 0.273, 6.83, options={"audio_codec": codec}, audio=audio,
                                       offset=0.49, hls=True)
                ordinary = self.work / "ordinary.mp4"
                media_engine._bounded_output([*command[:-1], str(ordinary)], 15)
                self.assertTrue(try_smart_cut(command, 15, 65536, self.run_tool))
                self.assert_video(video, 0.273, 6.83)
                streams = []
                for path in (ordinary, self.dest):
                    streams.append(self.probe(path, "-select_streams", "a:0", "-show_entries",
                                              "stream=codec_name,start_time,duration")["streams"][0])
                expected, actual = streams
                self.assertEqual(actual["codec_name"], "aac")
                self.assertGreater(float(actual["start_time"]), 0.18)
                for field in ("start_time", "duration"):
                    self.assertAlmostEqual(float(actual[field]), float(expected[field]), delta=0.001)
                self.assertEqual(self.audio_hash(self.dest), self.audio_hash(ordinary))

    def test_changed_parameter_sets_inside_copied_body_fall_back(self):
        first, second = self.work / "one.ts", self.work / "two.ts"
        self.video(first, duration=4, extra=("-mpegts_flags", "+initial_discontinuity"))
        self.video(second, duration=4, extra=("-mpegts_flags", "+initial_discontinuity",
                   "-output_ts_offset", "4.033333", "-x264-params", "ref=1"))
        src = self.work / "source.ts"
        src.write_bytes(first.read_bytes() + second.read_bytes())
        attempt = self.command(src, 0.273, 6.83, hls=True)
        self.assertFalse(try_smart_cut(attempt, 15, 65536, self.run_tool))
        self.assertTrue(any("filter_units=pass_types=7|8" in cmd for cmd in self.commands))
        self.assertFalse(self.dest.exists())
        self.assertFalse(any(self.work.glob(".smart-cut-*")))

    def test_failed_or_unsupported_attempt_preserves_destination(self):
        source = self.work / "source.mp4"
        self.video(source, duration=2)
        self.dest.write_bytes(b"existing")
        self.assertFalse(try_smart_cut(self.command(source, 0.273, 1.83, options={"max_height": 48}),
                                      15, 65536, self.run_tool))
        unsupported_command = self.command(source, 0.273, 1.83)
        unsupported_command[0] = "/usr/bin/ffmpeg"
        self.assertFalse(try_smart_cut(unsupported_command, 15, 65536, self.run_tool))

        def fail(*_):
            raise MediaFailure("media_timeout")

        self.assertFalse(try_smart_cut(self.command(source, 0.273, 1.83), 15, 65536, fail))
        self.assertEqual(self.dest.read_bytes(), b"existing")
        self.assertFalse(any(self.work.glob(".smart-cut-*")))


if __name__ == "__main__":
    unittest.main()
