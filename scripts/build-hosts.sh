#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"

if [ "$#" -eq 0 ]; then
  set -- x86_64-unknown-linux-musl aarch64-unknown-linux-musl
  if [ "$(uname -s)" = Darwin ]; then
    set -- "$@" aarch64-apple-darwin x86_64-apple-darwin
  fi
fi

for triple in "$@"; do
  if command -v rustup > /dev/null; then
    rustup target add "$triple"
  fi
  case "$triple" in
    *-linux-musl)
      flags="CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_RUSTFLAGS"
      export "$flags=-Clinker=rust-lld -Clinker-flavor=ld.lld"
      ;;
  esac
  cargo build --release --package polar-remote --bin polar-code-host --target "$triple"
  mkdir -p "$target/hosts/$triple"
  cp "$target/$triple/release/polar-code-host" "$target/hosts/$triple/polar-code-host"
done
