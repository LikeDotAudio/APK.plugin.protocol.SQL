// Part of the APK.audio project — http://APK.audio — made by Anthony Kuzub
// MIT Licence. Free, for everyone, for ever. Full text in LICENSE at the root.
//! The live capture — the layer that connects the bus to the tables.
//!
//! [`crate::DeltaEngine`] decides what changed and [`crate::mariadb::Writer`]
//! stores it; this subscribes, filters, batches and beats the session. It is the
//! only place where the two meet.
//!
//! # Why the event loop runs on its own thread
//!
//! Writes are batched by size **or by age**, whichever comes first, and age is
//! the half that matters: without it the last few deltas before a quiet period
//! sit unwritten indefinitely, and the capture appears to be missing exactly the
//! change that preceded the silence. `Connection::iter()` blocks until the next
//! packet, so a loop built on it alone cannot notice that a batch has aged. The
//! event loop therefore drains into a channel and the capture loop waits on
//! `recv_timeout`, which wakes for a message *or* for the deadline.

use std::collections::HashMap;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use apk_plugin_runner::session::{self, Session};

use crate::mariadb::{now_us, DatabaseConfig, DbError, Writer};
use crate::{Delta, DeltaEngine};

/// What `config.ini` says. Never credentials — the orchestrator publishes that
/// file **retained** to `APK.audio/System/Protocols/sql/config`, so anything in
/// it is readable by anything that can subscribe to the broker.
#[derive(Debug, Clone)]
pub struct CaptureConfig {
    pub enabled: bool,
    /// The subscription. A wildcard here does not mean a row per message: an
    /// unchanged republish costs one hash comparison and no write.
    pub capture: String,
    pub capture_ignore: Vec<String>,
    pub topic_publish: String,
    pub vendor: String,
    pub batch_max_rows: usize,
    pub batch_max_ms: u64,
    pub heartbeat_ms: u64,
}

impl Default for CaptureConfig {
    fn default() -> Self {
        CaptureConfig {
            enabled: true,
            capture: "APK.audio/#".to_string(),
            capture_ignore: vec![
                "APK.audio/System/Protocols/sql/#".to_string(),
                gui_sql_wildcard(),
                "$SYS/#".to_string(),
                MIRROR_IN.to_string(),
            ],
            topic_publish: "APK.audio/System/Protocols/sql/pub".to_string(),
            vendor: "mariadb".to_string(),
            batch_max_rows: 500,
            batch_max_ms: 1000,
            heartbeat_ms: 5000,
        }
    }
}

