#!/bin/sh
set -eu

if [ "$#" -ne 1 ]; then
  echo "usage: scripts/install-host.sh <machine>" >&2
  echo "The machine is a name ssh knows, such as pc or me@pc." >&2
  exit 64
fi

cd "$(dirname "$0")/.."
machine="$1"

case "$machine" in
  -*) echo "$machine is not the name of a machine." >&2; exit 64 ;;
esac

found="$(ssh -- "$machine" 'uname -sm')"
case "$found" in
  "Linux x86_64") triple=x86_64-unknown-linux-musl ;;
  "Linux aarch64" | "Linux arm64") triple=aarch64-unknown-linux-musl ;;
  "Darwin arm64") triple=aarch64-apple-darwin ;;
  "Darwin x86_64") triple=x86_64-apple-darwin ;;
  *) echo "Polar Code's host does not run on $found." >&2; exit 1 ;;
esac

rustup target add "$triple"
case "$triple" in
  *-linux-musl)
    flags="CARGO_TARGET_$(echo "$triple" | tr 'a-z-' 'A-Z_')_RUSTFLAGS"
    export "$flags=-Clinker=rust-lld -Clinker-flavor=ld.lld"
    ;;
esac
cargo build --release --package polar-remote --bin polar-code-host --target "$triple"

program="${CARGO_TARGET_DIR:-target}/$triple/release/polar-code-host"
ssh -- "$machine" '
  set -eu
  folder="$HOME/.local/bin"
  mkdir -p "$folder"
  cat > "$folder/polar-code-host.new"
  chmod 755 "$folder/polar-code-host.new"
  mv "$folder/polar-code-host.new" "$folder/polar-code-host"
  "$folder/polar-code-host" version
' < "$program"

echo "Installed on $machine. Add it under Settings, Machines."
