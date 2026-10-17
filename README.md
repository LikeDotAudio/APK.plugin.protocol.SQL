# APK:plugin:SQL

SQL — the DataBus timeline delta capture: a row only when a topic value actually moved.

| | |
|---|---|
| **Recipe** | **no `Docker/` here, on purpose**: the container is `Broker-SqlCapture`, built by `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/Dockerfile` (from this `SRC/`) and run beside the broker it records — a second `Docker/` here would be a second container writing the same timeline |
| **Source** | `SRC/` (this repository — https://github.com/LikeDotAudio/APK.plugin.protocol.SQL.git) — `apkaudio-sql`, bin `sql-capture`; `SRC/config.ini` is staged into that image as `/app/config.ini` |
| **Workspace** | `PODS/POD.THICK/DISCOVERY.Engine/SRC/Cargo.toml`; the orchestrator neither links nor runs it (PLAN-3316.01, 2026-09-27). Its self test is `cargo test -p apkaudio-sql` only: `sql-capture` is not on `apk-plugin-runner`, so nothing answers `…/sql/outgoing/selftest_run` on the bus until it is |
| **Talks to** | the broker, and `sql-proxy:3306` — `PODS/POD.database/DATABASE.server.SQL` (the Galera cluster behind SQL-Proxy) |

Hosting is a compose fact, not a directory fact: the crate is a plugin like the others, and its one container lives with the bus. Credentials arrive as the six `APK_SQL_*` variables, never from `config.ini`, which is published retained. Was `APK:BareMetal/PLUGINS/PLUGIN:protocol:SQL`.

---

*© 2026 — Written & Maintained by Anthony P. Kuzub. MIT Licence.*
