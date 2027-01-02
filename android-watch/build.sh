#!/usr/bin/env bash
# Build a local test APK using only Android platform tools, JDK and Cargo.
set -euo pipefail
cd "$(dirname "$0")"
: "${ANDROID_JAR:?}" "${BUILD_TOOLS:?}" "${ANDROID_NDK_HOME:?}" "${JAVA_HOME:?}"
export PATH="$JAVA_HOME/bin:$BUILD_TOOLS:$PATH"
export TMPDIR="$PWD/.work"
mkdir -p "$TMPDIR"
export JAVA_TOOL_OPTIONS="-Djava.io.tmpdir=$TMPDIR -Duser.home=$TMPDIR"
bash rust-build.sh
rm -rf build/classes build/gen build/dex
mkdir -p build/{classes,gen,dex}
aapt2 compile --dir res -o build/res.zip
aapt2 link -I "$ANDROID_JAR" --manifest AndroidManifest.xml -o build/base.apk \
  --java build/gen build/res.zip
mapfile -d '' -t sources < <(find src build/gen -name '*.java' -print0)
javac -encoding UTF-8 --release 8 -classpath "$ANDROID_JAR" \
  -d build/classes "${sources[@]}"
jar cf build/classes.jar -C build/classes .
d8 --min-api 26 --lib "$ANDROID_JAR" --output build/dex build/classes.jar
(
  cd build
  jar uf base.apk -C dex classes.dex lib
  zipalign -f 4 base.apk aligned.apk
  python3 ../sign-debug.py
  apksigner verify nypm4tidal.apk
)
