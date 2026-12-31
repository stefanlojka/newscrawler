#!/usr/bin/env python3
"""The Cloud commands, login and the routes serve passes on, against a stand-in Cloud: python3 tests/live/cloud_hostile.py target/release/newscrawler

Loopback only. Nothing here talks to Firecrawl, and the login goes to a temporary folder.
"""
import base64, hashlib, http.client, http.server, json, os, re, shutil, socket, stat, subprocess, sys, tempfile, threading, time, urllib.parse
# A client that goes away is no news.
http.server.ThreadingHTTPServer.handle_error = lambda *a: None
NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
HOME = tempfile.mkdtemp(prefix="newscrawler-cloud-"); LOGIN = os.path.join(HOME, "deep", "credentials.json")
CLEAN = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL"))} | {"HOME": HOME, "USERPROFILE": HOME, "FIRECRAWL_CLI_CREDENTIALS": LOGIN}
results = []
def check(name, ok, got=""): results.append(bool(ok)); print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:700]}"), flush=True)

class Cloud(http.server.BaseHTTPRequestHandler):
    """Records every request. The answer is `Cloud.reply`, or what was sent."""
    protocol_version = "HTTP/1.1"; log = []; reply = None; polls = []
    def log_message(self, *a): pass
    def any(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0)); Cloud.log.append((self.command, self.path, dict(self.headers), body))
        if self.path == "/api/auth/cli/status": status, kind, out = Cloud.polls.pop(0) if Cloud.polls else (200, "application/json", b'{"status":"pending"}')
        elif self.path.startswith("/v2/cut"): self.close_connection = True; self.wfile.write(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\nhalf"); return
        else: status, kind, out = Cloud.reply or (200, "application/json", b'{"success":true,"data":{"markdown":"FROM CLOUD"}}')
        self.send_response(status); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(out))); self.end_headers(); self.wfile.write(out)
    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = any
class Site(http.server.BaseHTTPRequestHandler):
    seen = []
    def log_message(self, *a): pass
    def do_GET(self):
        if self.path == "/scan.pdf": self.send_response(200); self.send_header("Content-Type", "application/pdf"); self.end_headers(); self.wfile.write(SCAN); return
        Site.seen.append((self.path, self.headers["User-Agent"])); self.send_response(200 if self.path == "/ok" else 403); self.send_header("Content-Type", "text/html"); self.end_headers(); self.wfile.write(b"<p>Sign in</p>")
SCAN = b"%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Count 1/Kids[3 0 R]>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents 4 0 R/Resources<</XObject<</I 5 0 R>>>>>>endobj\n4 0 obj<</Length 26>>stream\nq 200 0 0 200 0 0 cm /I Do\nendstream endobj\n5 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceGray/BitsPerComponent 8/Length 1>>stream\nA\nendstream endobj\n"
def up(h): s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), h); s.daemon_threads = True; threading.Thread(target=s.serve_forever, daemon=True).start(); return s.server_address[1]
CLOUD, SITE = up(Cloud), up(Site); BASE = {"FIRECRAWL_API_URL": f"http://127.0.0.1:{CLOUD}", "FIRECRAWL_WEB_URL": f"http://127.0.0.1:{CLOUD}/"}
def newscrawler(*args, **env): Cloud.log.clear(); r = subprocess.run([NEWSCRAWLER, *args], env=CLEAN | BASE | env, capture_output=True, text=True, timeout=60, encoding="utf-8"); return r.returncode, r.stdout, r.stderr
def J(s):
    try: return json.loads(s)
    except ValueError: return {}

