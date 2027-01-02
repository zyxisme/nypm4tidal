"""First-time setup only. Never replace a registered Android signing identity."""
import argparse
import base64
import hashlib
import os
from pathlib import Path
import secrets
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
WATCH = ROOT / "android-watch"


def run(*args, data=None, env=None, cwd=ROOT):
    return subprocess.run(args, input=data, cwd=cwd, env=env, check=True, capture_output=True).stdout


def check_empty():
    for group, names in (("secrets", {"WATCH_KEYSTORE", "WATCH_STORE_PASSWORD"}),
                         ("variables", {"WATCH_CERT_SHA256"})):
        existing = run("gh", "api", "--paginate", f"repos/{{owner}}/{{repo}}/actions/{group}",
                       "--jq", f".{group}[].name").decode().splitlines()
        if names.intersection(existing):
            sys.exit("Watch signing already registered or partly configured; refusing to overwrite.")


def prepare(backup):
    if backup.is_relative_to(ROOT) or not backup.is_absolute():
        sys.exit("Choose an absolute backup directory outside the repository.")
    backup.mkdir(mode=0o700)
    password = secrets.token_urlsafe(48)
    key = backup / "release.p12"
    (backup / "password").write_text(password)
    env = dict(os.environ, WATCH_STORE_PASSWORD=password)
    store = ["-keystore", key, "-storetype", "PKCS12", "-storepass:env", "WATCH_STORE_PASSWORD"]
    run("keytool", "-genkeypair", *store, "-keyalg", "RSA", "-keysize", "4096",
        "-dname", "CN=Android Release", "-validity", "15000", env=env)
    certificate = run("keytool", "-exportcert", *store, env=env)
    fingerprint = hashlib.sha256(certificate).hexdigest()
    (backup / "certificate.sha256").write_text(fingerprint)
    env.update(WATCH_KEYSTORE=base64.b64encode(key.read_bytes()).decode(),
               WATCH_CERT_SHA256=fingerprint)
    with tempfile.TemporaryDirectory() as tmp:
        package = Path(tmp) / "watch.apk"
        run(sys.executable, "-I", "sign-release.py", "build/aligned.apk", package, cwd=WATCH, env=env)
        run(sys.executable, "tests/package.py", package, cwd=WATCH)
    return env


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--register", required=True, type=Path, metavar="NEW_BACKUP_DIRECTORY")
    args = parser.parse_args()
    os.umask(0o077)
    if not (WATCH / "build/aligned.apk").is_file():
        sys.exit("Build and test the watch app first.")
    check_empty()
    if not args.register.is_absolute():
        sys.exit("An absolute backup directory is required.")
    env = prepare(args.register.resolve())
    check_empty()
    for name in ("WATCH_STORE_PASSWORD", "WATCH_KEYSTORE"):
        run("gh", "secret", "set", name, data=env[name].encode())
    run("gh", "variable", "set", "WATCH_CERT_SHA256", data=env["WATCH_CERT_SHA256"].encode())
    print("Registered Android release signing.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Registration failed. Preserve any backup and check existing settings before retrying.")
