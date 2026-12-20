#!/bin/bash
set -eu
if [ -z "${HOPP_ALTERNATE_PORT:-}" ]; then unset HOPP_ALTERNATE_PORT; fi
case "${HOPP_ALTERNATE_PORT:-80}" in
  *[!0-9]*|3170|8080) echo "Invalid HOPP_ALTERNATE_PORT" >&2; exit 1 ;;
esac
[ "${HOPP_ALTERNATE_PORT:-80}" -gt 0 ] && [ "${HOPP_ALTERNATE_PORT:-80}" -le 65535 ] || exit 1
caddy run --config /etc/caddy/backend.Caddyfile --adapter caddyfile &
proxy=$!
/dist/backend/hoppscotch-backend serve &
backend=$!
trap 'kill "$proxy" "$backend" 2>/dev/null || true' EXIT
wait -n
