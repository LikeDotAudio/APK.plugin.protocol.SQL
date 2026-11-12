# Delivery — PLUGIN.SQL

| | |
|---|---|
| **Source** | this repo, https://github.com/LikeDotAudio/APK.plugin.protocol.SQL.git, submodule at `PODS/POD.THICK/PLUGINS/PLUGIN.SQL`; crate `apkaudio-sql`, the root of its own workspace (`SRC/Cargo.toml` `[workspace]`, `SRC/Cargo.lock`; PLAN-3406.01) — it takes `apk-plugin-runner` and `apkaudio-contracts` from APK.plugin.SDK (`sdk-v0.9`; `SRC/Cargo.lock` records them by that git tag, which the sql-capture image builds `--locked` against), patched back to `DISCOVERY.Engine/SRC/RUNNER` and the contracts inside the monorepo |
| **Built by** | this repo's `Docker/Dockerfile`, context `SRC/` alone: `cargo build --release --locked --bin sql-capture` against the SDK tag, stages `SRC/config.ini` as `/app/config.ini`, `ENTRYPOINT ["sql-capture"]`; image `broker-sqlcapture:0.1.0` + `:local`. (The broker stack's compose switches its `sql-capture.build` to it — handoff to DATABUS.Broker.MQTT; until then its own Dockerfile still builds this SRC/.) It is **not** in the shared `apk-plugins:local` image's compose (`DISCOVERY.Engine/Docker/docker-compose.yml` does not include it) |
| **Container** | `Broker-SqlCapture`, service `sql-capture` in the broker stack's compose, `restart: unless-stopped`, after `mosquitto` is healthy, `--config /app/config.ini`, broker `mqtt` by default |
| **Writes to** | `APK_SQL_HOST` — compose default `sql-proxy:3306`, the Galera cluster of `PODS/POD.database/DATABASE.server.SQL` |
| **Live URL** | none; it serves no page. Its output is rows and retained topics |

## Test

```bash
cd PODS/POD.THICK/PLUGINS/PLUGIN.SQL/SRC
cargo test                        # 33 tests: DeltaEngine, ini parsing, vendor refusal, schema contract, self test — no database
docker build -f ../Docker/Dockerfile .   # the image
```

`Documentation/🧩Manual and Artifacts/SMOKE.md` is written by `.apk.scripts/smoke.py` (checks the repo is pushed).

## Not automated

- CI: `.github/workflows/ci.yml` calls the SDK's `plugin-ci.yml@sdk-v0.9` (standalone `cargo test` against the tag).
- Nothing tests against a live database; a bench run with `--env .env --seconds N` does that by hand.
- Schema changes are applied by `DATABASE.schema.SQL` scripts, not by this binary.
- Rebuilding the container after a change: `up-stack` of the broker stack (`DATABUS.Broker.MQTT`), by hand.
- Pushing and bumping the root pointer: `.apk.scripts/deploy_all.py`, by hand.

## Delivered 2026-10-31: portable file names (no `:` `|` or case twins)

- The monorepo now checks out on Windows and macOS: no tracked name holds `<>:"|?*`, a trailing dot or space, a device name or a case-only twin. Colon folders became dot folders (the POD.x convention).
- The schema now lives at NODE.BareMetal `SRC/Core/DATABASE.schema.SQL/`; the `mariadb.rs` contract test's path join, `config.ini` and the docs follow.
- Verified: `cargo test` in `SRC/` (33 passed).

## Delivered from the 2026-10-30 audit

