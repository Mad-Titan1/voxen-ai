#!/usr/bin/env bash
# Starts the API, dashboard and voice agent together. Ctrl+C stops all three.
set -euo pipefail
cd "$(dirname "$0")/.."
[ -f .env ] || cp .env.example .env
set -a
# shellcheck disable=SC1091
. ./.env
set +a

pids=()
cleanup() { kill "${pids[@]}" 2>/dev/null || true; }
trap cleanup EXIT INT TERM

(cd apps/api && cargo run -q -p server --bin voxen-api 2>&1 | sed -u 's/^/[api] /') &
pids+=($!)
(cd apps/dashboard && npm run -s dev 2>&1 | sed -u 's/^/[dashboard] /') &
pids+=($!)
(cd apps/voice-agent && PYTHONUNBUFFERED=1 uv run -q voice-agent dev 2>&1 | sed -u 's/^/[agent] /') &
pids+=($!)

echo "Starting... API: http://localhost:${API_PORT:-8080}/health   Dashboard: http://localhost:3000"
wait
