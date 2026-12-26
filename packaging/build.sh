#!/bin/sh
# Runs in the container: builds both packages from /source into /dist.
set -eu

export CARGO_TARGET_DIR=/cache/target
# The source is read-only, so work on a copy.
mkdir /build
cd /source
cp -r Cargo.toml Cargo.lock LICENSE README.md contrib packaging src /build/
cd /build

cargo build --release --locked
cargo deb --no-build --no-strip --output /dist/
cargo generate-rpm --target-dir "$CARGO_TARGET_DIR" --output /dist/
