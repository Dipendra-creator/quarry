"""Tests of the Mac signing that need neither a Mac nor an Apple membership.

    python3 -m unittest discover packaging
"""
import base64
import contextlib
import io
import json
import plistlib
import subprocess
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import mac_signing
import release

FULL = {
    "APPLE_CERTIFICATE": base64.b64encode(b"certificate").decode(),
    "APPLE_CERTIFICATE_PASSWORD": "p12-password",
    "APPLE_API_KEY": "-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----",
    "APPLE_API_KEY_ID": "KEYID",
    "APPLE_API_ISSUER": "issuer",
}
IDENTITY = "A" * 40
LISTING = f'''Policy: Code Signing
  Matching identities
  1) {IDENTITY} "Developer ID Application: Some One (TEAM123456)"
     1 identities found

  Valid identities only
  1) {IDENTITY} "Developer ID Application: Some One (TEAM123456)"
     1 valid identities found
'''


class Mac:
    """Stands in for Apple's command line tools and keeps what was asked of them."""

    def __init__(self, **answers):
        self.calls, self.answers = [], answers

    def __call__(self, args, **_):
        self.calls.append(args)
        name = args[1] if args[0] in ("security", "xcrun") else args[0]
        if name == "notarytool":
            name = args[2]
        answer = self.answers.get(name, "")
        if isinstance(answer, list):
            answer = answer.pop(0)
        if args[:2] == ["security", "create-keychain"]:
            Path(args[-1]).touch()
        if isinstance(answer, int):
            return subprocess.CompletedProcess(args, answer, "", "it did not work")
        return subprocess.CompletedProcess(args, 0, answer, "")

    def said(self, *start):
        return [call for call in self.calls if tuple(call[:len(start)]) == start]


