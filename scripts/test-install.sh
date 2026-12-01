#!/bin/sh
# Tests install.sh against a fake release in a temporary directory: no network, no sudo.
# Usage: scripts/test-install.sh [path/to/install.sh] [shell]   (defaults: ./install.sh, sh)
set -eu
INSTALLER="${1:-install.sh}"
SH="${2:-sh}"
W="$(mktemp -d)"
trap 'chmod -R u+w "$W"; rm -rf "$W"' EXIT
T="$($SH "$INSTALLER" --dry-run | awk '/platform:/ { print $2 }')"
if command -v sha256sum >/dev/null 2>&1; then sum() { sha256sum "$@"; }; else sum() { shasum -a 256 "$@"; }; fi
mkdir -p "$W/bin" "$W/rel"
printf '#!/bin/sh\necho "hearth 9.9.9-test"\n' > "$W/bin/hearth"
printf '#!/bin/sh\necho agent\n' > "$W/bin/hearth-agent"
chmod +x "$W/bin/"*
tar -czf "$W/rel/hearth-$T.tar.gz" -C "$W/bin" hearth hearth-agent
(cd "$W/rel" && sum "hearth-$T.tar.gz" > SHA256SUMS && echo "0000  hearth-other.tar.gz" >> SHA256SUMS)

echo "== 1. good release, piped through sh"
# shellcheck disable=SC2002 # piped on purpose, the way `curl ... | sh` runs it
cat "$INSTALLER" | HEARTH_DOWNLOAD_BASE="file://$W/rel" $SH -s -- --install-dir "$W/inst"
test -x "$W/inst/hearth" && test -x "$W/inst/hearth-agent"
"$W/inst/hearth" | grep -q 9.9.9-test
echo "PASS 1"

echo "== 2. reinstall over existing binaries"
HEARTH_DOWNLOAD_BASE="file://$W/rel" HEARTH_INSTALL_DIR="$W/inst" $SH "$INSTALLER" >/dev/null
echo "PASS 2"

echo "== 3. tampered archive is refused"
cp -R "$W/rel" "$W/bad"
printf 'x' >> "$W/bad/hearth-$T.tar.gz"
if HEARTH_DOWNLOAD_BASE="file://$W/bad" $SH "$INSTALLER" --install-dir "$W/inst2" 2> "$W/err"; then
  echo "FAIL 3: accepted a tampered archive"; exit 1
fi
grep -q "checksum mismatch" "$W/err"; test ! -e "$W/inst2/hearth"
echo "PASS 3"

echo "== 4. missing SHA256SUMS entry is refused"
mkdir "$W/nosum"; cp "$W/rel/hearth-$T.tar.gz" "$W/nosum/"; echo "0000  other" > "$W/nosum/SHA256SUMS"
if HEARTH_DOWNLOAD_BASE="file://$W/nosum" $SH "$INSTALLER" --install-dir "$W/inst3" 2> "$W/err"; then
  echo "FAIL 4"; exit 1
fi
grep -q "no entry" "$W/err"
echo "PASS 4"

echo "== 5. unwritable directory without --sudo is refused, no sudo used"
mkdir "$W/ro"; chmod 555 "$W/ro"
if HEARTH_DOWNLOAD_BASE="file://$W/rel" $SH "$INSTALLER" --install-dir "$W/ro/bin" 2> "$W/err"; then
  echo "FAIL 5"; exit 1
fi
grep -q "not writable" "$W/err"
echo "PASS 5"

echo "== 6. missing release asset gives a clear error"
mkdir "$W/empty"
if HEARTH_DOWNLOAD_BASE="file://$W/empty" $SH "$INSTALLER" --install-dir "$W/inst4" 2> "$W/err"; then
  echo "FAIL 6"; exit 1
fi
grep -q "download failed" "$W/err"
echo "PASS 6"

echo "== 7. dry run changes nothing"
HEARTH_DOWNLOAD_BASE="file://$W/rel" $SH "$INSTALLER" --dry-run --install-dir "$W/inst5" >/dev/null
test ! -e "$W/inst5"
echo "PASS 7"
echo "ALL PASS ($SH, $T)"
