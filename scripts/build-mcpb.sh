#!/usr/bin/env bash
# Packs the Hearth MCP server as an MCP Bundle (.mcpb) for Claude Desktop on macOS.
#
#   scripts/build-mcpb.sh <version> <hearth binary> <output .mcpb>
#
# The binary should be a universal macOS `hearth` (arm64 and x86_64, joined with lipo): an MCP
# Bundle picks its binary by OS only, not by CPU. Needs node (npx) and jq. MCPB_CLI pins the
# bundler.
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?version, like 0.2.4}
binary=${2:?path to the hearth binary}
out=${3:?output .mcpb path}
cli=${MCPB_CLI:-@anthropic-ai/mcpb@2.1.2}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/server"
cp "$binary" "$work/server/hearth"
chmod 755 "$work/server/hearth"
cp plugins/testzeus-hearth/.claude-plugin/icon.png "$work/icon.png"
jq --arg v "$version" '.version = $v' mcpb/manifest.json >"$work/manifest.json"

npx --yes "$cli" validate "$work/manifest.json"
npx --yes "$cli" pack "$work" "$out"
