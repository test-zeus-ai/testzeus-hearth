#!/usr/bin/env bash
# Runs the host tests: a Mac joins the farm with the one-line join command and runs simulators
# chosen from the farm. Needs macOS with Xcode, an iOS runtime and Appium (XCUITest driver).
set -euo pipefail
cd "$(dirname "$0")"
ROOT=..
NS="${HEARTH_NAMESPACE:-hearth}"

fixtures/build-apps.sh
cargo build -q --release -p hearth-agent --manifest-path "$ROOT/Cargo.toml"
# join.sh skips installing hearth-agent when one is on PATH: use the one just built.
PATH="$(cd "$ROOT/target/release" && pwd):$PATH"
export PATH
export HEARTH_E2E_HOSTS=1
export HEARTH_KEY="${HEARTH_KEY:-$(kubectl -n "$NS" get secret hearth-key-default -o jsonpath='{.data.key}' | base64 -d)}"
node --test --test-concurrency=1 --test-timeout=1800000 "$@" tests/hosts.test.mjs
