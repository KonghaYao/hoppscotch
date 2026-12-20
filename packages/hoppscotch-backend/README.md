# Hoppscotch backend

The HTTP API, GraphQL queries and subscriptions, authentication, admin API,
mail, mock servers, published docs and database migrations run in a single
Rust executable. It uses Axum, async-graphql and SQLx with PostgreSQL.
The existing pnpm commands export the same schema used by the Rust service
to the frontend code generators. The server itself runs without Node or Prisma.

## Build and start

Use Rust 1.91.1, a C toolchain, pkg-config, OpenSSL development headers and a
PostgreSQL database with pg_trgm available. Run from this package directory.
Start from the repository's .env.example and supply your own values via the
environment or a parent .env file. Point DATABASE_URL at the actual host
(use localhost for a local database). For a new installation, generate a
unique 32-byte DATA_ENCRYPTION_KEY with `openssl rand -hex 16` and store it
securely. Keep that same key across restarts and upgrades.

```sh
cd rust
cargo build --locked --release
./target/release/hoppscotch-backend migrate
./target/release/hoppscotch-backend serve
```

The default listener is 0.0.0.0 on port 3170. Set HOST=127.0.0.1 for local
testing. GET /health checks PostgreSQL and GET /ping checks the process.
POST /graphql and WebSocket upgrades on /graphql share the same schema.
Both graphql-ws and graphql-transport-ws are supported. Open /api-docs for
the REST explorer. Production mode shows the infrastructure API there.

Set VITE_BASE_URL, VITE_ADMIN_URL and VITE_BACKEND_API_URL to the externally
reachable URLs. Set PRODUCTION=true with a comma-separated WHITELISTED_ORIGINS
list behind a TLS terminator. Enable TRUST_PROXY only when the trusted proxy
replaces incoming forwarding headers. Complete setup in the admin dashboard
and configure the mail or OAuth providers before testing sign-in. Analytics
are opt-in. In the standalone production Docker image Caddy listens on 3170
and forwards requests to the application on port 8080.

## Upgrade an existing instance

Back up PostgreSQL and the original encryption key. Rehearse the upgrade on
a restored copy. Stop writes, run the new binary's migrate command, then start
the new service and verify login and collection access. For rollback restore
the backup together with the old service and key. No down migration is run.

The binary embeds the SQL in prisma/migrations at compile time. A transaction
and advisory lock protect migration execution. Existing _prisma_migrations
rows are checked before applying pending SQL. Investigate unresolved, unknown
or modified ledger entries before retrying. For a custom ?schema= value the
target schema must already exist. The migration account needs permission to
create the tables, indexes and pg_trgm extension. The schema.prisma file is
kept for reference. Rebuild the executable after adding a migration.

## Development and testing

From the repository root run `pnpm gen-gql` to refresh the schema for web,
admin and desktop builds. The backend's `schema` command prints the same SDL
without connecting to a database. Keep rust/schema.gql in sync with resolvers.

From rust/ run `cargo fmt --check` and `cargo test --locked`. See the
[contract test guide](rust/tests/contract.md) for the full HTTP, WebSocket,
SMTP and migration suite, frontend operation coverage, baseline comparison
and browser scenarios. Use a separate empty disposable database for each
test invocation. Tests change instance settings and create test accounts.

## Operational limits and behavior

- Subscriptions and rate limits are process-local. Use one service instance
  for live collaboration. The in-memory event channel holds 256 messages.
- The service limits request bodies to 100 MiB, GraphQL depth to 32 and
  normal operation complexity to 50. Collection export rejects depth 128
  and the duplicate notification limits its encoded child list to 16 MiB.
- Authorization is checked again during live event delivery. Infrastructure
  token issuers must still have admin access. Sensitive headers are redacted
  in mock logs and secret environment values are omitted from public docs.
- Test real OAuth callbacks, outbound SMTP with TLS, wildcard mock DNS and
  production proxy routing against your deployment before rollout.

The offline Swagger UI assets in rust/api are from swagger-ui-dist 5.34.1.
The accompanying license and notices are included in the same directory.
