#!/usr/bin/env bash
# Release target only. The package Makefile remains architecture-independent.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
pkg=luci-app-nypm4tidal
version=$(python3 - <<'PY'
import tomllib
from pathlib import Path

def read(path):
    return tomllib.loads(Path(path).read_text(encoding="utf-8"))

version = read("Cargo.toml")["workspace"]["package"]["version"]
proxy = read("luci-app-nypm4tidal/proxy/Cargo.toml")["package"]["version"]
if version != proxy:
    raise SystemExit("Proxy and workspace versions differ")
print(version)
PY
)
grep -Fxq "PKG_VERSION:=$version" "$pkg/Makefile"
release=$(sed -n 's/^PKG_RELEASE:=//p' "$pkg/Makefile")
[[ $release =~ ^[0-9]+$ ]]

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
downloads=${LUCI_DOWNLOAD_DIR:-$tmp}
mkdir -p "$downloads"
downloads=$(cd "$downloads" && pwd)

unpack() {
    local file="$downloads/$1" hash=$2 url=$3 dir=$4
    if [[ ! -f $file ]]; then
        curl --fail --location --retry 3 --silent --show-error "$url" -o "$file"
    fi
    printf '%s  %s\n' "$hash" "$file" | sha256sum --check -
    mkdir -p "$dir"
    tar --no-same-owner -xf "$file" --strip-components=1 -C "$dir"
}

# ImmortalWrt 25.12.3: SDK sha256sums and revisions from feeds.buildinfo.
sdk_url=https://downloads.immortalwrt.org/releases/25.12.3/targets/bcm27xx/bcm2710
unpack sdk-bcm2710.tar.zst 02be9d295cf375ee367f0d8a0eb77701f374eb7e95db1885c76499f605d00e40 \
    "$sdk_url/immortalwrt-sdk-25.12.3-bcm27xx-bcm2710_gcc-14.3.0_musl.Linux-x86_64.tar.zst" "$tmp/sdk"

