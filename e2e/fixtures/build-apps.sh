#!/usr/bin/env bash
# Builds the sample apps the device tests install:
#   fixtures/out/HearthDemo.app.zip  a one-screen iOS simulator app (needs Xcode)
#   fixtures/out/demo.apk            Appium's own settings app, as a small installable APK
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p out

if command -v xcrun >/dev/null; then
  work=$(mktemp -d)
  app="$work/Payload/HearthDemo.app"
  mkdir -p "$app"
  sdk=$(xcrun --sdk iphonesimulator --show-sdk-path)
  arch=$(uname -m)
  xcrun --sdk iphonesimulator swiftc -parse-as-library -O \
    -target "$arch-apple-ios17.0-simulator" -sdk "$sdk" \
    ios-demo/main.swift -o "$app/HearthDemo" 2>/dev/null \
  || xcrun --sdk iphonesimulator swiftc -O -target "$arch-apple-ios17.0-simulator" -sdk "$sdk" \
    ios-demo/main.swift -o "$app/HearthDemo"
  cp ios-demo/Info.plist "$app/Info.plist"
  codesign --force --sign - "$app" >/dev/null 2>&1 || true
  (cd "$work" && zip -qr "$OLDPWD/out/HearthDemo.app.zip" Payload)
  rm -rf "$work"
  echo "built out/HearthDemo.app.zip"
fi

apk=$(find "${HOME}/.appium" -name 'settings_apk-debug.apk' 2>/dev/null | head -1 || true)
if [ -n "$apk" ]; then
  cp "$apk" out/demo.apk
  echo "copied out/demo.apk (io.appium.settings)"
fi
