# Import Telegram Desktop chat history

Add older messages to one group's Stats dashboard. You need the [instance owner account](../../learn.md#current-access). This procedure does not [migrate a PostgreSQL database](../../operations/import.md).

## Start an import

1. In Telegram Desktop, open the group and export its chat history. Select machine-readable JSON without media.
2. Open **Chat Stats** in the Mini App. Select the matching group and open **Import**. Check the [target group](../../learn.md#group-history) before starting.
3. Compare the export with the displayed [limits](import-api.md#read-limits). If it exceeds either limit, export shorter date ranges.
4. Choose **File upload** and select `result.json`. Alternatively, choose **Server path** for a [file on the server](import-api.md#import-a-server-file). Enter its path relative to the import root, `/state/stats-import` in Compose.
5. Select **Start import**. Wait for the [job](../../learn.md#import-jobs) to finish after the upload reaches 100%.
6. Open the group's statistics and select a period that includes the exported dates. The [first text search](../../learn.md#text-index) can take longer than an unfiltered count.

## Read the result

**Export records** counts entries in the JSON `messages` array, including service messages. **Inserted** counts new messages. **Skipped** includes duplicate IDs and unsupported entries. Membership events come from service messages and do not increase the export record count.

Telegram Desktop can assign negative IDs to messages from before a group became a supergroup. Yoink preserves those IDs and reply targets. If a previous import missed older messages or messages without text, repeat the import for the same group.

## Recover an interrupted import

- **Upload stalled:** the percentage counts [acknowledged bytes](import-api.md#upload-a-part). The app makes up to three attempts per part for network failures, HTTP 408, 429 or server errors.
- **Request too large:** check both the server limits and the proxy's request body limit. The proxy must accept a full part. A server path avoids the proxy upload limit, not the import limits.
- **Restart or timeout:** submit the same file to the same group. [Completed batches](../../learn.md#import-jobs) remain saved. A second attempt skips existing messages.
- **Missing records:** compare the date range and target group, then check the duplicate and unsupported counts. An import does not overwrite existing messages.

## Use a trusted LAN route

Leave `yoink_stats_import_lan_origin` empty for same-origin uploads. Only set it to a trusted HTTPS origin for **the same running instance**. The browser sends the owner's bearer token to that origin even when probing it.

Allow the Mini App origin to call [`GET /api/v1/stats/import/limits`](import-api.md#read-limits) and [`PUT /api/v1/stats/import/uploads/{upload_id}`](import-api.md#upload-a-part). Support OPTIONS preflights and the Authorization and Content-Type headers. Keep the route private.

The app compares the origin, part size and export limits before sending data. Matching limits do not prove instance identity. If the probe fails or a part needs a retry, the app uses the original API.
