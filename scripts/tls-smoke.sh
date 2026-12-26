#!/usr/bin/env bash
# Test native HTTPS (rustls) with a short-lived local CA.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${BIN:-$ROOT/target/x86_64-unknown-linux-musl/release/nypm4tidal}"
PORT="${PORT:-33101}"
TMP="$(mktemp -d)"
LOG="$TMP/server.log"
CERT="$TMP/cert.pem"
KEY="$TMP/key.pem"
BODY="$TMP/body"

if [ ! -x "$BIN" ]; then
  echo "binary not found: $BIN (run: cargo xtask dist)" >&2
  exit 1
fi

CA="$TMP/ca.pem"
cleanup() {
  if [ -n "${PID:-}" ]; then kill "$PID" 2>/dev/null || true; fi
  rm -rf "$TMP"
}
trap cleanup EXIT

# A separate test CA works with both OpenSSL and Schannel clients. Keep
# trust local to curl, and keep Git Bash from treating the subject as a path.
export MSYS2_ARG_CONV_EXCL='/CN='
openssl req -x509 -newkey rsa:2048 -nodes -days 1 \
  -keyout "$TMP/ca.key" -out "$CA" -subj "/CN=nypm4tidal test CA" \
  -addext 'basicConstraints=critical,CA:TRUE' >/dev/null 2>&1
openssl req -new -newkey rsa:2048 -nodes -keyout "$KEY" -out "$TMP/server.csr" \
  -subj "/CN=localhost" >/dev/null 2>&1
printf '%s\n' 'subjectAltName=DNS:localhost,IP:127.0.0.1' 'extendedKeyUsage=serverAuth' >"$TMP/server.ext"
openssl x509 -req -in "$TMP/server.csr" -CA "$CA" -CAkey "$TMP/ca.key" \
  -CAcreateserial -days 1 -extfile "$TMP/server.ext" -out "$CERT"

"$BIN" --host 127.0.0.1 --port "$PORT" --data-dir "$TMP/data" \
  --tls-cert "$CERT" --tls-key "$KEY" >"$LOG" 2>&1 &
PID=$!

# Schannel can require a trusted Windows root even with --cacert. Use the
# same local CA through OpenSSL instead of modifying the system trust store.
request() {
  local path="$1"
  if curl --version | grep -q Schannel; then
    printf 'GET %s HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n' "$path" |
      openssl s_client -quiet -verify_return_error -verify_ip 127.0.0.1 \
        -connect "127.0.0.1:$PORT" -CAfile "$CA" >"$BODY" || return 1
    local protocol status rest
    read -r protocol status rest <"$BODY"
    printf '%s' "$status"
  else
    curl -sS -m 10 --cacert "$CA" -o "$BODY" -w '%{http_code}' "https://127.0.0.1:$PORT$path"
  fi
}

for _ in $(seq 1 50); do
  if request /api/health >/dev/null 2>&1; then
    break
  fi
  sleep 0.1
done

check_https() {
  local desc="$1" path="$2" expected="$3"
  local code
  code="$(request "$path")"
  if [ "$code" != "$expected" ]; then
    echo "FAIL: $desc -> HTTP $code (expected $expected)"
    cat "$BODY"
    exit 1
  fi
  echo "ok: $desc"
}

check_https "https health" "/api/health" 200
check_https "https spa fallback" "/playlist/12345" 200
check_https "https embedded wasm" "/nypm4tidal_bg.wasm" 200

if curl --version | grep -q HTTP2; then
  version="$(curl -sS -m 10 --http2 --cacert "$CA" -o /dev/null -w '%{http_version}' \
    "https://127.0.0.1:$PORT/api/health")"
  if [ "$version" != "2" ]; then
    echo "FAIL: ALPN did not negotiate HTTP/2 (got HTTP/$version)"
    exit 1
  fi
  echo "ok: https ALPN HTTP/2"
elif command -v node >/dev/null 2>&1; then
  # Git for Windows ships curl without HTTP/2. Test a real h2 request using
  # Node's built-in client with trust scoped to the same temporary CA.
  node - "$PORT" "$CA" <<'JS'
const fs = require('fs');
const http2 = require('http2');
const client = http2.connect('https://127.0.0.1:' + process.argv[2], {
  ca: fs.readFileSync(process.argv[3]),
  servername: 'localhost',
});
client.setTimeout(10000, () => client.destroy(new Error('HTTP/2 timeout')));
const request = client.request({ ':path': '/api/health' });
request.on('response', headers => {
  if (client.alpnProtocol !== 'h2' || headers[':status'] !== 200) {
    throw new Error('HTTP/2 health check failed');
  }
  console.log('ok: https ALPN HTTP/2');
});
request.on('end', () => client.close());
request.resume();
request.end();
JS
fi

# A plain-HTTP request to the TLS port must not be served as a normal response.
if curl -sS -m 5 -o /dev/null "http://127.0.0.1:$PORT/api/health" 2>/dev/null; then
  echo "FAIL: plain HTTP unexpectedly succeeded on TLS port"
  exit 1
fi
echo "ok: plain HTTP rejected on TLS port"

echo "tls smoke test passed"