impl CaptureConfig {
    /// Parse `Protocol-sql/config.ini`. Anything absent keeps its default, so a
    /// truncated or partly-hand-edited file degrades to the shipped behaviour
    /// rather than to a capture that silently records nothing.
    pub fn from_ini(path: &std::path::Path) -> CaptureConfig {
        let mut cfg = CaptureConfig::default();
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(_) => return cfg,
        };
        let mut section = String::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                section = line[1..line.len() - 1].to_ascii_lowercase();
                continue;
            }
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_string());
            match (section.as_str(), k.as_str()) {
                ("sql", "enabled") => cfg.enabled = v.eq_ignore_ascii_case("true"),
                // `topic_listen` / `topic_ignore`, not `capture` / `capture_ignore`.
                //
                // These two keys were always the honest declaration of what this
                // agent subscribes to -- loaded HERE, used at the `subscribe`
                // below -- but they were spelled in this crate's private
                // vocabulary, and the shell reads the bus's. `bus-ledger.js`
                // lifts `topic_listen` off the retained `<topic>/config` payload
                // and `bus-street.js` draws it as the far kerb: which agent a
                // message in flight is aimed at.
                //
                // So the far kerb was empty for eighteen agents (PLAN-304.01),
                // and this crate -- the one crate in the workspace that both
                // subscribes AND loads its filter from config -- was declaring
                // it under a name nothing on the far side looked for. Renaming
                // the KEY is the whole fix: the value, the reader and the
                // subscribe are unchanged, and the struct fields keep the names
                // that describe what they do inside the capture.
                //
                // This does NOT reopen `a7117150`, which removed `topic_listen`
                // from 14 crates that declared it while linking no MQTT client.
                // The workspace Cargo.toml states the rule that sweep left
                // behind -- declare a key only where a named function loads it,
                // and name that function beside the key. `from_ini` is that
                // function, and this is the arm.
                ("sql", "topic_listen") => cfg.capture = v,
                ("sql", "topic_ignore") => {
                    cfg.capture_ignore = v
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        // A filter MQTT would refuse matches nothing; say so
                        // once at load instead of ignoring nothing quietly.
                        .filter(|f| match apkaudio_mqtt::TopicFilter::new(f) {
                            Ok(_) => true,
                            Err(e) => {
                                apk_plugin_runner::elog!(error, "🛑 [SQL] topic_ignore entry `{f}` is not an MQTT filter ({e:?}) — dropped");
                                false
                            }
                        })
                        .collect()
                }
                ("sql", "topic_publish") => cfg.topic_publish = v,
                ("database", "vendor") => cfg.vendor = v,
                ("database", "batch_max_rows") => {
                    if let Ok(n) = v.parse() {
                        cfg.batch_max_rows = n
                    }
                }
                ("database", "batch_max_ms") => {
                    if let Ok(n) = v.parse() {
                        cfg.batch_max_ms = n
                    }
                }
                ("database", "heartbeat_ms") => {
                    if let Ok(n) = v.parse() {
                        cfg.heartbeat_ms = n
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    /// The vendor, if this crate can write to it — otherwise why not, by name.
    ///
    /// `vendor` is retained at `APK.audio/Gui/Sql/Status/Vendor` and stamped on
    /// the session row, so a value the writer cannot honour would tell the
    /// Protocols window a mirror is being fed that is not (LOOSE-sql-config).
    /// The writer is `mariadb.rs` and nothing else; a second vendor joins
    /// [`WRITERS`] in the same change that adds its writer.
    pub fn writer(&self) -> Result<&str, String> {
        let v = self.vendor.to_ascii_lowercase();
        WRITERS
            .iter()
            .copied()
            .find(|w| *w == v)
            .ok_or_else(|| {
                format!(
                    "[database] vendor = {} has no writer in this crate — it writes only: {}",
                    self.vendor,
                    WRITERS.join(", ")
                )
            })
    }

    fn ignored(&self, topic: &str) -> bool {
        NEVER_RECORDED.iter().any(|f| topic_matches(f, topic))
            || self.capture_ignore.iter().any(|f| topic_matches(f, topic))
    }
}

/// The vendors this crate has a writer for. `src/mariadb.rs` (the `mysql`
/// crate) is the only one; DATABASE.schema.SQL/schema also holds mssql and
/// postgres schemas, which have no writer here.
pub const WRITERS: &[&str] = &["mariadb"];

/// How long a batch is retried before the capture gives up and exits.
///
/// Sized to a Galera failover, not to a network blip: behind SQL-Proxy, a
/// killed writer node took 9 s to be evicted and replaced (measured
/// 2026-09-17). A minute covers that several times over; past it, the database
/// is not failing over, it is gone, and exiting with `WriteFailed` is honest.
pub const WRITE_RETRY_WINDOW: Duration = Duration::from_secs(60);

/// Write a batch, reconnecting and retrying the SAME batch until it lands or
/// [`WRITE_RETRY_WINDOW`] runs out.
///
/// Each retry first asks whether the previous attempt in fact committed — a
/// connection can die between the server's COMMIT and the client reading its
/// OK — so a batch is never written twice and never dropped.
fn flush_with_retry(writer: &mut Writer, pending: &[Delta]) -> Result<u64, DbError> {
    let started = Instant::now();
    let mut backoff = Duration::from_millis(250);
    let mut last_err = match writer.flush(pending) {
        Ok(n) => return Ok(n),
        Err(e) => e,
    };
    while started.elapsed() < WRITE_RETRY_WINDOW {
        apk_plugin_runner::elog!(warn, "⚠️  [SQL] write failed ({last_err}) — reconnecting, batch of {} held", pending.len());
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_secs(5));
        if let Err(e) = writer.reconnect() {
            last_err = e;
            continue;
        }
        match writer.batch_committed(pending) {
            Ok(true) => {
                eprintln!("✅ [SQL] the failed attempt had committed — not writing it twice");
                return Ok(pending.iter().filter(|d| !d.segments.is_empty()).count() as u64);
            }
            Ok(false) => {}
            Err(e) => {
                last_err = e;
                continue;
            }
        }
        match writer.flush(pending) {
            Ok(n) => {
                eprintln!("✅ [SQL] reconnected after {:?}; batch written, session unbroken", started.elapsed());
                return Ok(n);
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

/// Topics that are NEVER written to SQL, whatever `topic_ignore` says.
///
/// `APK.audio/Gui/Live` is the bus's EPHEMERAL root: `mixer-live-bus.js` puts
/// the desk's meters there at 20 Hz, non-retained, precisely because a reading
/// is true for one frame and is not a setting. Recorded, it was 75% of the
/// timeline — 175 rows/s, ~15 M rows a day of `Meter -5.9 → -9.3` — and every
/// replica of the database would carry it three times.
///
/// A CONSTANT, NOT AN INI DEFAULT. `topic_ignore` REPLACES the defaults when it
/// is present, so a hand-edited ini that drops a line would quietly start
/// recording meters again. Meters go on the bus live; they never go in the
/// database, and that is decided here.
///
/// DISCOVERY IS STATUS ONLY (owner's rule, 2026-09-17). What a hunter found —
/// the per-protocol `Device` trees, a scan's working state, the rendered
/// Discovered tables — is live bus information and never enters the database.
/// The one discovery record SQL keeps is the presence status under
/// `APK.audio/Discovery/#`, and [`status_only`] cuts that down to
/// [`DISCOVERY_STATUS_KEYS`] before it is stored. Here rather than in the ini
/// for the meters' reason: an ini that drops a line must not start storing it.
///
/// `…/Discovery/{protocol}/{deviceId}/verified` (contracts 0.4.0, ROAD-3437) is
/// the agent's PROOF that it re-verified a thing, restated every restatement
/// period: a liveness tick, exactly the kind of field whose cost the 2026-09-17
/// measurement put at 1,072 MB in five hours. Status is the presence document
/// beside it; the proof is never stored.
///
/// `…/Discovery/{protocol}/{deviceId}/record` (contracts 0.5.0, ROAD-3437 step
/// 3) is the thing's IDENTITY — make, model, address, the typed `extra` its
/// engine table needs. That is discovery information, not status, so by the
/// owner's rule it is never stored either; the presence document stays the one
/// discovery record SQL keeps.
pub const NEVER_RECORDED: [&str; 6] = [
    "APK.audio/Gui/Live/#",
    "APK.audio/System/Protocols/+/Device/#",
    "APK.audio/System/Protocols/+/Scan/#",
    "APK.audio/System/Gui/Discovered/#",
    "APK.audio/Discovery/+/+/verified",
    "APK.audio/Discovery/+/+/record",
];

/// THE MIRROR CONVENTION (audit #5). An agent that copies other agents'
/// traffic to a side channel before parsing it publishes that copy at
/// `APK.audio/{Agent}/monitor/in` — AUDIO.komand does, at the contract's
/// `topics::komand_monitor("in")`. The capture already records every one of
/// those messages at its source topic, so a mirror is never written. One
/// filter covers every agent that follows the convention; no agent is named.
/// `monitor/out` is the agent's OWN output and is recorded.
pub const MIRROR_IN: &str = "APK.audio/+/monitor/in";

/// Where discovery presence lives: `APK.audio/Discovery/{protocol}/{deviceId}`.
/// Protocol and device are the topic path, so the payload needs neither.
/// Built by the contract (`topics::discovery_wildcard`), never restated here.
pub fn discovery_presence() -> String {
    apkaudio_contracts::topics::discovery_wildcard(None)
        .expect("the all-protocol discovery wildcard takes no segment and cannot fail")
}

/// The only fields of a presence document the database keeps. Online is
/// `lastOnline > lastOffline`, so no `state` is needed; everything else a
/// document carries (make, model, address, serial, …) is dropped.
pub const DISCOVERY_STATUS_KEYS: [&str; 3] = ["lastOnline", "lastOffline", "lastDiscovered"];

/// A presence payload reduced to [`DISCOVERY_STATUS_KEYS`].
/// Any other topic, or a payload that is not a JSON object, is returned as is.
/// An object with none of the keys stores as `{}` — never as the identity it
/// arrived with.
pub fn status_only(topic: &str, payload: String) -> String {
    if !topic_matches(&discovery_presence(), topic) {
        return payload;
    }
    let Ok(serde_json::Value::Object(doc)) = serde_json::from_str::<serde_json::Value>(&payload) else {
        return payload;
    };
    let mut kept = serde_json::Map::new();
    for k in DISCOVERY_STATUS_KEYS {
        if let Some(v) = doc.get(k) {
            kept.insert(k.to_string(), v.clone());
        }
    }
    serde_json::Value::Object(kept).to_string()
}

/// MQTT topic-filter match — LIB.MQTT's §4.7 matcher (`apkaudio_mqtt`, tag
/// `mqtt-v0.2.0`), not a private copy (audit 2026-10-30). Applied locally
/// because `capture_ignore` is an exclusion on a single wildcard subscription:
/// MQTT has no negative filter, so unsubscribing a subtree of `APK.audio/#`
/// does nothing. Re-exported so `crate::agent::topic_matches` callers stay.
pub use apkaudio_mqtt::topic_matches;

/// How the capture stopped, for `bus_session.end_reason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// A bounded run reached its duration — `--seconds`.
    DurationElapsed,
    /// The broker reader ended. An error no longer ends it — the session
    /// reconnects, paced by broker_backoff — so this is a reader that stopped.
    BrokerLost,
    /// The database refused a write.
    WriteFailed,
}

impl EndReason {
    fn slug(self) -> &'static str {
        match self {
            EndReason::DurationElapsed => "duration-elapsed",
            EndReason::BrokerLost => "broker-lost",
            EndReason::WriteFailed => "write-failed",
        }
    }
}

/// What a run did, so a caller can report it without re-reading the database.
#[derive(Debug, Clone)]
pub struct RunReport {
    pub session_guid: String,
    pub observed: u64,
    pub written: u64,
    pub topics_held: usize,
    pub end_reason: EndReason,
}

/// Subscribe, capture, and write until `run_for` elapses — or forever if it is
/// `None`.
///
/// Blocking. Run it on a dedicated thread, the way the orchestrator runs every
/// other protocol agent.
pub fn run_capture_agent(
    cfg: &CaptureConfig,
    db: &DatabaseConfig,
    mqtt_host: &str,
    mqtt_port: u16,
    bus: &str,
    run_for: Option<Duration>,
) -> Result<RunReport, String> {
    // The listener `bus_session` records: this crate, by its own name.
    let mut writer = Writer::open(db, env!("CARGO_PKG_NAME"), mqtt_host, mqtt_port, bus)
        .map_err(|e| format!("cannot open the capture session: {e}"))?;
    let session = writer.session_guid_hex();
    println!("🗄️  [SQL] session {session} open on {}@{}:{}", db.database, db.host, db.port);

    // THE RUNNER'S SESSION (PLAN-3428.01, RP-08): a client id unique per node
    // and process — the fixed `apkaudio-sql` let a second capture on the same
    // broker kick the first off for ever — the house credentials, and a
    // reconnect paced by broker_backoff instead of a reader that gave up on
    // the first error. The retained tree arrives in one burst the moment the
    // subscription lands, so the queue and the packet ceiling hold a bench's
    // worth of topics rather than a conversational trickle.
    let (client, mut connection) = Session::new(crate::self_test::MODULE, "capture")
        .to(mqtt_host, mqtt_port)
        .keep_alive(Duration::from_secs(20))
        .max_packet(1024 * 1024)
        .capacity(1024)
        .connect();

    let (tx, rx) = mpsc::channel::<(String, String, u8, bool)>();
    let pump = {
        let client = client.clone();
        let filter = cfg.capture.clone();
        std::thread::spawn(move || {
            for event in session::paced("sql:capture", &mut connection) {
                match event {
                    // EVERY CONNACK SUBSCRIBES: a clean session forgets its
                    // subscriptions, so a reconnect without this would capture
                    // nothing while looking connected. QoS 0 — a delta capture
                    // that applies backpressure to the broker degrades the
                    // bench it exists to observe; missing a message under
                    // overload is the better failure, and `bus_session`
                    // records that the window was covered. `try_` because
                    // this thread is the one that drains the queue.
                    rumqttc::Event::Incoming(rumqttc::Packet::ConnAck(_)) => {
                        match client.try_subscribe(filter.as_str(), rumqttc::QoS::AtMostOnce) {
                            Ok(()) => println!("👂 [SQL] subscribed {filter}"),
                            Err(e) => apk_plugin_runner::elog!(warn, "⚠️  [SQL] cannot subscribe to {filter}: {e}"),
                        }
                    }
                    rumqttc::Event::Incoming(rumqttc::Packet::Publish(p)) => {
                        // One message off the bus: this capture's packet
                        // (ROAD-3472), written or suppressed downstream.
                        apk_plugin_runner::loopback::packet_received();
                        // Lossy on purpose: a binary payload is still a change,
                        // and dropping it would make the timeline claim a topic
                        // held steady while it was in fact moving.
                        let payload = String::from_utf8_lossy(&p.payload).to_string();
                        if tx.send((p.topic, payload, p.qos as u8, p.retain)).is_err() {
                            return; // capture loop is gone
                        }
                    }
                    // Our own DISCONNECT, at the end of a bounded run: done,
                    // or the paced reader would reconnect for ever.
                    rumqttc::Event::Outgoing(rumqttc::Outgoing::Disconnect) => return,
                    _ => {}
                }
            }
        })
    };
    println!("👂 [SQL] capturing {} (ignoring {})", cfg.capture, cfg.capture_ignore.join(", "));

    publish_status(&client, cfg, db, &session, true);

    let mut engine = DeltaEngine::new();
    // Seed from what is already recorded, or the retained tree the broker is
    // about to replay would be written again as a tree of first sights.
    match writer.last_seen() {
        Ok(rows) => {
            for (topic, value, at_us) in &rows {
                engine.seed(topic, value, *at_us);
            }
            if !rows.is_empty() {
                println!("🌱 [SQL] seeded {} topics from bus_now — a replay is not a change", rows.len());
            }
        }
        Err(e) => apk_plugin_runner::elog!(warn, "⚠️  [SQL] could not seed from bus_now ({e}) — a retained replay will be recorded as first sight"),
    }
    let mut pending: Vec<Delta> = Vec::with_capacity(cfg.batch_max_rows);
    let mut batch_opened = Instant::now();
    let mut last_beat = Instant::now();
    let started = Instant::now();
    let mut recent: Vec<String> = Vec::new();
    let mut last_write_at = String::from("—");
    // Assigned on every path out of the loop below, so there is no default
    // here: a session must never be closed with a reason nothing chose.
    let end;

    loop {
        if let Some(limit) = run_for {
            if started.elapsed() >= limit {
                end = EndReason::DurationElapsed;
                break;
            }
        }

        let wait = Duration::from_millis(cfg.batch_max_ms.min(cfg.heartbeat_ms).max(50));
        // One tick per turn — a message or the deadline, so a silent bus still
        // ticks and the runner's watchdog judges a stuck loop, not a quiet one.
        apk_plugin_runner::tick();
        match rx.recv_timeout(wait) {
            Ok((topic, payload, qos, retained)) => {
                if !cfg.ignored(&topic) {
                    let payload = status_only(&topic, payload);
                    if let Some(d) = engine.observe(&topic, &payload, now_us(), qos, retained, bus) {
                        if recent.len() >= 12 {
                            recent.remove(0);
                        }
                        recent.push(format!(
                            "{} {} → {}",
                            d.topic,
                            d.prev_value.clone().unwrap_or_else(|| "—".into()),
                            truncate(&d.value, 48)
                        ));
                        pending.push(d);
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                end = EndReason::BrokerLost;
                break;
            }
        }

        let full = pending.len() >= cfg.batch_max_rows;
        let stale = !pending.is_empty()
            && batch_opened.elapsed() >= Duration::from_millis(cfg.batch_max_ms);
        if full || stale {
            match flush_with_retry(&mut writer, &pending) {
                Ok(n) => {
                    println!("✍️  [SQL] wrote {n} deltas ({} rows this session)", writer.rows_written());
                    last_write_at = crate::mariadb::datetime6(now_us());
                }
                Err(e) => {
                    apk_plugin_runner::elog!(error, "🛑 [SQL] write failed after {WRITE_RETRY_WINDOW:?} of retries: {e}");
                    end = EndReason::WriteFailed;
                    break;
                }
            }
            pending.clear();
            batch_opened = Instant::now();
        }

        if last_beat.elapsed() >= Duration::from_millis(cfg.heartbeat_ms) {
            if let Err(e) = writer.heartbeat() {
                apk_plugin_runner::elog!(warn, "⚠️  [SQL] heartbeat failed: {e} — reconnecting");
                // The next flush would find the dead connection anyway; finding
                // it here costs nothing and keeps the session's heartbeat true.
                if writer.reconnect().is_ok() {
                    let _ = writer.heartbeat();
                }
            }
            let (observed, written) = engine.counters();
            publish_capture(
                &client,
                cfg,
                observed,
                written,
                engine.topic_count(),
                pending.len(),
                &last_write_at,
                &recent,
            );
            last_beat = Instant::now();
        }
    }

    // The tail of the batch is written before the session closes. A capture
    // that dropped it would leave the last change before the shutdown missing —
    // which is the change most worth having.
    if !pending.is_empty() {
        if let Err(e) = writer.flush(&pending) {
            apk_plugin_runner::elog!(error, "🛑 [SQL] final flush failed: {e}");
        }
    }
    let (observed, written) = engine.counters();
    publish_capture(
        &client, cfg, observed, written, engine.topic_count(), 0, &last_write_at, &recent,
    );
    publish_status(&client, cfg, db, &session, false);
    let _ = writer.close(end.slug());
    let _ = client.disconnect();
    drop(rx);
    let _ = pump.join();

    Ok(RunReport {
        session_guid: session,
        observed,
        written,
        topics_held: engine.topic_count(),
        end_reason: end,
    })
}

fn truncate(s: &str, n: usize) -> String {
    let one_line = s.replace(['\n', '\r'], " ");
    if one_line.chars().count() <= n {
        one_line
    } else {
        format!("{}…", one_line.chars().take(n).collect::<String>())
    }
}

/// `APK.audio/Gui/Sql/Status/{field}` — the contract's builder
/// (`topics::gui_sql_status`, since contracts 0.2.0 / sdk-v0.6). The fields are
/// constants, so a refusal is a programming error.
pub fn gui_sql_status(field: &str) -> String {
    apkaudio_contracts::topics::gui_sql_status(field).expect("a constant Gui/Sql/Status field")
}

/// `APK.audio/Gui/Sql/Capture/{field}` — `topics::gui_sql_capture`.
pub fn gui_sql_capture(field: &str) -> String {
    apkaudio_contracts::topics::gui_sql_capture(field).expect("a constant Gui/Sql/Capture field")
}

/// `APK.audio/Gui/Sql/#` — `topics::gui_sql_wildcard`, never recorded.
pub use apkaudio_contracts::topics::gui_sql_wildcard;

/// Retained, because the Protocols window must show the truth when it opens
/// rather than when the next heartbeat happens to land.
fn retain(client: &rumqttc::Client, topic: &str, payload: String) {
    // Counted, never `let _ =` (ROAD-3472): a refused publish is a failure on /telemetry.
    apk_plugin_runner::loopback::published(client.publish(topic, rumqttc::QoS::AtLeastOnce, true, payload.into_bytes()).is_ok());
}

fn publish_status(
    client: &rumqttc::Client,
    cfg: &CaptureConfig,
    db: &DatabaseConfig,
    session: &str,
    connected: bool,
) {
    retain(client, &gui_sql_status("Vendor"), cfg.vendor.clone());
    retain(client, &gui_sql_status("Host"), db.host.clone());
    retain(client, &gui_sql_status("Port"), db.port.to_string());
    retain(client, &gui_sql_status("Database"), db.database.clone());
    retain(
        client,
        &gui_sql_status("Connected"),
        if connected { "connected".into() } else { String::from("closed") },
    );
    retain(client, &gui_sql_status("SessionGuid"), session.to_string());
    retain(client, &gui_sql_status("Enable"), cfg.enabled.to_string());
}

#[allow(clippy::too_many_arguments)]
fn publish_capture(
    client: &rumqttc::Client,
    cfg: &CaptureConfig,
    observed: u64,
    written: u64,
    topics_held: usize,
    pending: usize,
    last_write_at: &str,
    recent: &[String],
) {
    retain(client, &gui_sql_capture("Observed"), observed.to_string());
    retain(client, &gui_sql_capture("Written"), written.to_string());
    // The ratio is the capture's whole argument for existing, so it is measured
    // and published rather than asserted in a comment.
    retain(
        client,
        &gui_sql_capture("Suppressed"),
        observed.saturating_sub(written).to_string(),
    );
    retain(client, &gui_sql_capture("TopicsHeld"), topics_held.to_string());
    retain(client, &gui_sql_capture("PendingBatch"), pending.to_string());
    retain(client, &gui_sql_capture("LastWriteAt"), last_write_at.to_string());
    retain(client, &gui_sql_capture("Recent"), recent.join("\n"));

    let mut summary = HashMap::new();
    summary.insert("observed", serde_json::json!(observed));
    summary.insert("written", serde_json::json!(written));
    summary.insert("suppressed", serde_json::json!(observed.saturating_sub(written)));
    summary.insert("topics_held", serde_json::json!(topics_held));
    summary.insert("pending", serde_json::json!(pending));
    summary.insert("last_write_at", serde_json::json!(last_write_at));
    if let Ok(json) = serde_json::to_string(&summary) {
        retain(client, &cfg.topic_publish, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_wildcard_matches_the_subtree_and_its_root() {
        assert!(topic_matches("APK.audio/#", "APK.audio/System/Protocols/ptp/offset_ns"));
        assert!(topic_matches("APK.audio/#", "APK.audio"));
        assert!(!topic_matches("APK.audio/#", "Other/System"));
    }

    #[test]
    fn plus_matches_exactly_one_level() {
        assert!(topic_matches("APK.audio/+/Protocols", "APK.audio/System/Protocols"));
        assert!(!topic_matches("APK.audio/+/Protocols", "APK.audio/System/Deep/Protocols"));
        assert!(!topic_matches("APK.audio/+", "APK.audio"));
    }

    #[test]
    fn the_capture_never_records_its_own_status() {
        // The failure this prevents: a listener that records its own heartbeat
        // records a change every beat, forever, and becomes the loudest thing
        // in its own timeline.
        let cfg = CaptureConfig::default();
        assert!(cfg.ignored("APK.audio/System/Protocols/sql/pub"));
        assert!(cfg.ignored("APK.audio/Gui/Sql/Capture/Observed"));
        assert!(cfg.ignored("$SYS/broker/uptime"));
        assert!(!cfg.ignored("APK.audio/System/Protocols/ptp/offset_ns"));
    }

    #[test]
    fn meters_are_never_recorded_even_when_the_ini_forgets_them() {
        let dir = std::env::temp_dir().join("apkaudio-sql-ini-meters");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.ini");
        // An ini whose ignore list says nothing about Gui/Live at all.
        std::fs::write(&p, "[sql]\ntopic_ignore = $SYS/#\n").unwrap();
        let cfg = CaptureConfig::from_ini(&p);
        assert!(cfg.ignored("APK.audio/Gui/Live/Strip/src_hooks/Meter"));
        assert!(cfg.ignored("APK.audio/Gui/Live/Strip/src_hb-kick/Insert/COMPRESS"));
        assert!(cfg.ignored("APK.audio/Gui/Live"));
        // Neighbours of the ephemeral root are still history.
        assert!(!cfg.ignored("APK.audio/Gui/Mixer/Strip/src_hooks/Fader"));
        assert!(!cfg.ignored("APK.audio/Gui/Livestock"));
    }

    #[test]
    fn discovery_information_never_reaches_the_database() {
        // Even an ini that ignores nothing about discovery.
        let dir = std::env::temp_dir().join("apkaudio-sql-ini-discovery");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.ini");
        std::fs::write(&p, "[sql]\ntopic_ignore = $SYS/#\n").unwrap();
        let cfg = CaptureConfig::from_ini(&p);
        assert!(cfg.ignored("APK.audio/System/Protocols/dante/Device/Metro16-DANTE2AVB/Channel/Ch16/sample_rate"));
        assert!(cfg.ignored("APK.audio/System/Protocols/dnssd/Device/foo/last_online"));
        assert!(cfg.ignored("APK.audio/System/Protocols/visa/Scan/progress"));
        assert!(cfg.ignored("APK.audio/System/Gui/Discovered/Audio"));
        // The plugin's own status is not discovery information.
        assert!(!cfg.ignored("APK.audio/System/Protocols/dante/status"));
        assert!(!cfg.ignored("APK.audio/Discovery/dante/dante:metro16"));
        // The proof leaf beside it ticks every restatement: never stored.
        assert!(cfg.ignored("APK.audio/Discovery/dante/dante:metro16/verified"));
        // The identity record beside it is discovery information: never stored.
        assert!(cfg.ignored("APK.audio/Discovery/dante/dante:metro16/record"));
        assert!(cfg.ignored("APK.audio/Discovery/trunk_sim/trunk_sim:caster_01/record"));
        assert!(!cfg.ignored("APK.audio/Discovery/trunk_sim/trunk_sim:caster_01"));
    }

    #[test]
    fn a_presence_document_is_stored_as_its_status_only() {
        let doc = r#"{"schemaVersion":2,"protocol":"dante","deviceId":"dante:metro16","state":"active",
            "since":"2026-09-17T10:00:00Z","make":"Metric Halo","model":"Metro16","address":"10.0.0.5",
            "lastOnline":"2026-09-17T10:00:00Z","lastOffline":null,"lastDiscovered":"2026-09-17T10:00:00Z"}"#;
        let kept = status_only("APK.audio/Discovery/dante/dante:metro16", doc.to_string());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&kept).unwrap(),
            serde_json::json!({"lastOnline":"2026-09-17T10:00:00Z","lastOffline":null,
                "lastDiscovered":"2026-09-17T10:00:00Z"})
        );
        // Everything else passes through untouched.
        let other = r#"{"make":"x"}"#.to_string();
        assert_eq!(status_only("APK.audio/Gui/Mixer/Strip/a", other.clone()), other);
        assert_eq!(status_only("APK.audio/Discovery/dante/x", "gone".into()), "gone");
    }

    #[test]
    fn the_shipped_ini_ignores_every_monitor_mirror() {
        // `monitor/in` is a byte copy of every APK.audio/Gui/# publish (AUDIO.komand
        // publishes it at contracts' `komand_monitor("in")`), which this capture
        // already records at its source topic. The convention, not komand's name,
        // is what the ini lists.
        let ini = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config.ini");
        let cfg = CaptureConfig::from_ini(&ini);
        let komand_in = apkaudio_contracts::topics::komand_monitor("in").unwrap();
        let komand_out = apkaudio_contracts::topics::komand_monitor("out").unwrap();
        assert!(cfg.ignored(&komand_in), "{komand_in}");
        assert!(!cfg.ignored(&komand_out), "{komand_out} is komand's own output");
        assert!(cfg.ignored("APK.audio/System/Protocols/sql/pub"));
        assert!(CaptureConfig::default().ignored(&komand_in), "the built-in default follows the convention too");
    }

    #[test]
    fn the_gui_sql_builders_spell_the_panel_tree() {
        assert_eq!(gui_sql_status("Vendor"), "APK.audio/Gui/Sql/Status/Vendor");
        assert_eq!(gui_sql_capture("Recent"), "APK.audio/Gui/Sql/Capture/Recent");
        assert!(topic_matches(&gui_sql_wildcard(), &gui_sql_capture("Observed")));
    }

    #[test]
    fn a_vendor_with_no_writer_is_refused_by_name() {
        let dir = std::env::temp_dir().join("apkaudio-sql-ini-vendor");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.ini");
        for (vendor, ok) in [("mariadb", true), ("MariaDB", true), ("postgres", false), ("mssql", false)] {
            std::fs::write(&p, format!("[database]\nvendor = {vendor}\n")).unwrap();
            let cfg = CaptureConfig::from_ini(&p);
            match cfg.writer() {
                Ok(w) => assert!(ok, "{vendor} accepted as {w}"),
                Err(why) => {
                    assert!(!ok, "{vendor} refused: {why}");
                    assert!(why.contains(vendor), "the refusal names the value: {why}");
                }
            }
        }
        let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("config.ini");
        assert_eq!(CaptureConfig::from_ini(&shipped).writer(), Ok("mariadb"));
    }

    #[test]
    fn a_truncated_ini_degrades_to_the_shipped_defaults() {
        let dir = std::env::temp_dir().join("apkaudio-sql-ini-test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("config.ini");
        std::fs::write(&p, "[sql]\ntopic_listen = APK.audio/System/#\n").unwrap();
        let cfg = CaptureConfig::from_ini(&p);
        assert_eq!(cfg.capture, "APK.audio/System/#");
        assert_eq!(cfg.batch_max_rows, 500, "absent keys keep their default");
        assert_eq!(cfg.heartbeat_ms, 5000);
    }
}
