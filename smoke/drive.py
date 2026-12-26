"""Opens a packaged Quarry on a test machine, clicks through it and takes pictures."""
import json, os, subprocess, sys, time, traceback
from pathlib import Path

app, mcp, out = sys.argv[1], sys.argv[2], Path(sys.argv[3])
MAC = sys.platform == "darwin"
out.mkdir(parents=True, exist_ok=True)
work = Path(os.environ["RUNNER_TEMP"]) / "quarry-smoke"
cfg = work / "cfg"
cfg.mkdir(parents=True, exist_ok=True)
db = work / "shop.db"
subprocess.run([sys.executable, str(Path(__file__).with_name("demo_db.py")), str(db)], check=True)
(cfg / "connections.json").write_text(json.dumps({"groups": [], "connections": [
    {"id": "shop", "name": "Shop", "driver": "sqlite", "file_path": str(db), "tag": "development"}]}))
(cfg / "settings.json").write_text(json.dumps({"look": "quarry", "appearance": "light", "check_updates": False, "sql_folders": {"shop": str(work / "sql")}}))
(work / "sql" / "reports").mkdir(parents=True, exist_ok=True)
(work / "sql" / "by-city.sql").write_bytes(b"select city, count(*) from customers\r\ngroup by city")
(work / "sql" / "reports" / "sales.sql").write_text("select 1")
env = dict(os.environ, QUARRY_CONFIG_DIR=str(cfg), RUST_BACKTRACE="1", RUST_LOG="info")
log = open(out / "log.txt", "w", encoding="utf-8")

def say(*a):
    print(*a, flush=True); print(*a, file=log, flush=True)

import pyautogui
pyautogui.FAILSAFE = False
pyautogui.PAUSE = 0.15
CMD = "command" if MAC else "ctrl"
say("screen", pyautogui.size())

def shot(name):
    p = out / f"{name}.png"
    try:
        if MAC:
            subprocess.run(["screencapture", "-x", str(p)], check=True)
        else:
            from PIL import ImageGrab
            ImageGrab.grab(all_screens=False).save(p)
        say("picture", name)
    except Exception as e:
        say("no picture", name, repr(e))

def windows():
    """[(title, x, y, w, h)] of Quarry's windows, frontmost first."""
    if MAC:
        import Quartz
        l = Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, 0)
        return [(w.get("kCGWindowName"), *[int(w["kCGWindowBounds"][k]) for k in ("X", "Y", "Width", "Height")]) for w in l
                if w["kCGWindowOwnerPID"] == proc.pid and w["kCGWindowLayer"] == 0]
    import ctypes
    from ctypes import wintypes
    u, found = ctypes.windll.user32, []
    def each(h, _):
        pid = wintypes.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value == proc.pid and u.IsWindowVisible(h):
            r = wintypes.RECT(); u.GetWindowRect(h, ctypes.byref(r))
            t = ctypes.create_unicode_buffer(200); u.GetWindowTextW(h, t, 200)
            found.append((t.value, r.left, r.top, r.right - r.left, r.bottom - r.top))
        return True
    u.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)(each), 0)
    return found

def front():
    """Puts Quarry above whatever else the machine shows."""
    if MAC:
        try: subprocess.run(["osascript", "-e", f'tell application "System Events" to set frontmost of (first process whose unix id is {proc.pid}) to true'], capture_output=True, timeout=10)
        except Exception as e: say("not in front:", repr(e)[:200])
        return
    import ctypes
    from ctypes import wintypes
    u = ctypes.windll.user32
    def each(h, _):
        pid = wintypes.DWORD(); u.GetWindowThreadProcessId(h, ctypes.byref(pid))
        if pid.value == proc.pid and u.IsWindowVisible(h):
            u.SetWindowPos(wintypes.HWND(h), wintypes.HWND(-1), 0, 0, 0, 0, 3); u.SetForegroundWindow(h)
        return True
    u.EnumWindows(ctypes.WINFUNCTYPE(ctypes.c_bool, wintypes.HWND, wintypes.LPARAM)(each), 0)
    time.sleep(1)

