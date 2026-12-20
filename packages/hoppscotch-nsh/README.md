# Hoppscotch NSH UI

The self-hosted client and admin console embed the same [NSH](https://github.com/longbridge/nsh) 0.9.0 Web application. The Rust API and PostgreSQL schema are unchanged. NSH renders these controls from `App.tsx`.

| Region | NSH owns | Host owns |
| --- | --- | --- |
| navigation | Responsive main and admin links, current route and branding | Router guards, translated labels, URLs and drawer state |
| realtime | Protocol tabs and active destination | WebSocket, SSE, Socket.IO and MQTT editors and transports |
| rest | Send and cancel | URL, request details, shortcuts, history and execution |
| graphql, query | Connect, disconnect, run, stop and save actions | Editors, operation selection, schema, subscriptions and persistence |
| dashboard | Loading, error and count cards | Admin permissions and metrics query |

`host/NshSurface.vue` passes a serializable display model and theme to a player. The only NSH host capability is `action`. Each host validates the action before it invokes an existing command. Credentials, request headers and bodies stay in the host. Each region has one active outlet per page. A route or tab change reuses its player and releases the previous callbacks. All regions share one WASM download. There is no second router or legacy control renderer.

## Set up

From the repository root, use mise 2026.12.1 or newer on Linux (glibc 2.39 or newer) or macOS, on x64 or arm64. Inspect the checked-in tool definitions before trusting a new checkout. The lock pins the CLI and the separate Web runtime. Configure the root `.env` for the [Rust API](../hoppscotch-backend/README.md) before starting the hosts.

```sh
mise install --locked
mise exec -- corepack enable pnpm
test -f .env || cp .env.example .env
mise exec -- pnpm install --frozen-lockfile
mise run verify
mise run dev
```

- `mise run check` runs `nsh check`. Set `NSH_TSC` to an installed compiler for offline checks.
- `mise run test` runs the headless NSH tests. `mise run verify` combines checks, tests and Web packaging.
- `mise run build` builds both production sites. For one site use `mise exec -- pnpm --filter @hoppscotch/selfhost-web build` or `mise exec -- pnpm --filter hoppscotch-sh-admin build --base /admin/`. Use a matching `VITE_ADMIN_URL` for subpath deployments. Set `HOPP_SOURCEMAP=true` for web source maps.
- `scripts/nsh.mjs` runs `nsh package --target web` and exports the application descriptor and its local files. Vite still bundles the Vue host, editor workers and PWA. Changes to the NSH source trigger repackaging in development. The cache under `.nsh/site` is disposable. Container and desktop jobs can consume a matching package with `HOPP_NSH_PREBUILT=1`. A missing or stale package fails the build.
- Serve the emitted `nsh/` directory next to each site's HTML. Serve `.wasm` as `application/wasm` and JS modules as JavaScript. A site policy must permit WebAssembly compilation. Check the configured base path if the server returns the SPA HTML for runtime requests.

## End-to-end tests

Use a local test PostgreSQL server with permission to create databases. Install Rust 1.91.1, psql, curl, OpenSSL and Python 3.12 with the packages below. Use the same Python environment for installation and the test command. The suite builds the Rust API and both hosts, uses local SMTP and HTTP fixtures and runs Chromium against the live API. Ports 3000, 3115, 3176 and 3178 must be free.

```sh
mise exec -- python3 -m venv packages/hoppscotch-nsh/.nsh/venv
. packages/hoppscotch-nsh/.nsh/venv/bin/activate
python3 -m pip install playwright==1.62.0 websockets==16.0
python3 -m playwright install chromium
npm install --prefix packages/hoppscotch-nsh/.nsh/socket --ignore-scripts socket.io@4.8.1
export NODE_PATH="$PWD/packages/hoppscotch-nsh/.nsh/socket/node_modules"
export DATABASE_URL=postgresql://localhost/postgres
mise run test:e2e
```

`scripts/nsh-e2e.sh` uses the supplied database only for control statements. It creates a separate random database for each scenario and drops that database on exit. Set `CHROMIUM` or `BACKEND_BIN` to absolute executable paths to reuse existing binaries. `WEB_DIST` and `ADMIN_DIST` can point to prebuilt sites configured for the loopback endpoints in the script. Set `BROWSER_EVIDENCE` to an existing directory for screenshots.

To compare the old web build, run [tests/run.sh](../hoppscotch-backend/rust/tests/run.sh) with `tests/web_requests_browser.py`, a fresh test database, `PORT=3178`, `WEB_DIST` pointing to the old build, `WEB_TRACE` set to an absolute output filename, and both `WEB_ORIGINAL=1` and `WEB_GRAPHQL_JSON=1`. This changes only the GraphQL response media type for the reference editor. Set `WEB_BASELINE` to that file for `mise run test:e2e` to override the checked-in reference from commit `5d93382`. The new editor receives the original Rust response directly. For the old admin build use `tests/admin_actions_browser.py` with `ADMIN_BASELINE=1`, `PORT=3176`, `VITE_ADMIN_URL=http://127.0.0.1:3115` and the old `ADMIN_DIST`.

WebSocket, SSE, Socket.IO and MQTT use local loopback traffic. The Socket.IO 4.8.1 server accepts client versions 2, 3 and 4. The MQTT fixture checks CONNECT, topic subscription, server push, a QoS 0 UTF-8 publish and reply, unsubscribe and disconnect over WebSocket. External brokers, identity providers and native desktop packaging require separate integration environments.
