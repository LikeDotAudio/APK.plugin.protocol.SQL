# PLUGIN.SQL contracts

← [Standards and Protocols](INDEX.md) · [Wiki home](../README.md) · [Repo README](../../README.md)

Every contract that this code keeps. The paths are under `SRC/`.

## MQTT

| Topic | Direction | Retained | Payload | Kept by |
|---|---|---|---|---|
| `topic_listen` (`APK.audio/#`), QoS 0 | subscribe | | every topic except the ignored | `SRC/src/agent.rs:113` |
| `APK.audio/Gui/Sql/Status/*` | publish | yes | leaves `Vendor`, `Host`, `Port`, `Database`, `Connected` (`connected`, `closed`), `SessionGuid`, `Enable` | `SRC/src/agent.rs:581` |
| `APK.audio/Gui/Sql/Capture/*` | publish | yes | leaves `Observed`, `Written`, `Suppressed`, `TopicsHeld`, `PendingBatch`, `LastWriteAt`, `Recent` | `SRC/src/agent.rs:586` |
| `topic_publish` (`…/sql/pub`) | publish | yes | JSON `observed`, `written`, `suppressed`, `topics_held`, `pending`, `last_write_at` | `SRC/src/agent.rs:652` |

Never recorded: `SRC/src/agent.rs:269` plus `topic_ignore`.

## Database (MariaDB)

Tables `bus_type`, `bus_identity`, `bus_session`, `bus_topic`, `bus_delta`; views `bus_now`, `bus_coverage` (`SRC/schema/delta-capture.mariadb.sql`). The DDL belongs to NODE.BareMetal; this file is a copy that a test checks. Every key is a UUIDv7 that the listener makes.

## Environment and command line

| Name | Meaning |
|---|---|
| `APK_SQL_HOST`, `_PORT`, `_DATABASE`, `_USER`, `_PASSWORD` | database (`SRC/src/mariadb.rs:150`) |
| `--env PATH` | load `APK_SQL_*` from a file |
| `--config PATH` | `config.ini` |
| `--host`, `--port` | broker |
| `--seconds N` | bounded run without the runner |
| `--bus NAME` | label on every row |

See `SRC/src/bin/sql-capture.rs`.

## Configuration (`config.ini`)

`[sql]`: `enabled`, `topic_listen`, `topic_ignore`, `topic_publish`. `[database]`: `vendor`, `batch_max_rows` 500, `batch_max_ms` 1000, `heartbeat_ms` 5000.

## Library

`apkaudio-sql` exports the pure `DeltaEngine` (`SRC/src/lib.rs:137`).

## Shared runner contracts

The binary is built on `apk-plugin-runner` (the `APK.plugin.SDK` repository). The runner keeps these contracts for this module. The file paths are those of the monorepo engine tree.

| Contract | Value | Kept by |
|---|---|---|
| Broker | `MQTT_HOST`, `MQTT_PORT`, `APK_MQTT_USERNAME`, `APK_MQTT_PASSWORD` | `DISCOVERY.Engine/SRC/RUNNER/src/lib.rs:338`, `DISCOVERY.Engine/SRC/RUNNER/src/session.rs:27` |
| Config, retained | `APK.audio/System/Protocols/sql/config` (`config.ini` as JSON), `/status` = `online`, `/host` on a broker that the bench owns | `DISCOVERY.Engine/SRC/RUNNER/src/wire.rs:181` |
| Last will, retained | `APK.audio/System/Protocols/sql/incoming/state` = `unavailable` | `DISCOVERY.Engine/SRC/RUNNER/src/wire.rs:36` |
| Tick | `APK.audio/System/Protocols/sql/incoming/telemetry` with `uptime_s`, `pid`, `last_tick_age_s` | `DISCOVERY.Engine/SRC/RUNNER/src/wire.rs:68` |
| API description, retained | `APK.audio/System/Protocols/sql/incoming/api`; `APK.audio/System/Protocols/sql/outgoing/api_get` asks for it again | `DISCOVERY.Engine/SRC/RUNNER/src/api.rs:5` |
| Self test | `APK.audio/System/Protocols/sql/outgoing/selftest` and `/outgoing/selftest_run`; the result comes back in `incoming/` | `DISCOVERY.Engine/SRC/RUNNER/src/wire.rs:337` |
| Config override | `APK_PLUGIN_CONFIG` = a `config.ini` file that replaces the compiled-in one | `DISCOVERY.Engine/SRC/RUNNER/src/group.rs:34` |
| Watchdog and stop | `APK_PLUGIN_STALL_SECS` (default 120), `APK_PLUGIN_DRAIN_SECS` (default 8), `APK_POD` | `DISCOVERY.Engine/SRC/RUNNER/src/lib.rs:370` |
| Command line | no argument runs the agent; `--help` and `--version` print and exit | `DISCOVERY.Engine/SRC/RUNNER/src/lib.rs:365` |
| Disable | `enabled = false`: the process idles and reports "disabled in config" | `DISCOVERY.Engine/SRC/RUNNER/src/lib.rs:434` |
| Loopback telemetry | `GET /status` and `GET /telemetry` on `127.0.0.1:8234`; `APK_TELEMETRY_PORT` moves it, `0` turns it off | `agent.toml` `[telemetry]`, `DISCOVERY.Engine/SRC/RUNNER/src/loopback.rs:53` |

