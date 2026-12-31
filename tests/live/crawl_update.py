#!/usr/bin/env python3
"""crawl --out --update against sites that change: python3 tests/live/crawl_update.py target/release/newscrawler [--rounds 12]

Loopback only. Each case has its own site and folder; cases run in parallel.
"""
import concurrent.futures, hashlib, http.server, json, os, random, subprocess, sys, tempfile, threading, time
from crawl_hostile import ENV, NEWSCRAWLER, check, links, results, run

ROUNDS = int(sys.argv[sys.argv.index("--rounds") + 1]) if "--rounds" in sys.argv else 12
TMP = tempfile.mkdtemp(prefix="newscrawler-update-")
DATE = "Mon, 28 Dec 2026 10:00:00 GMT"
http.server.ThreadingHTTPServer.handle_error = lambda *a: None
http.server.ThreadingHTTPServer.request_queue_size = 128

class Site:
    """`pages` gives HTML, or (status, headers, text). `says` is how it tells versions apart: etag, date or nothing."""
    def __init__(self, pages, says="etag"):
        self.pages, self.says, self.log, self.asked, site = pages, says, [], [], self
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *a): pass
            def do_GET(self):
                p = site.pages(self.path) if callable(site.pages) else site.pages.get(self.path); st, h, b = p if isinstance(p, tuple) else (200, {}, p) if p is not None else (404, {}, "no")
                b = b if isinstance(b, bytes) else b.encode(); tag = '"' + hashlib.md5(b).hexdigest() + '"'; mine = {"etag": {"ETag": tag}, "date": {"Last-Modified": DATE}}.get(site.says, {}) if st == 200 else {}
                same = st == 200 and ((site.says == "etag" and self.headers["If-None-Match"] == tag) or (site.says == "date" and self.headers["If-Modified-Since"] == DATE))
                site.asked.append((self.path, self.headers["If-None-Match"], self.headers["If-Modified-Since"]))
                st, b = (304, b"") if same else (st, b); site.log.append((self.path, st))
                self.send_response(st)
                for k, v in {"Content-Type": "text/html; charset=utf-8", **mine, **h}.items(): self.send_header(k, v)
                if not same: self.send_header("Content-Length", str(len(b)))
                self.end_headers(); self.wfile.write(b)
        self.s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); self.s.daemon_threads = True; self.url = f"http://127.0.0.1:{self.s.server_address[1]}"
        threading.Thread(target=self.s.serve_forever, daemon=True).start()
    def got(self, status):
        return sorted(p for p, s in self.log if s == status and p not in ("/robots.txt", "/sitemap.xml"))

def folder(): return os.path.join(tempfile.mkdtemp(dir=TMP), "out")
def crawl(s, out, *a):
    s.log.clear(); s.asked.clear(); return run("crawl", s.url + "/", "--out", out, *a)
def files(out):
    all = {}
    for n in sorted(os.listdir(out)):
        if not n.startswith("."):
            with open(os.path.join(out, n), "rb") as f: all[n] = f.read()
    return all
def hidden(out): return sorted(n.rsplit(".", 1)[1] for n in os.listdir(out) if n.startswith("."))
def url_of(b): return json.loads(b.split(b"\n")[1][5:])

def unchanged(says):
    s = Site({"/": links("/a", "/b"), "/a": links("/c"), "/b": "<title>B</title><p>b</p>", "/c": "<p>c</p>"}, says); out = folder(); all = ["/", "/a", "/b", "/c"]
    r = crawl(s, out, "--update"); first = files(out); check(f"{says}: the first time all pages are fetched", r.returncode == 0 and s.got(200) == all and "0 of 4 pages have not changed" in r.stderr and len(first) == 4, r.stderr)
    r2 = crawl(s, out, "--update"); check(f"{says}: the second time none is, and links that only an unchanged page has are still followed", r2.returncode == 0 and s.got(304) == all and s.got(200) == [] and "4 of 4 pages have not changed" in r2.stderr, (s.log, r2.stderr))
    check(f"{says}: the files and the list are the same", files(out) == first and r2.stdout == r.stdout and hidden(out) == ["jsonl", "known"], (list(files(out)), hidden(out)))
    s.pages["/b"] = "<title>B2</title><p>new b</p>"
    if says == "etag":
        r = crawl(s, out, "--update"); now = files(out); check("a page that changed is fetched, and no other", s.got(200) == ["/b"] and "3 of 4" in r.stderr and sum(b"new b" in b for b in now.values()) == 1 and len(now) == 4, (s.log, now))

