// Part of the APK.audio project — http://APK.audio — made by Anthony Kuzub
// MIT Licence. Free, for everyone, for ever. Full text in LICENSE at the root.
//! The MariaDB writer — the layer that turns a [`Delta`] into rows.
//!
//! Deliberately separate from [`crate::DeltaEngine`], which holds no connection
//! and performs no IO. The engine decides *whether* something changed; this
//! decides *how it is stored*, and only this file knows a database exists.
//!
//! # Everything here is idempotent against a live capture
//!
//! The type tree and the topic tree are both `SELECT`-then-`INSERT` against a
//! `UNIQUE` key, so a second listener, a restart mid-batch, or a re-applied
//! schema all converge rather than duplicate. `bus_delta` is the one table that
//! only ever grows — which is correct, because a delta is an event and an event
//! does not happen twice.
//!
//! # The GUID is minted here, never by the database
//!
//! `AUTO_INCREMENT` would make the three mirrors three separate databases that
//! happen to share a shape. Every key written by this file is a UUIDv7 the
//! listener generated, so the same delta carries the same 16 bytes into MariaDB,
//! PostgreSQL and SQL Server -- `PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/schema/delta-capture.*.sql`,
//! held identical by `PODS/POD.THICK/NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/test/check-mirror-parity.py`.

use std::collections::{BTreeMap, HashMap};

use mysql::prelude::*;
use mysql::{params, Conn, Opts, OptsBuilder, Transaction, TxOpts};

/// The writer's error. `mysql::Error` stays behind this adapter: the capture
/// loop (agent.rs) only needs to print it and retry, so it never names the
/// vendor crate (audit 2026-10-30 #3). A second writer (postgres, mssql) wraps
/// its own driver's error here and the agent does not change.
#[derive(Debug)]
pub struct DbError(mysql::Error);

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for DbError {}

impl From<mysql::Error> for DbError {
    fn from(e: mysql::Error) -> Self {
        DbError(e)
    }
}

/// What every public [`Writer`] call returns.
pub type DbResult<T> = Result<T, DbError>;

/// THE COLUMNS THIS WRITER NAMES, per table — one list each, used to build the
/// SQL below and checked against the vendored DDL (`SRC/schema/`) by
/// `tests::every_column_written_exists_in_the_schema` (audit #1). The schema
/// is owned by NODE.BareMetal `DATABASE:schema:SQL`; a column renamed there
/// fails `cargo test` here, not the capture at run time.
pub const SESSION_INSERT: &[&str] = &[
    "session_guid", "listener", "vendor", "broker_host", "broker_port", "bus", "started_at", "heartbeat_at",
    "schema_version",
];

/// The timeline schema version this writer writes (`bus_session.schema_version`,
/// NODE.BareMetal b510073). Readers and writers stage an upgrade by it.
pub const SCHEMA_VERSION: u16 = 1;
/// `bus_session` columns the heartbeat and the close UPDATE.
pub const SESSION_UPDATE: &[&str] = &["heartbeat_at", "ended_at", "end_reason", "session_guid"];
pub const IDENTITY_INSERT: &[&str] = &["guid", "type_guid", "created_at"];
pub const TOPIC_INSERT: &[&str] = &[
    "topic_guid", "parent_guid", "segment", "path", "path_hash", "depth",
    "is_leaf", "value_type_guid", "first_seen_at", "last_seen_at", "delta_count",
];
pub const DELTA_INSERT: &[&str] = &[
    "delta_guid", "session_guid", "topic_guid", "observed_at", "prev_value", "value",
    "value_num", "value_json", "value_type_guid", "value_hash", "held_us", "qos", "retained", "bus",
];
pub const TYPE_INSERT: &[&str] = &["type_guid", "parent_guid", "slug", "name", "depth", "materialised_path"];

/// Every (table, columns) pair above — what the schema test walks.
pub const WRITTEN: &[(&str, &[&str])] = &[
    ("bus_session", SESSION_INSERT),
    ("bus_session", SESSION_UPDATE),
    ("bus_identity", IDENTITY_INSERT),
    ("bus_topic", TOPIC_INSERT),
    ("bus_delta", DELTA_INSERT),
    ("bus_type", TYPE_INSERT),
];