## Topic filters

| Rule | Value | Kept by |
|---|---|---|
| Never recorded, whatever `config.ini` says | `APK.audio/Gui/Live/#`, `APK.audio/System/Protocols/+/Device/#`, `…/Protocols/+/Scan/#`, `APK.audio/System/Gui/Discovered/#`, `APK.audio/Discovery/+/+/verified`, `APK.audio/Discovery/+/+/record` | `SRC/src/agent.rs:268` |
| Monitor mirrors, never recorded | `APK.audio/+/monitor/in` | `SRC/src/agent.rs:285` |
| Shipped `topic_ignore` | `APK.audio/System/Protocols/sql/#`, `APK.audio/Gui/Sql/#`, `$SYS/#`, `APK.audio/+/monitor/in`, `APK.audio/System/Gui/Discovered/#`, `APK.audio/System/Census/#` | `SRC/config.ini` |
| Presence documents `APK.audio/Discovery/{protocol}/{deviceId}` | only `lastOnline`, `lastOffline`, `lastDiscovered` are stored | `SRC/src/agent.rs` (`status_only`) |

## Capture rules

| Item | Contract | Kept by |
|---|---|---|
| A change | a delta is written when the SHA-256 of a topic's payload differs from the last | `SRC/src/lib.rs:158` |
| Value types | `number`, `boolean`, `json`, `text` | `SRC/src/lib.rs:74` |
| Seeding | the engine is seeded from view `bus_now` at start | `SRC/src/agent.rs:440`, `SRC/src/mariadb.rs:589` |
| Session | `listener` = package name, `vendor` `mariadb`, `schema_version` 1; `end_reason` `duration-elapsed`, `broker-lost`, `write-failed` | `SRC/src/mariadb.rs:66`, `:256`, `SRC/src/agent.rs:341` |
| Type tree | `bus`, `bus/session`, `bus/topic`, `bus/delta`, `bus/value/{number,text,json,boolean}` | `SRC/src/mariadb.rs:196` |
| Writes | batch of `batch_max_rows` or `batch_max_ms`; retry up to 60 s with reconnect | `SRC/src/agent.rs:192`, `:498` |
| MQTT | keep-alive 20 s, packet ceiling 1 MiB, subscribe `QoS 0` | `SRC/src/agent.rs:387`, `:408` |
| `vendor` | only `mariadb` has a writer; another value stops the program | `SRC/src/agent.rs:160`, `SRC/src/bin/sql-capture.rs:72` |
| `--env` file | `KEY=VALUE` lines, `#` comments, optional quotes | `SRC/src/bin/sql-capture.rs:176` |
| `-h`, `--help`; unknown argument exits 2; not configured exits 1 | | `SRC/src/bin/sql-capture.rs:56`, `:84` |
| `APK_SQL_PORT` | default 3306 | `SRC/src/mariadb.rs:168` |

## Container image

`Docker/Dockerfile`: build on `rust:1.94-bookworm` with `cargo build --release --locked --bin sql-capture`; optional build secret `apk_deps_token`; runtime `debian:bookworm-slim` with `ca-certificates` and `mosquitto-clients`; `config.ini` copied to `/app/config.ini`; entry point `sql-capture`. `SRC/.dockerignore` leaves out `target/` and `.cargo/`. The repository has no compose file.

Without `--config` the program reads `config.ini` from the build directory of the crate (`SRC/src/bin/sql-capture.rs:61`), not from `/app`; when the file is absent the built-in defaults apply (`SRC/src/agent.rs:71`).

## Exported library API

`apkaudio-sql`: modules `agent`, `mariadb`, `self_test`; `DeltaEngine`, `Delta`, `ValueType`, `split_topic`; `agent::{CaptureConfig, run_capture_agent, RunReport, EndReason, NEVER_RECORDED, MIRROR_IN, status_only}`; `mariadb::{DatabaseConfig, Writer, datetime6}`.

`SRC/schema/delta-capture.mariadb.sql` states that PostgreSQL and SQL Server mirrors of it exist. They are not in this repository.

## Build

| Item | Contract | Kept by |
|---|---|---|
| CI | reusable workflow `APK.plugin.SDK/.github/workflows/plugin-ci.yml@sdk-v2.5` | `.github/workflows/ci.yml` |
| Shared crates | `sdk-v2.5`, `mqtt-v2.5.0` | `SRC/Cargo.toml:23` |

## Self-test checks

