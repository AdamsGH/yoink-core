# Documentation

## Quick starts

On a new host, complete [installation](operations/installation.md#prerequisites). Choose [source builds](operations/installation.md#build-from-source) or [published images](operations/installation.md#use-published-images). For an existing instance, use [deployment and rollback](operations/deployment.md#upgrade-the-backend) instead.

### Telegram

In a group with [Stats access](features/stats.md#access), send the following [command](features/stats.md#commands) to list up to ten participants by message count:

```text
/stats counts -n 10
```

### Mini App

Open the [Mini App](learn.md#telegram-and-the-mini-app) through Telegram. Select **Chat Stats**, open the same group and choose a reporting period. To add older messages, [import chat history](features/stats/import.md).

### HTTP

On the Compose host, run the [startup checks](operations/installation.md#check-startup). Expect HTTP 200 from readiness and the running bundle version from the [system endpoint](architecture/api.md#health-and-metrics).

## Learn

[Follow a request](learn.md) from Telegram to the database. See how access, saved messages and search results relate.

## Use Yoink

- [Downloads](features/downloads/README.md): commands, settings, cookies, history, and content rules.
- [Music](features/music.md): provider links, cards, and optional audio.
- [Stats](features/stats.md): group analytics, commands, [chat imports](features/stats/import.md) and the [import API](features/stats/import-api.md).
- [Insight](features/insight/README.md): summaries, prompts, and AI configuration.
- [Inbox](features/inbox/README.md): saved items, classification, and GitHub Stars.

## Operate an instance

- [Installation](operations/installation.md)
- [Configuration](operations/configuration.md)
- [Deployment](operations/deployment.md)
- [Local releases](operations/releases.md)
- [Image publication](operations/publication.md)
- [Backup and restore](operations/backup-restore.md)
- [Legacy PostgreSQL import](operations/import.md)
- [YouTube services](operations/youtube-services.md)
- [Optional user-mode Telegram session](operations/user-session.md)

## Understand the system

- [Runtime architecture](architecture/overview.md)
- [Authorization](architecture/access-control.md)
- [HTTP API](architecture/api.md)
- [Persistence and recovery](architecture/persistence.md)
- [Worker protocol](architecture/worker-protocol.md)
- [Product lifecycle and configuration](architecture/products.md)
- [Frontend architecture](architecture/frontend.md)
- [Native database decision](architecture/decisions/0003-native-turso-runtime.md)

## Develop and verify

- [Development checks](development/verification.md)
- [Local GitHub CI runner](development/local-ci.md)
- [Media fixtures](development/media-fixtures.md)
- [Insight fixtures](development/fixtures/insight.md)
- [Inbox fixtures](development/fixtures/inbox.md)
- [Documentation and Wiki export](development/documentation.md)

Commands use the repository root unless a page states another working directory. Standalone server defaults differ from the supplied Compose deployment.