/// `a, b, c` — a column list for an INSERT.
fn cols(c: &[&str]) -> String {
    c.join(", ")
}

/// Rows per statement. Multi-row inserts are bounded by `max_allowed_packet`,
/// which on shared hosting is whatever the host decided it is; a hundred rows
/// of bus payload sits far inside the smallest value seen in the wild.
const CHUNK: usize = 100;

/// One node of the topic tree as the batch describes it, before it is known
/// whether the database already holds it.
struct Node {
    depth: usize,
    path: String,
    parent: Option<[u8; 32]>,
    segment: String,
    at_us: i64,
}

/// `(?,?,?),(?,?,?)` — `rows` tuples of `cols` placeholders.
fn tuples(rows: usize, cols: usize) -> String {
    let one = format!("({})", vec!["?"; cols].join(","));
    vec![one; rows].join(",")
}

/// The same, allowing a literal in a fixed position, so a column that is always
/// `0`, `1` or `NULL` is not sent once per row.
fn tuples_with(rows: usize, cols: &[&str]) -> String {
    let one = format!("({})", cols.join(","));
    vec![one; rows].join(",")
}

fn to_hash(bytes: &[u8]) -> [u8; 32] {
    let mut h = [0u8; 32];
    let n = bytes.len().min(32);
    h[..n].copy_from_slice(&bytes[..n]);
    h
}

use crate::{sha256, Delta, ValueType};

/// Where to write. Credentials come from the environment — never from
/// `config.ini`, which the orchestrator publishes retained to the broker.
#[derive(Debug, Clone)]
pub struct DatabaseConfig {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub password: String,
}

impl DatabaseConfig {
    /// Read the same six `APK_SQL_*` names used by `apply-schema.sh`, by
    /// `test-connection.sh` and by the GitHub repository secrets.
    ///
    /// Returns the list of names that were missing rather than a bare `None`,
    /// because "could not connect" with no reason is the failure this whole
    /// subsystem was built to stop producing.
    pub fn from_env() -> Result<DatabaseConfig, Vec<&'static str>> {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
        let mut missing = Vec::new();
        for k in ["APK_SQL_HOST", "APK_SQL_DATABASE", "APK_SQL_USER", "APK_SQL_PASSWORD"] {
            if get(k).is_none() {
                missing.push(match k {
                    "APK_SQL_HOST" => "APK_SQL_HOST",
                    "APK_SQL_DATABASE" => "APK_SQL_DATABASE",
                    "APK_SQL_USER" => "APK_SQL_USER",
                    _ => "APK_SQL_PASSWORD",
                });
            }
        }
        if !missing.is_empty() {
            return Err(missing);
        }
        Ok(DatabaseConfig {
            host: get("APK_SQL_HOST").unwrap(),
            port: get("APK_SQL_PORT").and_then(|p| p.parse().ok()).unwrap_or(3306),
            database: get("APK_SQL_DATABASE").unwrap(),
            user: get("APK_SQL_USER").unwrap(),
            password: get("APK_SQL_PASSWORD").unwrap(),
        })
    }
}

/// The nine `bus_type` rows this capture resolves against, by slug.
#[derive(Debug, Default, Clone)]
pub struct TypeIds(HashMap<String, [u8; 16]>);

impl TypeIds {
    fn get(&self, slug: &str) -> [u8; 16] {
        // Every slug here is inserted by `ensure_type_tree` before anything can
        // look one up, so a miss is a programming error rather than a data one.
        *self.0.get(slug).expect("type tree not bootstrapped")
    }
    fn for_value(&self, t: ValueType) -> [u8; 16] {
        self.get(t.slug())
    }
}

