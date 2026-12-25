# APK:plugin:SQL

**Documentation:** [Manual](Documentation/%F0%9F%A7%A9Manual%20and%20Artifacts/MANUAL.md) · [Contracts](Documentation/%F0%9F%A4%9DStandards%20and%20Protocols/CONTRACTS.md) · [Character](Documentation/%F0%9F%8F%9BPhilosophy/CHARACTER.md) · [Development ideas](Documentation/%F0%9F%92%A1Notes%20and%20Ideas/DEVELOPMENT-IDEAS.md)

SQL — the DataBus timeline delta capture: a row only when a topic value actually moved.

| | |
|---|---|
| **Recipe** | `Docker/Dockerfile` — the image recipe lives here (context `SRC/` alone, `cargo build --release --locked` against the SDK tag, `SRC/config.ini` staged at `/app/config.ini`, `ENTRYPOINT ["sql-capture"]`, tags `broker-sqlcapture:<version>` + `:local`). **No compose here, on purpose**: the one container is `Broker-SqlCapture` (service `sql-capture`) in `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/docker-compose.yml`, beside the broker — a second compose would be a second container writing the same timeline |
| **Source** | `SRC/` (this repository — https://github.com/LikeDotAudio/APK.plugin.protocol.SQL.git) — crate `apkaudio-sql`, bin `sql-capture` (`SRC/src/bin/sql-capture.rs`); `SRC/config.ini` is staged into that image as `/app/config.ini` and passed with `--config` |
| **Workspace** | its own — `SRC/Cargo.toml` carries `[workspace]` and `SRC/Cargo.lock` (PLAN-3406.01), so the image needs only `SRC/`. It takes `apk-plugin-runner` and `apkaudio-contracts` from APK.plugin.SDK by tag `sdk-v2.5`, and the committed `SRC/Cargo.lock` should record them as that git tag (at 1d038a4 it carries the path-package entries instead — DELIVERY) — it is the image's lock. In the monorepo a generated, locally excluded `SRC/.cargo/config.toml` (`.apk.scripts/plugin_standalone.py --apply`) patches them back to `DISCOVERY.Engine/SRC/RUNNER` and the contracts; cargo then rewrites the two lock entries to path packages — **do not commit that diff** (`git checkout SRC/Cargo.lock`). The orchestrator neither links nor runs it (PLAN-3316.01, 2026-09-27) |
| **Runner** | without `--seconds`, `sql-capture` runs its capture as the one agent of `apk_plugin_runner::serve`, so the runner publishes `config.ini` retained, holds the last will, ticks telemetry and answers `APK.audio/System/Protocols/sql/outgoing/selftest_run` |
| **Talks to** | the broker (`--host`, compose default `mqtt` = Storage-Broker), and the database named by `APK_SQL_HOST` — compose default `sql-proxy:3306`, the Galera cluster of `PODS/POD.database/DATABASE.server.SQL` |

Hosting is a compose fact, not a directory fact: the crate is a plugin like the others, and its one container lives with the bus. Credentials arrive as the `APK_SQL_*` variables (`HOST`, `PORT`, `DATABASE`, `USER`, `PASSWORD`; `--env FILE` loads them), never from `config.ini`, which is published retained. Was `APK:BareMetal/PLUGINS/PLUGIN:protocol:SQL`.

## Run, build, test

```bash
# From PODS/POD.THICK/PLUGINS/PLUGIN.SQL/SRC (its own workspace root):
cargo test                                       # 33 tests: DeltaEngine, config, the schema contract, self test — no database
# The image, from SRC/ alone (what CI and the broker stack build):
# (BuildKit + the apk_deps_token secret for private LIB.MQTT — see Docker/Dockerfile)
cargo run --bin sql-capture -- --help
# A bounded bench run against a real database (prints a summary, no runner):
cargo run --bin sql-capture -- --env .env --seconds 30
```

| Flag | Default | What |
|---|---|---|
| `--host`, `--port` | `$MQTT_HOST` / `$MQTT_PORT`, else `127.0.0.1:1883` | broker to capture |
| `--seconds N` | forever, under the runner | bench run, then a summary |
| `--bus NAME` | `local` | label recorded on every row |
| `--config PATH` | the crate's own `config.ini` (a build-stage path; the container passes `/app/config.ini`) | |
| `--env PATH` | | loads `APK_SQL_*` from a file |

A missing credential is named and the process exits 1 (`DatabaseConfig::from_env`).

## Config (`SRC/config.ini`)

| Key | Read by | What |
|---|---|---|
| `[sql] enabled` | `CaptureConfig::from_ini` | `false` exits 0 doing nothing |
| `[sql] topic` | `apk-plugin-runner` (`module_topic`) | where the config, status and self test live |
| `[sql] topic_listen` | `CaptureConfig::from_ini` | subscription, default `APK.audio/#` |
| `[sql] topic_ignore` | `CaptureConfig::from_ini` | never recorded, on top of `NEVER_RECORDED` in `SRC/src/agent.rs` |
| `[sql] topic_publish` | `CaptureConfig::from_ini` | retained counters JSON |
| `[database] vendor` | `CaptureConfig::from_ini` | must be `mariadb`, the only writer (`SRC/src/mariadb.rs`); any other value stops `sql-capture` at start by name (`CaptureConfig::writer`) |
| `[database] batch_max_rows`, `batch_max_ms`, `heartbeat_ms` | `CaptureConfig::from_ini` | batching and session heartbeat |
| `[database] host`, `port`, `database` | **nothing** | the connection comes from `APK_SQL_*` |

## On the bus

| Topic | Kept? | What |
|---|---|---|
| `APK.audio/#` (minus the ignore list) | — | subscribed |
| `APK.audio/Gui/Sql/Status/{Vendor,Host,Port,Database,Connected,SessionGuid,Enable}` (`gui_sql_status`) | retained | where the capture is pointed (from the environment) |
| `APK.audio/Gui/Sql/Capture/{Observed,Written,Suppressed,TopicsHeld,PendingBatch,LastWriteAt,Recent}` (`gui_sql_capture`) | retained | live counters for the Protocols window |
| `APK.audio/System/Protocols/sql/pub` | retained | the counters as one JSON |
| `APK.audio/System/Protocols/sql/config`, `/incoming/…`, `/outgoing/selftest[_run]` | per the runner | `apk-plugin-runner` |

Meters (`APK.audio/Gui/Live/#`), every protocol's `Device/#` and `Scan/#`, and `APK.audio/System/Gui/Discovered/#`
are refused in code (`NEVER_RECORDED`), whatever `topic_ignore` says.

## When something goes wrong

- A write the database refuses is retried for 60 s (`WRITE_RETRY_WINDOW`, sized to a Galera failover measured
  at 9 s); past that the capture ends `write-failed`.
- The broker connection ending ends the capture `broker-lost`.
- Under the runner, either ending is a return; the runner exits non-zero and `restart: unless-stopped` restarts
  the container. A killed capture leaves a session with no `ended_at` and a heartbeat that stops, so a gap reads
  as "we were not watching", not "the bench was quiet" (`heartbeat_ms`).

## Philosophy

- **Rows grow with change, not traffic.** A republished identical payload costs one hash comparison and no write
  (`SRC/src/lib.rs`, `DeltaEngine`).
- **The engine is pure.** `DeltaEngine` holds no connection and does no IO, so it is tested exhaustively without
  a database (`SRC/src/lib.rs` tests).
- **Identity is minted here, not by the database** — a GUID (UUID v7), so the same delta in every mirror carries
  the same id (`SRC/src/lib.rs`).
- **Do not record yourself, and do not record what is derived.** Its own status trees, every `APK.audio/+/monitor/in` mirror (the convention: an agent's copy of other traffic),
  Discovered tables and the census are ignored; meters and device/scan trees are refused in code
  (`SRC/config.ini` `topic_ignore`, `NEVER_RECORDED`).
- **No secret in anything published.** `config.ini` is retained on the bus, so credentials are environment only
  (`DatabaseConfig::from_env`, `SRC/src/bin/sql-capture.rs`).
- **A missing credential is named, not guessed** (`sql-capture.rs`).
- **Declare a key only where a named function loads it.** `topic_listen` / `topic_ignore` / `topic_publish` are
  declared because `CaptureConfig::from_ini` reads them (`SRC/config.ini`, `SRC/src/agent.rs`). The `[database]`
  `host`, `port` and `database` keys break this rule today: nothing reads them.
- **One container writes the timeline.** No `Docker/` here, so there is never a second capture.

## Wiki

The depth — principles, architecture, delivery, smoke results — is in the wiki: [Documentation/README.md](Documentation/README.md).

## Plans

Plans live only in `Documentation/🛣Roadmap/roadmap.htm` at the root of APK.audio.

---

*© 2026 — Written & Maintained by Anthony P. Kuzub. MIT Licence.*

<!-- wiki:smoke -->
**Smoke test** — ✅ PASS 1/1 since 2026-10-30 12:51 EDT — [results](Documentation/%F0%9F%A7%A9Manual%20and%20Artifacts/SMOKE.md)
<!-- /wiki:smoke -->
