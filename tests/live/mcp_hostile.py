#!/usr/bin/env python3
"""mcp and init against damaged input, slow sites and odd settings files: python3 tests/live/mcp_hostile.py target/release/newscrawler

Loopback only. Settings files are made in a temporary folder that stands in for the home folder.
"""
import http.server, json, os, random, shutil, socket, stat, subprocess, sys, tempfile, threading, time
NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL", "CLAUDE_", "CODEX_", "GEMINI_", "XDG_"))} | {"FIRECRAWL_CLOUD": "off"}
results = []; WINDOWS = os.name == "nt"
def check(name, ok, got=""): results.append(bool(ok)); print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:600]}"), flush=True)

def site():
    """/hang never answers, /huge is a page of 3 MB, anything else is a small page."""
    s = socket.create_server(("127.0.0.1", 0), backlog=256); seen = []
    def one(c):
        try:
            p = c.recv(65536).decode("latin-1").split(" ")[1]; seen.append(p)
            if p.startswith("/hang"): time.sleep(120); return
            b = ("<h1>T</h1>" + "<p>word &amp; \"word\" \\ word</p>" * (100_000 if p == "/huge" else 3)).encode()
            c.sendall(f"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {len(b)}\r\nConnection: close\r\n\r\n".encode() + b)
        except (OSError, IndexError): pass
        finally: c.close()
    def loop():
        while True: threading.Thread(target=one, args=(s.accept()[0],), daemon=True).start()
    threading.Thread(target=loop, daemon=True).start()
    return s.getsockname()[1], seen
PORT, SEEN = site(); S = f"http://127.0.0.1:{PORT}"

class Mcp:
    def __init__(self, *args):
        self.p = subprocess.Popen([NEWSCRAWLER, "mcp", *args], env=ENV, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE); self.lines = []; self.bad = []
        def read():
            for l in self.p.stdout:
                try: self.lines.append(json.loads(l))
                except ValueError: self.bad.append(l)
        self.t = threading.Thread(target=read, daemon=True); self.t.start()
    def raw(self, b): self.p.stdin.write(b); self.p.stdin.flush()
    def send(self, id, method, **params): self.raw(json.dumps({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).encode() + b"\n")
    def tool(self, id, name, **a): self.send(id, "tools/call", name=name, arguments=a)
    def got(self, id, wait=20):
        end = time.time() + wait
        while time.time() < end:
            for m in list(self.lines):
                if m.get("id") == id and type(m.get("id")) is type(id): return m
            time.sleep(0.005)
    def end(self, wait=30):
        t = time.time()
        try: self.p.stdin.close()
        except OSError: pass
        try: code = self.p.wait(wait)
        except subprocess.TimeoutExpired: self.p.kill(); return None, time.time() - t
        self.t.join(5); return code, time.time() - t
def text(m): return m["result"]["content"][0]["text"]

m = Mcp()
r = random.Random(7); base = [
    json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "firecrawl_scrape", "arguments": {"url": "about:blank", "formats": ["markdown", {"type": "json", "prompt": "x"}]}, "_meta": {"progressToken": 3}}}).encode(),
    json.dumps({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}).encode(),
    json.dumps({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "firecrawl_batch_create", "arguments": {"ops": [{"op": "scrape", "url": "about:blank", "tag": "t"}], "concurrency": 2, "export": {"format": "csv", "inline": False}}}}).encode(),
    json.dumps({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "firecrawl_batch_status", "arguments": {"limit": 3, "offset": 1, "timeoutMs": 5}}}).encode()]
bits = [b"", b"\xff", b"\xed\xa0\x80", b"\"", b"{", b"}", b"[", b"]", b",", b"9" * 40, b"-1", b"1e999", b"null", b"true", b"\\u0000", b"\\ud800", b"\x00", b"{}", b"[]"]
for i in range(3000):
    b = bytearray(base[i % 4])
    for _ in range(r.randint(1, 5)): k = r.randrange(len(b) + 1); b[k:k + r.randint(0, 9)] = r.choice(bits)
    m.raw(bytes(b).replace(b"\n", b" ") + b"\n")
