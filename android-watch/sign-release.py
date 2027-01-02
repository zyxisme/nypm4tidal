"""Sign only the aligned CI artifact, verifying the registered certificate before publication."""
import base64
import binascii
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def sign(source, output):
    store = os.environ.pop('WATCH_KEYSTORE')
    password = os.environ.pop('WATCH_STORE_PASSWORD')
    expected = os.environ['WATCH_CERT_SHA256'].lower()
    if not store or not password or not re.fullmatch('[a-f0-9]{64}', expected):
        raise ValueError
    signer = Path(os.environ['BUILD_TOOLS']) / 'apksigner'
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        key = Path(tmp) / 'release.p12'
        signed = Path(tmp) / 'signed.apk'
        key.write_bytes(base64.b64decode(store, validate=True))
        subprocess.run([
            signer, 'sign', '--ks', key, '--ks-pass', 'env:WATCH_STORE_PASSWORD',
            '--v4-signing-enabled', 'false', '--out', signed, source,
        ], env=dict(os.environ, WATCH_STORE_PASSWORD=password), capture_output=True, check=True)
        result = subprocess.run([signer, 'verify', '--print-certs', signed],
                                check=True, capture_output=True, text=True)
        fingerprints = re.findall(r'^Signer #\d+ certificate SHA-256 digest: ([0-9a-fA-F]+)$',
                                  result.stdout, re.MULTILINE)
        if [value.lower() for value in fingerprints] != [expected]:
            raise ValueError
        signed.replace(output)


if __name__ == '__main__':
    try:
        sign(Path(sys.argv[1]), Path(sys.argv[2]))
    except (IndexError, KeyError, ValueError, OSError, binascii.Error, subprocess.SubprocessError):
        sys.exit('Watch signing or certificate verification failed.')