/// The type tree, parents first so each row's parent already exists.
///
/// Matches `test/fixture.mariadb.sql` slug for slug and name for name: the
/// fixture is what proves the three mirrors agree, and a capture that minted a
/// different tree would be writing rows the parity proof does not cover.
const TYPE_TREE: &[(&str, &str, Option<&str>, i32, &str)] = &[
    ("bus", "Bus identity", None, 0, "bus"),
    ("session", "Capture run", Some("bus"), 1, "bus/session"),
    ("topic", "Topic node", Some("bus"), 1, "bus/topic"),
    ("delta", "Value change", Some("bus"), 1, "bus/delta"),
    ("value", "Payload value", Some("bus"), 1, "bus/value"),
    ("number", "Number", Some("bus/value"), 2, "bus/value/number"),
    ("text", "Text", Some("bus/value"), 2, "bus/value/text"),
    ("json", "JSON", Some("bus/value"), 2, "bus/value/json"),
    ("boolean", "Boolean", Some("bus/value"), 2, "bus/value/boolean"),
];

/// An open capture session and the connection it writes through.
pub struct Writer {
    conn: Conn,
    /// Kept so the SAME session can reconnect. Behind SQL-Proxy a connection is
    /// pinned to one Galera node, and when that node dies ProxySQL drops the
    /// client; the cluster carries on under a new writer, and so must the
    /// session (measured 2026-09-17: the capture exited instead).
    opts: Opts,
    types: TypeIds,
    /// path_hash → topic_guid, so a topic seen a thousand times costs one
    /// `SELECT` in total. The bus has a bounded topic set and an unbounded
    /// message count; caching the bounded one is the whole win.
    topics: HashMap<[u8; 32], [u8; 16]>,
    session_guid: [u8; 16],
    rows_written: u64,
}

impl Writer {
    /// Connect, bootstrap the type tree, and open a `bus_session`.
    ///
    /// The session row is written *before* the first delta on purpose: a
    /// capture that wrote deltas under no session would leave rows whose
    /// coverage cannot be established, and `bus_coverage` is the only thing
    /// that lets a gap be read as "quiet" rather than "not watching".
    pub fn open(
        db: &DatabaseConfig,
        listener: &str,
        broker_host: &str,
        broker_port: u16,
        bus: &str,
    ) -> DbResult<Writer> {
        let opts: Opts = OptsBuilder::new()
            .ip_or_hostname(Some(db.host.clone()))
            .tcp_port(db.port)
            .user(Some(db.user.clone()))
            .pass(Some(db.password.clone()))
            .db_name(Some(db.database.clone()))
            .into();
        let mut conn = Conn::new(opts.clone())?;

        let types = ensure_type_tree(&mut conn)?;

        let session_guid = new_guid();
        let now = now_us();
        let mut tx = conn.start_transaction(TxOpts::default())?;
        insert_identity(&mut tx, session_guid, types.get("session"), now)?;
        tx.exec_drop(
            format!(
                "INSERT INTO bus_session ({}) VALUES (:g, :l, 'mariadb', :bh, :bp, :bus, :t, :t, :sv)",
                cols(SESSION_INSERT)
            ),
            params! {
                "g" => session_guid.to_vec(),
                "l" => listener,
                "bh" => broker_host,
                "bp" => broker_port,
                "bus" => bus,
                "t" => datetime6(now),
                "sv" => SCHEMA_VERSION,
            },
        )?;
        tx.commit()?;

        Ok(Writer { conn, opts, types, topics: HashMap::new(), session_guid, rows_written: 0 })
    }

    pub fn session_guid_hex(&self) -> String {
        hex(&self.session_guid)
    }

    pub fn rows_written(&self) -> u64 {
        self.rows_written
    }

