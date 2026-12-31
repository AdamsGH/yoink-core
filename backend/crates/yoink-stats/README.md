# Native Stats

The crate owns eligible ingestion, Telegram Desktop imports, analytics, commands and the derived search index.

The shared server composes this application crate. It is not a standalone server and does not initialize a separate database.

- [Product guide](../../../docs/features/stats.md)
- [Import guide](../../../docs/features/stats/import.md) and [HTTP reference](../../../docs/features/stats/import-api.md)
- [Runtime architecture](../../../docs/architecture/overview.md)
- [Development checks](../../../docs/development/verification.md)

Use the existing backend recipes for focused checks:

```sh
just --justfile backend/justfile test-crate yoink-stats
just --justfile backend/justfile lint-crate yoink-stats
```
