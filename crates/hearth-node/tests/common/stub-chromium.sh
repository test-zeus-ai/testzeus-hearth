#!/bin/sh
# Stands in for Chromium: runs the `chromium.sh` a test put in the node's work directory, which
# finds the profile directory in $profile.
for arg in "$@"; do
  case "$arg" in
    --user-data-dir=*) profile="${arg#*=}" ;;
  esac
done
mkdir -p "$profile"
# <work dir>/<session>/profile
# shellcheck source=/dev/null
. "$profile/../../chromium.sh"
