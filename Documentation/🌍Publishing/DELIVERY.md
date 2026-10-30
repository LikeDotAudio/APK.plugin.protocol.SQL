# Delivery — PLUGIN.SQL

| | |
|---|---|
| **Source** | this repo, https://github.com/LikeDotAudio/APK.plugin.protocol.SQL.git, submodule at `PODS/POD.THICK/PLUGINS/PLUGIN.SQL`; crate `apkaudio-sql`, a member of the `PODS/POD.THICK/DISCOVERY.Engine/SRC` workspace |
| **Built by** | `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/Dockerfile`: copies the plugin workspace, `cargo build --release -p apkaudio-sql --bin sql-capture`, stages `SRC/config.ini` as `/app/config.ini`; image `broker-sqlcapture:local`. It is **not** in the shared `apk-plugins:local` image's compose (`DISCOVERY.Engine/Docker/docker-compose.yml` does not include it) |
| **Container** | `Broker-SqlCapture`, service `sql-capture` in the broker stack's compose, `restart: unless-stopped`, after `mosquitto` is healthy, `--config /app/config.ini`, broker `mqtt` by default |
| **Writes to** | `APK_SQL_HOST` — compose default `sql-proxy:3306`, the Galera cluster of `PODS/POD.database/DATABASE.server.SQL` |
| **Live URL** | none; it serves no page. Its output is rows and retained topics |

## Test

```bash
cd PODS/POD.THICK/DISCOVERY.Engine/SRC
cargo test -p apkaudio-sql        # 29 tests: DeltaEngine, ini parsing, vendor refusal, self test — no database
```

`Documentation/🧩Manual and Artifacts/SMOKE.md` is written by `.apk.scripts/smoke.py` (checks the repo is pushed).

## Not automated

- No CI workflow in this repo; nothing runs the tests on push.
- Nothing tests against a live database; a bench run with `--env .env --seconds N` does that by hand.
- Schema changes are applied by `DATABASE:schema:SQL` scripts, not by this binary.
- Rebuilding the container after a change: `up-stack` of the broker stack (`DATABUS.Broker.MQTT`), by hand.
- Pushing and bumping the root pointer: `.apk.scripts/deploy_all.py`, by hand.
