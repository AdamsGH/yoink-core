"""Copy closed H.264 GOPs and encode only the edges of a local MP4 clip."""
from __future__ import annotations

from dataclasses import dataclass
from fractions import Fraction
import json
import os
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory

from failures import MediaFailure


_BIN = Path(__file__).resolve().parent / "bin"
_CLOCK = 90_000
_MAX_PACKETS = 300_000
_NAL_LIMIT = 4 * 1024 * 1024
_TS_OPTIONS = ["-mpegts_copyts", "1", "-mpegts_flags", "+initial_discontinuity"]
_MUX_OPTIONS = ["-avoid_negative_ts", "disabled"]
_PREFIX = ["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "2", "-filter_threads", "2", "-y"]


class _Unsupported(Exception):
    pass


def _require(condition):
    if not condition:
        raise _Unsupported


@dataclass
class _Clip:
    video: Path
    audio: Path | None
    output: Path
    start: Fraction
    duration: Fraction
    audio_codec: str
    audio_offset: str | None
    hls: bool
    height: int | None


def _clip(command):
    _require(Path(command[0]).resolve() == _BIN / "ffmpeg")
    _require(command[1:1 + len(_PREFIX)] == _PREFIX)
    args = list(command[1 + len(_PREFIX):])
    hls = args[0] == "-i"
    if hls:
        video = Path(args[1]).resolve()
        del args[:2]
        audio, audio_offset = None, None
        if args[0] == "-itsoffset":
            audio_offset = args[1]
            _require(abs(Fraction(audio_offset)) < 60 and args[2] == "-i")
            audio = Path(args[3]).resolve()
            _require(args[4:8] == ["-map", "0:v:0", "-map", "1:a:0"])
            del args[:8]
        _require(args[0] == "-ss")
        start = Fraction(args[1])
        del args[:2]
    else:
        _require(args[0] == "-ss" and args[2] == "-i")
        start, video = Fraction(args[1]), Path(args[3]).resolve()
        audio, audio_offset = None, None
        del args[:4]
    _require(args[0] == "-t" and args[2:5] == ["-c:v", "libx264", "-c:a"])
    duration, audio_codec = Fraction(args[1]), args[5]
    # The compact 30 FPS profile needs a single AVC1 stream, not AVC3 joins.
    _require(args[6:8] == ["-fpsmax", "60"])
    del args[6:8]
    _require(args[6:10] == ["-preset", "veryfast", "-movflags", "+faststart"])
    height = None
    if len(args) == 13:
        match = re.fullmatch(r"scale=-2:min\(ih\\,(\d+)\)", args[11])
        _require(args[10] == "-vf" and match is not None)
        height = int(match[1])
    else:
        _require(len(args) == 11)
    output = Path(args[-1]).absolute()
    _require(output.suffix.lower() == ".mp4" and 0 <= start < 24 * 3600 and 1 <= duration <= 3600)
    _require(audio_codec in ("aac", "copy", "libmp3lame", "libopus"))
    _require(all(path.parent == output.parent.resolve() and path != output.resolve() and path.is_file()
                 for path in (video, audio) if path is not None))
    return _Clip(video, audio, output, start, duration, audio_codec, audio_offset, hls, height)


def _seconds(ticks):
    return f"{ticks / _CLOCK:.8f}"


@dataclass(frozen=True)
class _Packet:
    pts: int
    dts: int
    duration: int
    key: bool


class _Tools:
    def __init__(self, work, run, timeout, output_limit):
        self.work = work
        self.run = run
        self.timeout = timeout
        self.output_limit = output_limit

    def ffmpeg(self, *args):
        return self.run([str(_BIN / "ffmpeg"), *_PREFIX, "-xerror", *map(str, args)],
                        self.timeout, self.output_limit)

    def probe(self, path):
        return json.loads(self.run([
            str(_BIN / "ffprobe"), "-v", "error", "-show_entries",
            "format=format_name,start_time:stream=codec_name,codec_type,width,height,pix_fmt,"
            "profile,level,field_order,has_b_frames,color_range,color_space,color_transfer,color_primaries,"
            "sample_aspect_ratio,codec_tag_string,start_time,duration:stream_disposition=attached_pic:"
            "stream_side_data=rotation", "-of", "json", str(path),
        ], self.timeout, self.output_limit))

    def audio_end(self, path, near):
        # MP4 stream duration can exclude the initial empty edit or include it,
        # depending on muxing. Read the actual final packet's presentation end.
        info = json.loads(self.run([
            str(_BIN / "ffprobe"), "-v", "error", "-select_streams", "a:0",
            "-read_intervals", f"{max(0, float(near) - 0.25):.8f}%",
            "-show_entries", "packet=pts_time,duration_time", "-of", "json", str(path),
        ], self.timeout, self.output_limit))
        last = info["packets"][-1]
        return Fraction(last["pts_time"]) + Fraction(last["duration_time"])

    def packets(self, inputs, stop=None, bsf=None):
        # Keep a long 60 fps clip's packet table off the bounded stdout pipe.
        # This is metadata only. Cap both the muxer output and the parsed packet count.
        table = self.work / "packets.crc"
        bound = 32 * 1024 * 1024
        self.ffmpeg("-copyts", *inputs, *(["-to", _seconds(stop)] if stop is not None else []),
                    "-map", "0:v:0", "-c", "copy", *(["-bsf:v", bsf] if bsf else []), *_MUX_OPTIONS,
                    "-fs", bound, "-f", "framecrc", table)
        _require(table.stat().st_size < bound)
        packets, clock = [], None
        with table.open() as handle:
            for line in handle:
                if line.startswith("#tb 0:"):
                    clock = Fraction(line.split(":", 1)[1]) * _CLOCK
                if line.startswith("#"):
                    continue
                fields = [part.strip() for part in line.split(",")]
                _require(clock is not None and len(fields) >= 6 and len(packets) < _MAX_PACKETS)
                dts, pts, duration = (round(int(value) * clock) for value in fields[1:4])
                key = not any(item.startswith("F=") and not int(item[2:], 16) & 1 for item in fields[6:])
                packets.append(_Packet(pts, dts, duration, key))
        _require(packets and all(a.dts < b.dts for a, b in zip(packets, packets[1:])))
        return packets


def _input(path, seek):
    # MPEG-TS seeking can begin inside a GOP. The HLS downloader already limits
    # its local prefix, so only seek on indexed inputs.
    return (["-ss", _seconds(seek)] if seek else []) + ["-i", path]


def _track(info, kind):
    tracks = [stream for stream in info["streams"] if stream["codec_type"] == kind]
    _require(len(tracks) <= 1)
    return tracks[0] if tracks else None


_PICTURE_FIELDS = ("width", "height", "pix_fmt", "sample_aspect_ratio", "profile", "level",
                   "color_range", "color_space", "color_transfer", "color_primaries")


def _picture(track):
    return tuple(track.get(field) for field in _PICTURE_FIELDS)


def _check_join(tools, output, join, pts, idr_pts):
    lo, hi = max(0, join - _CLOCK // 4), join + _CLOCK // 4
    expected = [tick for tick in pts if lo <= tick < hi]
    # Seek before the join, then validate the decoded frames on both sides. A
    # decoder that discards frames after an SPS change may not report an error.
    # Seek to an IDR rather than an open GOP recovery point with leading frames.
    seek = max((tick for tick in idr_pts if tick <= lo), default=pts[0])
    check = tools.ffmpeg("-copyts", "-err_detect", "explode",
                         "-seek_timestamp", "1", "-ss", _seconds(seek), "-i", output,
                         "-to", _seconds(hi + _CLOCK // 8), "-map", "0:v:0",
                         "-vf", f"settb=1/{_CLOCK},trim=start_pts={lo}:end_pts={hi}",
                         "-fps_mode", "passthrough", "-enc_time_base", f"1:{_CLOCK}",
                         "-threads", "1", *_MUX_OPTIONS, "-f", "framecrc", "-")
    rows = check.splitlines()
    _require(b"#tb 0: 1/90000" in rows)
    decoded = [int(row.split(b",")[2]) for row in rows if not row.startswith(b"#")]
    _require(decoded == expected and any(tick < join for tick in decoded) and any(tick >= join for tick in decoded))


def _encode_edge(tools, inputs, output, first, stop, count, video):
    colors = []
    for field, flag in (("color_range", "color_range"), ("color_space", "colorspace"),
                        ("color_transfer", "color_trc"), ("color_primaries", "color_primaries")):
        if video.get(field) not in (None, "unknown", "reserved"):
            colors += ["-" + flag, video[field]]
    delay = video["has_b_frames"]
    # Keep a consistent decode lead at the join even on easy-to-code frames.
    b_frames = 2 if delay == 2 else delay
    x264 = "open-gop=0:b-adapt=0" + (":b-pyramid=none" if delay < 2 else "")
    level = video["level"]
    tools.ffmpeg("-copyts", "-err_detect", "explode", *inputs, "-map", "0:v:0",
                 "-vf", f"settb=1/{_CLOCK},trim=start_pts={first}:end_pts={stop}",
                 "-frames:v", count, "-c:v", "libx264", "-preset", "veryfast", "-threads", "2",
                 "-profile:v", video["profile"].lower().replace("constrained ", ""),
                 "-level:v", f"{level // 10}.{level % 10}", "-bf", b_frames, "-x264-params", x264, *colors,
                 "-fps_mode", "passthrough", "-enc_time_base", f"1:{_CLOCK}",
                 *_TS_OPTIONS, "-muxdelay", "0", "-muxpreload", "0", *_MUX_OPTIONS, output)


def _nal_types(path):
    # Callers extract only the first access unit or only SPS/PPS records.
    with path.open("rb") as handle:
        data = handle.read(_NAL_LIMIT + 1)
    _require(len(data) <= _NAL_LIMIT)
    return [(nal[0] & 31, nal.rstrip(b"\x00")) for nal in re.split(b"\x00\x00\x00?\x01", data) if nal]


def _check_part(tools, path, video):
    info = tools.probe(path)
    _require(_picture(_track(info, "video")) == _picture(video))
    first = tools.work / "first.h264"
    tools.ffmpeg("-i", path, "-map", "0:v:0", "-c", "copy", "-frames:v", "1",
                 "-fs", _NAL_LIMIT + 1, "-f", "h264", first)
    types = {kind for kind, _ in _nal_types(first)}
    _require({5, 7, 8} <= types and 1 not in types)


def _audio(tools, clip, track):
    if track is None:
        return None
    audio = tools.work / "audio.mp4"
    ss = ["-ss", str(float(clip.start))]
    if clip.hls:
        offset = ["-itsoffset", clip.audio_offset] if clip.audio is not None else []
        source = [*offset, "-i", clip.audio or clip.video, *ss]
    else:
        source = [*ss, "-i", clip.video]
    tools.ffmpeg(*source, "-t", str(float(clip.duration)), "-map", "0:a:0",
                 "-c:a", clip.audio_codec, audio)
    return audio


def _cut(clip, tools):
    info = tools.probe(clip.video)
    fmt, video = info["format"], _track(info, "video")
    _require(video and video["codec_name"] == "h264" and video["pix_fmt"] == "yuv420p"
             and video["profile"] in ("Constrained Baseline", "Baseline", "Main", "High")
             and 10 <= video["level"] <= 62
             and video.get("field_order") in (None, "progressive") and video["has_b_frames"] in (0, 1, 2)
             and not video.get("side_data_list") and not video.get("disposition", {}).get("attached_pic")
             and (clip.height is None or video["height"] <= clip.height))
    _require("mpegts" in fmt["format_name"] if clip.hls else "mp4" in fmt["format_name"].split(","))
    _require(clip.audio is not None or not any(s["codec_type"] == "subtitle" for s in info["streams"]))
    audio_track = _track(tools.probe(clip.audio) if clip.audio is not None else info, "audio")
    _require(clip.audio is None or audio_track is not None)
    start = round((Fraction(fmt["start_time"]) + clip.start) * _CLOCK)
    stop = start + round(clip.duration * _CLOCK)
    seek = 0 if clip.hls else max(0, round(clip.start * _CLOCK) - 5 * _CLOCK)
    inputs = _input(clip.video, seek)
    source = tools.packets(inputs, stop + _CLOCK)
    displayed = sorted((p for p in source if start <= p.pts < stop), key=lambda p: p.pts)
    selected = [p.pts for p in displayed]
    _require(len(selected) > 3 and all(_CLOCK // 60 - 1 <= b - a < _CLOCK // 8 for a, b in zip(selected, selected[1:])))
    _require(selected[0] - start <= max(displayed[0].duration, selected[1] - selected[0]) + 1
             and stop - selected[-1] <= max(displayed[-1].duration, selected[-1] - selected[-2]) + 1)
    # A key flag can mean a recovery point inside an open GOP, not an IDR. A
    # fresh decoder can start the copied body only at an actual IDR packet.
    idrs = {(p.pts, p.dts) for p in tools.packets(inputs, stop + _CLOCK, bsf="filter_units=pass_types=5")}
    keys = [(index, packet.pts) for index, packet in enumerate(source)
            if packet.key and (packet.pts, packet.dts) in idrs and start <= packet.pts <= stop]
    _require(len(keys) >= 2)
    # A short re-encoded edge has insufficient frames to reproduce B-frame decode delay.
    first_key, last_key = keys[0], keys[-1]
    if 0 < sum(pts < first_key[1] for pts in selected) < 4:
        first_key = keys[1]
    if 0 < sum(pts >= last_key[1] for pts in selected) < 4:
        last_key = keys[-2]
    i, left = first_key
    j, right = last_key
    _require(right - left >= _CLOCK // 2 and i < j)
    body = source[i:j]
    _require(sorted(p.pts for p in body) == [pts for pts in selected if left <= pts < right])

    # Split on the two known key packets. The generated middle file uses an
    # independent MPEG-TS header and retains the original presentation clock.
    # The segment muxer starts a new file only at key packets, so do not prefix
    # a split point when the initial input packet itself is the left boundary.
    cuts = [right] if i == 0 else [left, right]
    pattern = tools.work / "body-%d.ts"
    tools.ffmpeg("-copyts", *inputs, "-to", _seconds(stop + _CLOCK),
                 "-map", "0:v:0", "-c", "copy", *_MUX_OPTIONS, "-f", "segment",
                 "-segment_times", ",".join(_seconds(cut - 1) for cut in cuts), "-segment_format", "mpegts",
                 "-segment_format_options",
                 "mpegts_copyts=1:mpegts_flags=+initial_discontinuity:avoid_negative_ts=disabled", pattern)
    middle = tools.work / f"body-{int(i != 0)}.ts"
    suffix = tools.work / f"body-{len(cuts)}.ts"
    if i != 0:
        (tools.work / "body-0.ts").unlink()
    before = [pts for pts in selected if pts < left]
    after = [pts for pts in selected if pts >= right]
    parts = []
    if before:
        head = tools.work / "head.ts"
        _encode_edge(tools, inputs, head, start, left, len(before), video)
        parts.append((head, before))
    parts.append((middle, sorted(p.pts for p in body)))
    if after:
        tail = tools.work / "tail.ts"
        # Decode the already split suffix, not the entire HLS range up to it.
        _check_part(tools, suffix, video)
        _encode_edge(tools, ["-i", suffix], tail, right, stop, len(after), video)
        parts.append((tail, after))
    suffix.unlink(missing_ok=not after)

    parameters = tools.work / "parameters.h264"
    tools.ffmpeg("-i", middle, "-map", "0:v:0", "-c", "copy", "-bsf:v", "filter_units=pass_types=7|8",
                 "-fs", _NAL_LIMIT + 1, "-f", "h264", parameters)
    units = _nal_types(parameters)
    _require(all(len({nal for kind, nal in units if kind == unit_type}) == 1 for unit_type in (7, 8)))

    joined = tools.work / "joined.ts"
    timeline = []
    with joined.open("wb") as handle:
        for path, pts in parts:
            _check_part(tools, path, video)
            packets = tools.packets(["-i", path])
            _require(packets[0].key and sorted(p.pts for p in packets) == pts
                     and (not timeline or timeline[-1].dts < packets[0].dts))
            timeline.extend(packets)
            with path.open("rb") as piece:
                shutil.copyfileobj(piece, handle)
            path.unlink()

    audio = _audio(tools, clip, audio_track)
    trimmed_audio = _track(tools.probe(audio), "audio") if audio else None
    audio_args = []
    if trimmed_audio is not None:
        # A second MP4 mux can expand the final partial AAC packet to its full
        # codec duration. Preserve the earlier of the edit end and packet end.
        edit_end = Fraction(trimmed_audio["start_time"]) + Fraction(trimmed_audio["duration"])
        audio_end = min(edit_end, tools.audio_end(audio, edit_end))
        audio_args = ["-bsf:a", f"setts=duration=min(DURATION\\,max(1\\,round({float(audio_end):.8f}/TB)-PTS))"]
    output = tools.work / "clip.mp4"
    tools.ffmpeg("-copyts", "-itsoffset", _seconds(-start), "-i", joined,
                 *(["-i", audio] if audio else []), "-map", "0:v:0", *(["-map", "1:a:0"] if audio else []),
                 "-c", "copy", "-tag:v", "avc3", *audio_args, *_MUX_OPTIONS, "-movie_timescale", str(_CLOCK),
                 "-movflags", "+faststart", output)
    limit = os.environ.get("YOINK_WORKER_MAX_BYTES")
    if limit is not None:
        _require(output.stat().st_size <= int(limit))
    final = tools.packets(["-i", output])
    _require(len(final) == len(timeline) and all(
        abs(a.pts - (b.pts - start)) <= 1 and abs(a.dts - (b.dts - start)) <= 1 and a.key == b.key
        for a, b in zip(final, timeline)))
    result = tools.probe(output)
    final_video = _track(result, "video")
    _require(final_video["codec_tag_string"] == "avc3" and _picture(final_video) == _picture(video))
    final_audio = _track(result, "audio")
    _require((final_audio is not None) == (audio is not None))
    if trimmed_audio is not None:
        # With another, longer track present, ffprobe can report the codec's
        # untrimmed last packet length. The final track duration includes the edit.
        actual_end = Fraction(final_audio["start_time"]) + Fraction(final_audio["duration"])
        _require(final_audio["codec_name"] == trimmed_audio["codec_name"]
                 and abs(Fraction(final_audio["start_time"]) - Fraction(trimmed_audio["start_time"])) <= Fraction(1, 1000)
                 and abs(actual_end - audio_end) <= Fraction(1, 1000))
    final_pts = sorted(p.pts for p in final)
    final_idrs = [final_pts[0], *(p.pts - start for p in body if (p.pts, p.dts) in idrs)]
    for join in (left, right):
        if selected[0] < join <= selected[-1]:
            _check_join(tools, output, join - start, final_pts, final_idrs)
    output.replace(clip.output)


def try_smart_cut(command, timeout, output_limit, run) -> bool:
    """Publish a verified smart clip, or leave the output to the normal encoder."""
    try:
        clip = _clip(command)
        with TemporaryDirectory(prefix=".smart-cut-", dir=clip.output.parent) as directory:
            _cut(clip, _Tools(Path(directory), run, timeout, output_limit))
        return True
    except (_Unsupported, MediaFailure, OSError, ValueError, KeyError, TypeError, IndexError, ZeroDivisionError):
        return False