def silent():
    s = Site({"/": links("/a"), "/a": "<p>a</p>"}, says="nothing"); out = folder(); crawl(s, out, "--update"); r = crawl(s, out, "--update")
    check("a site that says nothing of versions is fetched whole, as ever", r.returncode == 0 and s.got(200) == ["/", "/a"] and not [a for a in s.asked if a[1] or a[2]] and "0 of 2" in r.stderr, (s.asked, r.stderr))

def without():
    s = Site({"/": links("/a"), "/a": "<p>a</p>"}); out = folder(); crawl(s, out); one = hidden(out); crawl(s, out)
    check("without --update nothing is kept or asked", one == ["jsonl"] == hidden(out) and s.got(200) == ["/", "/a"] and not [a for a in s.asked if a[1] or a[2]], (one, s.asked))
    r = run("crawl", s.url + "/", "--update"); check("--update needs --out", r.returncode == 2 and "--update needs --out" in r.stderr, r)

def options():
    s = Site({"/": links("/a") + "<nav>menu</nav>", "/a": "<nav>menu</nav><main><p>a</p></main>"}); out = folder(); crawl(s, out, "--update"); crawl(s, out, "--update", "--full-page"); one = s.got(200); full = files(out); fresh = folder(); crawl(s, fresh, "--full-page")
    check("pages made with other options are not used", one == ["/", "/a"] and full == files(fresh), (one, full))
    crawl(s, out, "--update", "--full-page", "--header", "Cookie: a=b"); check("nor those that were for somebody else", s.got(200) == ["/", "/a"], s.log)
    s = Site({"/": links("/a"), "/a": links("/b"), "/b": "<p>b</p>"}); out = folder(); crawl(s, out, "--update", "--max-depth", "1"); crawl(s, out, "--update"); check("a page whose links were not read before is read again", {"/", "/a", "/b"} == {url_of(b)[len(s.url):] for b in files(out).values()}, s.log)

def busy():
    s = Site({"/": links("/a"), "/a": "<p>a</p>"}); out = folder(); crawl(s, out, "--update"); turns = []; old = dict(s.pages)
    s.pages = lambda p: (turns.append(p), (429, {"Retry-After": "1"}, "wait"))[1] if p == "/a" and not turns else old.get(p); r = crawl(s, out, "--update")
    check("a site that is busy first is asked in the same way again", r.returncode == 0 and s.got(304) == ["/", "/a"] and s.got(429) == ["/a"] and s.got(200) == [], (s.log, r.stderr))
    s.pages = lambda p: (503, {}, "down"); before = files(out); r = crawl(s, out, "--update"); check("a site that is down takes no file away", set(before.items()) <= set(files(out).items()), (r.stderr, list(files(out))))
    s.pages = old; crawl(s, out, "--update"); check("and is known when it is back", s.got(304) == ["/", "/a"], s.log)

def numbers():
    s = Site({"/": links("/a", "/b"), "/a": "<p>a</p>", "/b": "<p>b</p>"}); out = folder(); crawl(s, out, "--update"); mine = os.path.join(out, "0002-notes.md")
    with open(mine, "w") as f: f.write("my own")
    s.pages["/"] = links("/new", "/a", "/b"); s.pages["/new"] = "<p>new</p>"; crawl(s, out, "--update"); urls = [url_of(b)[len(s.url):] for n, b in files(out).items() if n != "0002-notes.md"]
    check("a page that moves to another number leaves no second file, and other files stay", urls == ["/", "/new", "/a", "/b"] and open(mine).read() == "my own", list(files(out)))
    s.pages["/"] = links("/b"); crawl(s, out, "--update"); left = {url_of(b)[len(s.url):] for n, b in files(out).items() if n != "0002-notes.md"}; check("a page that the site leads to no more keeps its file", left == {"/", "/new", "/a", "/b"} and len(files(out)) == 5, list(files(out)))

