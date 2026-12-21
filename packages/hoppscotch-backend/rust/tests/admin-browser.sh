#!/usr/bin/env bash
# Install workspace dependencies and Python Playwright + Chromium beforehand.
# Run this script with a fresh disposable PostgreSQL DATABASE_URL.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${DATABASE_URL:?Use a new disposable PostgreSQL database}"
export PORT="${PORT:-3176}"
export VITE_ADMIN_URL="${VITE_ADMIN_URL:-http://127.0.0.1:3115}"
export VITE_BACKEND_GQL_URL="http://127.0.0.1:$PORT/graphql"
export VITE_BACKEND_API_URL="http://127.0.0.1:$PORT/v1"
export VITE_BASE_URL="http://localhost:3000"
export VITE_SHORTCODE_BASE_URL="$VITE_BASE_URL"
unset HOPP_ALLOW_RUNTIME_ENV
cargo build --locked
node ../export-schema.mjs
admin="$(cd ../../hoppscotch-sh-admin && pwd)"
export ADMIN_DIST="$admin/dist"
(
    cd "$admin"
    pnpm run gql-codegen
    pnpm run build
)
exec bash tests/run.sh tests/admin_browser.py
