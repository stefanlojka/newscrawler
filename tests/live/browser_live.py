#!/usr/bin/env python3
"""--browser with pages that need JavaScript, on this machine: python3 tests/live/browser_live.py target/release/newscrawler

Needs Chrome or one of its kin, and not Windows; without, it only checks what is said then.
"""
import concurrent.futures, glob, http.server, json, os, shutil, signal, subprocess, sys, tempfile, threading, time
from crawl_hostile import ENV, NEWSCRAWLER, check, results

http.server.ThreadingHTTPServer.handle_error = lambda *a: None
TMP = tempfile.mkdtemp(prefix="newscrawler-browser-")
ENV = {k: v for k, v in ENV.items() if k != "FIRECRAWL_LOCAL_BROWSER"} | {"FIRECRAWL_CLOUD": "off"}
TEXT = "These words were written by a script after the page had come. " * 8

class Site:
    def __init__(self, pages):
        self.log, site = [], self
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *a): pass
            def do_GET(self):
                site.log.append((self.path, dict(self.headers))); p = site.pages.get(self.path)
                st, h, b = p(self) if callable(p) else p if isinstance(p, tuple) else (200, {}, p) if p is not None else (404, {}, "no")
                b = b.encode(); self.send_response(st)
                for k, v in ({"Content-Type": "text/html; charset=utf-8"} | h).items(): self.send_header(k, v)
                self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
        self.pages = pages; s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); s.daemon_threads = True; self.port = s.server_address[1]; self.url = f"http://127.0.0.1:{self.port}"
        threading.Thread(target=s.serve_forever, daemon=True).start()
    def paths(self): return [p for p, _ in self.log]
    def sent(self, path, name): return [h.get(name) for p, h in self.log if p == path]

def run(*a, env={}, timeout=120):
    t = time.time(); r = subprocess.run([NEWSCRAWLER, *a], capture_output=True, encoding="utf-8", errors="replace", env=ENV | env, timeout=timeout); r.took = time.time() - t; return r
def scrape(url, *a, **k):
    r = run("scrape", url, *a, **k)
    try: r.data = json.loads(r.stdout).get("data") or {}
    except ValueError: r.data = {}
    r.md = r.data.get("markdown") or ""; return r
def app(script): return f'<!doctype html><html><head><title>App</title></head><body><div id="root"></div><script>{script}</script></body></html>'
def write(text=TEXT, more=""): return f"document.getElementById('root').innerHTML='<main><h1>Made here</h1><p>{text}</p>{more}</main>';"
JSON = {"Content-Type": "application/json"}
AUTO = ("--browser", "auto")
shell = Site({"/": app(write())}); plain = Site({"/": "<main><h1>Plain</h1><p>" + "A page with all its text. " * 40 + "</p></main>"})

r = scrape(shell.url); check("without --browser nothing is loaded twice, and the warning says what helps", "Made here" not in r.md and shell.paths() == ["/"] and "--browser auto" in r.stdout, r.stdout)
r = scrape(shell.url, *AUTO, env={"NEWSCRAWLER_BROWSER": "/nowhere/chrome"}); check("without a browser the page is as before, and it is said", r.returncode == 0 and "could not be loaded in a browser" in r.stdout, r.stdout + r.stderr)
probe = scrape(shell.url, *AUTO)
if "can't use a browser on Windows" in probe.stdout or "no Chrome, Edge" in probe.stdout:
    print("no browser here, so the rest is left out"); print(f"{sum(results)}/{len(results)} passed"); sys.exit(not all(results))
check("a page that a script writes", "# Made here" in probe.md and "written by a script" in probe.md and "incomplete" not in probe.stdout and probe.data.get("metadata", {}).get("statusCode") == 200, probe.stdout + probe.stderr)

def needed():
    r = scrape(plain.url, *AUTO); check("auto: a page that has its text is not loaded in a browser", "# Plain" in r.md and plain.paths() == ["/"], plain.paths())