    /// Write a batch in one transaction, in **statements per shape** rather than
    /// statements per row.
    ///
    /// The naive shape — walk the tree, insert the identity, insert the delta,
    /// update the leaf, once per delta — is about six round trips per row.
    /// Against a remote shared-hosting MariaDB that is the entire cost of the
    /// capture: measured here, a first batch of 500 deltas ran longer than 85
    /// seconds without committing, because a bench's retained tree arrives in
    /// one burst the instant the subscription lands. Latency, not throughput.
    ///
    /// So the batch is transposed. Every path it touches is resolved in one
    /// `SELECT`, missing tree nodes are created one depth level at a time
    /// (parents before children is the only ordering `fk_topic_parent` needs),
    /// and identities, deltas and leaf touches each go in a single multi-row
    /// statement. A 500-delta batch becomes roughly sixteen round trips.
    ///
    /// # A failed flush leaves the writer as it found it
    ///
    /// Step 3 caches each topic GUID it creates *before* the transaction
    /// commits. If the transaction then dies — a Galera node killed under it —
    /// those rows are rolled back and the cache would name topics that do not
    /// exist, so every retry would fail its foreign key. The GUIDs this call
    /// added are therefore removed again on any error, and the batch can be
    /// retried as it stands.
    pub fn flush(&mut self, batch: &[Delta]) -> DbResult<u64> {
        let mut added: Vec<[u8; 32]> = Vec::new();
        let result = self.flush_once(batch, &mut added);
        if result.is_err() {
            for hash in &added {
                self.topics.remove(hash);
            }
        }
        Ok(result?)
    }

    /// Open a new connection for this same session. The session row, the type
    /// tree and every committed topic are already in the database, so nothing
    /// else has to be redone.
    pub fn reconnect(&mut self) -> DbResult<()> {
        self.conn = Conn::new(self.opts.clone())?;
        Ok(())
    }

    /// Did this batch commit even though the call reported an error?
    ///
    /// A connection can die AFTER the server committed and BEFORE the client
    /// read the OK. Retrying that batch would be refused on its primary keys.
    /// A transaction is atomic and every delta GUID is minted here, so one
    /// lookup of one GUID from the batch answers for all of it.
    pub fn batch_committed(&mut self, batch: &[Delta]) -> DbResult<bool> {
        let writable: Vec<&Delta> = batch.iter().filter(|d| !d.segments.is_empty()).collect();
        let Some(first) = writable.first() else { return Ok(true) };
        let found: Option<u8> = self.conn.exec_first(
            "SELECT 1 FROM bus_delta WHERE delta_guid = ?",
            (first.delta_guid.to_vec(),),
        )?;
        if found.is_some() {
            self.rows_written += writable.len() as u64;
        }
        Ok(found.is_some())
    }

