# Deployment and rollback

The supplied Compose deployment runs the native Rust backend. PostgreSQL and Redis remain outside default startup. They do not receive current native writes.

The legacy Compose overlay requires an existing local Python image. It neither builds the old application nor starts background jobs. Stop the native service first. After native writes, verify reverse migration or explicitly accept data loss before switching.

## Services

| Service | Role | Default host exposure |
| --- | --- | --- |
| `yoink` | Bot, HTTP API, and native products | 8003. |
| `yoink-frontend` | React Mini App | 3010. |
| `yoink-nginx` | HTTP edge | 8081. |
| `tg-bot-api` | Local TDLight Bot API | Loopback 8082. |
| `yoink-proxy` | HTTP facade over the host proxy | Internal only. |
| `native-youtube-auth-gateway` | YouTube providers and Unix adapter | Unix socket only. |

The [installation guide](installation.md) covers fresh hosts and the separate Bot API image. The [Compose manifest](../../docker-compose.yaml) defines ports, resource limits, mounts, and health checks.

## State and isolation

Native state lives in `data/native`, owned by UID/GID 10001. The backend has a read-only root and separate private product workspaces.

Bot API files mount read-only at `/telegram-files`. The runtime needs read/traverse ACLs for UID 10001, including defaults for new files.

The combined YouTube service exposes only its private Unix socket to consumers. Its supervisor checks the providers and drains the gateway during shutdown. See [YouTube service operation](youtube-services.md).

### Optional AMD clip encoding

CPU encoding remains the default. The `docker-compose.vaapi.yaml` overlay maps one AMD DRM render node into the backend. It adds only the node's group and read/write access to the node. It does not expose a primary GPU node or enable privileged mode.

1. Identify the AMD render node with `ls -l /dev/dri/by-path`. Confirm that its driver is `amdgpu`.
2. Export `YOINK_VAAPI_RENDER_NODE` with the render node path. Export `YOINK_VAAPI_RENDER_GID` with the numeric group ID from `stat -c '%g' "$YOINK_VAAPI_RENDER_NODE"`.
3. Use both Compose files with a backend release that includes VA-API support. Keep the same files in later Compose invocations while the option is active.

```sh
docker compose -f docker-compose.yaml -f docker-compose.vaapi.yaml up -d --no-deps yoink
```

Set `COMPOSE_FILE=docker-compose.yaml:docker-compose.vaapi.yaml` when you invoke the release manager with VA-API enabled. If the host render node disappears, remove the overlay before you recreate the backend.

VA-API accelerates only the encode step of eligible H.264 MP4 clips. The CPU still decodes, trims, and scales the video. Eligible sources have one 8-bit 4:2:0 video stream, even dimensions, and at most 2,073,600 pixels. Neither dimension can exceed 1920 pixels. HDR uses the CPU. If the hardware encode fails or exceeds the file size limit, the worker uses the original CPU command.

To disable VA-API, recreate `yoink` without the overlay.

## Upgrade the backend

Version 0.6.0 requires [migration 28](../architecture/persistence.md#delivery-state-and-uncertainty). The release manager changes the image but does not migrate the database.

1. Check schema and request compatibility. Keep the [backup utility](backup-restore.md) that matches the current database.
2. Build or download the new image. Check the candidate with `just --justfile backend/justfile release-status` after [registration](releases.md).
3. Stop the writer with `docker compose stop -t 165 yoink`. Check that it exited with code 0.
4. Run `just backup run`. Verify the archive with `just backup restore latest`. Stop if either command fails.
5. If the schema changes, run the migration and schema check below with the candidate image.
6. Run `just --justfile backend/justfile release-deploy`. Check [readiness](installation.md#check-startup), authentication and the changed bot commands.
7. Confirm the release only after human acceptance.

For 0.6.0, run these commands from the repository root at step 5. The temporary override selects the candidate while `.env` still names the old image.

```sh
yoink_rust_image=yoink/rust-backend:0.6.0 docker compose run --rm --no-deps --pull never yoink migrate
yoink_rust_image=yoink/rust-backend:0.6.0 docker compose run --rm --no-deps --pull never yoink check-schema
```

Both commands must print `database schema ready`. If either fails, keep the writer stopped. Review [recovery options](#rollback) before starting another image.

Check `YOINK_RUST_DELIVERY_TIMEOUT_SECS` in existing `.env` files. An explicit value overrides the [new delivery deadline](../architecture/persistence.md#delivery-state-and-uncertainty).

Backend deployment replaces only `yoink`. Frontend and auxiliary changes need separate image updates and container recreation.

Deploy matching frontend and backend contracts together. An old SPA can continue running in an open browser tab after the frontend container changes.

## Rollback

`release-rollback` restores the retained runtime image. It does not restore database contents, downgrade schemas, or roll back frontend and YouTube services.

A previous binary may reject a newer schema or persisted request type. Use a compatible binary or an explicitly selected pre-upgrade backup. Never rewrite journals to force compatibility.

Do not restart the legacy PostgreSQL application after native writes. Its database is stale. Returning to it requires a verified reverse migration or an explicit data-loss decision.

## Backup and restore

`just backup run` stops the native writer, creates a verified archive, and resumes the same runtime. Check readiness afterward.

`just backup restore ARCHIVE` writes an inactive database under `data/native-restore`. It does not activate that database.

Archives contain plaintext credentials and private content. Store and transport them privately. Native backups have no automatic S3 schedule in the supplied deployment.

See [backup and restore](backup-restore.md) for archive validation, crash recovery, and external-effect reconciliation.

## Legacy migration

The PostgreSQL importer is an offline migration tool, not runtime replication. It publishes a new verified native file without replacing a live database.

A migration requires stopped source writers, equivalence checks, a restore rehearsal, and exclusive bot polling. See [the import procedure](import.md).
