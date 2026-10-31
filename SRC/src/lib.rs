// Part of the APK.audio project — http://APK.audio — made by Anthony Kuzub
// MIT Licence. Free, for everyone, for ever. Full text in LICENSE at the root.
//! `apkaudio-sql` — the DataBus timeline delta capture.
//!
//! A bare-metal listener that sits on the bus and records, to SQL, **when each
//! topic's value changed and what it changed from**. Not a message log — a
//! timeline.
//!
//! # Why this is not the thing it replaces
//!
//! `APK:BareMetal/MQTT Data base/` was the first attempt: SQLite, a `mqtt_logs`
//! table, one row appended per message received. Every one of its tables holds
//! zero rows — it never ran — but the shape was the deeper problem. A retained
//! heartbeat republishing `online` once a second writes 86,400 identical rows a
//! day, and the question actually asked of a bench — *"what was the offset at
//! 14:02, and when did it last change?"* — needs a scan of all 86,400 to answer.
//! Rows grew with **traffic**; information did not grow at all.
//!
//! Here a republished identical payload costs one hash comparison and **no
//! write**. Rows grow with **change**, which is the thing being studied.
//!
//! # The engine is pure
//!
//! [`DeltaEngine`] holds no connection and performs no IO. It takes an
//! observation and returns [`Some(Delta)`] if the value moved, [`None`] if it
//! did not. That is the whole intellectual content of a delta capture, and
//! keeping it free of a database means it can be tested exhaustively without
//! one — which is what the tests at the bottom of this file do.
//!
//! Identity is a GUID minted **here**, never by the database: `AUTO_INCREMENT`,
//! `IDENTITY(1,1)` and `GENERATED AS IDENTITY` each count on their own, so the
//! same delta written to all three mirrors would carry three different ids and
//! the captures could never be compared. The mirrors live in
//! `PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE.schema.SQL/schema/` and `PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE.schema.SQL/test/check-mirror-parity.py`
//! is what proves they agree.

pub mod agent;
pub mod mariadb;

use std::collections::HashMap;
use sha2::{Digest, Sha256};

/// The value types the capture recognises, mirroring the `bus_type` tree in the
/// schema (`bus/value/{number,boolean,json,text}`).
///
/// Resolved once per observation so the type is a column rather than a guess
/// made at query time by every consumer separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueType {
    Number,
    Boolean,
    Json,
    Text,
}

impl ValueType {
    /// The slug, matching `bus_type.slug` and the `materialised_path` under
    /// `bus/value/`.
    pub fn slug(self) -> &'static str {
        match self {
            ValueType::Number => "number",
            ValueType::Boolean => "boolean",
            ValueType::Json => "json",
            ValueType::Text => "text",
        }
    }

    /// Classify a raw payload.
    ///
    /// Order matters. A number is tried before JSON because `serde_json` parses
    /// `412` as a valid JSON number, and typing every bare reading as `json`
    /// would empty the `number` class of exactly the readings it exists for.
    /// `true`/`false` likewise parse as JSON and are caught first.
    pub fn classify(payload: &str) -> ValueType {
        let t = payload.trim();
        if t.parse::<f64>().is_ok() {
            return ValueType::Number;
        }
        if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("false") {
            return ValueType::Boolean;
        }
        // Only object and array payloads count as JSON. A bare quoted string is
        // valid JSON too, and calling it `json` would hide a text reading
        // behind a type nothing queries as text.
        if (t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')) {
            if serde_json::from_str::<serde_json::Value>(t).is_ok() {
                return ValueType::Json;
            }
        }
        ValueType::Text
    }
}

/// One row of `bus_delta`: a value that moved.
#[derive(Debug, Clone)]
pub struct Delta {
    /// UUIDv7, minted here. The same 16 bytes go to all three mirrors.
    pub delta_guid: [u8; 16],
    pub topic: String,
    /// SHA-256 of the topic path — `bus_topic.path_hash`, the unique key.
    pub topic_hash: [u8; 32],
    /// The topic split into its tree segments, root first. `bus_topic` stores
    /// one row per segment, so this is what the writer walks to find or create
    /// the leaf.
    pub segments: Vec<String>,
    pub prev_value: Option<String>,
    pub value: String,
    /// Populated only when the payload parses as a number, so a meter can be
    /// averaged without casting text in a `WHERE` clause. `None` means "not
    /// numeric" — never "zero".
    pub value_num: Option<f64>,
    pub value_type: ValueType,
    pub value_hash: [u8; 32],
    /// How long `prev_value` held, in microseconds. `None` on a topic's first
    /// sight, where there is no previous value and a zero would be a lie.
    pub held_us: Option<i64>,
    /// Microseconds since the Unix epoch.
    pub observed_at_us: i64,
    pub qos: u8,
    pub retained: bool,
    pub bus: String,
}

/// What the engine remembers about a topic between observations.
#[derive(Debug, Clone)]
struct LastSeen {
    value: String,
    hash: [u8; 32],
    at_us: i64,
}