# Commands.
c, o, e = newscrawler("search", "blood", "language", "--limit", "3"); q = Cloud.log[0] if Cloud.log else None
check("search: keyless, as typed, and marked with where it ran", c == 0 and J(o).get("source") == "firecrawl-cloud" and q[:2] == ("POST", "/v2/search") and J(q[3]).get("query") == "blood language" and J(q[3])["limit"] == 3 and "Authorization" not in q[2], (c, o, e, q))
c, o, e = newscrawler("search", "x", FIRECRAWL_API_KEY="fc-k"); check("search: with a key", Cloud.log[0][2].get("Authorization") == "Bearer fc-k", Cloud.log)
got = [(m, x[0], newscrawler(x[0], *x[1:], FIRECRAWL_CLOUD=m, FIRECRAWL_API_KEY="k")[0], len(Cloud.log)) for m in ("off", "nonsense", "search") for x in (["search", "x"], ["find-tools", "x"], ["data", "p", "c"])]
check("FIRECRAWL_CLOUD: off and unknown values send nothing, search sends searches", [g[2:] for g in got] == [(1, 0)] * 6 + [(0, 1), (1, 0), (1, 0)], got)
Cloud.reply = (429, "application/json", b'{"success":false,"error":"Keyless limit reached","signup_url":"https://f.example/up"}'); c, o, e = newscrawler("search", "x"); check("search: over the keyless limit, says how to go on", c == 1 and "newscrawler login" in e and "https://f.example/up" in e and o == "", (c, o, e))
Cloud.reply = (401, "application/json", b'{"success":false,"error":"Unauthorized\\u001b[2J"}'); c, o, e = newscrawler("search", "x", FIRECRAWL_API_KEY="old"); check("search: a revoked key, without what could drive a terminal", c == 1 and "newscrawler login" in e and "\x1b" not in e, (c, o, e))
bad = []
for reply in ((200, "text/html", b"<p>hi"), (200, "application/json", b"[" * 100000), (200, "application/json", b"null"), (500, "text/plain", b"\xff\xfe"), (200, "application/json", b""), (302, "text/html", b"")):
    Cloud.reply = reply; c, o, e = newscrawler("search", "x"); bad.append((c, o, e[:90]))
check("search: answers that make no sense are errors", all(b[0] == 1 and b[1] == "" and b[2] for b in bad), bad)
Cloud.reply = None; c, o, e = newscrawler("data", "p", "c", "--options", '{"a":1}'); check("data: needs an account, and sends nothing without one", c == 1 and "newscrawler login" in e and not Cloud.log, (c, o, e))
c, o, e = newscrawler("data", "p", "c", "--options", '{"a":[1.50,"\\u00e9"]}', FIRECRAWL_API_KEY="k"); check("data: the call", c == 0 and J(Cloud.log[0][3])["alexandria"] == [{"provider": "p", "capability": "c", "options": {"a": [1.5, "é"]}}], (c, o, e, Cloud.log))
got = [newscrawler("data", "p", "c", "--options", x, FIRECRAWL_API_KEY="k")[0] for x in ("[1]", "{", "", "nul")]; check("data: options that are no object are refused", got == [1] * 4 and not Cloud.log, got)
closed = socket.create_server(("127.0.0.1", 0)); dead = closed.getsockname()[1]; closed.close(); c, o, e = newscrawler("search", "x", FIRECRAWL_API_URL=f"http://127.0.0.1:{dead}"); check("search: a Cloud that is down", c == 1 and "could not reach" in e, (c, o, e))