def alive(where):
    code = proc.poll()
    say("alive" if code is None else f"GONE with {code}", "after", where)
    return code is None

def start():
    global proc
    proc = subprocess.Popen([app], env=env, stdout=open(out / "app-out.txt", "a"), stderr=subprocess.STDOUT)
    time.sleep(8)

MAC_KEYS = dict(a=0, s=1, d=2, f=3, w=13, e=14, r=15, p=35, l=37, k=40, enter=36, escape=53, f1=122, tab=48)
MAC_KEYS.update({",": 43, "x": 7, "=": 24, "-": 27, "t": 17})
def press(*k):
    """A key with its modifiers and nothing else, as a keyboard sends it."""
    if not MAC: return pyautogui.hotkey(*k)
    import Quartz as Q
    flags = sum({"command": Q.kCGEventFlagMaskCommand, "ctrl": Q.kCGEventFlagMaskControl, "shift": Q.kCGEventFlagMaskShift, "alt": Q.kCGEventFlagMaskAlternate}[m] for m in k[:-1])
    if k[-1] == "f1": flags |= Q.kCGEventFlagMaskSecondaryFn
    for down in (True, False):
        e = Q.CGEventCreateKeyboardEvent(None, MAC_KEYS[k[-1]], down)
        Q.CGEventSetFlags(e, flags); Q.CGEventPost(Q.kCGHIDEventTap, e); time.sleep(0.05)
def write(text):
    if not MAC: return pyautogui.write(text, interval=0.02)
    import Quartz as Q
    for c in text:
        for down in (True, False):
            e = Q.CGEventCreateKeyboardEvent(None, 0, down)
            Q.CGEventSetFlags(e, 0); Q.CGEventKeyboardSetUnicodeString(e, len(c), c); Q.CGEventPost(Q.kCGHIDEventTap, e)
        time.sleep(0.03)
def key(*k): press(*k); time.sleep(1)
def click(x, y, n=1, button="left"):
    if MAC and n == 2:
        # The Mac tells apps which click of a double click it is.
        import Quartz as Q
        pyautogui.moveTo(x, y)
        for i in (1, 2):
            for kind in (Q.kCGEventLeftMouseDown, Q.kCGEventLeftMouseUp):
                e = Q.CGEventCreateMouseEvent(None, kind, (x, y), Q.kCGMouseButtonLeft)
                Q.CGEventSetIntegerValueField(e, Q.kCGMouseEventClickState, i)
                Q.CGEventPost(Q.kCGHIDEventTap, e); time.sleep(0.04)
    else:
        pyautogui.click(x, y, clicks=n, interval=0.08, button=button)
    time.sleep(1)

def wait_for(title, seconds=20):
    """The place of a window by its title, once it is there."""
    for _ in range(seconds):
        for w in windows():
            if w[0] == title: time.sleep(1); return w
        time.sleep(1)
    say("no window called", title, windows()); return windows()[0]