# Only the pinned SDK host tools are needed to sign an existing Release.
if [[ ${1:-} == --apk-tools ]]; then
    [[ $# == 2 && ! -e $2 ]] || { echo "Expected a new host tools directory" >&2; exit 1; }
    mv "$tmp/sdk/staging_dir/host" "$2"
    "$2/bin/apk" --version >/dev/null
    exit 0
fi

unpack packages.tar.gz fe0f55dd7be732c5ed46c9f8f57846066debe15339036973e2513de5b8fdfe5f \
    "https://codeload.github.com/immortalwrt/packages/tar.gz/d9d90fbce5d96da98e82d631cdc9601fca70882b" "$tmp/packages"
unpack luci.tar.gz 072756232c76fc072529b7b87747cb3c666bd1520198e4a95917305e0eda99eb \
    "https://codeload.github.com/immortalwrt/luci/tar.gz/5dac2a419ba34bf1c300a7aa54e0afc09489515d" "$tmp/luci"
unpack core.tar.gz 9a6fd1bb4d2ffb579ce20012dbf24e2da22ace9e3743817d3c3e11a48d35d70f \
    "https://codeload.github.com/immortalwrt/immortalwrt/tar.gz/cc895f1679a728eb0a7eb8d4bdfd936252ee95a5" "$tmp/core"

cd "$tmp/sdk"
# Recreate host links on this machine, not the SDK build host.
find staging_dir/host/bin -maxdepth 1 -xtype l -delete
make prepare-mk
cat > feeds.conf <<EOF
src-link base $tmp/core/package
src-link packages $tmp/packages
src-link luci $tmp/luci
EOF
./scripts/feeds update -a
./scripts/feeds install rust luci-base rpcd mpd-full pulseaudio-daemon-avahi bluez-daemon

# Copy only the package sources; never pick up a host target/ from the smoke test.
mkdir -p "package/$pkg/proxy"
cp -R "$root/$pkg"/{Makefile,htdocs,root} "package/$pkg/"
cp -R "$root/$pkg/proxy"/{Cargo.toml,Cargo.lock,src} "package/$pkg/proxy/"
cat > .config <<EOF
CONFIG_PACKAGE_$pkg=m
CONFIG_USE_APK=y
# CONFIG_ALL_NONSHARED is not set
# CONFIG_ALL_KMODS is not set
# CONFIG_ALL is not set
EOF
make defconfig
grep -Eq "^CONFIG_PACKAGE_$pkg=[my]$" .config || { echo "LuCI package not enabled" >&2; exit 1; }
grep -Fxq 'CONFIG_USE_APK=y' .config || { echo "SDK is not using APK" >&2; exit 1; }
grep -Fxq 'CONFIG_TARGET_bcm27xx_bcm2710=y' .config || { echo "Unexpected SDK target" >&2; exit 1; }
grep -Fxq 'CONFIG_TARGET_ARCH_PACKAGES="aarch64_cortex-a53"' .config || {
    echo "Unexpected SDK architecture" >&2
    exit 1
}

# Use the preinstalled Rust target with the feed's rust-package.mk and SDK
# linker. Runtime dependencies come from the firmware feeds, not this build.
target_libdir=$(rustc --print target-libdir --target aarch64-unknown-linux-musl)
if [[ ! -d $target_libdir ]]; then
    echo "Missing aarch64 musl standard library in the SDK build toolchain" >&2
    exit 1
fi
# Populate the SDK's libc/libgcc dependency manifests before packaging.
make -j2 NO_DEPS=1 package/toolchain/compile
make -j2 NO_DEPS=1 "CARGO_HOME=${CARGO_HOME:-$tmp/sdk/dl/cargo}" "package/$pkg/compile"

# Only this exact APK may leave the SDK; never publish its dependency tree.
name="$pkg-$version-r$release.apk"
mapfile -t packages < <(find bin/packages -type f -name "$name")
[[ ${#packages[@]} == 1 ]] || { echo "Expected one $name" >&2; exit 1; }
package=${packages[0]}
apk=staging_dir/host/bin/apk
"$apk" verify --allow-untrusted "$package"
"$apk" adbdump --allow-untrusted --format json "$package" > "$tmp/metadata.json"
python3 - "$tmp/metadata.json" "$pkg" "$version-r$release" <<'PY'
import json, sys
from pathlib import Path

info = json.loads(Path(sys.argv[1]).read_text())["info"]
if (info["name"], info["version"], info["arch"]) != (sys.argv[2], sys.argv[3], "aarch64_cortex-a53"):
    raise SystemExit("Unexpected LuCI APK identity or target")
deps = {"luci-base", "rpcd", "mpd-full", "pulseaudio-daemon-avahi", "bluez-daemon", "kmod-bluetooth"}
if not deps.issubset(info["depends"]):
    raise SystemExit("Incomplete LuCI APK runtime dependencies")
PY

tree="$tmp/unpacked"
mkdir "$tree"
"$apk" extract --allow-untrusted --no-chown --destination "$tree" "$package"
proxy="$tree/usr/bin/nypm4tidal-luci-proxy"
test -x "$proxy"
test -x "$tree/etc/init.d/nypm4tidal"
LC_ALL=C readelf -h "$proxy" | grep -q 'Machine:.*AArch64'
LC_ALL=C readelf -l "$proxy" | grep -q 'ld-musl-aarch64.so.1'
for file in etc/config/nypm4tidal etc/init.d/nypm4tidal \
            "usr/share/luci/menu.d/$pkg.json" "usr/share/rpcd/acl.d/$pkg.json"; do
    cmp "$root/$pkg/root/$file" "$tree/$file"
done
view=luci-static/resources/view/nypm4tidal/player.js
cmp "$root/$pkg/htdocs/$view" "$tree/www/$view"
mkdir -p "$root/dist"
cp "$package" "$root/dist/$name"
