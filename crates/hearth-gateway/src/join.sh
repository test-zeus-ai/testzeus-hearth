#!/bin/sh
# Joins this machine to a Hearth farm: installs hearth-agent if it is missing, then runs
# `hearth-agent join`, which saves the agent's settings and starts it as a login service.
#
#   curl -fsSL https://farm.example.com/join.sh | sh -s -- https://farm.example.com hj_...
#
# Extra arguments go to `hearth-agent join` (see `hearth-agent join --help`), e.g.
# `--advertise http://10.0.0.12:4800` when the farm reaches this machine by another address,
# or `--no-service` to only write the settings.
# HEARTH_INSTALL_URL replaces the installer (mirrors, testing); HEARTH_INSTALL_DIR where it goes.
set -eu

if [ "$#" -lt 2 ]; then
  echo "usage: join.sh <farm-url> <join-code> [hearth-agent join options]" >&2
  exit 2
fi
FARM="$1"
CODE="$2"
shift 2

if ! command -v hearth-agent >/dev/null 2>&1; then
  INSTALL_DIR="${HEARTH_INSTALL_DIR:-$HOME/.local/bin}"
  echo "Installing hearth-agent into $INSTALL_DIR"
  curl -fsSL "${HEARTH_INSTALL_URL:-https://raw.githubusercontent.com/test-zeus-ai/testzeus-hearth/main/install.sh}" |
    HEARTH_INSTALL_DIR="$INSTALL_DIR" sh
  PATH="$INSTALL_DIR:$PATH"
  export PATH
fi

exec hearth-agent join "$FARM" "$CODE" "$@"
