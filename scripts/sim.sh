#!/usr/bin/env bash
# Runs the simulated callers against a fresh, throwaway copy of the test data.
#   scripts/sim.sh            run all scripts and print the report
#   scripts/sim.sh generate   rewrite tests/sim-calls/*/*.yaml from the seed data
# Extra arguments go to the runner, e.g. `scripts/sim.sh --only credit-hold`.
set -euo pipefail
cd "$(dirname "$0")/.."

base_url="${DATABASE_URL:-postgres://voxen:voxen@localhost:5432/voxen}"
sim_db="voxen_sim"
export DATABASE_URL="${base_url%/*}/${sim_db}"
export API_PORT="${SIM_API_PORT:-8091}"
export API_BASE_URL="http://localhost:${API_PORT}"
export AGENT_SERVICE_TOKEN="sim-$(openssl rand -hex 16)"
export SQLX_OFFLINE=true
export RUST_LOG="${RUST_LOG:-warn}"

echo "Preparing fresh database ${sim_db}..."
psql -q "$base_url" -c "drop database if exists ${sim_db} with (force)" -c "create database ${sim_db}" >/dev/null
(cd apps/api && cargo run -q -p db --bin seed >/dev/null)

if [ "${1:-}" = "generate" ]; then
  cd apps/voice-agent && exec uv run -q python ../../tests/sim-calls/generate.py
fi

(cd apps/api && cargo build -q -p server --bin voxen-api)
apps/api/target/debug/voxen-api &
api_pid=$!
trap 'kill "$api_pid" 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do
  curl -sf "${API_BASE_URL}/health" >/dev/null && break
  sleep 0.2
done

cd apps/voice-agent
uv run -q python -m voice_agent.sim "$@"
