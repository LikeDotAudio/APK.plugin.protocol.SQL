# PLUGIN.SQL operator manual

← [Manual and Artifacts](INDEX.md) · [Wiki home](../README.md) · [Repo README](../../README.md)

This manual is in ASD-STE100 Simplified Technical English.

## Purpose

This plugin records when the value of an MQTT topic changes. It writes one row for each change to a MariaDB database. A repeated equal value writes no row.

## Before you start

- The broker must run.
- The database must have the delta-capture schema.
- Set `APK_SQL_HOST`, `APK_SQL_PORT`, `APK_SQL_DATABASE`, `APK_SQL_USER` and `APK_SQL_PASSWORD`.

CAUTION: Put the database password in the environment only. The plugin publishes `config.ini` on the bus.

## Start the plugin

The container is `Broker-SqlCapture`. The broker stack starts it.

1. Set the `APK_SQL_*` variables.
2. Start the stack in `PODS/POD.databus/DATABUS.Broker.MQTT/Docker/`.

## Make a test run

1. Go to `PODS/POD.THICK/PLUGINS/PLUGIN.SQL/SRC`.
2. Run for 30 seconds:

```sh
cargo run --bin sql-capture -- --env .env --seconds 30
```

3. Read the summary.

## Screen description

The counters show on the bus in `APK.audio/Gui/Sql/Capture/*`, and the Protocols window draws them.

![Tables and views of the vendored schema](../%F0%9F%93%B8Shots/schema.png)

The picture shows the output of `grep` on the vendored schema.

## Operate

1. Read `Gui/Sql/Status/Connected`.
2. Read `Gui/Sql/Capture/Written` and `Suppressed`.
3. Query the view `bus_now` for the present value of each topic.
4. Query `bus_delta` for the history.

## Troubleshooting

| Problem | Cause | Action |
|---|---|---|
| The program exits with a variable name | A credential is missing | Set that variable |
| The program exits at start with a vendor name | Only `mariadb` has a writer | Set `vendor = mariadb` |
| The capture ends `write-failed` | The database refused writes for 60 seconds | Check the database |
| The capture ends `broker-lost` | The broker connection ended | Check the broker |
| A session has no `ended_at` | The process was killed | The heartbeat shows the gap |

## Limits

- The plugin does not record meters, device trees, scan trees or its own status.
- The plugin records only the status of a discovery document.
- The plugin records on the bus that `--bus` names.

*Part of APK.audio. MIT Licence.*