# Login.
def login(*polls, **env):
    Cloud.log.clear(); Cloud.polls = list(polls); p = subprocess.Popen([NEWSCRAWLER, "login", "--no-browser"], env=CLEAN | BASE | env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try: o, e = p.communicate(timeout=30)
    except subprocess.TimeoutExpired: p.kill(); o, e = p.communicate()
    return p.returncode, o, e
done = (200, "application/json", json.dumps({"status": "complete", "apiKey": "fc-new", "apiUrl": BASE["FIRECRAWL_API_URL"], "teamName": "A\x1b[2Jb"}).encode())
os.makedirs(os.path.dirname(LOGIN)); open(LOGIN, "w").write("{}"); os.chmod(LOGIN, 0o644)
c, o, e = login((200, "application/json", b'{"status":"pending"}'), (503, "text/plain", b"busy"), done); link = re.search(r"code_challenge=([\w-]+)#session_id=(\w+)", o); sent = [J(x[3]) for x in Cloud.log]
proof = base64.urlsafe_b64encode(hashlib.sha256(sent[0]["code_verifier"].encode()).digest()).rstrip(b"=").decode() if sent else ""
check("login: waits, proves itself, and shows a link that does not hold the secret", c == 0 and link and link[1] == proof and link[2] == sent[0]["session_id"] and len(link[2]) == 64 and sent[0]["code_verifier"] not in o and "fc-new" not in o + e and "\x1b" not in o, (c, o, e, sent))
check("login: saved for this user alone", J(open(LOGIN).read()) == {"apiKey": "fc-new", "apiUrl": BASE["FIRECRAWL_API_URL"]} and (os.name == "nt" or stat.S_IMODE(os.stat(LOGIN).st_mode) == 0o600) and os.listdir(os.path.dirname(LOGIN)) == ["credentials.json"], open(LOGIN).read())
before = open(LOGIN).read(); c, o, e = login((403, "application/json", b"{}")); check("login: refused, and the old login stays", c == 1 and "refused" in e and open(LOGIN).read() == before, (c, o, e))
newscrawler("search", "x"); a = Cloud.log[0][2].get("Authorization"); newscrawler("search", "x", FIRECRAWL_API_KEY="mine"); b = Cloud.log[0][2].get("Authorization"); check("login: used afterwards, unless there is a key", (a, b) == ("Bearer fc-new", "Bearer mine"), (a, b))
other = up(Cloud); newscrawler("search", "x", FIRECRAWL_API_URL=f"http://127.0.0.1:{other}"); check("login: its key goes to no other API", "Authorization" not in Cloud.log[0][2], Cloud.log)

# What serve passes on.
def port(): s = socket.create_server(("127.0.0.1", 0)); p = s.getsockname()[1]; s.close(); return p
class Serve:
    def __init__(self, *args, host="127.0.0.1", **env):
        self.host, self.port = host, port(); self.p = subprocess.Popen([NEWSCRAWLER, "serve", "--port", str(self.port), *args], env=CLEAN | BASE | env, stderr=subprocess.PIPE, text=True); self.says = self.p.stderr.readline()
    def ask(self, method, path, body=None, raw=False, **h):
        Cloud.log.clear(); c = http.client.HTTPConnection(self.host, self.port, timeout=60); h = {k.replace("_", "-"): v for k, v in h.items()}
        if isinstance(body, dict): body = json.dumps(body); h = {"Content-Type": "application/json"} | h
        try: c.request(method, path, body, h); a = c.getresponse(); return a.status, a.getheader("Content-Type"), a.read()
        except (OSError, http.client.HTTPException) as e: return 0, "", repr(e).encode()
        finally: c.close()
    def __enter__(self): return self
    def __exit__(self, *a): self.p.kill(); self.p.wait(); self.p.stderr.close()
os.remove(LOGIN)
with Serve() as s:
    Cloud.reply = (418, "image/png", bytes(range(256))); a = s.ask("POST", "/v2/agent?x=1&y=%2F", {"prompt": "hi"}, Authorization="Bearer fc-caller", x_origin="app\xc3\xa9 1")
    q = Cloud.log[0] if Cloud.log else None; check("serve: another route goes on as it came, and its answer comes back as it is", a == (418, "image/png", bytes(range(256))) and q[:2] == ("POST", "/v2/agent?x=1&y=%2F") and J(q[3]) == {"prompt": "hi"} and q[2]["Authorization"] == "Bearer fc-caller" and q[2]["X-Origin"] == "app1", (a, q))
    Cloud.reply = None; got = [(m, s.ask(m, f"/v2/agent/{m}", None if m in ("GET", "DELETE") else {"m": m})[0], [x[:2] for x in Cloud.log]) for m in ("GET", "POST", "PUT", "PATCH", "DELETE")]; check("serve: every method", all(x[1] == 200 and x[2] == [(x[0], f"/v2/agent/{x[0]}")] for x in got), got)
    form = b"--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.bin\"\r\n\r\n" + bytes(range(256)) * 40000 + b"http://127.0.0.1/\r\n--b--\r\n"; a = s.ask("POST", "/v2/parse", form, Content_Type="multipart/form-data; boundary=b"); check("serve: an upload of 10 MB arrives whole", a[0] == 200 and Cloud.log[0][3] == form, (a, len(Cloud.log)))
    a = s.ask("POST", "/v2/scrape", {"alexandria": [{"provider": "p"}]}); check("serve: a provider call in /v2/scrape goes on", a[0] == 200 and J(Cloud.log[0][3]) == {"alexandria": [{"provider": "p"}]}, (a, Cloud.log))
    got = [(p, s.ask("GET", p)[0], len(Cloud.log)) for p in ("/v2/../admin", "/v2/%2e%2e/admin", "/v2/x/..%5cy", "/v2/.%2E", "/v2/x/./y", "/v0/x", "/admin", "/v2")]; check("serve: paths that climb out or are not v2 stay here", all(x[1] in (400, 404) and x[2] == 0 for x in got) and [x[1] for x in got[:5]] == [400] * 5, got)
    got = [s.ask("POST", "/v2/agent", b"a=b", Content_Type="application/x-www-form-urlencoded", **h)[0] for h in ({"Origin": f"http://127.0.0.1:{s.port}"}, {"Origin": "https://evil.example"}, {"Sec-Fetch-Site": "cross-site"})] + [s.ask("OPTIONS", "/v2/agent", Origin="https://evil.example")[0]]; check("serve: a web page cannot spend the key", got[:3] == [403] * 3 and got[3] in (403, 405) and not Cloud.log, got)
    Cloud.reply = (401, "application/json", b'{"success":false,"error":"Unauthorized: Token missing"}'); a = s.ask("POST", "/v2/agent", {}); b = s.ask("POST", "/v2/agent", {}, Authorization="Bearer fc-x"); check("serve: a keyless refusal says how to sign in, one with a key stays", a[0] == b[0] == 401 and b"newscrawler login" in a[2] and b[2] == Cloud.reply[2], (a, b)); Cloud.reply = None
    a = s.ask("GET", "/v2/cut"); check("serve: an answer cut short is an error", a[0] == 502 and J(a[2]).get("code") == "CLOUD_ERROR", a)
    P = "http://10.255.0.1:8080/secret"; E = urllib.parse.quote(P, safe=""); M = "multipart/form-data; boundary=b"; F = f'--b\r\nContent-Disposition: form-data; name="options"\r\n\r\n{{"url":"{P}"}}\r\n--b--\r\n'.encode()
    tries = {"body": ("POST", "/v2/agent", {"urls": [P]}), "bare": ("POST", "/v2/extract", {"urls": ["localhost:3000/x"]}), "prompt": ("POST", "/v2/agent", {"prompt": f"read {P} please"}), "query": ("GET", f"/v2/x?url={P}", None), "encoded": ("GET", f"/v2/x?url={E}", None), "twice": ("GET", "/v2/x?url=" + urllib.parse.quote(E), None),
        "path": ("GET", f"/v2/x/{E}", None), "deep": ("POST", "/v2/x", {"a": [{"b": {"webhook": {"url": "http://printer.local/"}}}]}), "provider": ("POST", "/v2/scrape", {"alexandria": [{"options": {"url": P}}]}), "search": ("POST", "/v2/search", {"query": f"site:{P}"}), "delete": ("DELETE", f"/v2/x?u={E}", None)}
    got = {k: (s.ask(*v)[0], len(Cloud.log)) for k, v in tries.items()}; got["form"] = (s.ask("POST", "/v2/parse", F, Content_Type=M)[0], len(Cloud.log)); got["odd type"] = (s.ask("POST", "/v2/x", P.encode(), Content_Type="text/plain")[0], len(Cloud.log)); check(f"serve: {len(got)} ways to send a private address on are refused", set(got.values()) <= {(403, 0), (400, 0)}, got)
    check("serve: still there", s.p.poll() is None and s.ask("GET", "/health")[0] == 200)
with Serve("--token", "t0ken", FIRECRAWL_API_KEY="") as s:
    a = s.ask("POST", "/v2/agent", {}, Authorization="Bearer t0ken"); n = len(Cloud.log); check("serve: its own token does not travel on", a[0] == 200 and n == 1 and "Authorization" not in Cloud.log[0][2], (a, Cloud.log)); check("serve: without the token nothing goes on", s.ask("POST", "/v2/agent", {})[0] == 401 and not Cloud.log)
with Serve(FIRECRAWL_API_KEY="fc-own") as s: s.ask("POST", "/v2/agent", {}, Authorization="Bearer fc-caller"); check("serve: its own key wins", Cloud.log[0][2].get("Authorization") == "Bearer fc-own", Cloud.log)
for mode, want in (("off", [501, 501]), ("search", [501, 200])):
    with Serve(FIRECRAWL_CLOUD=mode) as s: got = [s.ask("POST", p, {})[0] for p in ("/v2/agent", "/v2/search")]; check(f"serve: FIRECRAWL_CLOUD={mode}", got == want, got)
with Serve("--allow-private") as s: got = [s.ask("POST", "/v2/scrape", {"url": f"http://{h}:{SITE}/"}) for h in ("127.0.0.1", "localhost")]; check("serve: a refused page on this machine is not asked of the Cloud", all(a[0] == 200 and b'"blocked":true' in a[2] for a in got) and not Cloud.log, got)
with Serve("--allow-private") as s: a = s.ask("POST", "/v2/scrape", {"url": f"http://localhost:{SITE}/scan.pdf"}); check("serve: a scan on this machine is not asked of the Cloud", a[0] == 200 and J(a[2])["data"]["markdown"] == "" and "picture without text" in J(a[2])["data"]["warning"] and not Cloud.log, a)
newscrawler("scrape", f"http://localhost:{SITE}/"); n = len(Cloud.log); got = [newscrawler(*a, FIRECRAWL_API_KEY="k")[0] for a in (["search", P], ["search", "see localhost:3000/x"], ["find-tools", P], ["data", "p", "c", "--options", json.dumps({"url": P})])]; check("commands: private addresses stay here", got == [1] * 4 and n == 0 and not Cloud.log, (got, n, Cloud.log))

# Who may call, and as whom newscrawler calls.
def refused(*args, **env): r = subprocess.run([NEWSCRAWLER, "serve", "--port", str(port()), *args], env=CLEAN | env, capture_output=True, text=True, timeout=20); return r.returncode, r.stderr
got = [refused("--host", h) for h in ("0.0.0.0", "::", "192.0.2.1", "[::]")]; check("serve: open to others only with a token", all(c == 1 and "--token" in e for c, e in got), got)
got = [refused("--host", h, "--token", "x") for h in ("example.com", "", "1.2.3", "192.0.2.1")]; check("serve: an address this machine does not have", all(c in (1, 2) and e for c, e in got), got)
with Serve("--host", "0.0.0.0", FIRECRAWL_LOCAL_TOKEN="abc") as s: got = [s.ask("GET", "/health", **h)[0] for h in ({}, {"Authorization": "Bearer abd"}, {"Authorization": "Bearer abc"}, {"Authorization": "Bearer abc", "Host": "evil.example"})]; check("serve: the token from the environment", got == [401, 401, 200, 403] and "0.0.0.0" in s.says, (got, s.says))
try: socket.create_server(("::1", 0), family=socket.AF_INET6).close(); six = True
except OSError: six = False
if six:
    with Serve("--host", "::1", host="::1") as s: check("serve: on IPv6", s.ask("GET", "/health")[0] == 200 and "[::1]" in s.says, s.says)
Site.seen.clear(); u = f"http://127.0.0.1:{SITE}/ok"; newscrawler("scrape", u); newscrawler("scrape", u, "--user-agent", "me/1"); newscrawler("scrape", u, FIRECRAWL_LOCAL_USER_AGENT="env/1"); newscrawler("scrape", u, "--user-agent", "me/1", "-H", "User-Agent: head/1"); newscrawler("map", u, "--user-agent", "me/2")
agents = [a for p, a in Site.seen]; check("user agent: flag, environment, header", " Newscrawler/" in agents[0] and "firecrawl" not in agents[0].lower() and agents[1:4] == ["me/1", "env/1", "head/1"] and set(agents[4:]) == {"me/2"}, agents)
check("user agent: control characters are refused", newscrawler("scrape", u, "--user-agent", "a\r\nX: b")[0] == 2 and newscrawler("scrape", u, FIRECRAWL_LOCAL_USER_AGENT="a\tb")[0] == 2)
shutil.rmtree(HOME, ignore_errors=True); print(f"{sum(results)}/{len(results)} passed"); sys.exit(0 if all(results) else 1)
