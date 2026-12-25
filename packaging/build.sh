#!/usr/bin/env bash
# Builds the program for this machine as it is released, tests that build, builds it again elsewhere, and fails if the
# second one is not the same file.
#
#   packaging/build.sh <platform in platforms.json> <output directory>
set -euo pipefail
cd "$(dirname "$0")/.."
platform=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
target=$(node -p "require('./packaging/platforms.json')['$platform'].target")
exe=kest
cargo_home=${CARGO_HOME:-$HOME/.cargo}
flags=()
case $platform in
  linux-*)
    # Static, so one file runs with every C library.
    export "CC_${target//-/_}=musl-gcc"
    ;;
  darwin-x64) export MACOSX_DEPLOYMENT_TARGET=10.12 ;;
  darwin-arm64) export MACOSX_DEPLOYMENT_TARGET=11.0 ;;
  win32-*)
    exe=kest.exe
    cargo_home=$(cygpath -w "$cargo_home")
    # Needs no Visual C++ runtime on the machine, and no time stamp in the file.
    flags+=(-Ctarget-feature=+crt-static -Clink-arg=/Brepro)
    ;;
esac
# The directories of the machine that builds are not part of the program.
flags+=("--remap-path-prefix=$cargo_home=/cargo")
CARGO_ENCODED_RUSTFLAGS=$(IFS=$'\x1f'; echo "${flags[*]}")
export CARGO_ENCODED_RUSTFLAGS
rustup target add "$target"

build() { cargo build --release --locked --target "$target" -p kest; }
digest() { node -p "require('crypto').createHash('sha256').update(require('fs').readFileSync(process.argv[1])).digest('hex')" "$1"; }

build
mkdir -p "$out/$platform"
cp "target/$target/release/$exe" "$out/$platform/$exe"
first=$(digest "$out/$platform/$exe")
if [[ -z ${SKIP_TESTS:-} ]]; then
  cargo test --workspace --release --locked --no-fail-fast --target "$target"
  # The tests start target/<target>/release/kest. They only count if that is still the file that is released.
  [[ $(digest "target/$target/release/$exe") == "$first" ]] || { echo "the tested program is another one" >&2; exit 1; }
fi
if [[ -z ${SKIP_REBUILD:-} ]]; then
  elsewhere=$(mktemp -d)/again
  mkdir -p "$elsewhere"
  git archive HEAD | tar -x -C "$elsewhere"
  cd "$elsewhere"
  build
  second=$(digest "target/$target/release/$exe")
  echo "first $first, second $second"
  [[ $second == "$first" ]] || { cp "target/$target/release/$exe" "$out/$platform/second-$exe"; echo "the two builds differ" >&2; exit 1; }
fi
