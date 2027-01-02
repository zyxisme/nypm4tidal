#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
bin="${ANDROID_NDK_HOME:?}/toolchains/llvm/prebuilt/linux-x86_64/bin"

mkdir -p build/lib
export CARGO_TARGET_DIR="$PWD/native/target"
for abi in arm64-v8a armeabi-v7a; do
  case "$abi" in
    arm64-v8a) target=aarch64-linux-android; cc=aarch64-linux-android ;;
    armeabi-v7a) target=armv7-linux-androideabi; cc=armv7a-linux-androideabi ;;
  esac
  key=${target//-/_}
  export "CC_$key=$bin/${cc}26-clang" "CXX_$key=$bin/${cc}26-clang++"
  export "AR_$key=$bin/llvm-ar" "RANLIB_$key=$bin/llvm-ranlib"
  export "CARGO_TARGET_${key^^}_LINKER=$bin/${cc}26-clang"
  cargo build --manifest-path native/Cargo.toml --release --locked --target "$target"
  mkdir -p "build/lib/$abi"
  cp "native/target/$target/release/libwatch_core.so" "build/lib/$abi/"
done
