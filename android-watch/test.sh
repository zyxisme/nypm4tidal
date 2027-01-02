#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export PATH="${JAVA_HOME:?}/bin:${BUILD_TOOLS:?}:$PATH"
export TMPDIR="$PWD/.work"
mkdir -p .work/tests
export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$TMPDIR -Duser.home=$TMPDIR"
export CARGO_TARGET_DIR="$PWD/native/target"
cargo test --manifest-path native/Cargo.toml --locked
cargo build --manifest-path native/Cargo.toml --locked
javac --release 8 -d .work/tests src/music/nypm/watch/{Dial,Order}.java tests/WatchTests.java
java -Djava.library.path="$CARGO_TARGET_DIR/debug" -cp .work/tests music.nypm.watch.WatchTests
python3 tests/package.py
