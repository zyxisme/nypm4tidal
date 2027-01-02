#!/bin/sh
# Generated for the project's GitHub Pages site. Run locally after reviewing it.
set -eu
umask 022
feed='@FEED@'
expected='@SHA256@'
key=/etc/apk/keys/nypm4tidal.pem
repo=/etc/apk/repositories.d/nypm4tidal.list

fail() { echo "$1" >&2; exit 1; }
[ "$(id -u)" = 0 ] || fail "请在路由器上以管理员身份执行"
[ -r /etc/openwrt_release ] || fail "无法确定当前固件"
# shellcheck source=/dev/null
. /etc/openwrt_release
if [ "$DISTRIB_ID" != ImmortalWrt ] || [ "$DISTRIB_RELEASE" != 25.12.3 ] ||
    [ "$DISTRIB_TARGET" != bcm27xx/bcm2711 ] || [ "$DISTRIB_ARCH" != aarch64_cortex-a72 ]; then
    fail "固件或架构不匹配，未安装"
fi
command -v apk >/dev/null || fail "需要 APK 包管理器"
case "$feed" in https://*) ;; *) fail "请从已发布的软件源下载安装脚本" ;; esac

mkdir -p /etc/apk/keys /etc/apk/repositories.d
if [ -L "$key" ] || [ -L "$repo" ]; then fail "请先检查已有软件源"; fi
if [ -e "$repo" ]; then
    [ "$(cat "$repo")" = "$feed/packages.adb" ] || fail "已有不同的软件源，未覆盖"
fi
verify_key() {
    actual=$(sha256sum "$1")
    [ "${actual%% *}" = "$expected" ] || fail "签名公钥不匹配，未更换信任"
}
if [ -e "$key" ]; then
    verify_key "$key"
else
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    wget -qO "$tmp/public" "$feed/nypm4tidal.pem"
    verify_key "$tmp/public"
    cp "$tmp/public" "$key"
fi
if [ ! -e "$repo" ]; then
    printf '%s\n' "$feed/packages.adb" > "$repo"
fi
apk update
apk add --upgrade luci-app-nypm4tidal
