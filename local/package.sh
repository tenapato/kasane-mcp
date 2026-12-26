#!/bin/sh
# Run after cargo build --release --locked. Stage only release files.
set -eu
cd "$(dirname "$0")"
out=target/release
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/local" "$stage/docs"
cp "$out/kasane-local" ../LICENSE "$stage/"
cp README.md "$stage/local/"
cp ../docs/local-first.md ../docs/preview.md ../docs/api.md ../docs/rust-reader.md ../docs/benchmark-10k.jsonl "$stage/docs/"
COPYFILE_DISABLE=1 tar -czf "$out/kasane-local.tar.gz" -C "$stage" kasane-local LICENSE local docs
cd "$out"
shasum -a 256 kasane-local.tar.gz > kasane-local.sha256
shasum -a 256 -c kasane-local.sha256
