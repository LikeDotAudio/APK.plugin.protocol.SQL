// Part of the APK.audio project — http://APK.audio — made by Anthony Kuzub
// MIT Licence. Free, for everyone, for ever. Full text in LICENSE at the root.
//! `sql-capture` — run the DataBus timeline delta capture standalone.
//!
//! Two ways to run, one binary:
//!
//!     sql-capture --config /app/config.ini --host mqtt     # the container
//!     sql-capture --env .env --seconds 30                  # a bench, bounded
//!
//! WITHOUT `--seconds` the capture runs under `apk_plugin_runner::serve`, like
//! every other plugin container: the runner publishes this crate's config.ini
//! retained, holds the last will, ticks telemetry and ANSWERS
//! `outgoing/selftest_run` for `sql` — which nothing did once the orchestrator
//! stopped hosting protocols in-process (LOOSE-sql-selftest). The capture
//! agent itself is unchanged; a capture that ends (broker lost, write failed)
//! is a return, and the runner turns a return into a non-zero exit the
//! container's restart policy acts on.
//!
//! WITH `--seconds` it is the bounded bench run it always was: no runner, no
//! retained config, a summary printed at the end.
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
    // This crate's own name and version into `incoming/api` (PLAN-3407.01).
    apk_plugin_runner::stamp!();
    // `MQTT_HOST`/`MQTT_PORT` first, the names the runner reads; `--host` and
    // `--port` override them below and are written back so the runner's own
    // session dials the same broker the capture does.
    let (mut host, mut port) = apk_plugin_runner::broker_address();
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

    // A vendor with no writer is named, not stamped on the session as if it
    // were being fed (LOOSE-sql-config).
    if let Err(why) = cfg.writer() {
        apk_plugin_runner::elog!(error, "🛑 [SQL] {why} ({})", ini.display());
        std::process::exit(1);
    }

    // A missing credential is named, not guessed at. "Could not connect" with
    // no reason is the failure this subsystem exists to stop producing.
    let database = match DatabaseConfig::from_env() {
        Ok(database) => database,
        Err(missing) => {
            apk_plugin_runner::elog!(error, "🛑 [SQL] not configured — missing: {}", missing.join(", "));
            eprintln!("    set -a; . .env; set +a     (or pass --env .env)");
            std::process::exit(1);
        }
    };

    let Some(seconds) = seconds else {
        serve_under_runner(cfg, database, &host, port, bus, &ini);
    };

    match run_capture_agent(&cfg, &database, &host, port, &bus, Some(Duration::from_secs(seconds))) {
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
            apk_plugin_runner::elog!(error, "🛑 [SQL] {e}");
            std::process::exit(1);
        }
    }
}

/// The container path: the capture as the one agent of an `apk-plugin-runner`
/// process. Never returns.
fn serve_under_runner(
    cfg: CaptureConfig,
    database: DatabaseConfig,
    host: &str,
    port: u16,
    bus: String,
    ini: &std::path::Path,
) -> ! {
    // SAFETY: as in `load_env_file` — still single-threaded; the runner, the
    // broker client and the pool do not exist until `serve` below. These two
    // make the runner's session dial the broker `--host`/`--port` named, and
    // publish the config.ini the capture actually read rather than the copy
    // compiled in, so the bus shows what is running.
    unsafe {
        std::env::set_var("MQTT_HOST", host);
        std::env::set_var("MQTT_PORT", port.to_string());
        std::env::set_var("APK_PLUGIN_CONFIG", ini);
    }
    // The compiled-in agent.toml (ROAD-3472): the runner serves GET /status and
    // GET /telemetry on 127.0.0.1:8234 — `running` until the first bus message
    // reaches the capture, `serving` after.
    apk_plugin_runner::__declare_manifest!("agent.toml");
    apk_plugin_runner::serve(
        apk_plugin_runner::Plugin {
            token: apkaudio_sql::self_test::MODULE,
            config_ini: include_str!("../../config.ini"),
            self_test: apkaudio_sql::self_test::self_test_json,
        },
        vec![(
            "run_capture_agent",
            Box::new(move |host: String, port: u16| {
                match run_capture_agent(&cfg, &database, &host, port, &bus, None) {
                    Ok(r) => apk_plugin_runner::elog!(
                        error,
                        "🛑 [SQL] capture ended ({:?}) after {} observed / {} written",
                        r.end_reason, r.observed, r.written
                    ),
                    Err(e) => apk_plugin_runner::elog!(error, "🛑 [SQL] {e}"),
                }
            }),
        )],
    )
}

fn usage() {
    eprintln!(
        "sql-capture — DataBus timeline delta capture\n\
         \n\
           --host HOST      broker host (default $MQTT_HOST, else 127.0.0.1)\n\
           --port PORT      broker port (default $MQTT_PORT, else 1883)\n\
           --seconds N      bench run: N seconds, then close cleanly and print a\n\
                            summary. Without it the capture runs forever under\n\
                            apk-plugin-runner and answers outgoing/selftest_run\n\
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
        apk_plugin_runner::elog!(warn, "⚠️  [SQL] cannot read {}", path.display());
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
