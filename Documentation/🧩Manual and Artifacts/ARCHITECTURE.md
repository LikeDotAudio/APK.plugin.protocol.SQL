# Architecture — PLUGIN.SQL

## Use it

- In the pod it is the container `Broker-SqlCapture`, started with the broker by
  `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/docker-compose.yml`. It needs the `APK_SQL_*` variables.
- Bench run, bounded, no runner: from `PODS/POD.THICK/PLUGINS/PLUGIN.SQL/SRC` (its own workspace),
  `cargo run --bin sql-capture -- --env .env --seconds 30`.
- Watch it: retained `APK.audio/Gui/Sql/Status/*` (where it points) and `APK.audio/Gui/Sql/Capture/*`
  (counters), the Protocols window's SQL frames, and the runner's `APK.audio/System/Protocols/sql/…`.

## Inside

```
sql-capture (SRC/src/bin/sql-capture.rs)
  args → CaptureConfig::from_ini(--config)      enabled=false → exit 0
       → CaptureConfig::writer()                 vendor ≠ mariadb → exit 1, named
       → DatabaseConfig::from_env()              missing APK_SQL_* → exit 1, named
  --seconds N → run_capture_agent(..., Some(N)) and print a summary
  otherwise   → apk_plugin_runner::serve(token "sql", run_capture_agent)
                  runner: config.ini retained, Will, telemetry, selftest_run

agent::run_capture_agent (SRC/src/agent.rs)
  Writer::open → bus_session row ─┐
  MQTT subscribe topic_listen QoS0│ pump thread → mpsc
  loop: ignored()? → status_only() → DeltaEngine::observe → Delta? → pending
        pending ≥ batch_max_rows or older than batch_max_ms → flush_with_retry → Writer::flush
        every heartbeat_ms → Writer::heartbeat; retain Gui/Sql/Capture/* and sql/pub
  ends: DurationElapsed | BrokerLost | WriteFailed  → bus_session.end_reason
```

| File | Owns |
|---|---|
| `SRC/src/lib.rs` | `DeltaEngine` (hash compare, previous value, UUIDv7), `ValueType::classify`, `split_topic` |
| `SRC/src/agent.rs` | `CaptureConfig`, `WRITERS`, `NEVER_RECORDED`, `topic_matches`, the capture loop, retry |
| `SRC/src/mariadb.rs` | `DatabaseConfig::from_env`, `Writer` (session, identity, topic, delta, type rows; heartbeat) |
| `SRC/src/self_test.rs` | `Depth::Own` checks: landing spots build, config section, filter matching, topic split |
| `SRC/config.ini` | `[sql]` topics, `[database]` vendor and batching |

The schema it writes (`bus_session`, `bus_identity`, `bus_topic`, `bus_delta`, `bus_type`) is
`PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/schema/delta-capture.mariadb.sql`.
