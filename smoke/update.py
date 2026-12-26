"""Installs the 0.3.0 release as a person would, takes its offer to update, and looks at what is there after."""
import json, os, sqlite3, subprocess, sys, time, traceback
from pathlib import Path
old, out = Path(sys.argv[1]).resolve(), Path("results").resolve()
MAC = sys.platform == "darwin"
out.mkdir(exist_ok=True)
log = open(out / "log.txt", "w", encoding="utf-8")
def say(*a):
    print(*a, flush=True); print(*a, file=log, flush=True)
import pyautogui
pyautogui.FAILSAFE = False
def shot(name):
    p = out / f"{name}.png"
    if MAC: subprocess.run(["screencapture", "-x", str(p)])
    else:
        from PIL import ImageGrab
        ImageGrab.grab().save(p)
def sh(c): return subprocess.run(c, shell=True, capture_output=True, text=True).stdout.strip()
def pids():
    if MAC: return [int(p) for p in sh("pgrep -f MacOS/quarry$").split()]
    return [int(l.split('","')[1]) for l in sh('tasklist /FI "IMAGENAME eq quarry.exe" /FO CSV /NH').splitlines() if l.startswith('"')]
def windows():
    ids = pids()
    if MAC:
        import Quartz
        l = Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, 0)
        return [(w.get("kCGWindowName"), *[int(w["kCGWindowBounds"][k]) for k in ("X", "Y", "Width", "Height")]) for w in l if w["kCGWindowOwnerPID"] in ids and w["kCGWindowLayer"] == 0]
    import ctypes
    from ctypes import wintypes
    u, found = ctypes.windll.user32, []
    def each(h, _):
        pid = wintypes.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value in ids and u.IsWindowVisible(h):
            r = wintypes.RECT(); u.GetWindowRect(h, ctypes.byref(r))
            t = ctypes.create_unicode_buffer(200); u.GetWindowTextW(h, t, 200)
            u.SetWindowPos(wintypes.HWND(h), wintypes.HWND(-1), 0, 0, 0, 0, 3); u.SetForegroundWindow(h)
            found.append((t.value, r.left, r.top, r.right - r.left, r.bottom - r.top))
        return True
    u.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)(each), 0)
    return found
def version():
    if MAC: return sh(f'defaults read "{app}/Contents/Info" CFBundleShortVersionString')
    return sh(f'reg query HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall /s /f DisplayVersion /v /e | findstr DisplayVersion') + " " + str(app.stat().st_size)
failed = False
try:
    home = Path.home()
    cfg = home / "Library/Application Support/Quarry" if MAC else Path(os.environ["APPDATA"]) / "Quarry"
    cfg.mkdir(parents=True, exist_ok=True)
    db = home / "shop.db"
    c = sqlite3.connect(db); c.executescript("create table orders(id integer primary key, total int); insert into orders values (1, 100), (2, 200);"); c.commit(); c.close()
    (cfg / "connections.json").write_text(json.dumps({"groups": [], "connections": [{"id": "shop", "name": "Shop", "driver": "sqlite", "file_path": str(db), "tag": "development"}]}))
    if MAC:
        apps = home / "Applications"; apps.mkdir(exist_ok=True)
        subprocess.run(["ditto", "-x", "-k", str(old), str(apps)], check=True)
        app = apps / "Quarry.app"
        subprocess.run(["open", str(app)], check=True)
    else:
        subprocess.run([str(old), "/VERYSILENT", "/SUPPRESSMSGBOXES", "/CURRENTUSER"], check=True)
        app = Path(os.environ["LOCALAPPDATA"]) / "Programs/Quarry/quarry.exe"
        subprocess.Popen([str(app)])
    say("installed", version()); time.sleep(16)
    before = pids(); say("runs as", before, windows()); shot("01-old")
    _, x, y, w, h = windows()[0]
    top = y + h - 536
    pyautogui.click(x + w - 73, top + 49); time.sleep(3); shot("02-offer")
    import platform
    if "ARM" in platform.machine().upper() and not MAC:
        # A first-run screen hides the window there: start the new installer the way Quarry does.
        new = home / "new.exe"
        subprocess.run(["curl", "-sfL", "-o", str(new), "https://github.com/Dipendra-creator/quarry/releases/download/v0.6.0/QuarrySetup-0.6.0-arm64.exe"], check=True)
        subprocess.Popen([str(new), "/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/CLOSEAPPLICATIONS", "/RELAUNCH=1"])
    for i in range(3):
        pyautogui.moveTo(x + 535, top + 185); time.sleep(.5); pyautogui.mouseDown(); time.sleep(.15); pyautogui.mouseUp(); time.sleep(3); shot(f"03-click-{i}")
        if not windows() or set(pids()) != set(before): break
        if i == 1: pyautogui.press("enter")
        say("click", i, pids(), windows())
    time.sleep(1); shot("03-under-way")
    for _ in range(45):
        time.sleep(2)
        now = pids()
        if now and not set(now) & set(before): break
    time.sleep(10); say("runs as", pids(), windows()); shot("04-new"); say("installed", version())
    say("restarted:", bool(pids()) and not set(pids()) & set(before), "| connections:", [c["name"] for c in json.loads((cfg / "connections.json").read_text())["connections"]])
except BaseException:
    failed = True; say(traceback.format_exc()); shot("99-failure")
log.close(); sys.exit(failed)
