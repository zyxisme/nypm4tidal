#!/usr/bin/env bash
# Smoke-test the musl static binary: API, SPA fallback and embedded assets.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${BIN:-$ROOT/target/x86_64-unknown-linux-musl/release/nypm4tidal}"
PORT="${PORT:-33100}"
DATA_DIR="$(mktemp -d)"
LOG="$(mktemp)"

if [ ! -x "$BIN" ]; then
  echo "binary not found: $BIN (run: cargo xtask dist)" >&2
  exit 1
fi

"$BIN" --host 127.0.0.1 --port "$PORT" --data-dir "$DATA_DIR" >"$LOG" 2>&1 &
PID=$!
trap 'kill "$PID" 2>/dev/null || true; rm -rf "$DATA_DIR" "$LOG"' EXIT

for _ in $(seq 1 50); do
  if curl -fsS -m 2 "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done

check() {
  local desc="$1" path="$2" expected="$3"
  local code
  code="$(curl -sS -m 10 -o "$DATA_DIR/body" -w '%{http_code}' "http://127.0.0.1:$PORT$path")"
  if [ "$code" != "$expected" ]; then
    echo "FAIL: $desc -> HTTP $code (expected $expected)"
    cat "$DATA_DIR/body"
    exit 1
  fi
  echo "ok: $desc"
}

check "health" "/api/health" 200
if [ -n "${NYPMTIDAL_VERSION:-}" ]; then
  expected="${NYPMTIDAL_VERSION#v}"
  actual="$("$BIN" --version | tr -d '\r')"
  if [ "$actual" != "nypm4tidal $expected" ] ||
     ! grep -Fq "\"version\":\"$expected\"" "$DATA_DIR/body"; then
    echo "FAIL: expected version $expected, got '$actual' and $(cat "$DATA_DIR/body")"
    exit 1
  fi
  echo "ok: CLI and health version $expected"
fi
check "spa fallback" "/playlist/12345" 200
asset_version="$(sed -n "s|.*'/nypm4tidal.js?v=\([0-9a-f]\{16\}\)'.*|\1|p" "$DATA_DIR/body")"
test -n "$asset_version" && grep -Fq "/styles.css?v=$asset_version" "$DATA_DIR/body" || {
  echo "FAIL: HTML references inconsistent JS/CSS versions"
  exit 1
}
check "service worker" "/sw.js" 200
grep -Fq "nypm4tidal-shell-$asset_version" "$DATA_DIR/body"
check "versioned JS" "/nypm4tidal.js?v=$asset_version" 200
grep -Fq "nypm4tidal_bg.wasm?v=$asset_version" "$DATA_DIR/body"
for query in "" "?v=previous" "?v=$asset_version"; do
  curl -fsSI -m 10 "http://127.0.0.1:$PORT/nypm4tidal_bg.wasm$query" >"$DATA_DIR/headers"
  if [ "$query" = "?v=$asset_version" ]; then
    grep -iq '^cache-control: .*immutable' "$DATA_DIR/headers"
  else
    grep -iq '^cache-control: no-cache' "$DATA_DIR/headers"
  fi
done
echo "ok: shell versions and WASM cache headers"
check "embedded css" "/styles.css" 200
check "embedded wasm" "/nypm4tidal_bg.wasm" 200
check "video player library" "/vendor/shaka-player.compiled.js" 200
check "default cover" "/img/default-cover.svg" 200
check "config" "/api/config" 200
check "instance settings" "/api/settings" 200
check "invalid lyric source -> 400" "/api/lyric?id=7&source=custom" 400
check "account" "/api/account" 200
if [ "${SMOKE_ONLINE:-0}" = 1 ]; then
  check "search" "/api/search?keywords=daft+punk&kind=artist&limit=3" 200
  check "editorial page" "/api/page?name=pages/home" 200
  check "explore links" "/api/explore/links" 200
fi
check "missing search parameters -> 400" "/api/search" 400
check "playback needs login -> 401" "/api/playback?id=1" 401
check "unknown api -> 404" "/api/not-an-endpoint" 404
check "collection needs login -> 401" "/api/liked/ids" 401

echo "smoke test passed"
