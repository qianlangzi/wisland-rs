"""Run in the publisher image. No live release directories or keys are used."""
import json
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path

import publish


class PublisherTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        publish.OUT = root / "public"
        (publish.OUT / "releases").mkdir(parents=True)
        publish.KEY = root / "test.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(publish.KEY)], check=True)
        self.package = root / "wisland-rs-v1.2.3-windows-x86_64.zip"
        self.exe = bytearray(1_000_001)
        self.exe[:2] = b"MZ"
        self.exe[60] = 128
        self.exe[128:134] = b"PE\0\0\x64\x86"
        self.exe.extend(b"Wisland/1.2.3 (Windows x64)")

    def write(self, extra=False):
        with zipfile.ZipFile(self.package, "w", zipfile.ZIP_DEFLATED) as z:
            z.writestr("wisland-app.exe", self.exe)
            if extra:
                z.writestr("config.json", "{}")

    def test_atomic_and_immutable(self):
        self.write()
        result = publish.publish(self.package, "v1.2.3")
        self.assertEqual(publish.current(), result)
        envelope = json.loads((publish.OUT / "latest.json").read_text())
        self.assertEqual(len(envelope["signature"]), 128)
        self.exe[512] = 1
        self.write()
        with self.assertRaises(ValueError):
            publish.publish(self.package, "v1.2.3")
        self.assertEqual(publish.current(), result)

    def test_rejects_broken_wrong_version_and_private_files(self):
        self.package.write_bytes(b"incomplete")
        with self.assertRaises(zipfile.BadZipFile):
            publish.publish(self.package, "v1.2.3")
        self.write()
        with self.assertRaises(ValueError):
            publish.publish(self.package, "v1.2.4")
        self.write(True)
        with self.assertRaises(ValueError):
            publish.publish(self.package, "v1.2.3")
        self.assertIsNone(publish.current())


if __name__ == "__main__":
    unittest.main()
