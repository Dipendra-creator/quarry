"""The checks that a made-up certificate cannot pass, on an app that Apple did notarize."""
import sys, zipfile
sys.path.insert(0, "packaging")
from pathlib import Path
import mac_signing
s = mac_signing.DeveloperId("x", "x", "x", "x", "x")
for p in sys.argv[1:]:
    p = Path(p)
    s.check(p); print("Developer ID requirement passes:", p)
    try:
        print(mac_signing.call("xcrun", "stapler", "validate", p).strip().splitlines()[-1])
    except RuntimeError as e: print("stapler:", e)
    s.assess(p); print("Gatekeeper passes:", p)
    if p.is_dir(): print("ticket at Contents/CodeResources:", (p / "Contents/CodeResources").is_file())