def tool(name, args, *flags):
    p = subprocess.Popen([mcp, *flags], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    lines = [{"id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "smoke", "version": "1"}}},
             {"id": 2, "method": "tools/call", "params": {"name": name, "arguments": args}}]
    for l in lines:
        p.stdin.write(json.dumps({"jsonrpc": "2.0", **l}) + "\n")
    p.stdin.flush()
    answers = [p.stdout.readline() for _ in lines]
    p.stdin.close(); p.wait(10)
    return answers[-1].strip()[:700]

failed = False
try:
    # The system's keychain, through the tool that saves connections.
    say("save:", tool("save_connection", {"name": "Keychain test", "driver": "postgres", "host": "127.0.0.1", "user": "u", "password": "smoke-secret"}, "--standalone"))
    saved = [c for c in json.loads((cfg / "connections.json").read_text())["connections"] if c["name"] == "Keychain test"]
    say("in the file:", {k: v for k, v in saved[0].items() if k != "id"}, "password in the file:", "smoke-secret" in (cfg / "connections.json").read_text())
    if MAC:
        r = subprocess.run("security find-generic-password -a %s" % saved[0]["id"], shell=True, capture_output=True, text=True, timeout=20)
        say("keychain lists it:", r.returncode == 0, r.stderr.strip()[:200])
    else:
        r = subprocess.run("cmdkey /list", shell=True, capture_output=True, text=True)
        say("credential manager lists it:", saved[0]["id"] in r.stdout)

    start(); front(); shot("01-welcome"); say(windows())
    if not alive("start"): raise SystemExit(1)
    _, x, y, w, h = windows()[0]
    top = 0 if h < 590 else h - 572
    click(x + 500, y + top + 96, 2); wait_for("Shop"); front()
    _, x, y, w, h = wait_for("Shop")
    shot("02-workspace"); say(windows())
    if not alive("opening a connection"): raise SystemExit(1)
    click(x + 70, y + 150, 2); shot("03-table")
    click(x + 70, y + 175, 2); click(x + 420, y + 260, button="right"); shot("03b-cell-menu"); press("escape"); time.sleep(.5)
    click(x + 420, y + 98, button="right"); shot("03c-header-menu"); press("escape"); time.sleep(.5)
    click(x + 114, y + 68); shot("03d-sql-folder"); click(x + 80, y + 136); click(x + 80, y + 155); key(CMD, "enter"); shot("03e-sql-file")
    write(" "); key(CMD, "s"); say("the file now:", (work / "sql" / "by-city.sql").read_bytes()); click(x + 42, y + 68)
    key(CMD, "e")
    write("select status, count(*) as orders, sum(total) as money from orders group by status")
    press("escape"); key(CMD, "enter"); time.sleep(1); shot("04-query")
    key(CMD, "shift", "x"); time.sleep(1); shot("04b-plan"); key(CMD, "enter"); time.sleep(1)
    key(CMD, "="); key(CMD, "="); shot("04c-larger"); key(CMD, "-"); key(CMD, "-")
    click(x + 330, y + h - 20); shot("05-chart")
    key(CMD, ","); shot("06-preferences"); press("escape"); time.sleep(.5)
    key(CMD, "l"); shot("07-assistant"); key(CMD, "l")
    key(CMD, "p"); shot("08-open-anything"); press("escape"); time.sleep(.5)
    key("f1"); shot("09-shortcuts"); press("escape"); time.sleep(.7); shot("09b-one-escape"); press("escape"); time.sleep(.7); shot("09c-two-escapes")
    key(CMD, "shift", "s"); time.sleep(2); shot("10-save-dialog"); press("escape"); time.sleep(1)
    say("attached:", tool("run_sql", {"connection": "Shop", "sql": "select count(*) from orders"}, "--attach"))
    click(x + 70, y + 200, 2); key(CMD, "w"); say("after closing a tab:", windows()); shot("10b-closed-tab")
    for _ in range(6): key(CMD, "w")
    say("after closing them all:", windows()); shot("10c-no-tabs"); key(CMD, "e"); shot("10d-new-tab-by-key"); key(CMD, "shift", "t"); time.sleep(1); shot("10e-reopened"); alive("everything")
    proc.terminate(); time.sleep(2)

    s = json.loads((cfg / "settings.json").read_text()); s.update(look="classic", appearance="dark"); (cfg / "settings.json").write_text(json.dumps(s))
    start(); front(); _, x, y, w, h = windows()[0]; top = 0 if h < 590 else h - 572
    shot("11-dark-welcome")
    click(x + 138, y + top + 374); time.sleep(3); front(); shot("12-tools"); say(windows())
    alive("tools"); proc.terminate()
except BaseException:
    failed = True
    say(traceback.format_exc()); shot("99-failure")
log.close()
sys.exit(failed)
# 0.5.0 on the Mac
