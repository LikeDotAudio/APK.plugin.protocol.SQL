# 🛣 Improvements — PLUGIN.SQL (from the 2026-10-30 architecture audit)

What this repo should change to meet the standard, most valuable first. Source: [🔍Audits/ARCHITECTURE-AUDIT.md](../%F0%9F%94%8DAudits/ARCHITECTURE-AUDIT.md).
← [Roadmap](INDEX.md)

| # | Improvement | Category | Effort (S/M/L) | Evidence |
|---|---|---|---|---|
| 1 | Version the timeline schema (a `schema_version` column in `bus_session`) so readers and this writer can stage upgrades. **Waiting on NODE.BareMetal (handoff filed)** — the DDL is theirs; this writer then adds it to `SESSION_INSERT`. | Change management | S | `SRC/src/mariadb.rs` `SESSION_INSERT` |
| 2 | Take the `Gui/Sql` builders from `apkaudio_contracts::topics` (they are in contracts 0.2.0). **Waiting on owner: next SDK tag** — the local fns have the same names. | Duplication Control | S | `SRC/src/agent.rs` `gui_sql_status` |
| 3 | Replace the private `topic_matches` with `apkaudio_mqtt::topic_matches`. **Waiting on foundation W03 LIB.MQTT push.** | Duplication Control | S | `SRC/src/agent.rs` `topic_matches` |

Delivered items: see [🌍Publishing/DELIVERY.md](../%F0%9F%8C%8DPublishing/DELIVERY.md).