class Signing(unittest.TestCase):
    def use(self, **answers):
        answers.setdefault("list-keychains", '    "/Users/x/Library/Keychains/login.keychain-db"\n')
        answers.setdefault("find-identity", LISTING)
        answers.setdefault("submit", json.dumps({"id": "1", "status": "Accepted"}))
        mac = Mac(**answers)
        for patch in (mock.patch.object(mac_signing.subprocess, "run", mac),
                      mock.patch.object(mac_signing.time, "sleep"),
                      contextlib.redirect_stdout(io.StringIO())):
            patch.__enter__()
            self.addCleanup(patch.__exit__, None, None, None)
        return mac

    def test_without_credentials_it_signs_ad_hoc(self):
        mac = self.use()
        # GitHub hands over an empty text for a secret that does not exist.
        for environ in ({}, dict.fromkeys(FULL, "")):
            with mac_signing.signer(environ) as signing:
                self.assertFalse(signing.notarized)
                signing.sign("Quarry.app")
                signing.sign_image("Quarry.dmg")
                signing.notarize("Quarry.app")
        self.assertEqual(mac.calls, [["codesign", "--force", "--sign", "-", "--timestamp=none", "Quarry.app"]] * 2)

    def test_half_the_credentials_are_an_error(self):
        mac = self.use()
        for name in FULL:
            with self.assertRaisesRegex(ValueError, f"Missing: {name}$"):
                with mac_signing.signer({**FULL, name: ""}):
                    pass
        with self.assertRaisesRegex(ValueError, "not base64"):
            with mac_signing.signer({**FULL, "APPLE_CERTIFICATE": "?"}):
                pass
        self.assertEqual(mac.calls, [])

    def test_signs_and_cleans_up(self):
        mac = self.use(codesign=[1, "", ""])  # The first time stamp fails.
        with mac_signing.signer(FULL) as signing:
            self.assertTrue(signing.notarized)
            signing.sign("Quarry.app")
            keychain = signing.keychain
        sign = mac.said("codesign", "--force")
        self.assertEqual(len(sign), 2)
        self.assertEqual(sign[0], ["codesign", "--force", "--options", "runtime", "--timestamp",
                                   "--keychain", str(keychain), "--sign", IDENTITY, "Quarry.app"])
        self.assertEqual(mac.calls[-1], ["security", "delete-keychain", str(keychain)])
        self.assertEqual(mac.calls[-2][-1], "/Users/x/Library/Keychains/login.keychain-db")
        self.assertFalse(keychain.parent.exists())

    def test_the_wrong_certificate_is_an_error(self):
        mac = self.use(**{"find-identity": LISTING.replace("Developer ID Application", "Apple Development")})
        with self.assertRaisesRegex(ValueError, "it holds 0"):
            with mac_signing.signer(FULL):
                pass
        self.assertTrue(mac.said("security", "delete-keychain"))

    def test_errors_do_not_show_the_password(self):
        self.use(**{"import": 1})
        with self.assertRaises(RuntimeError) as caught:
            with mac_signing.signer(FULL):
                pass
        self.assertEqual(str(caught.exception), "security import failed (1): it did not work")

    def test_uses_the_newest_xcode(self):
        self.assertIsNone(mac_signing.newest_xcode(Path("/nowhere")))
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            for name, version in (("Xcode", "16.4"), ("Xcode_9", "9.4.1"), ("Xcode_26.3", "26.3"), ("Xcode_27_beta", "27.0")):
                (folder / f"{name}.app/Contents").mkdir(parents=True)
                (folder / f"{name}.app/Contents/version.plist").write_bytes(
                    plistlib.dumps({"CFBundleShortVersionString": version}))
            (folder / "Xcode_broken.app").mkdir()
            self.assertEqual(mac_signing.newest_xcode(folder)["DEVELOPER_DIR"],
                             str(folder / "Xcode_26.3.app/Contents/Developer"))

    def test_a_crash_is_called_one(self):
        with mock.patch.object(mac_signing.subprocess, "run",
                               lambda args, **_: subprocess.CompletedProcess(args, -5, "", "")):
            with self.assertRaisesRegex(RuntimeError, r"^xcrun notarytool failed \(-5\): it crashed$"):
                mac_signing.call("xcrun", "notarytool", "submit")

    def test_notarizes(self):
        mac = self.use(stapler=[1, "", "", "", ""])  # The ticket is not there at once.
        with tempfile.TemporaryDirectory() as folder, mac_signing.signer(FULL) as signing:
            app = Path(folder) / "Quarry.app"
            app.mkdir()
            signing.notarize(app)
            signing.notarize(Path(folder) / "Quarry.dmg")
        uploads = [Path(call[3]).name for call in mac.said("xcrun", "notarytool", "submit")]
        self.assertEqual(uploads, ["Quarry.zip", "Quarry.dmg"])
        self.assertEqual(len(mac.said("xcrun", "stapler", "staple")), 3)
        self.assertEqual([call[3] for call in mac.said("spctl")], ["execute", "open"])

    def test_a_no_from_apple_stops_it_and_says_why(self):
        mac = self.use(submit=json.dumps({"id": "1", "status": "Invalid"}), log='{"issues": "why"}')
        with mac_signing.signer(FULL) as signing:
            with self.assertRaisesRegex(RuntimeError, "Invalid\n.*why"):
                signing.notarize("Quarry.dmg")
        self.assertFalse(mac.said("xcrun", "stapler"))


class Notes(unittest.TestCase):
    def notes(self, *tickets):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            for arch, ticket in zip(release.ARCHES, tickets):
                with zipfile.ZipFile(folder / f"Quarry-1.2.3-macos-{arch}.zip", "w") as archive:
                    archive.writestr("Quarry.app/Contents/Info.plist", "")
                    if ticket:
                        archive.writestr("Quarry.app/Contents/CodeResources", "")
            with mock.patch.object(release, "DOWNLOADS", folder), mock.patch.object(release, "TARGET", folder):
                release.notes("1.2.3")
            return (folder / "release-notes.md").read_bytes()

    def test_they_say_what_the_mac_packages_are(self):
        written = (release.ROOT / "packaging/release-notes.md").read_bytes()
        self.assertEqual(self.notes(False, False), written)
        notarized = self.notes(True, True).decode()
        self.assertIn(release.NOTARIZED_NOTE, notarized)
        self.assertNotIn("Open Anyway", notarized)
        with self.assertRaisesRegex(ValueError, "Only one"):
            self.notes(True, False)


if __name__ == "__main__":
    unittest.main()
