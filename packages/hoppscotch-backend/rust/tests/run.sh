#!/usr/bin/env bash
# This suite changes global settings and creates users. Refuse to touch non-empty databases.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${DATABASE_URL:?Use an empty disposable PostgreSQL database}"
[[ "$(psql "$DATABASE_URL" -XAtc "SELECT count(*) FROM pg_tables WHERE schemaname=current_schema()")" == 0 ]] || {
  echo "Use an empty test database" >&2
  exit 1
}
JWT_SECRET="$(openssl rand -hex 32)"
DATA_ENCRYPTION_KEY="$(openssl rand -hex 16)"
export JWT_SECRET DATA_ENCRYPTION_KEY ALLOW_ANALYTICS_COLLECTION=false
export VITE_ALLOWED_AUTH_PROVIDERS=EMAIL MAILER_SMTP_ENABLE=false VITE_BASE_URL=http://localhost:3000
export RATE_LIMIT_MAX=10000 HOST=127.0.0.1 PORT="${PORT:-3170}" PRODUCTION=false
export ROOT="http://$HOST:$PORT" VITE_BACKEND_API_URL="http://$HOST:$PORT/v1"
export WHITELISTED_ORIGINS="$VITE_BASE_URL,${VITE_ADMIN_URL:-http://localhost:3100}" NO_PROXY=localhost,127.0.0.1 no_proxy=localhost,127.0.0.1
unset PYTHONOPTIMIZE
bin="${BACKEND_BIN:-./target/debug/hoppscotch-backend}"
"$bin" migrate
"$bin" migrate
"$bin" serve &
pid=$!
trap 'kill "$pid" 2>/dev/null || true; wait "$pid" || true' EXIT
for _ in {1..100}; do
    kill -0 "$pid" || exit 1
    if curl -fs "$ROOT/health" >/dev/null; then break; fi
    sleep .1
done
test "$(curl -fsS "$ROOT/ping")" = Success
if [ "$#" == 0 ]; then
    node tests/validate-contract.mjs "$ROOT/graphql"
    set -- tests/*_e2e.py
fi
for test in "$@"; do
    echo "Running $test"
    if [[ -n "${DOCUMENT_LOG:-}" ]]; then
        python3 tests/document_coverage.py "$test"
    else
        python3 "$test"
    fi
done
