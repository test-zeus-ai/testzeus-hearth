#!/usr/bin/env bash
# Runs the end-to-end suite against a farm installed by `hearth up` (or any farm you point it at).
#   ./run.sh                     # all tests
#   ./run.sh tests/selenium.test.mjs
set -euo pipefail
cd "$(dirname "$0")"
NS="${HEARTH_NAMESPACE:-hearth}"
REL="${HEARTH_RELEASE:-hearth}"
export HEARTH_URL="${HEARTH_URL:-http://localhost:8080}"
key_of() { kubectl -n "$NS" get secret "$REL-key-$1" -o jsonpath='{.data.key}' | base64 -d; }
export HEARTH_KEY="${HEARTH_KEY:-$(key_of default)}"

# A team limited to one session, for the limit tests.
if [ -z "${HEARTH_LIMITED_KEY:-}" ]; then
  kubectl -n "$NS" get secret "$REL-key-e2e-limited" >/dev/null 2>&1 || kubectl -n "$NS" apply -f - >/dev/null <<YAML
apiVersion: hearth.testzeus.com/v1alpha1
kind: Team
metadata: { name: e2e-limited }
spec: { maxSessions: 1 }
---
apiVersion: v1
kind: Secret
metadata:
  name: $REL-key-e2e-limited
  labels: { hearth.testzeus.com/team: e2e-limited }
stringData: { key: hth_e2e_limited_$(openssl rand -hex 16) }
YAML
  kubectl -n "$NS" get secret "$REL-key-e2e-limited" >/dev/null
  HEARTH_LIMITED_KEY="$(key_of e2e-limited)"
  export HEARTH_LIMITED_KEY
  sleep 4 # the operator publishes keys every few seconds
fi

[ -d node_modules ] || npm ci --silent
if [ $# -gt 0 ]; then
  exec node --test --test-concurrency=1 --test-timeout=600000 "$@"
fi
exec npm test
