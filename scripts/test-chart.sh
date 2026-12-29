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

# The whole policy is compared, so that no rule can be lost or widened unseen.
# Helm versions differ in blank lines only, so those are left out.
expect() {
  cat > "$W/expected"
  sed -n '/^spec:/,/^---/p' "$W/policy" | grep -v -e '^---' -e '^ *$' > "$W/spec"
  diff -u "$W/expected" "$W/spec" >&2 || fail "$1"
}
base() {
  cat <<'YAML'
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/component: browser
  policyTypes: [Ingress, Egress]
  ingress:
    - from:
        - podSelector:
            matchLabels:
              app.kubernetes.io/instance: t
              app.kubernetes.io/component: gateway
      ports:
        - { port: 3000, protocol: TCP }
  egress:
    - to:
        - podSelector:
            matchLabels:
              app.kubernetes.io/instance: t
              app.kubernetes.io/component: gateway
      ports:
        - { port: 8080, protocol: TCP }
    - to:
        - namespaceSelector: {}
          podSelector:
            matchLabels: { k8s-app: kube-dns }
      ports:
        - { port: 53, protocol: UDP }
        - { port: 53, protocol: TCP }
YAML
}
with_public() {
  base
  cat <<'YAML'
    - to:
        - ipBlock:
            cidr: 0.0.0.0/0
            except: [10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 100.64.0.0/10]
YAML
}
# refused <text> <what> [helm args]: the chart does not render, and says why.
refused() {
  why="$1" what="$2"
  shift 2
  if "$HELM" template t "$CHART" -n hearth "$@" > "$W/policy" 2>&1; then fail "$what was accepted"; fi
  has "$why" "the refusal of $what does not say why"
}
NET=browser.networkPolicy

echo "== by default browsers reach the gateway, DNS and public addresses, and no private one"
policy
with_public | expect 'the default policy changed'

echo "== allowPublic: false leaves the gateway and DNS only"
policy --set $NET.allowPublic=false
base | expect 'allowPublic: false leaves something else open'

echo "== true and false may be text, and a missing allowPublic (an older release) means true"
policy --set-string $NET.allowPublic=false
base | expect 'the text "false" does not close'
policy --set-string $NET.allowPublic=true
with_public | expect 'the text "true" does not open'
policy --set $NET.allowPublic=null
with_public | expect 'a missing allowPublic cut browsers off'

echo "== anything else is refused, never read as open"
for v in False FALSE no off 0 ""; do
  refused 'use true or false' "allowPublic \"$v\"" --set-string "$NET.allowPublic=$v"
done
refused 'use true or false' 'allowPublic 0' --set $NET.allowPublic=0
refused 'needs browser.networkPolicy.enabled' 'allowPublic: false without the policy' \
  --set $NET.allowPublic=false --set $NET.enabled=false
refused 'allowPublc' 'a misspelled key' --set $NET.allowPublc=false

echo "== the policy can still be turned off"
policy --set $NET.enabled=false
hasnt 'component: browser' 'the browser policy is still there'

echo "== an extra rule without \"to\" is refused"
refused 'every rule needs a "to"' 'a rule that opens every address' --set "$NET.extraEgress[0].ports[0].port=443"

echo "== listed ranges and rules are all that is added"
cat > "$W/values.yaml" <<'YAML'
browser:
  networkPolicy:
    allowPublic: false
    allowCIDRs: [10.20.0.0/16, "fd00::/8"]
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
{
  base
  cat <<'YAML'
    - to:
        - ipBlock: { cidr: "10.20.0.0/16" }
        - ipBlock: { cidr: "fd00::/8" }
    - ports:
      - port: 3128
        protocol: TCP
      to:
      - podSelector:
          matchLabels:
            app: egress-proxy
YAML
} | expect 'the listed ranges and rules are not exactly what was added'

echo "== a pool's node selector and tolerations reach its BrowserPool"
"$HELM" template t "$CHART" -n hearth -s templates/pools.yaml -f "$W/values.yaml" > "$W/policy"
has 'example.com/browsers: "true"' 'nodeSelector is missing'
has 'effect: NoSchedule' 'the toleration is missing'

echo "== operator.reactMs reaches the operator, 0 and none included"
react() {
  "$HELM" template t "$CHART" -n hearth -s templates/operator.yaml "$@" > "$W/policy"
}
react
has 'HEARTH_REACT_MS, value: "200"' 'the default is missing'
react --set operator.reactMs=0
has 'HEARTH_REACT_MS, value: "0"' '0 is lost'
# What an upgrade with --reuse-values from an older chart gives.
react --set operator.reactMs=null
hasnt 'HEARTH_REACT_MS' 'set without a value'

echo "== a stopping gateway gets its drain time, a hanging one does not"
"$HELM" template t "$CHART" -n hearth -s templates/gateway.yaml --set gateway.drainSeconds=600 > "$W/policy"
has '^      terminationGracePeriodSeconds: 630$' 'the pod has no time to drain'
has '^            terminationGracePeriodSeconds: 30$' 'the liveness probe waits for the drain'

echo "chart tests passed"
