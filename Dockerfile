# syntax=docker/dockerfile:1.7
# One build for every Hearth image. Pick one with --target gateway | operator | browser.

ARG PLAYWRIGHT_VERSION=1.64.1

FROM rust:1-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p hearth-gateway -p hearth-operator -p hearth-node \
 && mkdir -p /out && cp target/release/hearth-gateway target/release/hearth-operator target/release/hearth-node /out/

FROM node:22-alpine AS ui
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
