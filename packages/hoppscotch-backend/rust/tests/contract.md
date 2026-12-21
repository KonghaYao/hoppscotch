# Backend contract checks

The reference is `KonghaYao/hoppscotch` at
`f690151d3f262c97305f87ddf141c6c39699b21e`. With `GENERATE_GQL_SCHEMA=true`,
the original `src/main.ts` calls `emitGQLSchemaFile`. That function passes 27
resolvers and no custom scalars to Nest's GraphQLSchemaFactory with
`numberScalarMode: 'integer'`, then calls GraphQL.js `printSchema`. The
resulting `rust/schema.gql` has 37 queries, 98 mutations and 50 subscriptions.
Its SHA-256 is `f42b7f5ff572d2b3d4b276fef6aff68dba432f2933a439b04b41ae8c5facf1ef`.

## Verify the Rust server

Run the commands from `packages/hoppscotch-backend/rust`. Provide an **empty,
disposable PostgreSQL database per command**. Tests create users, change global
settings and delete test data. They need `psql`, `curl`, OpenSSL, Python 3 with
`websockets` and Node.js with the workspace's `graphql` package. A standalone
installation of GraphQL.js 16 exposed via `NODE_PATH` also works.

```sh
cargo build --locked
DATABASE_URL="$COVERAGE_DATABASE_URL" DOCUMENT_REPORT="$PWD/coverage.txt" bash tests/coverage.sh
DATABASE_URL="$PARITY_DATABASE_URL" WORKFLOW_TRACE="$PWD/rust.json" bash tests/run.sh tests/compare_workflows.py
```

The first test runs the full suite, including introspection and frontend
document validation. The observer associates the latest file read with the
exact operation text sent through urllib or the WebSocket client. It counts
sends including expected API rejections and fails if any frontend document
is absent. Some operations occur in multiple packages. The count represents
files and includes no browser interaction. The optional report contains only
paths, transport and counts.

The second test checks 130 calls to 101 frontend documents against
`original-workflows.json`. It uses fixture users and signed access tokens.
Successful responses are compared by normalized GraphQL data and rejected
calls by their error message list. Generated IDs are mapped consistently
across calls, timestamps must be timezone-aware, and issued tokens must be
nonempty. JSON-encoded fields are compared structurally. The personal
environment list has no declared ordering in the original service, so it is
sorted for comparison. Other lists retain their order. The trace contains
document paths, SHA-256 digests and the expected rejection flag. The comparison
excludes stack traces, error extensions, elapsed time and raw secrets.

To run the schema check independently, use `node tests/validate-contract.mjs`.
Pass an introspection URL as the first argument to also compare a live server's
types, fields, enum values, defaults, deprecations and nullability. Descriptions
and declaration order are ignored.

## Regenerate the original trace

Use a separate checkout of the reference commit with its original backend
dependencies installed and its Prisma client generated from
`prisma/schema.prisma` (Prisma 7.10.1). The recorder uses Node.js 24, the
checkout's own TypeScript compiler options, and the original application entry
point. It applies the original migrations, verifies the generated SDL
byte-for-byte and runs the original HTTP server against another empty database.
Use an isolated development environment without production configuration.

```sh
export ORIGINAL_BACKEND=/absolute/path/to/original/packages/hoppscotch-backend
export WORKFLOW_TRACE="$PWD/original-new.json"
DATABASE_URL="$ORIGINAL_DATABASE_URL" bash tests/record-original.sh
cmp "$WORKFLOW_TRACE" tests/original-workflows.json
```

Review changes to the trace alongside frontend documents and operation
semantics before replacing the checked-in reference. Only the recorder needs
the original backend. The Rust server has no runtime dependency on it.

## Browser regression tests

Run `mise run test:e2e` from the repository root for the full NSH browser suite.
See the [frontend guide](../../../hoppscotch-nsh/README.md) for the locked NSH
tools and reference comparisons. For the individual smoke tests below, use
a shell with the same NSH tools and runtime on PATH and in NSH_RUNTIME.

Use Python Playwright 1.62 and Chromium (`python3 -m playwright install chromium`
or set CHROMIUM to an existing executable). Install the pnpm workspace first.
Each invocation below requires its own empty database. Both scenarios run a
local SMTP receiver, seed an account and mark onboarding complete, then sign
in through the real UI. Set BROWSER_EVIDENCE to an existing directory to save
screenshots. The tests do not contact external identity providers.

```sh
# From packages/hoppscotch-backend/rust
DATABASE_URL="$ADMIN_BROWSER_DATABASE_URL" bash tests/admin-browser.sh

# Build selfhost-web with endpoints matching tests/web_browser.py.
unset HOPP_ALLOW_RUNTIME_ENV
export VITE_BASE_URL=http://localhost:3000 VITE_SHORTCODE_BASE_URL=http://localhost:3000
export PORT=3178 VITE_BACKEND_API_URL=http://localhost:3178/v1
export VITE_BACKEND_GQL_URL=http://localhost:3178/graphql
export VITE_BACKEND_WS_URL=ws://localhost:3178/graphql
node ../export-schema.mjs
(cd ../../hoppscotch-common && pnpm run gql-codegen)
(cd ../../hoppscotch-selfhost-web && pnpm run gql-codegen && pnpm run build)
cargo build --locked
WEB_DIST="$PWD/../../hoppscotch-selfhost-web/dist" DATABASE_URL="$WEB_BROWSER_DATABASE_URL" bash tests/run.sh tests/web_browser.py
```

The admin scenario checks cookie rotation and workspace ownership, creation
and rename after reload. The web scenario verifies first-login settings and
collection creation, then reads both back in a new context with only cookies.
To exercise a release binary, build with --release and set BACKEND_BIN to
the absolute path of the release executable.
