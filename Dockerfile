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

FROM gcr.io/distroless/cc-debian12:nonroot AS gateway
COPY --from=build /out/hearth-gateway /usr/local/bin/hearth-gateway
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
 && apt-get install -y --no-install-recommends ffmpeg xvfb tini \
 && rm -rf /var/lib/apt/lists/* \
 && npm install -g playwright@${PLAYWRIGHT_VERSION} \
 && npm cache clean --force
COPY --from=build /out/hearth-node /usr/local/bin/hearth-node
ENV PLAYWRIGHT_BROWSERS_PATH=/ms-playwright
USER pwuser
EXPOSE 3000
ENTRYPOINT ["/usr/bin/tini", "--", "/usr/local/bin/hearth-node"]