Names in the report, kept by `SRC/src/self_test.rs`: `landing_spots_build`, `config_section_still_names_this_module`, `a_filter_matches_one_level_and_the_rest_separately`, `a_topic_splits_into_its_levels`. The exported entry is `self_test_json(depth_word)`.

## Log lines and problem records (shared runner)

| Topic | Retained | Content | Kept by (engine tree) |
|---|---|---|---|
| `APK.audio/System/Log/sql/{level}` | no | contract `LogLine` | `DISCOVERY.Engine/SRC/RUNNER/src/report.rs:5`, `:273` |
| `APK.audio/System/Problems/sql/{key}` | yes, cleared when the fault ends | contract `ProblemRecord` | `DISCOVERY.Engine/SRC/RUNNER/src/report.rs:177`, `:185` |

## Names in the source that are not contracts

The source holds these names. Each one is not a contract, for the reason given.

| Name | File and line | Why |
|---|---|---|
| `APK.audio/System/Protocols/ptp/offset_ns` | `SRC/src/agent.rs:662` | test value in unit test code: instance of pattern `APK.audio/System/Protocols/<token>/…` |
| `APK.audio/Gui/Sql/Capture/Observed` | `SRC/src/agent.rs:681` | test value in unit test code: instance of pattern `APK.audio/Gui/Sql/Capture/*` |
| `APK.audio/Gui/Live/Strip/src_hooks/Meter` | `SRC/src/agent.rs:694` | test value in unit test code: instance of pattern `APK.audio/Gui/<panel path>` |
| `APK.audio/Gui/Live/Strip/src_hb-kick/Insert/COMPRESS` | `SRC/src/agent.rs:695` | test value in unit test code: instance of pattern `APK.audio/Gui/<panel path>` |
| `APK.audio/Gui/Mixer/Strip/src_hooks/Fader` | `SRC/src/agent.rs:698` | test value in unit test code: instance of pattern `APK.audio/Gui/<panel path>` |
| `APK.audio/Gui/Livestock` | `SRC/src/agent.rs:699` | test value in unit test code: instance of pattern `APK.audio/Gui/<panel path>` |
| `APK.audio/System/Protocols/dante/Device/Metro16-DANTE2AVB/Channel/Ch16/sample_rate` | `SRC/src/agent.rs:710` | test value in unit test code: instance of pattern `APK.audio/System/Protocols/dante/Device/{name}/Channel/{channel}/{key}` |
| `APK.audio/System/Protocols/dnssd/Device/foo/last_online` | `SRC/src/agent.rs:711` | test value in unit test code: instance of pattern `APK.audio/System/Protocols/<protocol>/Device/<device path>` |
| `APK.audio/System/Protocols/visa/Scan/progress` | `SRC/src/agent.rs:712` | test value in unit test code: instance of pattern `APK.audio/System/Protocols/<protocol>/Scan/<leaf>` |
| `APK.audio/System/Gui/Discovered/Audio` | `SRC/src/agent.rs:713` | test value in unit test code: instance of pattern `APK.audio/System/Gui/Discovered/<category>` |
| `APK.audio/Discovery/dante/dante` | `SRC/src/agent.rs:716` | test value in unit test code: instance of pattern `APK.audio/Discovery/{protocol}/{deviceId}`; full value `APK.audio/Discovery/dante/dante:metro16` |
| `APK.audio/Discovery/trunk_sim/trunk_sim` | `SRC/src/agent.rs:721` | test value in unit test code: instance of pattern `APK.audio/Discovery/{protocol}/{deviceId}`; full value `APK.audio/Discovery/trunk_sim/trunk_sim:caster_01/record` |
| `APK.audio/Gui/Sql/Status/Vendor` | `SRC/src/agent.rs:760` | test value in unit test code: instance of pattern `APK.audio/Gui/Sql/Status/*` |
| `APK.audio/Gui/Sql/Capture/Recent` | `SRC/src/agent.rs:761` | test value in unit test code: instance of pattern `APK.audio/Gui/Sql/Capture/*` |

## Audit coverage

Line-by-line contract audit. Blank lines, punctuation-only lines, comment lines, Rust `use` lines and `#[cfg(test)]` modules were filtered out before reading; their contents are not audited.

Read: `Docker/Dockerfile`, `.github/workflows/ci.yml`, `SRC/.dockerignore`, `Cargo.toml`, `agent.toml`, `config.ini`, `schema/delta-capture.mariadb.sql`, `src/agent.rs`, `bin/sql-capture.rs`, `lib.rs`, `mariadb.rs`, `self_test.rs`.

Not read: any other test file under `SRC/`, `README.md` and other `Documentation/` pages, lock files, pictures, `.gitignore` (SQL header comments were read only in part).

The runner line references under `DISCOVERY.Engine/SRC/RUNNER/` belong to another repository. Only those lines and their neighbours were checked, not that whole source.

*Part of APK.audio. MIT Licence.*
