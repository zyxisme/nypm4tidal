"""Inspect only the APK structure, no install, accounts, logs or network calls."""
from pathlib import Path
import sys
import tomllib
import os
import struct
import subprocess
import zipfile

tools = Path(os.environ['BUILD_TOOLS'])
apk = Path(sys.argv[1]) if len(sys.argv) > 1 else Path('build/nypm4tidal.apk')
subprocess.run([tools / 'apksigner', 'verify', apk], check=True, capture_output=True)
subprocess.run([tools / 'zipalign', '-c', '4', apk], check=True, capture_output=True)
manifest = subprocess.run(
    [tools / 'aapt2', 'dump', 'badging', apk], check=True, capture_output=True
).stdout
version = tomllib.loads(Path('../Cargo.toml').read_text())['workspace']['package']['version']
assert tomllib.loads(Path('native/Cargo.toml').read_text())['package']['version'] == version
major, minor, patch = map(int, version.split('.'))
code = major * 1_000_000 + minor * 1000 + patch
assert minor < 1000 and patch < 1000 and 0 < code <= 2_100_000_000
assert f"versionName='{version}'".encode() in manifest
assert f"versionCode='{code}'".encode() in manifest
assert b'application-debuggable' not in manifest
assert (b"minSdkVersion:'26'" in manifest or b"sdkVersion:'26'" in manifest) and b"targetSdkVersion:'35'" in manifest
assert b"application-label:'nypm4tidal'" in manifest
assert b"music.nypm.watch.MainActivity" in manifest
with zipfile.ZipFile(apk) as package:
    assert not any(name.endswith(('.wasm', '.html', '.js')) for name in package.namelist())
    dex = package.read("classes.dex")
    assert b'android/webkit/WebView' not in dex
    for name in ['Playback', 'Downloads', 'Core', 'MainActivity']:
        assert ('Lmusic/nypm/watch/' + name + ';').encode() in dex
    for abi, machine in [('arm64-v8a', 183), ('armeabi-v7a', 40)]:
        binary = package.read('lib/' + abi + '/libwatch_core.so')
        assert binary[:4] == b'\x7fELF'
        assert struct.unpack_from('<H', binary, 18)[0] == machine
        assert b'Java_music_nypm_watch_Core_invoke' in binary
print('Package checks passed')
