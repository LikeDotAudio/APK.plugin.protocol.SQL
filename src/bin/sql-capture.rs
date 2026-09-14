// Part of the APK.audio project — http://APK.audio — made by Anthony Kuzub
// MIT Licence. Free, for everyone, for ever. Full text in LICENSE at the root.
//! `sql-capture` — run the DataBus timeline delta capture standalone.
//!
//! The orchestrator runs this agent in-process alongside every other protocol,
//! but a capture is also the thing you most want to point at a bench for ninety
//! seconds and then read the tables. That is what this binary is for.
//!
//!     sql-capture --env .env --seconds 30
//!
//! Credentials come from the environment — the same six `APK_SQL_*` names used
//! by `apply-schema.sh`, `test-connection.sh` and the GitHub repository secrets.
//! `--env` is a convenience that loads them from a file; it is not a second
//! configuration mechanism, and it never reads `config.ini`, which is published
//! retained to the broker and must therefore never hold a credential.

use std::path::PathBuf;
use std::time::Duration;

use apkaudio_sql::agent::{run_capture_agent, CaptureConfig};
use apkaudio_sql::mariadb::DatabaseConfig;

fn main() {
    let mut host = "127.0.0.1".to_string();
    let mut port: u16 = 1883;
    let mut seconds: Option<u64> = None;
    let mut bus = "local".to_string();
    let mut config: Option<PathBuf> = None;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        let next = |i: usize| args.get(i + 1).cloned().unwrap_or_default();
        match args[i].as_str() {
            "--host" => { host = next(i); i += 2 }
            "--port" => { port = next(i).parse().unwrap_or(1883); i += 2 }
            "--seconds" => { seconds = next(i).parse().ok(); i += 2 }
            "--bus" => { bus = next(i); i += 2 }
            "--config" => { config = Some(PathBuf::from(next(i))); i += 2 }
            "--env" => { load_env_file(&PathBuf::from(next(i))); i += 2 }
            "-h" | "--help" => { usage(); return }
            other => { eprintln!("unknown argument: {other}"); usage(); std::process::exit(2) }
        }
    }

    let ini = config.unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("config.ini")
    });
    let cfg = CaptureConfig::from_ini(&ini);
    if !cfg.enabled {
        println!("⏭️  [SQL] enabled = false in {} — nothing to do.", ini.display());
        return;
    }

    // A missing credential is named, not guessed at. "Could not connect" with
    // no reason is the failure this subsystem exists to stop producing.
    let database = match DatabaseConfig::from_env() {
        Ok(database) => database,
        Err(missing) => {
            eprintln!("🛑 [SQL] not configured — missing: {}", missing.join(", "));
            eprintln!("    set -a; . .env; set +a     (or pass --env .env)");
            std::process::exit(1);
        }
    };

    match run_capture_agent(&cfg, &database, &host, port, &bus, seconds.map(Duration::from_secs)) {
        Ok(r) => {
            let suppressed = r.observed.saturating_sub(r.written);
            println!();
            println!("session      {}", r.session_guid);
            println!("observed     {}", r.observed);
            println!("written      {}  ← rows in bus_delta", r.written);
            println!("suppressed   {suppressed}  ← republished identical payloads, not rows");
            println!("topics held  {}", r.topics_held);
            println!("ended        {:?}", r.end_reason);
        }
        Err(e) => {
            eprintln!("🛑 [SQL] {e}");
            std::process::exit(1);
        }
    }
}

fn usage() {
    eprintln!(
        "sql-capture — DataBus timeline delta capture\n\
         \n\
           --host HOST      broker host (default 127.0.0.1)\n\
           --port PORT      broker port (default 1883)\n\
           --seconds N      run for N seconds, then close the session cleanly\n\
           --bus NAME       bus label recorded on every row (default: local)\n\
           --config PATH    config.ini to read (default: the crate's own)\n\
           --env PATH       load APK_SQL_* from an env file before starting\n"
    );
}

/// Minimal `.env` reader — `KEY=value`, with optional surrounding quotes.
///
/// Deliberately not a dotenv dependency: this reads six names into the process
/// environment at startup and nothing else, and a credential path is a poor
/// place to add a crate that can do more than it is being asked to.
fn load_env_file(path: &PathBuf) {
    let Ok(text) = std::fs::read_to_string(path) else {
        eprintln!("⚠️  [SQL] cannot read {}", path.display());
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let v = v.trim();
        let v = v
            .strip_prefix('\'').and_then(|s| s.strip_suffix('\''))
            .or_else(|| v.strip_prefix('"').and_then(|s| s.strip_suffix('"')))
            .unwrap_or(v);
        // SAFETY: edition 2024 made `set_var` unsafe because mutating the
        // environment races any other thread reading it. There is no other
        // thread yet — this is called from the argument loop at the top of
        // `main`, before the runtime, the broker client or the pool exist.
        // Moving this call after a spawn is the thing that breaks it.
        unsafe { std::env::set_var(k.trim(), v) };
    }
}