def always():
    s = Site({"/": plain.pages["/"].replace("</main>", "<div id=root></div></main><script>document.getElementById('root').textContent='Added later.'</script>")})
    r = scrape(s.url, "--browser", "always"); check("always: every page is", "Added later." in r.md and len(s.paths()) >= 2, (r.md[-80:], s.paths()))
def asks():
    s = Site({"/": app("fetch('/api').then(r=>r.json()).then(d=>{document.getElementById('root').innerHTML='<main><h1>'+d.t+'</h1><p>'+d.p+'</p><img src=/i.png></main>'})"), "/api": lambda h: (time.sleep(0.7), (200, JSON, json.dumps({"t": "From the API", "p": TEXT})))[1]})
    r = scrape(s.url, *AUTO); check("what a page asks for is waited for, and pictures are not fetched", "# From the API" in r.md and "/api" in s.paths() and "/i.png" not in s.paths(), (r.stdout[:300], s.paths()))
    agent = {h.get("User-Agent") for _, h in s.log}; check("the site sees the same User-Agent", len(agent) == 1 and "Newscrawler/" in agent.pop(), s.log)
def login():
    other = Site({"/x.js": (200, {"Content-Type": "text/javascript", "Access-Control-Allow-Origin": "*"}, "window.X=1")})
    s = Site({"/": app("fetch('/api').then(r=>r.text()).then(t=>{" + write() + "})").replace("<head>", f'<head><script src="{other.url}/x.js"></script>'), "/api": (200, JSON, "{}")})
    r = scrape(s.url, *AUTO, "--header", "Authorization: Bearer secret"); check("a login goes to its own site, and to no other", "Made here" in r.md and set(s.sent("/", "Authorization") + s.sent("/api", "Authorization")) == {"Bearer secret"} and other.sent("/x.js", "Authorization") == [None], (s.log, other.log))
def guard():
    # Names that lead to this machine are private, so a page of the internet is played by the tests of the program. Here nothing private may be reached at all.
    r = scrape(shell.url, *AUTO, "--public-only"); check("--public-only: a page on this machine is not loaded", r.returncode == 1 and "BLOCKED_TARGET" in r.stdout, r.stdout)
def endless():
    s = Site({"/": app(write() + "setInterval(()=>fetch('/poll'),100)"), "/poll": "x"})
    r = scrape(s.url, *AUTO); check("a page that never stops asking is read all the same", "Made here" in r.md and r.took < 29, (r.took, r.stdout[:300]))
    s = Site({"/": app("while(true){}")}); r = scrape(s.url, *AUTO, "--timeout", "3000"); check("a page that hangs ends in time, with a word about it", r.returncode == 0 and "could not be loaded in a browser" in r.stdout and r.took < 25, (r.took, r.stdout[:400]))
def odd():
    s = Site({"/": app("alert('hi');confirm('x');" + write()), "/close": app("window.close();" + write()), "/new": app("window.open('/');" + write())})
    for p in s.pages: r = scrape(s.url + p, *AUTO); check(f"a page with dialogs or windows: {p}", "Made here" in r.md, r.stdout[:300])
    s = Site({"/": app("location.href='/there'"), "/there": app(write("Elsewhere. " * 30))}); r = scrape(s.url, *AUTO); check("a page that sends its visitors on", "Elsewhere." in r.md and r.data["metadata"]["url"].endswith("/there"), r.stdout[:400])
    s = Site({"/": (403, {}, app(write()))}); r = scrape(s.url, *AUTO); check("a page that refuses is not tried in a browser", s.log and not any("Sec-Fetch-Mode" in h for _, h in s.log), s.log)
    s = Site({"/": app("location.href='file:///etc/hosts';setTimeout(()=>{" + write() + "},200)")}); r = scrape(s.url, *AUTO); check("no file of this machine is read", "localhost" not in r.md, r.stdout[:300])
