# How Yoink handles a request

## Telegram and the Mini App

A group wants to know who posted most often last week. A Telegram [Stats command](features/stats.md#commands) answers one question. The Mini App lets you change the date range and compare charts without sending more messages.

Both interfaces reach the same [server](architecture/overview.md#request-flow). For other tasks, start with [Downloads](features/downloads/README.md), [Music](features/music.md), [Insight](features/insight/README.md) or [Inbox](features/inbox/README.md).

## Current access

Opening a dashboard does not grant access to a group. Telegram identifies the sender of a command. The Mini App exchanges signed launch data for an [API token](architecture/api.md#authentication).

Yoink checks what the account can do now. A member may be able to read a chart without being allowed to add historical messages. Only the instance owner can import them. See [Stats access](features/stats.md#access) and [authorization](architecture/access-control.md).

## Group history

A newly added bot cannot infer past activity from current membership. Stats records [eligible messages](features/stats.md) in the native database. A chat ID and message ID together identify a saved message.

An export can fill gaps. Importing overlapping dates into the same group keeps existing rows. The target matters: Yoink uses the group you select, not the name in the export.

## Import jobs

Sending the last byte does not mean the database has saved the messages. An upload receipt measures transfer progress. An import job reports validation and writes. The [import guide](features/stats/import.md) shows how to check both.

The Mini App uses short transactions so other requests can use the database between batches. A restart loses job status but keeps committed rows. The [API reference](features/stats/import-api.md) also describes single-transaction alternatives.

## Text index

A count by date can use saved rows directly. A word filter needs a way to find the matching messages. Yoink builds a separate [search index](features/stats-search.md#approved-search-contract) from the rows.

After an import, the first filtered query may wait for indexing. The database remains the source for [backup and recovery](operations/backup-restore.md).