m.send("after", "ping"); after = m.got("after", 60)
check("mcp: 3,000 damaged messages are survived", after and m.p.poll() is None and not m.bad, (m.p.poll(), m.bad[:2]))
odd = [b"\n\n \r\n", b"{" * 200_000 + b"\n", b"[" * 200_000 + b"\n", b'{"id":9,"method":"tools/call","params":{"name":"firecrawl_scrape","arguments":' + b'{"actions":[' * 5000 + b"\n", b"\xef\xbb\xbf{}\n", b"0\n", b'"x"\n', b'{"jsonrpc":"2.0","id":{},"method":"ping"}\n', b'{"jsonrpc":"2.0","id":1e400,"method":"ping"}\n', b'{"id":' + b"7" * 1000 + b',"method":"ping"}\n', b"x" * (17 << 20) + b"\n"]
for b in odd: m.raw(b)
m.send("odd", "ping"); check("mcp: deep, huge and empty messages are survived", m.got("odd", 60) and m.p.poll() is None and not m.bad, (m.p.poll(), m.bad[:1]))
code, took = m.end(); check("mcp: and it still ends with 0", code == 0 and took < 10, (code, took, m.p.stderr.read()[-500:]))

m = Mcp(); n = 400
for i in range(n): m.tool(i, "firecrawl_scrape", url=f"{S}/p{i}")
for i in range(n): m.got(i)
ids = [x["id"] for x in m.lines]; check(f"mcp: {n} calls at once get one answer each", sorted(ids) == list(range(n)) and all(f"/p{x['id']}\"" in text(x) for x in m.lines), len(ids))
big = m.tool("big", "firecrawl_scrape", url=f"{S}/huge") or m.got("big"); doc = json.loads(text(big)); parts = [doc["markdown"]]
while "Read on with" in doc.get("warning", "") and len(parts) < 400:
    a = json.loads(doc["warning"].split("Read on with firecrawl_scrape ")[1].rstrip(".")); k = f"b{len(parts)}"; m.tool(k, "firecrawl_scrape", **a); x = m.got(k); doc = json.loads(text(x)); parts.append(doc["markdown"])
    if len(text(x)) > 40_000: break
whole = "".join(parts); check("mcp: a page of 3 MB is read to its end in parts, fetched once", whole.count("\\ word") + whole.count("\\\\ word") >= 100_000 and SEEN.count("/huge") == 1, (len(parts), len(whole), SEEN.count("/huge")))
t = time.time(); m.tool("h", "firecrawl_scrape", url=f"{S}/hang"); time.sleep(0.2); m.send("p", "ping"); check("mcp: a page that hangs holds up nobody", m.got("p", 5) and time.time() - t < 2)
m.raw(b'{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"h"}}\n'); m.send("q", "ping"); m.got("q")
m.tool("s", "firecrawl_batch_create", ops=[{"op": "scrape", "url": f"{S}/hang{i}"} for i in range(30)], **{"async": True}); job = json.loads(text(m.got("s")))["job"]; time.sleep(0.3)
m.tool("c", "firecrawl_batch_cancel", jobId=job["id"]); c = json.loads(text(m.got("c"))); check("mcp: a batch runs 8 at once and the rest can be cancelled", c["cancelledOps"] == 22 and c["job"]["counts"]["running"] == 8, c["job"]["counts"])
code, took = m.end(); check("mcp: ends at once when only batches and cancelled calls run", code == 0 and took < 2, (code, took))