def crawls():
    nav = "".join(f'<a href="/p{i}">Page {i}</a> ' for i in range(1, 13)); pages = {"/": app(write(more=nav))} | {f"/p{i}": app(write(f"Number {i}. " * 40)) for i in range(1, 13)}
    s = Site(pages); out = os.path.join(TMP, "crawl"); r = run("crawl", s.url + "/", "--limit", "20", "--out", out, *AUTO, timeout=90); md = [open(f, encoding="utf-8").read() for f in glob.glob(out + "/*.md")]
    check("a crawl finds links that only a script writes", len(md) == 13 and all(any(f"Number {i}." in m for m in md) for i in range(1, 13)), (len(md), r.stderr[-400:]))
    pages["/p3"] = app(write("Changed. " * 40)); r = run("crawl", s.url + "/", "--limit", "20", "--out", out, *AUTO, "--update", timeout=90); md = [open(f, encoding="utf-8").read() for f in glob.glob(out + "/*.md")]
    check("--update does not take a page from a browser for unchanged", r.returncode == 0 and any("Changed." in m for m in md) and len(md) == 13, r.stderr[-400:])
def ends():
    s = Site({"/": app("fetch('/slow')"), "/slow": lambda h: (time.sleep(20), (200, {}, "x"))[1]})
    def mine(): return [l for l in subprocess.run(["ps", "-axo", "pid=,command="], capture_output=True, text=True).stdout.splitlines() if f"newscrawler-browser-" in l and "user-data-dir" in l and own in l]
    own = tempfile.mkdtemp(dir=TMP); p = subprocess.Popen([NEWSCRAWLER, "scrape", s.url, *AUTO], env=ENV | {"TMPDIR": own}, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL); t = time.time()
    while time.time() - t < 15 and "/slow" not in s.paths(): time.sleep(0.1)
    some = len(mine()); p.send_signal(signal.SIGKILL); p.wait(); t = time.time()
    while time.time() - t < 30 and mine(): time.sleep(0.1)
    check("the browser ends when the program is killed", some > 0 and not mine(), (some, mine()))
    while time.time() - t < 30 and os.listdir(own): time.sleep(0.1)
    check("nothing stays behind then either", os.listdir(own) == [], os.listdir(own))
    own = tempfile.mkdtemp(dir=TMP); r = scrape(shell.url, *AUTO, env={"TMPDIR": own}); t = time.time()
    # Its helpers end a moment after it.
    while time.time() - t < 5 and mine(): time.sleep(0.1)
    check("nothing stays behind", "Made here" in r.md and os.listdir(own) == [] and not mine(), (os.listdir(own), mine(), r.took, r.stdout[:600], r.stderr[:200]))
def late():
    """On a busy computer a browser takes long to start."""
    names = ["Google Chrome", "Chromium", "Microsoft Edge", "Brave Browser"]; real = [p for n in names for b in ("/Applications", os.path.expanduser("~/Applications")) for p in [f"{b}/{n}.app/Contents/MacOS/{n}"] if os.path.isfile(p)]
    real += [p for n in ("google-chrome-stable", "google-chrome", "chromium", "chromium-browser", "microsoft-edge", "brave-browser") for p in [shutil.which(n)] if p]
    slow = os.path.join(TMP, "slow-browser")
    with open(slow, "w") as f: f.write(f'#!/bin/sh\nsleep 22\nexec "{real[0]}" "$@"\n')
    os.chmod(slow, 0o755); s = Site({"/": app(write())}); r = scrape(s.url, *AUTO, env={"NEWSCRAWLER_BROWSER": slow}); check("a browser that starts late is waited for", "Made here" in r.md and r.took > 22, (r.took, r.stdout[:500]))
with concurrent.futures.ThreadPoolExecutor(5) as pool:
    for f in [pool.submit(j) for j in (late, needed, always, asks, login, guard, endless, odd, crawls)]: f.result()
ends()
print(f"{sum(results)}/{len(results)} passed"); sys.exit(not all(results))
