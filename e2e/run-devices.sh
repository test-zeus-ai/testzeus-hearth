#!/usr/bin/env bash
# Runs the device tests: installs the local device pools, starts a hearth-agent on this machine
# (Android emulator + iOS simulators), waits for devices, runs tests/devices.test.mjs.
set -euo pipefail
cd "$(dirname "$0")"
ROOT=..
NS="${HEARTH_NAMESPACE:-hearth}"

fixtures/build-apps.sh
helm upgrade hearth "$ROOT/charts/hearth" -n "$NS" --reuse-values -f values-devices.yaml --wait >/dev/null
TOKEN=$(kubectl -n "$NS" get secret hearth-agent-mac-1 -o jsonpath='{.data.token}' | base64 -d)
[ -f agent.local.toml ] || cp agent.toml.example agent.local.toml
cargo build -q --release -p hearth-agent --manifest-path "$ROOT/Cargo.toml"
WORK="${HEARTH_AGENT_WORK:-${TMPDIR:-/tmp}/hearth-agent-e2e}"
mkdir -p "$WORK"
HEARTH_AGENT_TOKEN="$TOKEN" "$ROOT/target/release/hearth-agent" --config agent.local.toml > "$WORK/agent.log" 2>&1 &
AGENT=$!
trap 'kill $AGENT 2>/dev/null || true' EXIT
echo "agent started (log: $WORK/agent.log); waiting for devices..."
export HEARTH_KEY="${HEARTH_KEY:-$(kubectl -n "$NS" get secret hearth-key-default -o jsonpath='{.data.key}' | base64 -d)}"
for _ in $(seq 1 120); do
  n=$(curl -s -H "authorization: Bearer $HEARTH_KEY" localhost:8080/api/pools | python3 -c 'import sys,json;print(sum(p.get("ready",0) for p in json.load(sys.stdin) if p["kind"]=="device"))' || echo 0)
  [ "$n" -ge 3 ] && break
  sleep 10
done
echo "devices ready: $n"
node --test --test-concurrency=1 --test-timeout=1800000 "$@" tests/devices.test.mjs
