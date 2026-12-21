# NSH 0.9 needs glibc 2.39. Its Web assets are architecture-independent.
FROM --platform=$BUILDPLATFORM node:24-trixie-slim AS nsh_builder
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates python3 && rm -rf /var/lib/apt/lists/*
COPY mise.lock ./
COPY scripts/install-nsh.py ./scripts/
RUN python3 scripts/install-nsh.py /opt/nsh
ENV PATH="/opt/nsh/bin:${PATH}" NSH_RUNTIME=/opt/nsh/runtime
COPY scripts/nsh.mjs ./scripts/
COPY packages/hoppscotch-nsh ./packages/hoppscotch-nsh
RUN node scripts/nsh.mjs build

FROM node:24-trixie AS builder

WORKDIR /usr/src/app

RUN corepack enable pnpm

COPY . .
COPY --from=nsh_builder /src/packages/hoppscotch-nsh/.nsh/site ./packages/hoppscotch-nsh/.nsh/site
ENV HOPP_NSH_PREBUILT=1
RUN pnpm install --force --frozen-lockfile

WORKDIR /usr/src/app/packages/hoppscotch-selfhost-web/
RUN pnpm run build


# Final stage, take the build artifacts and package it into a static Caddy server
FROM caddy:2-alpine
WORKDIR /site
COPY packages/hoppscotch-selfhost-web/Caddyfile /etc/caddy/Caddyfile
COPY --from=builder /usr/src/app/packages/hoppscotch-selfhost-web/dist/ .

EXPOSE 8080
