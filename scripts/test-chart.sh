#!/bin/sh
# Renders the chart and checks what browser pods may reach. Needs helm.
# Usage: scripts/test-chart.sh [helm command]   (default: helm)
set -eu
HELM="${1:-helm}"
CHART="$(dirname "$0")/../charts/hearth"
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT

fail() {
  echo "FAIL: $1" >&2
  cat "$W/policy" >&2
  exit 1
}

# policy [helm args]: the browser pods' NetworkPolicy, up to the emulators' one.
policy() {
  "$HELM" template t "$CHART" -n hearth -s templates/networkpolicy.yaml "$@" |
    awk '/name: t-emulators/ { exit } { print }' > "$W/policy"
}
has() { grep -q -- "$1" "$W/policy" || fail "$2"; }
hasnt() { if grep -q -- "$1" "$W/policy"; then fail "$2"; fi; }

echo "== browsers reach the public internet by default"
policy
has 'cidr: 0.0.0.0/0' 'the default lost the public internet'

echo "== allowPublic: false leaves the gateway and DNS only"
policy --set browser.networkPolicy.allowPublic=false
# The emulators' policy has its own block, so only this one is looked at.
hasnt 'ipBlock' 'a browser can still reach an address'
has 'port: 8080' 'a browser cannot reach the gateway'
has 'port: 53' 'a browser cannot resolve names'
# A rule with nothing under "to" allows every address.
if [ "$(grep -c -- '- to:' "$W/policy")" -ne 2 ]; then fail 'expected two egress rules'; fi

echo "== a false given as text closes it too"
policy --set-string browser.networkPolicy.allowPublic=false
hasnt 'ipBlock' 'the text "false" left the public internet open'

echo "== values of an older release, without allowPublic, keep the public internet"
policy --set browser.networkPolicy.allowPublic=null
has 'cidr: 0.0.0.0/0' 'a missing allowPublic cut browsers off'

echo "== an extra rule without \"to\" is refused"
if "$HELM" template t "$CHART" -n hearth --set 'browser.networkPolicy.extraEgress[0].ports[0].port=443' > "$W/policy" 2>&1; then
  fail 'a rule that opens every address was accepted'
fi
has 'every rule needs a "to"' 'the refusal does not say why'

echo "== listed ranges and rules are all that is added"
cat > "$W/values.yaml" <<'YAML'
browser:
  networkPolicy:
    allowPublic: false
    allowCIDRs: [10.20.0.0/16]
    extraEgress:
      - to: [{ podSelector: { matchLabels: { app: egress-proxy } } }]
        ports: [{ port: 3128, protocol: TCP }]
pools:
  - name: reserved
    engine: chromium
    playwrightVersion: "1.65"
    nodeSelector: { example.com/browsers: "true" }
    tolerations: [{ key: example.com/browsers, operator: Exists, effect: NoSchedule }]
YAML
policy -f "$W/values.yaml"
has 'cidr: 10.20.0.0/16' 'allowCIDRs is missing'
has 'app: egress-proxy' 'extraEgress is missing'
has 'port: 3128' "extraEgress lost its port"
hasnt '0.0.0.0/0' 'the public internet is still open'

echo "== a pool's node selector and tolerations reach its BrowserPool"
"$HELM" template t "$CHART" -n hearth -s templates/pools.yaml -f "$W/values.yaml" > "$W/policy"
has 'example.com/browsers: "true"' 'nodeSelector is missing'
has 'effect: NoSchedule' 'the toleration is missing'

echo "chart tests passed"
