import json
import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import vaapi
from failures import MediaFailure
from media_engine import _ffmpeg_args


def probe(**changes):
    stream = {"width": 1280, "height": 720, "pix_fmt": "yuv420p", **changes}
    return json.dumps({"streams": [stream]}).encode()


class VaapiTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.source = self.root / "video.ts"
        self.audio = self.root / "audio.ts"
        self.destination = self.root / "clip.mp4"
        self.clip = {"start_seconds": 1.25, "end_seconds": 2.75}
        self.command = _ffmpeg_args("/trusted/ffmpeg", self.source, self.destination, {}, "video", self.clip)

    def test_device_opt_in_does_not_run_tools_when_missing(self):
        run = Mock()
        with patch.dict(os.environ, {}, clear=True):
            self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, run))
        with patch.dict(os.environ, {"YOINK_WORKER_VAAPI": "1"}), patch.object(vaapi, "_DEVICE", self.source):
            self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, run))
            self.source.touch()
            self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, run))
            self.source.unlink()
            self.source.symlink_to("/dev/null")
            self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, run))
        run.assert_not_called()

    @patch.object(vaapi, "_enabled", return_value=True)
    def test_skips_other_encode_shapes_without_probing(self, _):
        variants = [
            ("video", {"video_codec": "h265"}, self.destination, self.clip),
            ("video", {}, self.root / "clip.webm", self.clip),
            ("video", {}, self.destination, None),
            ("audio", {}, self.root / "clip.m4a", self.clip),
        ]
        for mode, options, destination, clip in variants:
            with self.subTest(mode=mode, options=options, destination=destination, clip=clip):
                run = Mock()
                args = _ffmpeg_args("/trusted/ffmpeg", self.source, destination, options, mode, clip)
                self.assertFalse(vaapi.try_vaapi(args, 30, 4096, run))
                run.assert_not_called()

    @patch.object(vaapi, "_enabled", return_value=True)
    def test_skips_ineligible_source_and_failed_probe(self, _):
        for result in (probe(width=3840), probe(width=1279), probe(pix_fmt="yuv420p10le"),
                       probe(color_transfer="smpte2084"), b"not json", b"{}", MediaFailure("media_timeout")):
            with self.subTest(result=result):
                run = Mock(side_effect=[result])
                self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, run))
                run.assert_called_once()
                self.assertFalse(self.destination.exists())

    @patch.object(vaapi, "_enabled", return_value=True)
    def test_hls_preserves_offset_maps_trim_scale_and_audio(self, _):
        args = _ffmpeg_args("/trusted/ffmpeg", self.source, self.destination,
                            {"audio_codec": "aac", "max_height": 480}, "video", self.clip, hls_range=True)
        insertion = args.index("-ss")
        args[insertion:insertion] = ["-itsoffset", "0.3", "-i", str(self.audio), "-map", "0:v:0", "-map", "1:a:0"]
        original = list(args)

        def encode(cmd, timeout, output_limit):
            if cmd[0] == "/trusted/ffprobe":
                self.assertEqual(cmd[-1], str(self.source))
                self.assertEqual((timeout, output_limit), (5, 4096))
                return probe()
            self.assertEqual((timeout, output_limit), (30, 4096))
            self.assertEqual(cmd[cmd.index("-i"):cmd.index("-c:v")], args[args.index("-i"):args.index("-c:v")])
            self.assertEqual(cmd[cmd.index("-c:v") + 1], "h264_vaapi")
            self.assertEqual(cmd[cmd.index("-c:a") + 1], "aac")
            self.assertEqual(cmd[cmd.index("-movflags") + 1], "+faststart")
            self.assertEqual(cmd[cmd.index("-vf") + 1], r"scale=-2:min(ih\,480),format=nv12,hwupload")
            self.assertEqual(cmd[cmd.index("-fpsmax") + 1], "30")
            self.assertEqual(cmd[cmd.index("-rc_mode") + 1], "VBR")
            self.assertEqual(cmd[cmd.index("-maxrate") + 1], "900k")
            self.assertEqual(cmd[cmd.index("-b:v") + 1], "675k")
            self.assertNotIn("-crf", cmd)
            self.assertNotIn("-preset", cmd)
            self.assertFalse(self.destination.exists())
            Path(cmd[-1]).write_bytes(b"video")
            return b""

        self.assertTrue(vaapi.try_vaapi(args, 30, 4096, encode))
        self.assertEqual(args, original)
        self.assertEqual(self.destination.read_bytes(), b"video")
        self.assertEqual(list(self.root.iterdir()), [self.destination])

    @patch.object(vaapi, "_enabled", return_value=True)
    def test_native_avc_decode_avoids_round_trip_and_sizes_rate_for_source(self, _):
        def encode(cmd, *_):
            if cmd[0] == "/trusted/ffprobe":
                return probe(codec_name="h264")
            self.assertLess(cmd.index("-hwaccel"), cmd.index("-i"))
            self.assertEqual(cmd[cmd.index("-hwaccel_output_format") + 1], "vaapi")
            self.assertEqual(cmd[cmd.index("-vf") + 1], "scale_vaapi=format=nv12")
            self.assertEqual(cmd[cmd.index("-c:v") + 1], "h264_vaapi")
            self.assertEqual(cmd[cmd.index("-b:v") + 1], "1125k")
            Path(cmd[-1]).write_bytes(b"video")
            return b""

        self.assertTrue(vaapi.try_vaapi(self.command, 30, 4096, encode))

    @patch.object(vaapi, "_enabled", return_value=True)
    def test_failed_or_empty_hardware_attempt_keeps_cpu_retry_unchanged(self, _):
        original = list(self.command)
        self.destination.write_bytes(b"prior output")
        for failure in (None, MediaFailure("media_timeout"), MediaFailure("processing_failed")):
            with self.subTest(failure=failure):
                def encode(cmd, *_):
                    if cmd[0] == "/trusted/ffprobe":
                        return probe()
                    if failure:
                        Path(cmd[-1]).write_bytes(b"partial")
                        raise failure
                    return b""

                self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, encode))
                self.assertEqual(self.command, original)
                self.assertEqual(self.destination.read_bytes(), b"prior output")
                self.assertEqual(list(self.root.iterdir()), [self.destination])

    @patch.object(vaapi, "_enabled", return_value=True)
    @patch.dict(os.environ, {"YOINK_WORKER_MAX_BYTES": "4"})
    def test_oversized_hardware_output_is_not_published(self, _):
        def encode(cmd, *_):
            if cmd[0] == "/trusted/ffprobe":
                return probe()
            Path(cmd[-1]).write_bytes(b"video")
            return b""

        self.assertFalse(vaapi.try_vaapi(self.command, 30, 4096, encode))
        self.assertEqual(list(self.root.iterdir()), [])