    fn flush_once(&mut self, batch: &[Delta], added: &mut Vec<[u8; 32]>) -> mysql::Result<u64> {
        if batch.is_empty() {
            return Ok(0);
        }
        let mut tx = self.conn.start_transaction(TxOpts::default())?;

        // ---- 1. every node the batch touches, ancestors included ----------
        let mut nodes: HashMap<[u8; 32], Node> = HashMap::new();
        let mut leaf_hash: Vec<Option<[u8; 32]>> = Vec::with_capacity(batch.len());
        for d in batch {
            let mut path = String::new();
            let mut parent: Option<[u8; 32]> = None;
            let mut last: Option<[u8; 32]> = None;
            for (depth, segment) in d.segments.iter().enumerate() {
                if depth > 0 {
                    path.push('/');
                }
                path.push_str(segment);
                let hash = sha256(path.as_bytes());
                nodes.entry(hash).or_insert_with(|| Node {
                    depth,
                    path: path.clone(),
                    parent,
                    segment: segment.clone(),
                    at_us: d.observed_at_us,
                });
                parent = Some(hash);
                last = Some(hash);
            }
            // A payload published to a topic of nothing but separators has no
            // addressable node. `None` drops it rather than attributing the
            // change to the root, which did not produce it.
            leaf_hash.push(last);
        }

        // ---- 2. resolve what already exists, one SELECT per chunk ---------
        let unknown: Vec<[u8; 32]> =
            nodes.keys().copied().filter(|h| !self.topics.contains_key(h)).collect();
        for chunk in unknown.chunks(CHUNK) {
            let holes = vec!["?"; chunk.len()].join(",");
            let sql =
                format!("SELECT path_hash, topic_guid FROM bus_topic WHERE path_hash IN ({holes})");
            let args: Vec<mysql::Value> = chunk.iter().map(|h| h.to_vec().into()).collect();
            let rows: Vec<(Vec<u8>, Vec<u8>)> = tx.exec(sql, mysql::Params::Positional(args))?;
            for (hash, guid) in rows {
                self.topics.insert(to_hash(&hash), to_guid(&guid));
            }
        }

        // ---- 3. create the missing nodes, shallowest depth first ----------
        let mut by_depth: BTreeMap<usize, Vec<[u8; 32]>> = BTreeMap::new();
        for (hash, node) in &nodes {
            if !self.topics.contains_key(hash) {
                by_depth.entry(node.depth).or_default().push(*hash);
            }
        }
        let topic_type = self.types.get("topic");
        for (_depth, hashes) in by_depth {
            for chunk in hashes.chunks(CHUNK) {
                let mut idents: Vec<mysql::Value> = Vec::new();
                let mut topics: Vec<mysql::Value> = Vec::new();
                for hash in chunk {
                    let node = &nodes[hash];
                    let guid = new_guid();
                    let stamp = datetime6(node.at_us);
                    idents.extend([
                        guid.to_vec().into(),
                        topic_type.to_vec().into(),
                        mysql::Value::from(stamp.clone()),
                    ]);
                    let parent_guid: mysql::Value = match node.parent {
                        Some(p) => self.topics[&p].to_vec().into(),
                        None => mysql::Value::NULL,
                    };
                    topics.extend([
                        guid.to_vec().into(),
                        parent_guid,
                        node.segment.clone().into(),
                        node.path.clone().into(),
                        hash.to_vec().into(),
                        (node.depth as i64).into(),
                        mysql::Value::from(stamp.clone()),
                        mysql::Value::from(stamp),
                    ]);
                    self.topics.insert(*hash, guid);
                    added.push(*hash);
                }
                tx.exec_drop(
                    format!(
                        "INSERT INTO bus_identity ({}) VALUES {}",
                        cols(IDENTITY_INSERT),
                        tuples(chunk.len(), IDENTITY_INSERT.len())
                    ),
                    mysql::Params::Positional(idents),
                )?;
                tx.exec_drop(
                    format!(
                        "INSERT INTO bus_topic ({}) VALUES {}",
                        cols(TOPIC_INSERT),
                        tuples_with(
                            chunk.len(),
                            &["?", "?", "?", "?", "?", "?", "0", "NULL", "?", "?", "0"]
                        )
                    ),
                    mysql::Params::Positional(topics),
                )?;
            }
        }

        // ---- 4. identities and deltas, one statement each -----------------
        let delta_type = self.types.get("delta");
        let session = self.session_guid;
        // What each leaf must look like after this batch: latest stamp wins,
        // and the count is what this batch adds to whatever is already there.
        let mut touched: HashMap<[u8; 32], (i64, [u8; 16], u64)> = HashMap::new();

        let writable: Vec<(&Delta, [u8; 32])> = batch
            .iter()
            .zip(leaf_hash.iter())
            .filter_map(|(d, h)| h.map(|h| (d, h)))
            .collect();

        for chunk in writable.chunks(CHUNK) {
            let mut idents: Vec<mysql::Value> = Vec::new();
            let mut deltas: Vec<mysql::Value> = Vec::new();
            for (d, hash) in chunk {
                let topic_guid = self.topics[hash];
                let vtype = self.types.for_value(d.value_type);
                let stamp = datetime6(d.observed_at_us);

                idents.extend([
                    d.delta_guid.to_vec().into(),
                    delta_type.to_vec().into(),
                    mysql::Value::from(stamp.clone()),
                ]);
                deltas.extend([
                    d.delta_guid.to_vec().into(),
                    session.to_vec().into(),
                    topic_guid.to_vec().into(),
                    mysql::Value::from(stamp),
                    d.prev_value.clone().into(),
                    d.value.clone().into(),
                    d.value_num.into(),
                    // Only a real JSON payload goes in the JSON column. MariaDB
                    // types JSON as LONGTEXT with a validity CHECK, so a text
                    // reading written here is refused by the constraint rather
                    // than quietly stored.
                    if d.value_type == ValueType::Json {
                        d.value.clone().into()
                    } else {
                        mysql::Value::NULL
                    },
                    vtype.to_vec().into(),
                    d.value_hash.to_vec().into(),
                    d.held_us.into(),
                    (d.qos as i64).into(),
                    (if d.retained { 1i64 } else { 0i64 }).into(),
                    d.bus.clone().into(),
                ]);

                let entry = touched.entry(*hash).or_insert((d.observed_at_us, vtype, 0));
                if d.observed_at_us >= entry.0 {
                    entry.0 = d.observed_at_us;
                    entry.1 = vtype;
                }
                entry.2 += 1;
            }
            tx.exec_drop(
                format!(
                    "INSERT INTO bus_identity ({}) VALUES {}",
                    cols(IDENTITY_INSERT),
                    tuples(chunk.len(), IDENTITY_INSERT.len())
                ),
                mysql::Params::Positional(idents),
            )?;
            tx.exec_drop(
                format!(
                    "INSERT INTO bus_delta ({}) VALUES {}",
                    cols(DELTA_INSERT),
                    tuples(chunk.len(), DELTA_INSERT.len())
                ),
                mysql::Params::Positional(deltas),
            )?;
        }

        // ---- 5. touch the leaves, in one upsert ---------------------------
        // Every one of these rows exists by step 3, so the INSERT half never
        // fires and ON DUPLICATE KEY UPDATE always does. `is_leaf` means "a
        // value has been seen here" — not "has no children" — so a node that is
        // both stays correct. GREATEST stops a batch delivered out of order
        // from walking last_seen_at backwards.
        let touched_list: Vec<([u8; 32], (i64, [u8; 16], u64))> = touched.into_iter().collect();
        for chunk in touched_list.chunks(CHUNK) {
            let mut vals: Vec<mysql::Value> = Vec::new();
            for (hash, (at_us, vtype, count)) in chunk {
                let node = &nodes[hash];
                let stamp = datetime6(*at_us);
                vals.extend([
                    self.topics[hash].to_vec().into(),
                    match node.parent {
                        Some(p) => self.topics[&p].to_vec().into(),
                        None => mysql::Value::NULL,
                    },
                    node.segment.clone().into(),
                    node.path.clone().into(),
                    hash.to_vec().into(),
                    (node.depth as i64).into(),
                    vtype.to_vec().into(),
                    mysql::Value::from(stamp.clone()),
                    mysql::Value::from(stamp),
                    (*count as i64).into(),
                ]);
            }
            tx.exec_drop(
                format!(
                    "INSERT INTO bus_topic ({}) \
                     VALUES {} \
                     ON DUPLICATE KEY UPDATE \
                       is_leaf = 1, \
                       value_type_guid = VALUES(value_type_guid), \
                       last_seen_at = GREATEST(last_seen_at, VALUES(last_seen_at)), \
                       delta_count = delta_count + VALUES(delta_count)",
                    cols(TOPIC_INSERT),
                    tuples_with(
                        chunk.len(),
                        &["?", "?", "?", "?", "?", "?", "1", "?", "?", "?", "?"]
                    )
                ),
                mysql::Params::Positional(vals),
            )?;
        }

        tx.commit()?;
        let n = writable.len() as u64;
        self.rows_written += n;
        Ok(n)
    }

