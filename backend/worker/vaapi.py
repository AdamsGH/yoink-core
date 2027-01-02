"""Optional VA-API encoding for the worker's full H.264 clip command."""
from __future__ import annotations

import json
import os
import stat
import tempfile
from pathlib import Path
from typing import Callable

from failures import MediaFailure


_DEVICE = Path("/dev/dri/renderD191")


def _enabled() -> bool:
    # The launcher sets this only after validating the mapped AMD DRM device.
    if os.environ.get("YOINK_WORKER_VAAPI") != "1":
        return False
    try:
        node = _DEVICE.lstat()
        return (
            stat.S_ISCHR(node.st_mode)
            and os.major(node.st_rdev) == 226
            and 128 <= os.minor(node.st_rdev) < 192
        )
    except OSError:
        return False


def _eligible_video(probe: bytes) -> dict | None:
    info = json.loads(probe)
    streams = info.get("streams") if isinstance(info, dict) else None
    if not isinstance(streams, list) or len(streams) != 1 or not isinstance(streams[0], dict):
        return None
    stream = streams[0]
    width, height = stream.get("width"), stream.get("height")
    if (
        stream.get("pix_fmt") in ("yuv420p", "nv12")
        and stream.get("color_transfer") in (None, "unknown", "bt709", "smpte170m", "bt470bg", "iec61966-2-1")
        and type(width) is int and type(height) is int
        and 0 < width <= 1920 and 0 < height <= 1920
        and width * height <= 1920 * 1080 and width % 2 == height % 2 == 0
    ):
        return stream
    return None


def try_vaapi(command: list[str], timeout: int, output_limit: int,
              run: Callable[[list[str], int, int], bytes]) -> bool:
    """Publish the hardware encode on success, or leave the CPU command untouched."""
    if not _enabled() or not command or Path(command[0]).name != "ffmpeg":
        return False
    destination = Path(command[-1])
    if destination.suffix.lower() != ".mp4" or "-ss" not in command or "-t" not in command:
        return False

    # The caller supplies _ffmpeg_args, with optional HLS input and maps before -c:v.
    try:
        video = command.index("-c:v")
        source = command[command.index("-i") + 1]
        if command[video + 1] != "libx264":
            return False
    except (ValueError, IndexError):
        return False

    args = command[1:video] + ["-c:v", "h264_vaapi", "-bf", "0"]
    tail = command[video + 2:-1]
    if len(tail) % 2:
        return False
    scale = None
    for key, value in zip(tail[::2], tail[1::2]):
        if key == "-vf":
            scale = value
        elif key == "-maxrate":
            if not value.endswith("k") or not value[:-1].isdecimal():
                return False
            args.extend(("-rc_mode", "VBR", key, value))
        elif key in ("-c:a", "-movflags", "-fpsmax", "-bufsize", "-g"):
            args.extend((key, value))
        elif key not in ("-preset", "-pix_fmt", "-crf"):
            return False
    if "-rc_mode" not in args:
        args.extend(("-rc_mode", "CQP", "-qp", "23"))

    try:
        probe = run([
            str(Path(command[0]).with_name("ffprobe")), "-v", "error", "-select_streams", "v",
            "-show_entries", "stream=codec_name,width,height,pix_fmt,color_transfer:stream_side_data=rotation",
            "-of", "json", source,
        ], min(timeout, 5), output_limit)
        stream = _eligible_video(probe)
        if not stream:
            return False
        if "-maxrate" in args:
            peak = int(args[args.index("-maxrate") + 1][:-1])
            short_side = min(stream["width"], stream["height"])
            target = min(peak * 3 // 4, 675 if short_side <= 480 else 1125 if short_side <= 720 else 1800)
            args.extend(("-b:v", f"{target}k"))

        # Keep decoded frames on the GPU only when no CPU filter is needed.
        if stream.get("codec_name") == "h264" and not stream.get("side_data_list") and not scale:
            args[:0] = ["-hwaccel", "vaapi", "-hwaccel_device", "clip", "-hwaccel_output_format", "vaapi"]
            # Direct decoder surfaces can corrupt the first GOP on AMD/Mesa.
            # Give the encoder separate NV12 surfaces without leaving the GPU.
            args.extend(("-vf", "scale_vaapi=format=nv12"))
        else:
            filters = "format=nv12,hwupload"
            args.extend(("-vf", f"{scale},{filters}" if scale else filters))

        # Keep a failed or empty hardware attempt away from the destination and CPU retry.
        with tempfile.NamedTemporaryFile(prefix=".vaapi-", suffix=".mp4", dir=destination.parent,
                                         delete_on_close=False) as handle:
            temporary = Path(handle.name)
            handle.close()
            run([
                command[0], "-init_hw_device", f"vaapi=clip:{_DEVICE}", "-filter_hw_device", "clip",
                "-abort_on", "empty_output_stream", *args, str(temporary),
            ], timeout, output_limit)
            size = temporary.stat().st_size
            maximum = os.environ.get("YOINK_WORKER_MAX_BYTES")
            if not size or (maximum and size > int(maximum)):
                return False
            temporary.replace(destination)
            return True
    except (MediaFailure, OSError, ValueError):
        return False
