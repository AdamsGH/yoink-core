# Stats import API reference

All six operations require [owner access](../../learn.md#current-access) and [bearer authentication](../../architecture/api.md#authentication). Expect HTTP 401 for missing authentication, 403 for denied access and 503 when the service cannot admit work. A successful request returns HTTP 200 with JSON. Always check the job status separately.

## Read limits

`GET /api/v1/stats/import/limits`

Returns `max_bytes`, `max_messages`, `chunk_bytes` and nullable `lan_origin` for [import jobs](../../learn.md#import-jobs). Read these before splitting a file. See [server defaults and bounds](../../architecture/products.md#configuration).

## Upload a part

`PUT /api/v1/stats/import/uploads/{upload_id}`

Choose a fresh 32-digit hexadecimal upload ID. Supply query parameters `chat_id` (negative), `total` (file bytes) and `offset` (bytes already accepted). Send raw bytes in order from offset zero. Use exactly `chunk_bytes` per request except for a shorter final part.

The receipt contains `received` and a nullable `job`. Repeat the same part after a lost response. While the final [job](../../learn.md#import-jobs) remains available, repeating the final part returns that job. Gaps or conflicting partial data return 400. Oversized files or parts return 413.

## Discard a partial upload

`DELETE /api/v1/stats/import/uploads/{upload_id}`

Drops the caller's unfinished upload and returns `{"ok":true}` even if it no longer exists. This cannot cancel an [import job](../../learn.md#import-jobs) or remove saved rows.

## Import a server file

`POST /api/v1/stats/import/by-path`

Send JSON with only `path` and negative `chat_id`. Use a regular `.json` file under the [private import root](../../architecture/products.md#configuration). Paths can be relative to that root or absolute inside it. Symlinks and parent traversal are invalid.

The response contains the initial [job status](../../learn.md#import-jobs). Set the query parameter `batched=true` to match the Mini App. The default uses one transaction. Invalid paths return 400. Oversized files return 413.

## Import a multipart file

`POST /api/v1/stats/import`

Supply a negative `chat_id` in the query and one multipart field named `file` with a `.json` filename. This starts a single-transaction [import job](../../learn.md#import-jobs) and returns its initial status. Invalid fields return 400. Oversized files return 413.

## Read job status

`GET /api/v1/stats/import/{job_id}`

Use the returned `job_id` with the same account. Poll while `status` is `running`. On `done`, check `processed`, `total`, `inserted`, `skipped`, `duplicates`, `unsupported` and `events`. On `error`, inspect `error` before [retrying](import.md#recover-an-interrupted-import).

An unknown or evicted [job](../../learn.md#import-jobs) returns 404. Job IDs do not identify durable records across restarts.