    /// The bus as the capture last recorded it — one row per topic, from
    /// `bus_now`.
    ///
    /// `TIMESTAMPDIFF` against the epoch rather than `UNIX_TIMESTAMP`, which
    /// reads `DATETIME` in the *session* time zone. Rows are written UTC, and a
    /// connection landing on a host set to anything else would seed every hold
    /// time off by the offset.
    pub fn last_seen(&mut self) -> DbResult<Vec<(String, String, i64)>> {
        Ok(self.conn.query_map(
            "SELECT topic, COALESCE(value, ''), \
                    TIMESTAMPDIFF(MICROSECOND, '1970-01-01 00:00:00.000000', observed_at) \
             FROM bus_now",
            |(topic, value, at): (String, String, i64)| (topic, value, at),
        )?)
    }

    /// Beat the session. A session whose heartbeat stopped with no `ended_at`
    /// was killed rather than closed, and the range after it is "we were not
    /// watching" — never "the bench was quiet".
    pub fn heartbeat(&mut self) -> DbResult<()> {
        Ok(self.conn.exec_drop(
            "UPDATE bus_session SET heartbeat_at = :t WHERE session_guid = :g",
            params! { "t" => datetime6(now_us()), "g" => self.session_guid.to_vec() },
        )?)
    }

    /// Close the session with a stated reason, so the gap after it reads as
    /// deliberate.
    pub fn close(&mut self, reason: &str) -> DbResult<()> {
        let t = datetime6(now_us());
        Ok(self.conn.exec_drop(
            "UPDATE bus_session SET ended_at = :t, heartbeat_at = :t, end_reason = :r \
             WHERE session_guid = :g",
            params! { "t" => t, "r" => reason, "g" => self.session_guid.to_vec() },
        )?)
    }
}

