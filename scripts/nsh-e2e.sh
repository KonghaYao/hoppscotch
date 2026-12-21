#!/usr/bin/env bash
# Use an isolated PostgreSQL cluster with CREATEDB. Only drop databases that
# this run successfully created. The supplied connection is the control DB.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${DATABASE_URL:?Set DATABASE_URL to the test PostgreSQL server}"
rust="$PWD/packages/hoppscotch-backend/rust"
if [[ -z "${BACKEND_BIN:-}" ]]; then
  cargo build --locked --manifest-path "$rust/Cargo.toml"
  export BACKEND_BIN="$rust/target/debug/hoppscotch-backend"
fi
[[ -x "$BACKEND_BIN" ]] || { echo "BACKEND_BIN must be an absolute executable path" >&2; exit 1; }

unset HOPP_ALLOW_RUNTIME_ENV ADMIN_BASELINE WEB_ORIGINAL WEB_GRAPHQL_JSON PYTHONOPTIMIZE
export VITE_BASE_URL=http://localhost:3000 VITE_SHORTCODE_BASE_URL=http://localhost:3000
export VITE_ADMIN_URL=http://127.0.0.1:3115
if [[ -z "${WEB_DIST:-}" || -z "${ADMIN_DIST:-}" ]]; then
  node packages/hoppscotch-backend/export-schema.mjs
  node scripts/nsh.mjs build
fi
if [[ -z "${WEB_DIST:-}" ]]; then
  VITE_BACKEND_API_URL=http://localhost:3178/v1 \
  VITE_BACKEND_GQL_URL=http://localhost:3178/graphql \
  VITE_BACKEND_WS_URL=ws://localhost:3178/graphql \
    node scripts/nsh.mjs web
  export WEB_DIST="$PWD/packages/hoppscotch-selfhost-web/dist"
fi
if [[ -z "${ADMIN_DIST:-}" ]]; then
  VITE_BACKEND_API_URL=http://127.0.0.1:3176/v1 \
  VITE_BACKEND_GQL_URL=http://127.0.0.1:3176/graphql \
  VITE_BACKEND_WS_URL=ws://127.0.0.1:3176/graphql \
    node scripts/nsh.mjs admin
  export ADMIN_DIST="$PWD/packages/hoppscotch-sh-admin/dist"
fi

suite() (
  local name="hopp_nsh_$(openssl rand -hex 10)"
  local url
  url=$(python3 - "$name" <<'PY'
import os, sys
from urllib.parse import urlsplit
url = urlsplit(os.environ["DATABASE_URL"])
if url.scheme not in ("postgresql", "postgres"):
    raise SystemExit("Use a PostgreSQL URI")
print(url._replace(path="/" + sys.argv[1]).geturl())
PY
)
  psql "$DATABASE_URL" -Xq -v ON_ERROR_STOP=1 -c "CREATE DATABASE $name"
  trap 'psql "$DATABASE_URL" -Xq -v ON_ERROR_STOP=1 -c "DROP DATABASE $name"' EXIT
  PORT="$1" DATABASE_URL="$url" bash "$rust/tests/run.sh" "tests/$2"
)

# The reference trace was captured before the NSH migration, with the
# GraphQL response type normalized for the old editor. Keep Rust native here.
export WEB_BASELINE="${WEB_BASELINE:-$rust/tests/web_requests_baseline.json}"
python3 - <<'PYTHON'
import os
from pathlib import Path

web, admin = (Path(os.environ[name]) for name in ("WEB_DIST", "ADMIN_DIST"))
worker = (web / "sw.js").read_text()
assets = [p.relative_to(web) for p in (web / "nsh").rglob("*")
          if p.suffix in (".js", ".wasm", ".bin")]
assert any(p.suffix == ".wasm" for p in assets), "Missing NSH WASM"
for asset in assets:
    assert asset.as_posix() in worker, f"Missing from PWA precache: {asset}"
    assert (web / asset).read_bytes() == (admin / asset).read_bytes(), asset
print(f"PASS {len(assets)} shared NSH assets and PWA precache")
PYTHON

suite 3178 web_browser.py
suite 3178 web_requests_browser.py
suite 3178 web_tabs_browser.py
suite 3178 web_navigation_browser.py
suite 3178 web_socketio_browser.py
suite 3178 web_mqtt_browser.py
suite 3176 admin_actions_browser.py
