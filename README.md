# APK:plugin:SQL

SQL — the DataBus timeline delta capture: a row only when a topic value actually moved.

| | |
|---|---|
| **Recipe** | no `Docker/` here: the container is `Broker-SqlCapture`, built by `POD:databus/DATABUS:Broker:MQTT/Docker/Dockerfile` and run beside the broker it records |
| **Source** | `SRC/` (this repository — https://github.com/LikeDotAudio/APK.plugin.protocol.SQL.git) — `apkaudio-sql`, bin `sql-capture`; `SRC/config.ini` is staged into that image as `/app/config.ini` |
| **Workspace** | `APK:plugins:Build/SRC/Cargo.toml`; the orchestrator also depends on it by path |
| **Talks to** | the broker, and `sql-proxy:3306` — `POD:database/DATABASE:cluster:SQL` |

Hosting is a compose fact, not a directory fact: the crate is a plugin like the others, and its one container lives with the bus. Credentials arrive as the six `APK_SQL_*` variables, never from `config.ini`, which is published retained. Was `APK:BareMetal/PLUGINS/PLUGIN:protocol:SQL`.

---

*© 2026 — Written & Maintained by Anthony P. Kuzub. MIT Licence.*
