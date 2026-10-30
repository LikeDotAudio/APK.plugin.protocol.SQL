# Principles — PLUGIN.SQL

The rules `sql-capture` keeps, each with the code that keeps it. Ecosystem rules are the root's
([Doctrine](../../../../../../Documentation/%F0%9F%8F%9BPhilosophy/Doctrine/readme.Doctrine.md), [Data handoff](../../../../../../Documentation/%F0%9F%8F%9BPhilosophy/DATA%20HANDOFF%20PHILOSOPHY.md)); cited, not copied.

| Principle | Kept by |
|---|---|
| **Rows grow with change, not traffic.** An identical republish costs one SHA-256 comparison and no row. | `DeltaEngine::observe` (`SRC/src/lib.rs:158`) |
| **The engine is pure.** `DeltaEngine` holds no connection and does no IO, so it is tested without a database. | `SRC/src/lib.rs:137` and its tests |
| **Identity is minted here, not by the database.** Every key is a UUIDv7, so the same delta has the same id in every mirror and sorts by time as raw bytes. | `SRC/src/lib.rs:197`, `SRC/src/mariadb.rs:599`; tests `guids_are_uuidv7_and_sort_by_time_as_raw_bytes` |
| **Do not record yourself, nor what is derived.** Its own trees, the komand mirror, Discovered tables and the census are ignored; meters and every `Device/#`/`Scan/#` are refused in code whatever the ini says. | `topic_ignore` in `SRC/config.ini`; `NEVER_RECORDED` (`SRC/src/agent.rs:242`); `status_only` (`:262`) keeps only a discovery document's status |
| **No secret in anything published.** `config.ini` is retained on the bus, so credentials come only from `APK_SQL_*`. | `DatabaseConfig::from_env` (`SRC/src/mariadb.rs:85`) |
| **Name what is missing; never guess.** A missing credential, or a `vendor` with no writer, stops the binary with its name. | `SRC/src/bin/sql-capture.rs` (`CaptureConfig::writer`, `from_env`) |
| **Never write a batch twice, never drop one.** A failed write is retried for 60 s, asking first whether the lost attempt committed. | `flush_with_retry` (`SRC/src/agent.rs:185`), `Writer::batch_committed` (`SRC/src/mariadb.rs:264`) |
| **A gap reads as "not watching".** The session row carries a heartbeat; a killed capture leaves no `ended_at` and a stopped heartbeat. | `Writer::heartbeat` (`SRC/src/mariadb.rs:537`), `heartbeat_ms` |
| **Declare a key only where a named function loads it.** | `CaptureConfig::from_ini` (`SRC/src/agent.rs:66`) beside each key in `SRC/config.ini` |
| **One container writes the timeline.** No `Docker/` in this repo; the only container is `Broker-SqlCapture` in the broker stack. | `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/docker-compose.yml` service `sql-capture` |
| **The broker's capture builds without the plugins.** This crate is its own Cargo workspace and lockfile, so building it needs only the contracts and the runner; a plugin edit never touches the broker image. | `[workspace]` and `SRC/Cargo.lock`; `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/Dockerfile` (PLAN-3406.01) |

## Where the code breaks a rule

- `[database] host`, `port`, `database` are declared in `SRC/config.ini` and read by nothing — the one
  exception to "declare a key only where it is loaded". The file says so beside them.
- `CaptureConfig::from_ini` (`SRC/src/agent.rs:66`) returns the defaults when the file cannot be read,
  rather than naming the missing file.
