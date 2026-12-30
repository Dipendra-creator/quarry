"""Packages with a made-up certificate: everything real except Apple's yes."""
import sys
sys.path.insert(0, "packaging")
import mac_signing, release
real_check = mac_signing.DeveloperId.check
def check(self, path):
    try:
        real_check(self, path)
    except RuntimeError as e:
        print("REFUSED AS IT SHOULD BE:", str(e).splitlines()[-1])
    else:
        raise SystemExit("A made-up certificate passed as a Developer ID")
    mac_signing.call("codesign", "--verify", "--strict", path)
def notarize(self, path):
    print("WOULD NOTARIZE", path)
mac_signing.DeveloperId.check = check
mac_signing.DeveloperId.notarize = notarize
sys.argv = ["release.py", "package", "--platform", "macos", "--arch", sys.argv[1]]
release.main()
