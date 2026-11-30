#!/usr/bin/env bash
# Emulator pod entrypoint: writes the agent's config from the pod's environment, then runs the
# agent, which boots the emulator, starts Appium and reports the device to the gateway.
set -euo pipefail
: "${HEARTH_GATEWAY_URL:?}" "${HEARTH_AGENT_TOKEN:?}" "${HEARTH_POD_NAME:?}" "${HEARTH_POD_IP:?}" "${HEARTH_POOL:?}"
[ -e /dev/kvm ] || { echo "no /dev/kvm: emulator pods need nodes with hardware virtualisation" >&2; exit 1; }
cat > /tmp/agent.toml <<TOML
gateway_url = "${HEARTH_GATEWAY_URL}"
host = "cluster-${HEARTH_POD_NAME}"
agent_url = "http://${HEARTH_POD_IP}:4724"
listen = "0.0.0.0:4724"
work_dir = "/tmp/hearth-agent"

[android]
sdk_root = "${ANDROID_SDK_ROOT}"
emulator_args = ["-gpu", "swiftshader_indirect", "-no-audio", "-no-window"]

[[devices]]
pool = "${HEARTH_POOL}"
platform = "android"
avd = "hearth"
count = 1
TOML
exec /usr/local/bin/hearth-agent --config /tmp/agent.toml
