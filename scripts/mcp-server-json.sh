#!/usr/bin/env bash
# Writes the MCP Registry entry for a release: server.json with the version, the bundle's
# download URL and its SHA-256 filled in.
#
#   scripts/mcp-server-json.sh <version> <sha256 of hearth-mcp-darwin.mcpb> > out.json
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:?version, like 0.2.4}
sha=${2:?sha256 of the bundle}
case $sha in
*[!0-9a-f]* | "") echo "not a SHA-256: $sha" >&2 && exit 1 ;;
esac
[ ${#sha} -eq 64 ] || { echo "not a SHA-256: $sha" >&2 && exit 1; }

url="https://github.com/test-zeus-ai/testzeus-hearth/releases/download/v$version/hearth-mcp-darwin.mcpb"
jq --arg v "$version" --arg url "$url" --arg sha "$sha" \
  '.version = $v | .packages[0].version = $v | .packages[0].identifier = $url | .packages[0].fileSha256 = $sha' \
  server.json