def both(s, out):
    """An update and a new crawl. A system that has no ports left for a moment, after so many connections, says nothing about either."""
    for _ in range(20):
        a = crawl(s, out, "--update"); fresh = folder(); b = run("crawl", s.url + "/", "--out", fresh)
        if "Could not connect" not in a.stderr + b.stderr: break
        with lock: waits[0] += 1
        time.sleep(3)
    return a, b, fresh

waits, lock = [0], threading.Lock()
def rounds():
    """However a site changes and whenever a crawl is killed, an updated folder has what a new crawl brings."""
    r = random.Random(int(os.environ.get("SEED", "5"))); bad, kills, same = [], [0], [0]
    def one(seed):
        r = random.Random(seed); n = r.choice([6, 15, 30]); text = lambda: f"<title>T{r.random()}</title><p>{'word ' * r.randrange(200)}{r.random()}</p>"; to = lambda: [f"/p{r.randrange(n)}" for _ in range(r.randrange(6))]
        body = {i: text() for i in range(n)}; out_of = {i: to() for i in range(n)}; gone = set(); start = [f"/p{i}" for i in range(0, n, 2)]
        def answer(p):
            time.sleep(0.001)
            if p == "/": return links(*start)
            i = int(p[2:]) if p.startswith("/p") else None; return None if i is None or i in gone or i >= n else body[i] + links(*out_of[i])
        s = Site(answer, r.choice(["etag", "etag", "nothing"])); out = folder(); killed = False
        for k in range(ROUNDS):
            for _ in range(r.randrange(4)):
                i = r.randrange(n); what = r.randrange(5)
                if what == 0: body[i] = text()
                elif what == 1: out_of[i] = to()
                elif what == 2: gone.add(i)
                elif what == 3: gone.discard(i)
                else: r.shuffle(start)
            p = None
            if r.random() < 0.4:
                p = subprocess.Popen([NEWSCRAWLER, "crawl", s.url + "/", "--out", out, "--update"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=ENV)
                try: p.wait(r.random() * 0.15)
                except subprocess.TimeoutExpired:
                    p.kill(); p.wait()
                    with lock: kills[0] += 1
                    time.sleep(0.02)
            a, b, fresh = both(s, out); have, want = files(out), files(fresh)
            with lock: same[0] += int(next((l.split(" ")[0] for l in a.stderr.splitlines() if "have not changed" in l), 0))
            # Pages that come at the same moment can change places in any crawl, so the numbers are not compared.
            listed = {n: u for n, u, _ in (l.split("\t") for l in a.stdout.splitlines())}; urls = {url_of(x) for x in want.values()}; extra = [m for m, x in have.items() if m not in listed and url_of(x) in urls]; killed |= p is not None
            right = sorted(have.get(m, b"") for m in listed) == sorted(want.values()) and all(url_of(have[m]) == u for m, u in listed.items())
            if a.returncode or not right or (extra and not killed) or not set(hidden(out)) <= {"jsonl", "known"}:
                lost = [u for u in {url_of(x) for x in want.values()} ^ set(listed.values())]; differ = [(m, u, have.get(m, b"")[-60:], next((x[-60:] for x in want.values() if url_of(x) == u), None)) for m, u in listed.items() if have.get(m) not in want.values()]
                bad.append((seed, k, lost, differ, extra, hidden(out), a.stderr[-300:], b.stderr[-300:]))
    with concurrent.futures.ThreadPoolExecutor(6) as pool: list(pool.map(one, [r.random() for _ in range(12)]))
    check(f"after any change an updated folder has the files of a new crawl: {12 * ROUNDS} rounds, {kills[0]} kills, {same[0]} pages unchanged, {waits[0]} waits for a port", not bad and same[0] > 100, bad[:2])

if __name__ == "__main__":
    jobs = [lambda: unchanged("etag"), lambda: unchanged("date"), silent, without, options, busy, numbers, rounds]
    with concurrent.futures.ThreadPoolExecutor(8) as pool:
        for f in [pool.submit(j) for j in jobs]: f.result()
    print(f"{sum(results)}/{len(results)} passed"); sys.exit(not all(results))
