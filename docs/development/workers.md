# Worker development

The worker accepts typed version 2 requests on stdin and emits bounded NDJSON events. Each process handles one attempt in a private workspace.

Classified request failures produce fixed failure events. Malformed envelopes or configuration fail without a successful terminal result.

## Task families

- Media extraction uses pinned yt-dlp and gallery-dl for video, audio, playlists, clips, and galleries.
- Subtitle extraction returns bounded SRT, VTT, ASS, or SSA text documents.
- Format and stream-link reports use metadata extraction without downloading complete media.
- Inline search returns validated YouTube metadata without personal cookies or media artifacts.
- Content tasks supply guarded extraction for Insight and Inbox.
- Music tasks resolve provider links and optionally produce tagged MP3 audio.

[main.py](../../backend/worker/main.py) dispatches requests. The [protocol crate](../../backend/crates/yoink-worker-protocol/src/lib.rs) defines their typed boundaries.

## Execution and network policy

The fixed launcher requires Linux Landlock ABI 6 or newer. Unsupported kernels fail closed.

It clears the environment, confines filesystem access, and restricts process interactions. It is not a complete kernel network sandbox.

Worker clients validate source addresses and redirects. Private proxy origins have separate authority from source destinations.

Credentials enter bounded stdin fields. Temporary Netscape cookie files use private permissions and are removed during cleanup.

Ambient downloader configuration, plugins, arbitrary executable arguments, and browser-cookie discovery are disabled.

## Local media tools

The [runtime image](../../backend/Dockerfile) includes Deno and the yt-dlp EJS package for YouTube extraction. The [launcher](../../backend/crates/yoink-worker-launcher/src/main.rs) keeps Deno's cache outside the per-request workspace. Updating only the [YouTube services](../operations/youtube-services.md) does not update the extractor.

FFmpeg and ffprobe run through fixed image-owned wrappers. They allow selected local protocols and demuxers, not network manifests.

Adaptive VOD fixtures cover finite HLS MPEG-TS and separate-stream DASH. They do not establish arbitrary live-stream, encrypted-playback, or DRM support.

Subtitle documents are validated text. ASS/SSA tags are not rendered or executed. Embedding and burn-in remain separate unsupported workflows.

## Source metadata and artifacts

Media output includes bounded source prose for native content policy. The worker does not make a trusted NSFW decision.

The Rust executor independently validates descriptor bounds, artifact identity, paths, signatures, and workspace budgets.

Cached file IDs retain source metadata. The service reevaluates current content rules before delivery.

## Limits

For media downloads, `YOINK_RUST_DOWNLOAD_TIMEOUT_SECS` limits inactivity, not total runtime. A lower per-request `dl.download_timeout` shortens this window. The executor renews it when the workspace grows beyond its previous peak or the worker reports a higher percentage. Repeated progress messages do not count. Music audio transfers use the same check with their own timeout.

FFmpeg output growth renews the processing timeout. HLS clips report completed fragments before encoding. Socket, artifact, item, protocol output and workspace limits still apply. Search and metadata queries keep absolute deadlines.

Standalone worker settings use `YOINK_WORKER_*`. Native server configuration uses its typed `YOINK_RUST_*` controls. These namespaces are not interchangeable.

## Timing a download

Match `media worker completed` and `telegram media delivery finished` by operation ID and attempt. The worker reports `fetch_ms` for source preparation and transfer, `processing_ms` for local work, and the clip method. HLS clips can alternate between downloading and encoding. The worker subtracts rendering time from the fetch phase. Delivery logs report `delivery_ms` for each Telegram request unit, including cached sends. Cache hits have no worker phase.

For successful fresh downloads, `/metrics` reports `media_fetch_seconds`, `media_processing_seconds`, and `telegram_delivery_seconds`. The latter sums delivery units per operation. `download_duration_seconds` covers admission through confirmed completion, including queue time. Older workers can omit the phase measurements.

Each media request records `telegram_upload_seconds` from the first body poll and `telegram_ack_seconds` after the client reads the whole body. These measurements include interrupted attempts that reached the corresponding phase. Download counters distinguish `delivery_rate_limited_total`, `delivery_rejected_total`, `delivery_invalid_file_total`, `delivery_timeout_total` (overall deadline) and `delivery_unknown_total` (other ambiguous outcomes).

## Errors

Budget failures and expected upstream failures map to fixed categories. Raw exceptions, credential contents, source query values, and library stderr must not enter public diagnostics.

## Container-backed tests

```sh
just --justfile backend/justfile test-worker
just --justfile backend/justfile test-worker test_proxy_tunnel.py
just --justfile backend/justfile test-worker test_subtitle_engine.py
```

Python runs inside the worker container. Tests use synthetic sources and owned temporary state.

Worker unit tests do not establish Telegram delivery or browser behavior. Use [media acceptance](media-fixtures.md), [Insight fixtures](fixtures/insight.md), and [Inbox fixtures](fixtures/inbox.md) for those paths.
