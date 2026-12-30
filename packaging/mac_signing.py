"""Signs the macOS app and has Apple notarize it, when the credentials for that exist.

They come from the environment (GitHub Actions secrets in a release):

  APPLE_CERTIFICATE           Developer ID Application certificate with its key, a .p12 in base64
  APPLE_CERTIFICATE_PASSWORD  the password of that .p12
  APPLE_API_KEY               App Store Connect team key, the text of the .p8
  APPLE_API_KEY_ID            its key ID
  APPLE_API_ISSUER            its issuer ID

With none of them, the app is signed ad hoc and not notarized. With only some, packaging
stops, so that a typo in a name cannot put out an unsigned build unnoticed.
"""
import base64
import binascii
import contextlib
import json
import os
import plistlib
import re
import secrets
import subprocess
import tempfile
import time
from pathlib import Path

CREDENTIALS = ("APPLE_CERTIFICATE", "APPLE_CERTIFICATE_PASSWORD",
               "APPLE_API_KEY", "APPLE_API_KEY_ID", "APPLE_API_ISSUER")
# What Gatekeeper asks of a Developer ID signature: Apple's root, its Developer ID
# intermediate, and a certificate of the kind "Developer ID Application".
DEVELOPER_ID = ("=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists "
                "and certificate leaf[field.1.2.840.113635.100.6.1.13] exists")


def call(*args, attempts=1, wait=15, env=None):
    """Runs a tool and returns its output. Errors name the tool, never its arguments."""
    for attempt in range(1, attempts + 1):
        result = subprocess.run([str(arg) for arg in args], capture_output=True, text=True, env=env)
        if result.returncode == 0:
            return result.stdout
        if attempt < attempts:
            time.sleep(wait)
    name = " ".join(str(arg) for arg in args[:2])
    said = (result.stderr or result.stdout).strip() or ("it crashed" if result.returncode < 0 else "it did not say why")
    raise RuntimeError(f"{name} failed ({result.returncode}): {said}")


def newest_xcode(applications=Path("/Applications")):
    """The environment for xcrun to use the newest Xcode on this Mac, or the usual one.

    GitHub's macOS 15 machines have several and start with 16.4, whose notarytool
    crashed on every API key we tried.
    """
    found = []
    for app in applications.glob("Xcode*.app"):
        with contextlib.suppress(OSError, KeyError, ValueError, plistlib.InvalidFileException):
            info = plistlib.loads((app / "Contents/version.plist").read_bytes())
            if "beta" not in app.name.lower():
                version = tuple(int(part) for part in info["CFBundleShortVersionString"].split("."))
                found.append((version, str(app / "Contents/Developer")))
    return {**os.environ, "DEVELOPER_DIR": max(found)[1]} if found else None


class AdHoc:
    """Enough for Apple silicon to run the app. macOS warns about a copy from a browser."""
    notarized = False

    def sign(self, path):
        call("codesign", "--force", "--sign", "-", "--timestamp=none", path)

    def sign_image(self, path):
        pass

    def notarize(self, path):
        pass


