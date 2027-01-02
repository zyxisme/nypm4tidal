"""Inspect only the APK structure, no install, accounts, logs or network calls."""
from pathlib import Path
import os
import struct
import subprocess
import zipfile

tools = Path(os.environ['BUILD_TOOLS'])
apk = Path('build/nypm4tidal.apk')
subprocess.run([tools / 'apksigner', 'verify', apk], check=True, capture_output=True)
subprocess.run([tools / 'zipalign', '-c', '4', apk], check=True, capture_output=True)
manifest = subprocess.run(
    [tools / 'aapt2', 'dump', 'badging', apk], check=True, capture_output=True
).stdout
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
