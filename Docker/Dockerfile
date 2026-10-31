# syntax=docker/dockerfile:1
# PLUGIN.SQL — the bus timeline capture image (`sql-capture`), run as
# Broker-SqlCapture by PODS/POD.databus/DATABUS.Broker.MQTT's compose.
#   BuildKit only (RUN --mount=type=secret): build through compose (the broker
#   stack's, or any compose file naming this Dockerfile with `secrets:`), or
#   `docker buildx build --secret id=apk_deps_token,env=APK_DEPS_TOKEN
#       -t broker-sqlcapture:0.1.0 -t broker-sqlcapture:local
#       -f PODS/POD.THICK/PLUGINS/PLUGIN.SQL/Docker/Dockerfile PODS/POD.THICK/PLUGINS/PLUGIN.SQL/SRC`
#
# THE RECIPE LIVES WITH THE SOURCE (audit 2026-10-30; it was the broker stack's
# Docker/Dockerfile, which copied runner and contracts out of the checkout).
# THE CONTEXT IS THIS REPO'S SRC/ AND NOTHING ELSE. apkaudio-sql is its own
# cargo workspace (PLAN-3406.01) and names apk-plugin-runner and
# apkaudio-contracts from APK.plugin.SDK by the tag SRC/Cargo.toml pins; SRC/Cargo.lock
# records that tag's commit, so `--locked` builds exactly what `cargo test`
# passed in a standalone clone, and `git archive HEAD:SRC` is a full context.
# The ignore list is SRC/.dockerignore (target/ and the generated .cargo/).
# Image tags: broker-sqlcapture:<Cargo.toml version> and :local.

# ---------- build ----------
FROM rust:1.94-bookworm AS build

# pkg-config only: `mysql` is pinned with default-features off, so the
# dependency set is pure Rust and needs no C toolchain.
RUN apt-get update && apt-get install -y --no-install-recommends \
        pkg-config \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

# Not the default <workspace>/target: cargo puts <target-dir>/*/deps on
# LD_LIBRARY_PATH, and a path with a colon breaks it.
ENV CARGO_TARGET_DIR=/src/target

COPY . ./

# PRIVATE SIBLING: apkaudio-mqtt (LIB.MQTT, tag mqtt-v0.3.0) is a private
# repository; the SDK is public. The token arrives as a BuildKit SECRET, never a
# build arg, so it is in no layer and no image history — the same
# APK_DEPS_TOKEN plugin CI uses. Compose:
#   build: { secrets: [apk_deps_token] }   +   secrets: { apk_deps_token: { environment: APK_DEPS_TOKEN } }
# By hand: APK_DEPS_TOKEN=$(gh auth token) docker buildx build --secret id=apk_deps_token,env=APK_DEPS_TOKEN …
# Without it the fetch of LIB.MQTT fails with "failed to authenticate".
ENV CARGO_NET_GIT_FETCH_WITH_CLI=true
RUN --mount=type=secret,id=apk_deps_token,required=false \
    if [ -s /run/secrets/apk_deps_token ]; then \
      git config --global url."https://x-access-token:$(cat /run/secrets/apk_deps_token)@github.com/".insteadOf "https://github.com/"; \
    fi \
 && cargo build --release --locked --bin sql-capture \
 && rm -f /root/.gitconfig

# ---------- runtime ----------
FROM debian:bookworm-slim AS runtime

# ca-certificates for a MariaDB host that is not the container beside us;
# mosquitto-clients is the documented debug path from inside the stack.
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates mosquitto-clients \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

COPY --from=build /src/target/release/sql-capture /usr/local/bin/

# ⚠️ THE CONFIG IS STAGED AND THEN NAMED ON THE COMMAND LINE: sql-capture
#    defaults --config to env!("CARGO_MANIFEST_DIR")/config.ini, a COMPILE-TIME
#    path inside the build stage that does not exist here. Left to the default
#    it reads a missing file, `enabled` comes back false and it exits 0 having
#    captured nothing. The compose passes --config /app/config.ini.
COPY config.ini /app/config.ini

# NO CREDENTIALS ARE BAKED IN: the APK_SQL_* and APK_MQTT_* names arrive from
# the environment at run time, never from config.ini (published RETAINED).
ENTRYPOINT ["sql-capture"]
