"""Offline APK v3 client tests. Set APK to the SDK host executable."""

import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

APK = os.environ.get("APK", "apk")
PACKAGE = "luci-app-nypm4tidal"
ARCH = "aarch64_cortex-a53"
SCRIPT = Path(__file__).with_name("luci-feed.py")


def command(*args, **kwargs):
    result = subprocess.run(args, capture_output=True, **kwargs)
    if result.returncode:
        raise RuntimeError("isolated tool failed")
    return result.stdout


class FeedTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.key = command("openssl", "genrsa", "2048")
        pub = command("openssl", "pkey", "-pubout", input=self.key)
        self.expected = hashlib.sha256(pub).hexdigest()
        self.root = self.work / "client"
        self.root.mkdir()
        self.keys = self.root / "etc/apk/keys"
        self.keys.mkdir(parents=True)
        self.assets = self.work / "assets"
        self.assets.mkdir()
        self.site = self.work / "site"
        self.feed = self.site / "apk/immortalwrt/25.12.3" / ARCH

    def make_release(self, revision, arch=ARCH):
        version = f"1.0.{revision}"
        self.tag = "v" + version
        payload = self.work / "payload"
        payload.mkdir(exist_ok=True)
        (payload / "revision").write_text(version)
        self.package = self.assets / f"{PACKAGE}-{version}-r1.apk"
        command(APK, "mkpkg", "--info", f"name:{PACKAGE}", "--info",
                f"version:{version}-r1", "--info", f"arch:{arch}", "--files", payload,
                "--output", self.package)
        self.original = self.package.read_bytes()
        digest = hashlib.sha256(self.original).hexdigest()
        # A full release also contains an Android APK. Only the LuCI APK belongs in the feed.
        watch = self.assets / "nypm4tidal-watch-android.apk"
        watch.write_bytes(os.urandom(32))
        watch_digest = hashlib.sha256(watch.read_bytes()).hexdigest()
        (self.assets / "SHA256SUMS.txt").write_text(
            f"{watch_digest}  {watch.name}\n{digest}  {self.package.name}\n"
        )

    def build(self, *, valid=True):
        env = dict(os.environ, LUCI_FEED_SIGNING_KEY=self.key.decode(),
                   LUCI_FEED_KEY_SHA256=self.expected)
        result = subprocess.run(
            [sys.executable, SCRIPT, "--site", "https://" + self.work.name.replace("_", "") + ".invalid/",
             "--tag", self.tag, "--assets", self.assets, "--output", self.site],
            capture_output=True, env=env,
        )
        self.assertTrue((result.returncode == 0) == valid, "unexpected feed build status")
        self.assertTrue(self.site.exists() == valid)
        self.assertFalse(self.key in result.stdout + result.stderr)
        if not valid:
            return
        self.assertTrue(self.package.read_bytes() == self.original)
        self.assertEqual(len(list(self.feed.iterdir())), 3)
        self.assertTrue((self.feed / "packages.adb").is_file())
        self.assertTrue((self.feed / self.package.name).is_file())
        self.assertTrue((self.feed / "nypm4tidal.pem").is_file())
        self.assertEqual(len([p for p in self.site.rglob("*") if p.is_file()]), 5)
        for path in self.site.rglob("*"):
            if path.is_file():
                self.assertFalse(b"PRIVATE KEY" in path.read_bytes())
        installer = self.site / "install.sh"
        command("sh", "-n", installer)
        script = installer.read_text()
        self.assertIn("bcm27xx/bcm2710", script)
        self.assertIn(ARCH, script)
        page = (self.site / "index.html").read_text()
        self.assertIn("树莓派 3B", page)
        self.assertIn("bcm27xx/bcm2710", page)
        self.assertIn(ARCH, page)
        self.assertTrue(self.expected in script)
        self.assertFalse("--allow-untrusted" in script)

    def test_install_and_upgrade(self):
        self.make_release(1)
        self.build()
        public = self.feed / "nypm4tidal.pem"
        shutil.copyfile(public, self.keys / public.name)
        repos = self.root / "etc/apk/repositories.d"
        repos.mkdir()
        (repos / "nypm4tidal.list").write_text(str(self.feed / "packages.adb") + "\n")
        client = [APK, "--root", self.root, "--arch", ARCH]
        init = ["--usermode"] if os.geteuid() else []
        command(*client, "add", "--initdb", *init, PACKAGE)
        self.assertTrue((self.root / "revision").read_text() == self.tag[1:])

        self.package.unlink()
        shutil.rmtree(self.site)
        self.make_release(2)
        self.build()
        command(*client, "update")
        command(*client, "add", "--upgrade", PACKAGE)
        self.assertTrue((self.root / "revision").read_text() == self.tag[1:])

    def test_reject_untrusted_and_modified_artifacts(self):
        self.make_release(1)
        self.build()
        other = command("openssl", "genrsa", "2048")
        (self.keys / "other.pem").write_bytes(command("openssl", "pkey", "-pubout", input=other))
        for artifact in [self.feed / "packages.adb", self.feed / self.package.name]:
            verify = [APK, "verify", "--keys-dir", self.keys, artifact]
            self.assertNotEqual(subprocess.run(verify, capture_output=True).returncode, 0)
            shutil.copyfile(self.feed / "nypm4tidal.pem", self.keys / "nypm4tidal.pem")
            command(*verify)
            artifact.write_bytes(artifact.read_bytes()[:16])
            self.assertNotEqual(subprocess.run(verify, capture_output=True).returncode, 0)
            (self.keys / "nypm4tidal.pem").unlink()

    def test_fail_closed(self):
        self.make_release(1)
        self.expected = hashlib.sha256(os.urandom(32)).hexdigest()
        self.build(valid=False)
        pub = command("openssl", "pkey", "-pubout", input=self.key)
        self.expected = hashlib.sha256(pub).hexdigest()
        self.tag = "v1.0.2"
        self.build(valid=False)
        self.tag = "v1.0.1"
        self.package.write_bytes(self.original + b"!")
        self.build(valid=False)
        self.package.unlink()
        self.make_release(2, arch="x86_64")
        self.build(valid=False)
        self.make_release(3)
        self.build(valid=False)


if __name__ == "__main__":
    unittest.main()
