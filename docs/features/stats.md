# Stats

Stats records eligible group activity and serves analytics through Telegram commands and the Mini App. Native rows remain authoritative. A separate Tantivy index supports message search.

Private messages, disabled groups, and bot-command messages do not enter normal group ingestion. The Bot API does not report ordinary group-message deletions.

## Commands

Run `/stats` in a group to see the supported commands.

```text
/stats counts -n 10
/stats types
/stats words -n 20
/stats history --days 7
/stats user
```

Private chats support only `user` summaries across individually authorized enabled groups.

The parser also supports date bounds, user/type filters, and `-q` or `--lquery` where the selected command accepts them. See the [command implementation](../../backend/crates/yoink-stats/src/commands.rs) for the complete grammar.

## Access

Analytics require current administrative authority, a local moderator assignment, or verified Telegram membership, depending on the operation.

Member administration and synchronization have stricter checks. A dashboard route or cached membership result cannot replace current authorization.

## Configuration

Native settings use the `YOINK_RUST_` prefix. Relevant controls include:

- `YOINK_RUST_STATS_ENABLED`
- `YOINK_RUST_STATS_INDEX_DIR`
- `YOINK_RUST_STATS_REFRESH_INTERVAL_SECS`
- `YOINK_RUST_STATS_IMPORT_ROOT`

The supplied Compose stack enables Stats and places its index and import directory under private native state.

Username refresh starts after 60 seconds by default and repeats every 3600 seconds. Failed lookups do not erase known names.

## Search and imports

[Search](stats-search.md) uses an explicit tokenizer contract. It is not identical to PostgreSQL full-text search.

Owners can import a single Telegram Desktop chat from **Chat Stats > Import**. Export as machine-readable JSON without media. The page shows the server's file and message limits. For larger histories export shorter date ranges. Existing messages are skipped, so overlapping ranges are safe.

**Export records** counts every entry in the JSON `messages` array, including service messages. **Inserted** counts new rows. **Skipped** distinguishes previously saved IDs from unsupported entries. Membership events are derived from service messages, not additional export records.

Telegram Desktop gives older messages negative IDs after a group becomes a supergroup. If an earlier import missed that history or messages without text, import the same file into the same chat again. The importer keeps signed IDs and reply targets and does not overwrite existing rows.

The browser sends 4 MiB parts and counts bytes only after the server acknowledges them. A transient failure retries the same part. Once the final part arrives, the server validates the full export and saves it in short transactions. A restart loses unfinished uploads and job status, but completed batches remain. Import the same file again to finish. Server paths are relative to the configured private import root (`/state/stats-import` in Compose) and have the same limits.

For an optional LAN route, set `yoink_stats_import_lan_origin` in Compose to a trusted HTTPS origin serving **the same running instance**. It receives the owner's bearer token and chat data. Restrict it to your LAN. Allow the public app origin to call `GET /api/v1/stats/import/limits` and `PUT /api/v1/stats/import/uploads/{upload_id}` with the Authorization and Content-Type headers, including OPTIONS preflights. The browser checks that the LAN endpoint reports the same configuration. If it is unavailable or the browser denies local network access, transfers use the original API. Leave the setting empty for same-origin uploads only.

The [product configuration reference](../architecture/products.md) lists limits and lifecycle behavior. No production-scale throughput claim is made.