class DeveloperId:
    notarized = True

    def __init__(self, identity, keychain, api_key, key_id, issuer):
        self.identity = identity
        self.keychain = keychain
        self.xcode = newest_xcode()
        self.credentials = ("--key", api_key, "--key-id", key_id, "--issuer", issuer)

    def sign(self, path):
        # Notarization needs the hardened runtime. Quarry needs no exception from it, so
        # there is no entitlements file: it makes no code at run time, loads no libraries
        # but Apple's, and uses no camera, microphone or other app.
        self._sign(path, "--options", "runtime")

    def sign_image(self, path):
        self._sign(path)

    def _sign(self, path, *options):
        # The time stamp comes from an Apple server, which now and then does not answer.
        call("codesign", "--force", *options, "--timestamp", "--keychain", self.keychain,
             "--sign", self.identity, path, attempts=4)
        self.check(path)

    def check(self, path):
        call("codesign", "--verify", "--strict", "-R", DEVELOPER_ID, path)

    def notarize(self, path):
        """Sends an app or a disk image to Apple, waits, and attaches the ticket it gets."""
        path = Path(path)
        with tempfile.TemporaryDirectory() as folder:
            upload = path
            if path.is_dir():
                upload = Path(folder) / (path.stem + ".zip")
                call("ditto", "-c", "-k", "--keepParent", path, upload)
            print(f"Sending {path.name} to Apple", flush=True)
            answer = json.loads(call("xcrun", "notarytool", "submit", upload, *self.credentials,
                                     "--wait", "--timeout", "40m", "--output-format", "json", env=self.xcode))
        # notarytool ends without an error when Apple says no, so the status is what counts.
        status = answer.get("status")
        print(f"Apple's answer for {path.name}: {status} ({answer.get('id')})", flush=True)
        if status != "Accepted":
            try:
                reasons = call("xcrun", "notarytool", "log", answer["id"], *self.credentials, env=self.xcode)
            except (KeyError, RuntimeError) as error:
                reasons = f"No log: {error}"
            raise RuntimeError(f"Apple did not notarize {path.name}: {status}\n{reasons}")
        # The ticket can take a moment to reach the server that stapler asks.
        call("xcrun", "stapler", "staple", path, attempts=6, wait=20, env=self.xcode)
        call("xcrun", "stapler", "validate", path, env=self.xcode)
        self.assess(path)

    def assess(self, path):
        """Asks this Mac's Gatekeeper what it would say to a user."""
        kind = ("execute",) if Path(path).is_dir() else ("open", "--context", "context:primary-signature")
        call("spctl", "--assess", "--type", *kind, path)


def identity_in(listing):
    """The one Developer ID Application identity in `security find-identity` output."""
    found = dict(re.findall(r'^\s*\d+\) ([0-9A-F]{40}) "(Developer ID Application: .+?)"', listing, re.MULTILINE))
    if len(found) != 1:
        raise ValueError("APPLE_CERTIFICATE must hold one Developer ID Application certificate with its "
                         f"private key; it holds {len(found)}")
    return next(iter(found))


@contextlib.contextmanager
def signer(environ=os.environ):
    """What to sign with. The keychain it makes for that is gone afterwards."""
    given = {name: environ.get(name, "").strip() for name in CREDENTIALS}
    missing = [name for name, value in given.items() if not value]
    if len(missing) == len(CREDENTIALS):
        print("No Apple credentials: signing ad hoc, without notarization", flush=True)
        yield AdHoc()
        return
    if missing:
        raise ValueError(f"Apple credentials are incomplete. Missing: {', '.join(missing)}")
    try:
        certificate = base64.b64decode("".join(given["APPLE_CERTIFICATE"].split()), validate=True)
    except binascii.Error:
        raise ValueError("APPLE_CERTIFICATE is not base64") from None

    with tempfile.TemporaryDirectory() as folder:
        folder = Path(folder)  # Only this user can read it.
        p12, api_key, keychain = folder / "certificate.p12", folder / "key.p8", folder / "signing.keychain-db"
        p12.write_bytes(certificate)
        api_key.write_text(given["APPLE_API_KEY"] + "\n", encoding="ascii")
        password = secrets.token_hex(24)
        before = re.findall(r'"(.+)"', call("security", "list-keychains", "-d", "user"))
        try:
            call("security", "create-keychain", "-p", password, keychain)
            call("security", "set-keychain-settings", keychain)
            call("security", "unlock-keychain", "-p", password, keychain)
            call("security", "import", p12, "-k", keychain, "-f", "pkcs12",
                 "-P", given["APPLE_CERTIFICATE_PASSWORD"], "-T", "/usr/bin/codesign")
            p12.unlink()
            # Without this, macOS would ask on the screen whether codesign may use the key.
            call("security", "set-key-partition-list", "-S", "apple-tool:,apple:", "-s", "-k", password, keychain)
            call("security", "list-keychains", "-d", "user", "-s", keychain, *before)
            identity = identity_in(call("security", "find-identity", "-p", "codesigning", keychain))
            print("Signing with the Developer ID certificate", flush=True)
            yield DeveloperId(identity, keychain, api_key, given["APPLE_API_KEY_ID"], given["APPLE_API_ISSUER"])
        finally:
            call("security", "list-keychains", "-d", "user", "-s", *before)
            if keychain.exists():
                call("security", "delete-keychain", keychain)
