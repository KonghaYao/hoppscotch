#!/usr/bin/env bash
# Run the unmodified pre-migration checkout in an isolated test environment.
set -euo pipefail
: "${DATABASE_URL:?Provide a fresh disposable PostgreSQL database}"
: "${ORIGINAL_BACKEND:?Path to the original packages/hoppscotch-backend}"
: "${WORKFLOW_TRACE:?Absolute path for a new JSON trace}"
[[ "$WORKFLOW_TRACE" = /* && ! -e "$WORKFLOW_TRACE" ]]
tests=$(cd "$(dirname "$0")" && pwd)
cd "$ORIGINAL_BACKEND"
test -f src/generated/prisma/client.ts
test -f src/gql-schema.ts
[[ "$(psql "$DATABASE_URL" -XAtc 'SELECT count(*) FROM pg_tables WHERE schemaname=current_schema()')" == 0 ]] || {
    echo "Use an empty disposable database" >&2
    exit 1
}
export NODE_PATH="$PWD/node_modules:$PWD"
export PORT="${PORT:-3170}" PRODUCTION=false VITE_BASE_URL=http://localhost:3000
export ROOT="http://127.0.0.1:$PORT" WHITELISTED_ORIGINS="$VITE_BASE_URL"
export VITE_BACKEND_API_URL="$ROOT/v1" NO_PROXY=127.0.0.1,localhost no_proxy=127.0.0.1,localhost
export DATA_ENCRYPTION_KEY="$(openssl rand -hex 16)" JWT_SECRET="$(openssl rand -hex 32)"
unset PYTHONOPTIMIZE GENERATE_GQL_SCHEMA WORKFLOW_BASELINE
for sql in prisma/migrations/*/migration.sql; do
    psql "$DATABASE_URL" -Xq -v ON_ERROR_STOP=1 -f "$sql"
done
tmp=$(mktemp -d)
cleanup() {
    if [[ -n "${pid:-}" ]]; then
        kill "$pid" 2>/dev/null || true
        wait "$pid" || true
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT

# Use the checkout's own TypeScript options, including decorator metadata.
# No service, resolver, guard, database adapter or HTTP route is stubbed.
cat > "$tmp/register.cjs" <<'JS'
require("reflect-metadata")
const fs = require("node:fs")
const ts = require("typescript")
const options = require(process.cwd() + "/tsconfig.json").compilerOptions
const compilerOptions = ts.convertCompilerOptionsFromJson(options, process.cwd()).options
require.extensions[".ts"] = (module, fileName) => {
  const source = fs.readFileSync(fileName, "utf8")
  module._compile(ts.transpileModule(source, { fileName, compilerOptions }).outputText, fileName)
}
JS
node_ts=(node --no-experimental-strip-types -r "$tmp/register.cjs")
GENERATE_GQL_SCHEMA=true GQL_SCHEMA_EMIT_LOCATION="$tmp/schema.gql" \
    "${node_ts[@]}" -e "require('./src/main')"
cmp "$tmp/schema.gql" "$tests/../schema.gql"

# Start with the original encrypted defaults and a known per-run JWT secret
# for common.py. Mail and telemetry stay disabled on the disposable instance.
"${node_ts[@]}" - <<'JS'
const { PrismaService } = require("./src/prisma/prisma.service")
const { getDefaultInfraConfigs, disconnectSharedPrismaInstance } = require("./src/infra-config/helper")
const { encrypt } = require("./src/utils")
async function seed() {
  const prisma = new PrismaService()
  const data = await getDefaultInfraConfigs()
  for (const row of data) {
    if (row.name === "JWT_SECRET") row.value = encrypt(process.env.JWT_SECRET)
    if (["ALLOW_ANALYTICS_COLLECTION", "MAILER_SMTP_ENABLE"].includes(row.name)) row.value = "false"
    if (row.name === "RATE_LIMIT_MAX") row.value = "1000"
  }
  await prisma.infraConfig.createMany({ data })
  await disconnectSharedPrismaInstance()
  await prisma.onModuleDestroy()
}
seed().catch(e => { console.error(e); process.exit(1) })
JS
"${node_ts[@]}" -e "require('./src/main')" > "$tmp/original.log" 2>&1 &
pid=$!
for _ in {1..200}; do
    if ! kill -0 "$pid"; then tail -40 "$tmp/original.log" >&2; exit 1; fi
    if curl -s "$ROOT" >/dev/null; then break; fi
    sleep .2
done
node "$tests/validate-contract.mjs" "$ROOT/graphql"
WORKFLOW_RECORD_ORIGINAL=1 python3 "$tests/compare_workflows.py"