- **Schema contract test** — every column `src/mariadb.rs` writes is declared once (`SESSION_INSERT`, `SESSION_UPDATE`, `IDENTITY_INSERT`, `TOPIC_INSERT`, `DELTA_INSERT`, `TYPE_INSERT`, walked by `WRITTEN`) and the SQL is built from those lists; `every_column_written_exists_in_the_schema` checks them against the mariadb DDL, vendored read-only at `SRC/schema/delta-capture.mariadb.sql` (owner NODE.BareMetal `DATABASE.schema.SQL`), and `the_vendored_schema_is_the_owners` fails in the monorepo when the copy drifts. Runs in `cargo test` and so in plugin CI. Verified: 33 pass (monorepo), 33 pass in a standalone copy against `sdk-v0.5`.
- **`mysql::Error` behind the writer** — `mariadb::DbError` (+ `DbResult`); every public `Writer` call returns it and `agent.rs` `flush_with_retry` names `DbError`, not the vendor crate.
- **Mirror convention instead of naming komand** — `topic_ignore` lists `APK.audio/+/monitor/in` (and the built-in default carries `MIRROR_IN`): any agent's copy of other traffic at `APK.audio/{Agent}/monitor/in` is not recorded; `monitor/out` is. This also fixes a live miss: AUDIO.komand moved its mirror to the contract's `komand_monitor("in")` = `APK.audio/Komand/monitor/in`, which the old literal `…/System/Protocols/komand/monitor/in` no longer ignored. Test `the_shipped_ini_ignores_every_monitor_mirror` builds both komand topics from the contract.
- **Own the sql-capture image** (W06 handoff) — `Docker/Dockerfile`, context `SRC/` alone, `--locked` against `sdk-v0.5`; `SRC/Cargo.lock` regenerated so `apk-plugin-runner`/`apkaudio-contracts` are `git+…?tag=sdk-v0.5#f887018`; `SRC/.dockerignore`. Verified with `docker build -f Docker/Dockerfile SRC`. Part of the DataBus broker app (container `Broker-SqlCapture`); the broker compose switching to it is DATABUS.Broker.MQTT's change (handoff filed).
- **CI pinned** — `.github/workflows/ci.yml` → `plugin-ci.yml@sdk-v0.5`.
- **Gui/Sql topics in one place** (partial) — the 15 `APK.audio/Gui/Sql/…` literals are now `gui_sql_status`/`gui_sql_capture`/`gui_sql_wildcard` in `agent.rs`, the same names and output as contracts 0.2.0's builders; the switch to `apkaudio_contracts::topics` waits on the next SDK tag (see the audit).
- **RP-09 tick each capture turn / RP-07 discovery filter from the contract** (from the SDK/contracts audit) — already delivered by commit 5f9d736; nothing further.
- **Timeline schema versioned** — NODE.BareMetal b510073 added `bus_session.schema_version`; `SRC/schema/` re-vendored, `SESSION_INSERT` names the column and the writer stamps `mariadb::SCHEMA_VERSION` (1). The schema contract test requires it. Verified: 33 tests pass.
- **Topic matcher from LIB.MQTT** — `apkaudio-mqtt = { git = …, tag = "mqtt-v0.2.0" }`; the private `topic_matches` is gone (`pub use apkaudio_mqtt::topic_matches`), and every `topic_ignore` entry is validated once with `TopicFilter::new` (a refused filter is said and dropped).
- **Gui/Sql builders from contracts** — `gui_sql_status`/`gui_sql_capture`/`gui_sql_wildcard` are `apkaudio_contracts::topics`' (contracts 0.2.0 via `sdk-v0.6`).
- **Image fetches the private sibling by secret** — `Docker/Dockerfile` takes `APK_DEPS_TOKEN` as a BuildKit secret (`apk_deps_token`, never a build arg; not in the image history — checked), so the broker compose must declare `build.secrets` (handoff). `Cargo.lock` is git-sourced at `sdk-v0.6` + `mqtt-v0.2.0`.

Verified (repin wave): `cargo test` in the monorepo (33) and in a standalone copy against the tags (33); `docker compose build` of the image with the secret succeeds and `sql-capture --help` runs.
- **SDK repinned to `sdk-v0.7`** (1d038a4) — `SRC/Cargo.toml` and `plugin-ci.yml` both at `sdk-v0.7`, the tag that ships `docker/plugin-volumes.yml`. Verified 2026-10-31: `git archive HEAD:SRC` alone, `cargo test` against GitHub — 33 pass. The same commit had committed the monorepo lock diff (the SDK `source` lines dropped), so `--locked` failed outside the monorepo; fixed in 59950eb — `SRC/Cargo.lock` records `git+…?tag=sdk-v0.7#017faf3d` again, and `cargo check --locked --bin sql-capture` passes on a `git archive HEAD:SRC` copy (2026-10-31). `apkaudio-contracts` is in the lock twice (sdk-v0.7 direct, sdk-v0.6 through `apkaudio-mqtt` `mqtt-v0.2.0`) until LIB.MQTT releases on sdk-v0.7.
- **SDK `sdk-v0.9`** (PLAN-3432.01) — `SRC/Cargo.toml` takes the SDK at `tag = "sdk-v0.9"`; `.github/workflows/ci.yml` calls `plugin-ci.yml@sdk-v0.9`; LIB.MQTT at `mqtt-v0.3.0` (each released on `sdk-v0.9`); `SRC/Cargo.lock` re-resolved minimally against GitHub. Verified 2026-10-31: the tree alone (`git archive`, no `.cargo` patch) against GitHub, `cargo test --workspace --locked` in `SRC` — 33 pass; one `apkaudio-contracts` in the lock.

## Delivered 2026-11-11 – 2026-11-12

From this repository's own commits (the commit message is the record):

- pin sdk-v2.4 and the providers re-released on it (ROAD-3731: contracts 2.4.0 published) (`0acf06b`)
- ROAD-3731: error/warn prints go through apk_plugin_runner::elog! (13 lines) so they reach System/Log/<token>/<level> (`a4c542e`)
- Cargo.lock: refresh after local build (sdk-v2.4) (`46d123c`)

## Releases
- **Released `2.0.0`, tag `v2.0.0`** (2026-11-01, ROAD-3452, the owner's V2) — on `sdk-v2.0` (contracts 2.0.0); every manifest says 2.0.0; GitHub release `v2.0.0`.
