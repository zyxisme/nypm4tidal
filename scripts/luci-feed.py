"""Turn the verified LuCI asset of one stable release into a signed APK v3 feed."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from urllib.parse import urlsplit

PACKAGE = "luci-app-nypm4tidal"
ARCH = "aarch64_cortex-a53"
FIRMWARE = "25.12.3"
PREFIX = f"apk/immortalwrt/{FIRMWARE}/{ARCH}"
APK = os.environ.get("APK", "apk")


def require(condition, error):
    if not condition:
        raise ValueError(error)


def command(*args):
    # Never write tool output, key material or package metadata to CI logs.
    return subprocess.run(args, capture_output=True, check=True).stdout


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def verify_release(directory, tag):
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag), "not a stable release")
    assets = list(directory.glob(f"{PACKAGE}-*.apk"))
    require(len(assets) == 1, "expected one release APK")
    asset = assets[0]
    pattern = rf"{PACKAGE}-({re.escape(tag[1:])}-r[0-9]+)\.apk"
    match = re.fullmatch(pattern, asset.name)
    require(match and asset.is_file() and not asset.is_symlink(), "unexpected APK")
    checks = (directory / "SHA256SUMS.txt").read_text().splitlines()
    entries = [line for line in checks if line.endswith(asset.name)]
    require(entries == [f"{digest(asset)}  {asset.name}"], "release checksum mismatch")
    return asset, match[1]


def sign(asset, version, feed, work, secret, expected):
    keys = work / "keys"
    keys.mkdir()
    private = work / "signing.pem"
    private.touch(mode=0o600)
    private.write_bytes(secret)
    public = keys / "nypm4tidal.pem"
    command("openssl", "pkey", "-in", private, "-passin", "pass:", "-pubout", "-out", public)
    require(digest(public) == expected, "unexpected signing key")

    package = feed / asset.name
    index = feed / "packages.adb"
    shutil.copyfile(asset, package)
    trusted = ["--keys-dir", keys]
    # The SDK signs with a disposable key. Replace it only on a checksum-verified copy.
    command(APK, "verify", "--allow-untrusted", package)
    command(APK, "adbsign", "--allow-untrusted", "--reset-signatures",
            "--sign-key", private, package)
    command(APK, "verify", *trusted, package)
    command(APK, "mkndx", *trusted, "--sign-key", private, "--output", index, package)
    command(APK, "verify", *trusted, index)
    data = json.loads(command(APK, "adbdump", *trusted, "--format", "json", index))
    records = data["packages"]
    require(len(records) == 1, "unexpected index size")
    info = records[0]
    require((info["name"], info["version"], info["arch"]) == (PACKAGE, version, ARCH),
            "unexpected package metadata")
    shutil.copyfile(public, feed / public.name)


def build(args):
    secret = os.environ.pop("LUCI_FEED_SIGNING_KEY", "").encode()
    expected = os.environ.pop("LUCI_FEED_KEY_SHA256", "")
    require(secret and re.fullmatch("[0-9a-f]{64}", expected), "missing signing configuration")
    site = args.site.rstrip("/")
    url = urlsplit(site)
    require(url.scheme == "https" and url.hostname and
            re.fullmatch(r"https://[a-zA-Z0-9.-]+(?:/[a-zA-Z0-9._-]+)*", site),
            "invalid Pages URL")
    asset, version = verify_release(args.assets, args.tag)
    require(not args.output.exists(), "output directory already exists")
    with tempfile.TemporaryDirectory(dir=args.output.parent) as temp:
        work = Path(temp)
        public = work / "site"
        feed = public / PREFIX
        feed.mkdir(parents=True)
        sign(asset, version, feed, work, secret, expected)
        installer = Path(__file__).with_name("install-luci-feed.sh").read_text()
        installer = installer.replace("@FEED@", f"{site}/{PREFIX}").replace("@SHA256@", expected)
        (public / "install.sh").write_text(installer)
        (public / "index.html").write_text(
            '<!doctype html><html lang="zh-CN"><meta charset="utf-8">'
            '<meta name="viewport" content="width=device-width,initial-scale=1">'
            '<title>LuCI 播放代理软件源</title><h1>LuCI 播放代理软件源</h1>'
            f'<p>ImmortalWrt {FIRMWARE} · 树莓派 3B · bcm27xx/bcm2710 · {ARCH} · {version}</p>'
            '<p>仅供匹配的固件使用。先下载并审阅脚本，再在路由器上使用 sh 执行。</p>'
            '<p><a href="install.sh" download>安装脚本</a> · '
            f'<a href="{PREFIX}/nypm4tidal.pem">签名公钥</a> · '
            f'<a href="{PREFIX}/packages.adb">软件源索引</a></p></html>\n'
        )
        public.rename(args.output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--site", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    try:
        build(parser.parse_args())
    except (ValueError, KeyError, TypeError, OSError, subprocess.CalledProcessError) as error:
        raise SystemExit(f"LuCI feed verification failed ({type(error).__name__})") from None
