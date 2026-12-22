FROM rust:1.88.0-bookworm AS build
WORKDIR /build/tests/mock-tts
COPY LICENSE /build/
COPY tests/mock-tts/Cargo* ./
COPY tests/mock-tts/src ./src
RUN cargo build --release --locked
FROM debian:bookworm-slim
LABEL org.opencontainers.image.licenses="LicenseRef-MITNC-1.0"
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg && rm -rf /var/lib/apt/lists/*
COPY --from=build /build/tests/mock-tts/target/release/mock-tts /usr/local/bin/mock-tts
COPY LICENSE NOTICE /usr/share/doc/taleshelf/
USER 10001:10001
ENTRYPOINT ["mock-tts"]
