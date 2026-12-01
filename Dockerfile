# syntax=docker/dockerfile:1.7
# One build for every Hearth image. Pick one with --target gateway | operator | browser.

ARG PLAYWRIGHT_VERSION=1.65.1

FROM rust:1-bookworm AS build
# Multi-platform builds run side by side: each platform gets its own target/ cache (or one could
# copy the other's binaries), and the shared registry cache is locked while one of them unpacks.
ARG TARGETPLATFORM
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,id=hearth-target-${TARGETPLATFORM} \
    cargo build --release --locked -p hearth-gateway -p hearth-operator -p hearth-node -p hearth-agent \
 && mkdir -p /out && cp target/release/hearth-gateway target/release/hearth-operator \
      target/release/hearth-node target/release/hearth-agent /out/

FROM node:24-alpine AS ui
WORKDIR /ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY ui ./
RUN npm run build

FROM gcr.io/distroless/cc-debian12:nonroot AS gateway
COPY --from=build /out/hearth-gateway /usr/local/bin/hearth-gateway
COPY --from=ui /ui/dist /usr/share/hearth/ui
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/hearth-gateway"]

FROM gcr.io/distroless/cc-debian12:nonroot AS operator
COPY --from=build /out/hearth-operator /usr/local/bin/hearth-operator
ENTRYPOINT ["/usr/local/bin/hearth-operator"]

# A browser pod: Playwright's image (browsers and their system libraries), a virtual screen,
# ffmpeg for video, and hearth-node in charge.
FROM mcr.microsoft.com/playwright:v${PLAYWRIGHT_VERSION}-noble AS browser
ARG PLAYWRIGHT_VERSION
RUN apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg xvfb xdotool tini \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g playwright@${PLAYWRIGHT_VERSION} \
 && npm cache clean --force
COPY --from=build /out/hearth-node /usr/local/bin/hearth-node
ENV PLAYWRIGHT_BROWSERS_PATH=/ms-playwright
# pwuser, by number so Kubernetes can check runAsNonRoot.
USER 1001
EXPOSE 3000
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/hearth-node"]

# A WebDriver pod for Selenium: Debian's Chromium and Firefox ESR with drivers that match them.
FROM debian:trixie-slim AS browser-webdriver
ARG GECKODRIVER_VERSION=0.36.0
ARG TARGETARCH
RUN apt-get update \
 && apt-get install -y --no-install-recommends chromium chromium-driver firefox-esr \
      xvfb xdotool ffmpeg tini ca-certificates curl fonts-liberation fonts-noto-color-emoji \
 && case "${TARGETARCH:-$(dpkg --print-architecture)}" in \
      amd64) GD=linux64 ;; arm64) GD=linux-aarch64 ;; *) echo "unsupported arch" && exit 1 ;; esac \
 && curl -fsSL "https://github.com/mozilla/geckodriver/releases/download/v${GECKODRIVER_VERSION}/geckodriver-v${GECKODRIVER_VERSION}-${GD}.tar.gz" \
      | tar -xz -C /usr/local/bin geckodriver \
 && apt-get purge -y curl && apt-get autoremove -y && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 1000 hearth
COPY --from=build /out/hearth-node /usr/local/bin/hearth-node
ENV HEARTH_PROTOCOL=webdriver
USER 1000
EXPOSE 3000
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/hearth-node"]

# An Android emulator pod: one emulator, its Appium and a hearth-agent. Needs a node with
# /dev/kvm (x86_64 hosts with nested or bare-metal virtualisation).
FROM ubuntu:24.04 AS android
ARG API_LEVEL=35
ARG CMDLINE_TOOLS=13114758
ARG APPIUM_VERSION=3.9.1
# Appium 3 needs Node 20.19 or newer; Ubuntu's is older.
ARG NODE_VERSION=22.21.1
ARG UIAUTOMATOR2_VERSION=8.7.3
ENV ANDROID_SDK_ROOT=/opt/android-sdk ANDROID_HOME=/opt/android-sdk \
    PATH=/opt/android-sdk/cmdline-tools/latest/bin:/opt/android-sdk/platform-tools:/opt/android-sdk/emulator:$PATH
RUN apt-get update \
 && apt-get install -y --no-install-recommends openjdk-17-jre-headless unzip curl ca-certificates \
      ffmpeg tini libpulse0 libx11-6 libxcomposite1 libxcursor1 libxdamage1 libxi6 libxtst6 libnss3 \
      libgl1 libxkbfile1 xz-utils \
 && rm -rf /var/lib/apt/lists/* \
 && curl -fsSL "https://nodejs.org/dist/v${NODE_VERSION}/node-v${NODE_VERSION}-linux-x64.tar.xz" \
      | tar -xJ -C /usr/local --strip-components=1 \
 && mkdir -p /opt/android-sdk/cmdline-tools \
 && curl -fsSL -o /tmp/tools.zip "https://dl.google.com/android/repository/commandlinetools-linux-${CMDLINE_TOOLS}_latest.zip" \
 && unzip -q /tmp/tools.zip -d /opt/android-sdk/cmdline-tools && mv /opt/android-sdk/cmdline-tools/cmdline-tools /opt/android-sdk/cmdline-tools/latest \
 && rm /tmp/tools.zip \
 && yes | sdkmanager --licenses >/dev/null
# SDK downloads are large and occasionally truncated; retry each install.
RUN for i in 1 2 3; do sdkmanager --install "platform-tools" "emulator" "build-tools;35.0.1" "platforms;android-${API_LEVEL}" >/dev/null && break; sleep 5; done \
 && test -x /opt/android-sdk/emulator/emulator
RUN for i in 1 2 3; do sdkmanager --install "system-images;android-${API_LEVEL};google_apis;x86_64" >/dev/null && \
      test -d "/opt/android-sdk/system-images/android-${API_LEVEL}/google_apis/x86_64" && break; \
      rm -rf "/opt/android-sdk/system-images/android-${API_LEVEL}"; sleep 5; done \
 && echo no | avdmanager create avd -n hearth -k "system-images;android-${API_LEVEL};google_apis;x86_64" -d pixel_6
RUN npm install -g "appium@${APPIUM_VERSION}" && appium driver install "uiautomator2@${UIAUTOMATOR2_VERSION}" \
 && npm cache clean --force
COPY --from=build /out/hearth-agent /usr/local/bin/hearth-agent
COPY images/android/entrypoint.sh /usr/local/bin/hearth-emulator
EXPOSE 4724
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/hearth-emulator"]