class Limited(http.server.BaseHTTPRequestHandler):
    """Gives ten pages a second, and then says for how long it gives none."""
    protocol_version = "HTTP/1.1"; has, last, lock, asked = 10.0, time.time(), threading.Lock(), []
    def log_message(self, *a): pass
    def do_GET(self):
        L = Limited
        with L.lock:
            t = time.time(); L.has = min(10.0, L.has + (t - L.last) * 10); L.last = t; gives = L.has >= 1 and not self.path.startswith("/never"); L.has -= gives; L.asked.append((t, self.path))
        b = f"<main><h1>Page</h1><p>This is {self.path}</p></main>".encode() if gives else b"too many"
        self.send_response(200 if gives else 429); self.send_header("Content-Type", "text/html"); self.send_header("Content-Length", str(len(b)))
        if self.path.startswith("/never"): self.send_header("Retry-After", "3600")
        elif not gives: self.send_header("Retry-After", "1")
        self.end_headers(); self.wfile.write(b)
def limited():
    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Limited); s.daemon_threads = True; threading.Thread(target=s.serve_forever, daemon=True).start(); return f"http://127.0.0.1:{s.server_address[1]}"
m = Mcp(); A, B = limited(), limited(); ops = [{"op": "scrape", "url": u} for i in range(40) for u in ([f"{A}/p{i}", f"{B}/never{i}"] if i < 8 else [f"{A}/p{i}"])]
m.tool("l", "firecrawl_batch_create", ops=ops, concurrency=16, **{"async": False}); job = json.loads(text(m.got("l", 60)))["job"]
check("mcp: a batch fetches a page again when its site says too many requests, and leaves one alone that wants an hour", job["counts"]["completed"] == 40 and job["counts"]["failed"] == 8 and job["errorCodes"] == {"HTTP_ERROR": 8} and len([p for _, p in Limited.asked if p.startswith("/p")]) < 80, (job, len(Limited.asked)))
m.end()

m = Mcp(); m.tool(1, "firecrawl_batch_create", ops=[{"op": "scrape", "url": f"{S}/hang"}]); time.sleep(0.3); m.p.terminate(); check("mcp: a signal ends it", m.p.wait(5) is not None)
m = Mcp(); m.raw(b'{"jsonrpc":"2.0","id":1,"method":"ping"}'); code, took = m.end(); check("mcp: a last line without an end is answered", code == 0 and m.lines and m.lines[0]["id"] == 1, m.lines)
m = Mcp("--public-only"); m.tool(1, "firecrawl_scrape", url=f"{S}/secret"); x = m.got(1); check("mcp: --public-only refuses this machine", x["result"].get("isError") and "/secret" not in SEEN, x); m.end()