/// Insert the nine type rows if they are not already there, and return the map.
fn ensure_type_tree(conn: &mut Conn) -> mysql::Result<TypeIds> {
    let mut ids: HashMap<String, [u8; 16]> = HashMap::new();
    let mut by_path: HashMap<&str, [u8; 16]> = HashMap::new();
    for (slug, name, parent_path, depth, path) in TYPE_TREE {
        let existing: Option<Vec<u8>> =
            conn.exec_first("SELECT type_guid FROM bus_type WHERE materialised_path = ?", (path,))?;
        let guid = match existing {
            Some(v) => to_guid(&v),
            None => {
                let g = new_guid();
                let parent = parent_path.map(|p| by_path[p].to_vec());
                conn.exec_drop(
                    format!("INSERT INTO bus_type ({}) VALUES (:g, :p, :s, :n, :d, :path)", cols(TYPE_INSERT)),
                    params! {
                        "g" => g.to_vec(), "p" => parent, "s" => *slug,
                        "n" => *name, "d" => *depth, "path" => *path,
                    },
                )?;
                g
            }
        };
        by_path.insert(path, guid);
        ids.insert(slug.to_string(), guid);
    }
    Ok(TypeIds(ids))
}

fn insert_identity(
    tx: &mut Transaction<'_>,
    guid: [u8; 16],
    type_guid: [u8; 16],
    at_us: i64,
) -> mysql::Result<()> {
    tx.exec_drop(
        format!("INSERT INTO bus_identity ({}) VALUES (:g, :t, :at)", cols(IDENTITY_INSERT)),
        params! { "g" => guid.to_vec(), "t" => type_guid.to_vec(), "at" => datetime6(at_us) },
    )
}

fn new_guid() -> [u8; 16] {
    *uuid::Uuid::now_v7().as_bytes()
}

