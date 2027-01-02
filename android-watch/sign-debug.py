"""Use an ephemeral local test certificate; never package the signing material."""
import os
import secrets
import subprocess
import tempfile
from pathlib import Path

with tempfile.TemporaryDirectory() as work:
    key = str(Path(work) / "debug.jks")
    env = dict(os.environ, WATCH_PASS=secrets.token_urlsafe())
    subprocess.run([
        "keytool", "-genkeypair", "-keyalg", "RSA", "-keysize", "2048",
        "-keystore", key, "-storepass:env", "WATCH_PASS", "-alias", "debug",
        "-validity", "365", "-dname", "CN=Development",
    ], env=env, check=True)
    subprocess.run([
        "apksigner", "sign", "--ks", key, "--ks-pass", "env:WATCH_PASS",
        "--out", "nypm4tidal.apk", "aligned.apk",
    ], env=env, check=True)
