#!/usr/bin/python3 -I
"""Update an existing nypm4tidal systemd installation on Linux."""

import argparse
import fcntl
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from urllib.request import ProxyHandler, build_opener

BIN = Path("/usr/local/bin/nypm4tidal")
PREVIOUS = BIN.with_name(".nypm4tidal.previous")
SERVICE = "nypm4tidal.service"
HEALTH = "http://127.0.0.1:3000/api/health"
REPO = "zyxisme/nypm4tidal"


def version(value):
    if not re.fullmatch(r"v?[0-9]+\.[0-9]+\.[0-9]+", value):
        raise ValueError(f"无效的正式版版本号 {value!r}，例如 v0.2.0")
    return value.removeprefix("v")


def installed(path):
    result = subprocess.check_output(
        ["runuser", "-u", "nobody", "--", path, "--version"], text=True, timeout=5
    )
    return version(result.strip().removeprefix("nypm4tidal "))


def fetch(url):
    return subprocess.check_output([
        "curl", "-q", "-fsSL", "--proto", "=https", "--retry", "2",
        "--connect-timeout", "10", "--max-time", "120", url,
    ])


def download(target, dest):
    arch = {"x86_64": "x86_64", "aarch64": "arm64"}.get(platform.machine())
    if not arch:
        raise RuntimeError("仅支持 Linux x86_64 和 arm64")
    name = f"nypm4tidal-linux-{arch}"
    base = f"https://github.com/{REPO}/releases/download/v{target}"
    sums = fetch(f"{base}/SHA256SUMS.txt").decode().splitlines()
    data = fetch(f"{base}/{name}")
    if f"{hashlib.sha256(data).hexdigest()}  {name}" not in sums:
        raise RuntimeError("发布包 SHA256 校验失败，未替换程序")
    dest.write_bytes(data)
    dest.chmod(0o755)


def restart(expected):
    subprocess.run(["systemctl", "restart", SERVICE], check=True)
    local = build_opener(ProxyHandler({}))
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        try:
            with local.open(HEALTH, timeout=1) as response:
                info = json.load(response)
            if (info.get("service"), info.get("status"), info.get("version")) == (
                "nypm4tidal", "ok", expected
            ):
                return
        except (OSError, ValueError):
            pass
        time.sleep(0.5)
    raise RuntimeError(f"v{expected} 健康检查未通过")


def update(args):
    current = installed(BIN)
    if args.rollback:
        if not PREVIOUS.is_file():
            raise RuntimeError("尚无上一版备份")
        target = installed(PREVIOUS)
    elif args.tag:
        target = version(args.tag)
    else:
        release = json.loads(fetch(f"https://api.github.com/repos/{REPO}/releases/latest"))
        target = version(release["tag_name"])
    print(f"当前 v{current}，目标 v{target}", flush=True)
    if current == target:
        print("版本相同，无需更新。")
        return
    if args.check:
        return
    if not args.tag and not args.rollback:
        if tuple(map(int, target.split("."))) < tuple(map(int, current.split("."))):
            print("当前版本较新，跳过自动降级。")
            return

    # Keep all renames on the same filesystem. Never modify the data directory.
    with tempfile.TemporaryDirectory(prefix=".nypm4tidal-", dir=BIN.parent) as tmp:
        new, old = Path(tmp) / "new", Path(tmp) / "old"
        if args.rollback:
            os.link(PREVIOUS, new)
        else:
            download(target, new)
        os.link(BIN, old)
        try:
            new.replace(BIN)
            restart(target)
        except (Exception, KeyboardInterrupt):
            print(f"切换失败，正在恢复 v{current}…", file=sys.stderr)
            old.replace(BIN)
            restart(current)
            print(f"已恢复 v{current}，健康检查通过。", file=sys.stderr)
            raise
        old.replace(PREVIOUS)
    print(f"已切换至 v{target}，健康检查通过。")


def main():
    parser = argparse.ArgumentParser(description="默认更新至 GitHub 最新正式版。")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("tag", nargs="?", help="指定正式版，例如 v0.2.0")
    mode.add_argument("--check", action="store_true", help="只检查最新版本")
    mode.add_argument("--rollback", action="store_true", help="离线切换回上一版")
    args = parser.parse_args()
    if os.geteuid() != 0:
        parser.error("请以 root 身份执行")
    with open("/run/nypm4tidal-update.lock", "a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            sys.exit("已有更新任务正在运行。")
        update(args)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        sys.exit(f"更新失败，{exc}")