home = tempfile.mkdtemp(); at = lambda *p: os.path.join(home, *p)
def put(p, s, mode=0o644): os.makedirs(os.path.dirname(p), exist_ok=True); open(p, "wb").write(s); os.chmod(p, mode)
def init(*a, **e): return subprocess.run([NEWSCRAWLER, "init", *a], env=ENV | {"HOME": home, "USERPROFILE": home, "APPDATA": at("AppData", "Roaming")} | e, capture_output=True, text=True, timeout=30)
try:
    x = init(); check("init: no tools is said, with the entry", x.returncode == 0 and '"command"' in x.stdout and os.listdir(home) == [], x)
    put(at(".claude.json"), b'{\n  "numStartups": 1e2,\n  "projects": {"/x": {"mcpServers": {}}}\n}\n', 0o600)
    put(at("dotfiles", "mcp.json"), b'{\n    // my servers\n    "mcpServers": {\n        "x": {"command": "y"}, // one\n    },\n}\n', 0o640); os.makedirs(at(".cursor")); os.symlink(os.path.join("..", "dotfiles", "mcp.json"), at(".cursor", "mcp.json"))
    put(at(".codex", "config.toml"), b'model = "m" # keep\r\n[mcp_servers.a]\r\ncommand = "b"\r\n'); put(at(".gemini", "settings.json"), b'{"broken": ')
    old = {p: open(at(p), "rb").read() for p in (".claude.json", "dotfiles/mcp.json", ".codex/config.toml", ".gemini/settings.json")}
    x = init("--dry-run"); check("init: --dry-run writes nothing", x.returncode == 0 and all(open(at(p), "rb").read() == b for p, b in old.items()) and not os.path.exists(at(".claude.json.firecrawl-bak")), x)
    x = init(); new = {p: open(at(p), "rb").read() for p in old}
    check("init: a damaged file is left alone, the others are done", x.returncode == 0 and "Gemini CLI: skipped" in x.stdout and new[".gemini/settings.json"] == old[".gemini/settings.json"] and all(b"firecrawl" in new[p] for p in list(old)[:3]), x)
    c = json.loads(new[".claude.json"]); check("init: numbers and projects stay as they were", b'"numStartups": 1e2,\n  "projects": {"/x": {"mcpServers": {}}}' in new[".claude.json"] and c["mcpServers"]["firecrawl"]["args"] == ["mcp"], new[".claude.json"])
    mode = lambda p: stat.S_IMODE(os.stat(at(p)).st_mode)
    check("init: a link stays a link, and modes stay", os.path.islink(at(".cursor", "mcp.json")) and (WINDOWS or [mode(p) for p in (".claude.json", ".claude.json.firecrawl-bak", "dotfiles/mcp.json", "dotfiles/mcp.json.firecrawl-bak")] == [0o600, 0o600, 0o640, 0o640]), [oct(mode(p)) for p in (".claude.json", "dotfiles/mcp.json")])
    check("init: comments and line ends stay", b"// my servers" in new["dotfiles/mcp.json"] and b"// one\n" in new["dotfiles/mcp.json"] and new[".codex/config.toml"].startswith(old[".codex/config.toml"]) and new[".codex/config.toml"].count(b"\n") == new[".codex/config.toml"].count(b"\r\n"), new)
    init(); check("init: a second run changes nothing", all(open(at(p), "rb").read() == b for p, b in new.items()))
    check("init: the copies are the files as they were", all(open(at(p + ".firecrawl-bak"), "rb").read() == old[p] for p in list(old)[:3]))
    link = at("bin", "newscrawler" + ".exe" * WINDOWS); os.makedirs(at("bin")); os.symlink(NEWSCRAWLER, link); x = init("--agent", "windsurf", PATH=os.pathsep.join([at("bin"), ENV["PATH"]])); check("init: it is started by its name on the PATH", json.load(open(at(".codeium", "windsurf", "mcp_config.json")))["mcpServers"]["firecrawl"]["command"] == link, x)
    if not WINDOWS and os.getuid() != 0:
        os.chmod(at(".codex"), 0o500); x = init("--agent", "codex", "--public-only"); os.chmod(at(".codex"), 0o700)
        check("init: a folder that cannot be written is an error", x.returncode == 1 and "cannot write" in x.stderr and open(at(".codex/config.toml"), "rb").read() == new[".codex/config.toml"], x)
    r = random.Random(5); lost = []; bits = [b"", b'"', b"{", b"}", b"[", b"]", b",", b":", b"//", b"/*", b"*/", b"\\", b"\xff", b"\n", b'"mcpServers":{}', b'"firecrawl":1,', b"= ", b"#", b"'''", b"[mcp_servers]\n"]
    for i in range(600):
        p = ("dotfiles/mcp.json", ".codex/config.toml")[i % 2]; b = bytearray(new[p] if i % 3 else old[p])
        for _ in range(r.randint(1, 4)): k = r.randrange(len(b) + 1); b[k:k + r.randint(0, 9)] = r.choice(bits)
        open(at(p), "wb").write(b); x = init("--agent", ("cursor", "codex")[i % 2]); now = open(at(p), "rb").read()
        if x.returncode not in (0, 1) or (x.returncode == 1 and now != b): lost.append((bytes(b), x))
        for f in os.listdir(os.path.dirname(at(p))):
            if ".firecrawl-bak" in f: os.remove(os.path.join(os.path.dirname(at(p)), f))
    check("init: 600 damaged files are changed rightly or not at all", not lost, lost[:1])
finally: shutil.rmtree(home, ignore_errors=True)
print(f"{sum(results)} of {len(results)} checks passed"); sys.exit(0 if all(results) else 1)
