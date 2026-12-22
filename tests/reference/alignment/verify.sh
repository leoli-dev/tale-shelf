#!/bin/bash
# Run inside the Linux Rust toolchain container, from repository root.
set -euo pipefail
cargo fmt --check
mkdir -p /tmp/alignment-subtitles
ALIGNMENT_SUBTITLE_OUTPUT=/tmp/alignment-subtitles cargo test --locked audio::alignment_tests -- --nocapture
ffmpeg -v error -i /tmp/alignment-subtitles/sample.srt -f srt -
ffmpeg -v error -i /tmp/alignment-subtitles/sample.vtt -f webvtt -
