FROM debian:trixie-slim AS stt-fixture
RUN apt-get update && apt-get install -y --no-install-recommends espeak-ng=1.52.0+dfsg-5 ffmpeg && rm -rf /var/lib/apt/lists/*
RUN mkdir -p /fixture && espeak-ng -v cmn -s 170 -w /tmp/probe.wav '北京今天的天气很好，我们一起出去走走。' && ffmpeg -v error -i /tmp/probe.wav -ar 16000 -ac 1 -c:a pcm_s16le /fixture/stt-probe.wav

FROM rust:1.88.0-bookworm AS rust-toolchain
WORKDIR /workspace
COPY rust-toolchain.toml ./
RUN rustup component add rustfmt clippy
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg && rm -rf /var/lib/apt/lists/*
COPY --from=stt-fixture /fixture/stt-probe.wav /usr/share/taleshelf/stt-probe.wav

FROM node:22.16.0-bookworm-slim AS web-builder
WORKDIR /web
COPY web/package*.json ./
RUN npm ci
COPY LICENSE NOTICE /
COPY web/ ./
RUN npm run build

FROM rust-toolchain AS rust-builder
ARG CARGO_BUILD_JOBS=2
COPY Cargo.toml Cargo.lock LICENSE ./
COPY src ./src
COPY migrations ./migrations
RUN cargo build --release --locked

FROM debian:bookworm-slim AS runtime
LABEL org.opencontainers.image.licenses="LicenseRef-MITNC-1.0"
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates ffmpeg && rm -rf /var/lib/apt/lists/* && groupadd -g 10001 taleshelf && useradd -u 10001 -g 10001 -M -s /usr/sbin/nologin taleshelf
COPY --from=rust-builder /workspace/target/release/taleshelf /usr/local/bin/taleshelf
COPY --from=rust-toolchain /usr/share/taleshelf/stt-probe.wav /usr/share/taleshelf/stt-probe.wav
COPY --from=web-builder /web/dist /usr/share/taleshelf/web
COPY LICENSE NOTICE THIRD_PARTY_NOTICES.md /usr/share/doc/taleshelf/
COPY licenses/ /usr/share/doc/taleshelf/licenses/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/taleshelf"]

FROM caddy:2.10.0-alpine AS gateway
LABEL org.opencontainers.image.licenses="LicenseRef-MITNC-1.0"
COPY deploy/Caddyfile /etc/caddy/Caddyfile
COPY LICENSE NOTICE /usr/share/doc/taleshelf/
