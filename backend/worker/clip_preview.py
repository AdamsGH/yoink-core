"""Build a best-effort Telegram preview from a finished local video clip."""
from __future__ import annotations

import math
import re
import time
from pathlib import Path

from failures import MediaFailure


_MAX_JPEG_BYTES = 199_999
_MIN_JPEG_BUDGET = 1024
_MAX_EDGE = 320
_MAX_SAMPLE_BYTES = _MAX_EDGE ** 2 + 64
_SCALE = (
    "scale=w='if(gte(dar,1),320,max(2,round(320*dar)))':"
    "h='if(gte(dar,1),max(2,round(320/dar)),320)',setsar=1"
)


def sidecar(path: Path) -> Path:
    return path.with_name(path.name + ".preview.jpg")


def _content_bounds(sample: bytes) -> tuple[int, int, int, int] | None:
    header = re.match(rb"P5\n([0-9]{1,3}) ([0-9]{1,3})\n255\n", sample)
    if not header:
        return None
    width, height = (int(value) for value in header.groups())
    pixels = sample[header.end():]
    if not (2 <= width <= _MAX_EDGE and 2 <= height <= _MAX_EDGE
            and len(pixels) == width * height):
        return None

    def dark_edge(line: bytes) -> bool:
        return 20 * sum(value <= 20 for value in line) >= 19 * len(line)

    left, top, right, bottom = 0, 0, width, height
    while top < bottom and dark_edge(pixels[top * width:(top + 1) * width]):
        top += 1
    while bottom > top and dark_edge(pixels[(bottom - 1) * width:bottom * width]):
        bottom -= 1
    while left < right and dark_edge(pixels[top * width + left:bottom * width:width]):
        left += 1
    while right > left and dark_edge(pixels[top * width + right - 1:bottom * width:width]):
        right -= 1

    visible_width, visible_height = right - left, bottom - top
    if visible_width < 2 or visible_height < 2 or visible_width * visible_height < width * height / 5:
        return None
    visible = sorted(b"".join(pixels[row * width + left:row * width + right]
                              for row in range(top, bottom)))
    lo, hi = visible[len(visible) // 20], visible[len(visible) * 19 // 20]
    # Ignore flat fades and title cards that only contain a few stray pixels.
    if hi < 32 or hi - lo < 16:
        return None
    return visible_width, visible_height, left, top


def _publish(path: Path, jpeg: bytes) -> int:
    try:
        handle = sidecar(path).open("xb")
    except OSError:
        # Exclusive creation must never overwrite or follow an existing link.
        return 0
    try:
        with handle:
            handle.write(jpeg)
    except OSError:
        try:
            sidecar(path).unlink()
        except OSError:
            pass
        return 0
    return len(jpeg)


def write_preview(path: Path, duration: float, ffmpeg: str, run, deadline: float, budget: int) -> int:
    """Return bytes published, or zero when no safe preview fits the budget."""
    limit = min(budget, _MAX_JPEG_BYTES)
    if limit < _MIN_JPEG_BUDGET or not math.isfinite(duration) or duration <= 0:
        return 0
    # Prefer the interior of the clip. Seek elsewhere for fades or blank frames.
    for fraction in (0.50, 0.25, 0.75, 0.10, 0.90, 0):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            break
        command = [
            ffmpeg, "-nostdin", "-v", "error", "-filter_threads", "1",
            "-threads", "1", "-ss", f"{fraction * duration:.6f}", "-i", str(path),
            "-map", "0:V:0", "-frames:v", "1", "-threads", "1",
        ]
        try:
            sample = run(command + ["-vf", _SCALE, "-c:v", "pgm", "-f", "image2pipe", "pipe:1"],
                         remaining, _MAX_SAMPLE_BYTES)
            if not (bounds := _content_bounds(sample)):
                continue
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                break
            crop = "crop=" + ":".join(map(str, bounds)) + ":exact=1"
            jpeg = run(command + ["-vf", _SCALE + "," + crop, "-pix_fmt", "yuvj444p",
                                  "-c:v", "mjpeg", "-q:v", "4", "-f", "image2pipe", "pipe:1"],
                       remaining, limit)
            if len(jpeg) <= limit and jpeg.startswith(b"\xff\xd8\xff") and jpeg.endswith(b"\xff\xd9"):
                return _publish(path, jpeg)
        except MediaFailure:
            # A seek or decode can fail without invalidating the finished clip.
            continue
    return 0
