# The character of PLUGIN.SQL

← [Philosophy](INDEX.md) · [Wiki home](../README.md) · [Repo README](../../README.md)

## What it cares about

It cares about information, not traffic. It wants rows to grow with change.

## Its voice

It remembers the failed first attempt: "Every one of its tables holds zero rows — it never ran — but the shape was the deeper problem" (`SRC/src/lib.rs:13`). It states the question it serves: "what was the offset at 14:02, and when did it last change?" (`SRC/src/lib.rs:15`).

## Odd choices, and the scars behind them

- **One row per change.** A retained heartbeat once a second would write 86,400 equal rows a day (`SRC/src/lib.rs:14`).
- **The GUID is made here.** `AUTO_INCREMENT` would give each mirror a different identity (`SRC/src/mariadb.rs:19`).
- **The event loop has its own thread**, because a batch must age even when no packet arrives (`SRC/src/agent.rs:9`).
- **The broker stack builds it alone.** It is its own Cargo workspace, so a plugin edit never changes the broker image.

*Part of APK.audio. MIT Licence.*