/// The delta capture's decision function.
///
/// Holds the last value seen per topic and answers one question: did this
/// observation change anything?
#[derive(Debug, Default)]
pub struct DeltaEngine {
    seen: HashMap<String, LastSeen>,
    /// Counted for the window: how many messages arrived versus how many became
    /// rows. The ratio is the capture's whole argument for existing, so it is
    /// measured rather than asserted.
    observed: u64,
    written: u64,
}

impl DeltaEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Offer an observation. Returns `Some(Delta)` if the value moved and
    /// `None` if this topic already held exactly this payload.
    ///
    /// `observed_at_us` is microseconds since the Unix epoch — the common floor
    /// of the three vendors' timestamp precision. SQL Server could hold 100ns
    /// and the other two could not, so pinning down keeps `held_us` comparable
    /// across benches.
    pub fn observe(
        &mut self,
        topic: &str,
        payload: &str,
        observed_at_us: i64,
        qos: u8,
        retained: bool,
        bus: &str,
    ) -> Option<Delta> {
        self.observed += 1;
        let hash = sha256(payload.as_bytes());

        let previous = self.seen.get(topic);
        if let Some(p) = previous {
            if p.hash == hash {
                // The whole point: an unchanged republish is not a row.
                return None;
            }
        }

        let (prev_value, held_us) = match previous {
            // Saturating, and clamped at zero: a broker replaying a retained
            // message can deliver an observation stamped BEFORE the one held,
            // and a negative "how long it held" is not a fact about the bench.
            Some(p) => (
                Some(p.value.clone()),
                Some((observed_at_us - p.at_us).max(0)),
            ),
            None => (None, None),
        };

        self.seen.insert(
            topic.to_string(),
            LastSeen { value: payload.to_string(), hash, at_us: observed_at_us },
        );
        self.written += 1;

        let value_type = ValueType::classify(payload);
        Some(Delta {
            delta_guid: *uuid::Uuid::now_v7().as_bytes(),
            topic: topic.to_string(),
            topic_hash: sha256(topic.as_bytes()),
            segments: split_topic(topic),
            prev_value,
            value: payload.to_string(),
            value_num: if value_type == ValueType::Number { payload.trim().parse().ok() } else { None },
            value_type,
            value_hash: hash,
            held_us,
            observed_at_us,
            qos,
            retained,
            bus: bus.to_string(),
        })
    }

    /// Prime the engine with what the capture already recorded, before the
    /// first message arrives.
    ///
    /// Without this a restart is a liar. The engine's memory is in-process, so
    /// a fresh one has never seen any topic — and a broker re-delivers its
    /// whole retained tree the instant a wildcard subscription lands. Every one
    /// of those would be classified as a topic's *first sight*: a row with a
    /// `NULL` prev_value and no `held_us`, asserting a change that did not
    /// happen, at a time that is merely when the listener came up.
    ///
    /// Seeded from `bus_now`, a restart over an unchanged bench writes **no
    /// rows at all**, which is the claim the whole design rests on.
    pub fn seed(&mut self, topic: &str, value: &str, at_us: i64) {
        self.seen.insert(
            topic.to_string(),
            LastSeen { value: value.to_string(), hash: sha256(value.as_bytes()), at_us },
        );
    }

    /// Messages offered, and how many became rows. Published to
    /// `APK.audio/System/Protocols/sql/pub` for the Protocols window.
    pub fn counters(&self) -> (u64, u64) {
        (self.observed, self.written)
    }

    /// Distinct topics the capture is holding state for.
    pub fn topic_count(&self) -> usize {
        self.seen.len()
    }
}

