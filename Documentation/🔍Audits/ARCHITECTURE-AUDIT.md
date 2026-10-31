# 🔍 Architecture audit — PLUGIN.SQL (2026-10-30)

Audited against the APK.audio multi-repo architecture standard: coupling, boundaries, duplication, contracts.
← [Audits](INDEX.md) · Improvements: [🛣Roadmap/IMPROVEMENTS.md](../%F0%9F%9B%A3Roadmap/IMPROVEMENTS.md)

## Bounded context
The DataBus timeline delta capture: subscribes to `APK.audio/#`, writes a row only when a topic's value actually changed (`bus_session`, `bus_identity`, `bus_topic`, `bus_type`, `bus_delta`) into MariaDB/Galera; run as `Broker-SqlCapture` beside the broker. Rust 2024, crate `apkaudio-sql`, bin `sql-capture`, ~2.2 k lines, 29 tests (passing 2026-10-30). Sampled: `SRC/Cargo.toml`, `SRC/config.ini`, `SRC/src/lib.rs` (DeltaEngine), `SRC/src/agent.rs`, `SRC/src/mariadb.rs`, `SRC/src/self_test.rs`, `.github/workflows/ci.yml`, README.

## Context map
| Talks to | How (topic / endpoint / file / import) | Relationship |
|---|---|---|
| APK.plugin.SDK (`apkaudio-contracts`, `apk-plugin-runner`) | Cargo git deps `tag = "sdk-v0.5"`; patched to local paths in the monorepo by a generated `.cargo/config.toml` | Shared Kernel, versioned |
| Every bus publisher | sub `APK.audio/#` minus `topic_ignore` and `NEVER_RECORDED` | Conformist (records whatever is published) |
| Protocols window (OS DataBus ledger, `bus-ledger.js`) | retained `APK.audio/Gui/Sql/Status/*`, `…/Capture/*`, `APK.audio/System/Protocols/sql/{config,pub}` | Published Language |
| DATABASE.server.SQL (Galera, `sql-proxy:3306`) | `mysql` crate, `APK_SQL_*` env | Customer of the DB service |
| DATABASE:schema:SQL (`NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/schema/`) | tables the `INSERT`s in `mariadb.rs` target; schema owned there, vendored read-only at `SRC/schema/` and checked by `cargo test` | Shared database (schema in another repo), contract-tested |
| DATABUS.Broker.MQTT | its compose runs the container; the image recipe is this repo's `Docker/Dockerfile` (context `SRC/`) once that compose switches (handoff) | Hosted by (run) |
| Any mirroring agent (AUDIO.komand today) | `topic_ignore` `APK.audio/+/monitor/in` — a convention, no agent named | Published Language |

## Scorecard
| Category | Score (0–3) | Finding |
|---|---|---|
| Coupling & Cohesion | 3 | SDK by git tag, own workspace, own image recipe from `SRC/` alone; the schema is owned elsewhere but every written column is contract-tested against a vendored copy; mirrors are ignored by convention. |
| Boundary Integrity | 3 | DeltaEngine pure, writer isolated in `mariadb.rs` behind `DbError`; credentials never in retained config. |
| Duplication Control | 2 | Gui/Sql topics built in one place, but locally until the next SDK tag carries contracts' builders; `topic_matches` is a private copy until LIB.MQTT is pushed. |
| Testing & Contracts | 3 | Plugin CI pinned to `@sdk-v0.5`; INSERT columns checked against the DDL; mirror convention built from the contract. |
| Change management | 2 | SDK pinned `sdk-v0.5`, `--locked` image; the timeline schema is still unversioned (DDL change filed with its owner). |
Score key: 3 meets the standard · 2 minor gaps · 1 significant gaps · 0 absent / violated.

## Findings
1. **Good — standalone, versioned SDK.** [`SRC/Cargo.toml`](../../SRC/Cargo.toml) takes `apkaudio-contracts` and `apk-plugin-runner` from APK.plugin.SDK at `sdk-v0.5`, own workspace and lockfile (PLAN-3406.01), and its own image recipe [`Docker/Dockerfile`](../../Docker/Dockerfile) built from `SRC/` alone.
2. **Good — pure engine.** `DeltaEngine` in [`SRC/src/lib.rs`](../../SRC/src/lib.rs) holds no connection; GUIDs (UUID v7) minted here so every mirror shares ids.
3. **Good — secrets kept off the bus.** [`SRC/config.ini`](../../SRC/config.ini) explicitly removes host/port/database (published retained) in favour of `APK_SQL_*` env; unsupported `vendor` stops the process by name.
4. **Own status topics not yet from the contracts crate.** The `APK.audio/Gui/Sql/…` tree is built by `gui_sql_status`/`gui_sql_capture`/`gui_sql_wildcard` in `SRC/src/agent.rs` (one place). contracts 0.2.0 has the same builders, but the SDK tag this crate and its image build from (`sdk-v0.5`) does not. **Waiting on owner: publish the next SDK tag; then pin it and replace the three local fns with `use apkaudio_contracts::topics::{gui_sql_status, gui_sql_capture, gui_sql_wildcard}`.**
5. **Private topic matcher.** `topic_matches` in `SRC/src/agent.rs` duplicates LIB.MQTT's §4.7 matcher. **Waiting on foundation W03 LIB.MQTT push** (a git dep needs LIB.MQTT pushed by the owner; then `use apkaudio_mqtt::topic_matches` and validate `capture_ignore` with `TopicFilter::new`).
6. **Timeline schema unversioned.** No `schema_version` in `bus_session`; the DDL is NODE.BareMetal's. **Waiting on NODE.BareMetal (handoff filed)**: add the column; then this writer stamps `SCHEMA_VERSION` in `SESSION_INSERT` (the schema test will require it).
7. **Smoke page present** — [SMOKE.md](../%F0%9F%A7%A9Manual%20and%20Artifacts/SMOKE.md).

Delivered findings are recorded in [🌍Publishing/DELIVERY.md](../%F0%9F%8C%8DPublishing/DELIVERY.md).