fn to_guid(bytes: &[u8]) -> [u8; 16] {
    let mut g = [0u8; 16];
    let n = bytes.len().min(16);
    g[..n].copy_from_slice(&bytes[..n]);
    g
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Microseconds since the Unix epoch.
pub fn now_us() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

/// Format epoch microseconds as a MariaDB `DATETIME(6)` literal, in UTC.
///
/// Written out rather than pulled from `chrono` because this is the only date
/// arithmetic the crate does, and the capture's timestamps are the thing being
/// proven — a dependency here would have to be trusted, whereas this is tested
/// against known instants at the bottom of the file.
///
/// UTC, not local: a capture whose timestamps shift twice a year has a
/// `held_us` that is wrong by an hour on two days of the year, in opposite
/// directions, on exactly the nights a bench is most likely to be watched.
pub fn datetime6(us: i64) -> String {
    let secs = us.div_euclid(1_000_000);
    let micros = us.rem_euclid(1_000_000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (hh, mm, ss) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    format!("{y:04}-{m:02}-{d:02} {hh:02}:{mm:02}:{ss:02}.{micros:06}")
}

/// Howard Hinnant's `civil_from_days`, era-based and branch-light.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The DDL this writer targets, vendored from NODE.BareMetal (see
    /// `SRC/schema/README.md`) so the check runs wherever the crate builds.
    const SCHEMA: &str = include_str!("../schema/delta-capture.mariadb.sql");

    /// Column names per `CREATE TABLE` in a DDL file: the first lower-case word
    /// of each line inside the table body. Keys and constraints are upper case.
    fn ddl_columns(ddl: &str) -> HashMap<String, Vec<String>> {
        let mut out: HashMap<String, Vec<String>> = HashMap::new();
        let mut current: Option<String> = None;
        for line in ddl.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("CREATE TABLE IF NOT EXISTS ") {
                let name = rest.split(|c: char| c == ' ' || c == '(').next().unwrap_or("").to_string();
                out.entry(name.clone()).or_default();
                current = Some(name);
                continue;
            }
            if t.starts_with(')') {
                current = None;
                continue;
            }
            let Some(table) = &current else { continue };
            let word: String = t.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_').collect();
            if !word.is_empty() && t[word.len()..].starts_with(char::is_whitespace) {
                out.get_mut(table).unwrap().push(word);
            }
        }
        out
    }

    #[test]
    fn every_column_written_exists_in_the_schema() {
        let ddl = ddl_columns(SCHEMA);
        for (table, columns) in WRITTEN {
            let have = ddl.get(*table).unwrap_or_else(|| panic!("the schema has no table {table}"));
            for c in *columns {
                assert!(have.iter().any(|h| h == c), "{table}.{c} is written by mariadb.rs but not in the schema; have {have:?}");
            }
        }
        // `last_seen` reads the view, not a table.
        assert!(SCHEMA.contains("CREATE OR REPLACE VIEW bus_now"), "bus_now view is gone");
    }

    #[test]
    fn the_column_parser_reads_the_tables() {
        let ddl = ddl_columns(SCHEMA);
        assert!(ddl["bus_delta"].contains(&"value_hash".to_string()));
        assert!(!ddl["bus_delta"].iter().any(|c| c == "primary"), "keys are not columns");
        assert_eq!(ddl.len(), 5, "bus_type, bus_identity, bus_session, bus_topic, bus_delta: {:?}", ddl.keys());
    }

    /// In the monorepo the owner's file is beside us; the copy must be it.
    #[test]
    fn the_vendored_schema_is_the_owners() {
        let owner = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../NODE.BareMetal/SRC/Core/DATABASE:schema:SQL/schema/delta-capture.mariadb.sql");
        match std::fs::read_to_string(&owner) {
            Ok(text) => assert!(
                text == SCHEMA,
                "{} changed; re-copy it to SRC/schema/ and re-run (the schema test reads the copy)",
                owner.display()
            ),
            Err(_) => eprintln!("no NODE.BareMetal beside this crate -- the vendored copy stands alone"),
        }
    }

    #[test]
    fn datetime6_matches_the_fixture_instant() {
        // The fixture's first delta: 2026-08-28 14:01:59.220000 UTC.
        assert_eq!(datetime6(1_787_925_719_220_000), "2026-08-28 14:01:59.220000");
    }

    #[test]
    fn datetime6_handles_the_epoch_and_before_it() {
        assert_eq!(datetime6(0), "1970-01-01 00:00:00.000000");
        // One microsecond before the epoch must borrow across the day, not
        // render a negative microsecond field.
        assert_eq!(datetime6(-1), "1969-12-31 23:59:59.999999");
    }

    #[test]
    fn datetime6_survives_a_leap_day() {
        // 2024-02-29 00:00:00 UTC.
        assert_eq!(datetime6(1_709_164_800_000_000), "2024-02-29 00:00:00.000000");
    }

    #[test]
    fn guids_are_time_ordered_because_they_are_v7() {
        // The reason BINARY(16) is the storage type: v7 sorts by time, so the
        // primary key index is also the timeline index.
        let a = new_guid();
        std::thread::sleep(std::time::Duration::from_millis(2));
        let b = new_guid();
        assert!(a < b, "UUIDv7 must be monotonic: {} !< {}", hex(&a), hex(&b));
    }
}