/// Split an MQTT topic into its tree segments, root first.
///
/// Empty segments are dropped: `a//b` and a leading or trailing `/` are
/// legal on the wire but would create an unnamed tree node that nothing can
/// address.
pub fn split_topic(topic: &str) -> Vec<String> {
    topic.split('/').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect()
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &str = "APK.audio/System/Protocols/ptp/offset_ns";

    #[test]
    fn first_sight_has_no_previous_and_no_held_time() {
        let mut e = DeltaEngine::new();
        let d = e.observe(T, "412", 1_000_000, 1, false, "local").expect("first sight is a delta");
        assert_eq!(d.prev_value, None);
        // Not Some(0): nothing is known to have held for zero microseconds.
        assert_eq!(d.held_us, None);
        assert_eq!(d.value_num, Some(412.0));
    }

    #[test]
    fn a_seeded_engine_does_not_re_record_a_retained_tree() {
        // The restart case: the broker replays every retained topic, and none
        // of them changed while the listener was down.
        let mut e = DeltaEngine::new();
        e.seed("APK.audio/System/Protocols/ptp/offset_ns", "412", 1_000);
        assert!(
            e.observe("APK.audio/System/Protocols/ptp/offset_ns", "412", 2_000, 0, true, "local")
                .is_none(),
            "a retained replay of an unchanged value must not be a row"
        );
    }

    #[test]
    fn a_seed_still_yields_the_change_that_happened_while_we_were_down() {
        let mut e = DeltaEngine::new();
        e.seed("APK.audio/System/Protocols/ptp/offset_ns", "412", 1_000);
        let d = e
            .observe("APK.audio/System/Protocols/ptp/offset_ns", "-38", 4_898_000, 0, true, "local")
            .expect("a moved value is a row even across a restart");
        assert_eq!(d.prev_value.as_deref(), Some("412"));
        // The hold spans the outage, because the value did hold across it.
        assert_eq!(d.held_us, Some(4_897_000));
    }

    #[test]
    fn an_unchanged_republish_is_not_a_row() {
        let mut e = DeltaEngine::new();
        e.observe(T, "412", 1_000_000, 1, false, "local").unwrap();
        assert!(e.observe(T, "412", 2_000_000, 1, false, "local").is_none());
        assert!(e.observe(T, "412", 3_000_000, 1, false, "local").is_none());
        // Three messages, one row. This is the entire argument for the design.
        assert_eq!(e.counters(), (3, 1));
    }

    #[test]
    fn a_change_carries_what_it_came_from_and_how_long_that_held() {
        let mut e = DeltaEngine::new();
        e.observe(T, "412", 1_000_000, 1, false, "local").unwrap();
        let d = e.observe(T, "-38", 4_898_000, 1, false, "local").unwrap();
        assert_eq!(d.prev_value.as_deref(), Some("412"));
        assert_eq!(d.held_us, Some(3_898_000));
        assert_eq!(d.value_num, Some(-38.0));
    }

    #[test]
    fn a_retained_replay_stamped_in_the_past_cannot_produce_negative_hold() {
        let mut e = DeltaEngine::new();
        e.observe(T, "412", 5_000_000, 1, false, "local").unwrap();
        let d = e.observe(T, "-38", 1_000_000, 1, true, "local").unwrap();
        assert_eq!(d.held_us, Some(0), "clamped, not negative");
    }

    #[test]
    fn topics_are_independent() {
        let mut e = DeltaEngine::new();
        e.observe("a/b", "1", 1, 0, false, "local").unwrap();
        // Same payload, different topic — a delta, not a duplicate.
        assert!(e.observe("a/c", "1", 2, 0, false, "local").is_some());
        assert_eq!(e.topic_count(), 2);
    }

    #[test]
    fn value_types_match_the_bus_type_tree() {
        assert_eq!(ValueType::classify("412"), ValueType::Number);
        assert_eq!(ValueType::classify("-38.5"), ValueType::Number);
        assert_eq!(ValueType::classify("true"), ValueType::Boolean);
        assert_eq!(ValueType::classify(r#"{"a":1}"#), ValueType::Json);
        assert_eq!(ValueType::classify("[1,2]"), ValueType::Json);
        assert_eq!(ValueType::classify("online"), ValueType::Text);
        // A bare quoted string is valid JSON but is a text reading.
        assert_eq!(ValueType::classify("\"online\""), ValueType::Text);
        // Malformed object: text, not a parse failure that loses the row.
        assert_eq!(ValueType::classify("{not json}"), ValueType::Text);
    }

    #[test]
    fn a_number_is_not_typed_as_json() {
        // serde_json parses `412` happily; typing it `json` would empty the
        // number class of the readings it exists for.
        assert_eq!(ValueType::classify("412"), ValueType::Number);
        assert!(ValueType::classify("412").slug() == "number");
    }

    #[test]
    fn the_topic_becomes_tree_segments() {
        assert_eq!(split_topic(T).len(), 5);
        assert_eq!(split_topic(T)[0], "APK.audio");
        assert_eq!(split_topic(T)[4], "offset_ns");
        // Empty segments would be unaddressable tree nodes.
        assert_eq!(split_topic("/a//b/"), vec!["a", "b"]);
    }

    #[test]
    fn guids_are_uuidv7_and_sort_by_time_as_raw_bytes() {
        // The property the whole schema rests on: BINARY(16) ordering IS
        // chronological ordering. See the mirrors note, sec.1 (manual lane) -- SQL Server's
        // UNIQUEIDENTIFIER does NOT have this property, which is why the
        // schema stores these as BINARY(16) and never as UNIQUEIDENTIFIER.
        let mut e = DeltaEngine::new();
        let mut guids = Vec::new();
        for i in 0..8 {
            let d = e.observe(T, &format!("{i}"), i as i64 * 1000, 0, false, "local").unwrap();
            guids.push(d.delta_guid);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        let mut sorted = guids.clone();
        sorted.sort();
        assert_eq!(guids, sorted, "UUIDv7 must sort chronologically as raw bytes");
        // Version nibble is 7.
        assert_eq!(guids[0][6] >> 4, 0x7);
    }

    #[test]
    fn identical_payloads_hash_identically_across_topics() {
        let mut e = DeltaEngine::new();
        let a = e.observe("x", "hello", 1, 0, false, "local").unwrap();
        let b = e.observe("y", "hello", 2, 0, false, "local").unwrap();
        assert_eq!(a.value_hash, b.value_hash);
        assert_ne!(a.topic_hash, b.topic_hash);
    }
}

/// This crate's own self test — what it can prove about itself with nothing
/// plugged in. Reached from the bus through `outgoing/selftest_run`; see
/// `apkaudio_contracts::self_test` for the two inputs and the withdrawal the
/// first of them performs. PLAN-459.01.
pub mod self_test;
