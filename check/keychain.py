"""Saves a password with one signed copy and reads it with others. A fake Redis shows what arrives."""
import json, os, re, socket, subprocess, sys, threading, time
got = []
srv = socket.create_server(("127.0.0.1", 0)); port = srv.getsockname()[1]
def serve():
    while True:
        c, _ = srv.accept()
        def one(c=c):
            while data := c.recv(4096):
                got.append(data)
                c.sendall(b"-ERR no\r\n" * max(1, data.count(b"*")))
        threading.Thread(target=one, daemon=True).start()
threading.Thread(target=serve, daemon=True).start()
def mcp(exe, tool, args):
    got.clear()
    lines = [{"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
             {"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": args}}]
    try:
        r = subprocess.run([exe, "--standalone"], input="".join(json.dumps(l) + "\n" for l in lines), capture_output=True, text=True, timeout=20)
        out = r.stdout.splitlines()[-1][:200]
    except subprocess.TimeoutExpired:
        out = "WAITS (macOS asks on the screen)"
    return out, any(b"secret-pw" in g for g in got)
first, *others = sys.argv[1:]
print("saved by", first, mcp(first, "save_connection", {"name": "K", "driver": "redis", "host": "127.0.0.1", "port": port, "user": "", "password": "secret-pw"})[0])
for exe in [first, *others]:
    out, arrived = mcp(exe, "connect", {"connection": "K"})
    print("read by", exe, "-> password arrived:", arrived, "|", out)
