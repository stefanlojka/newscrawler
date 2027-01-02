#!/usr/bin/env python3
"""The options of scrape, crawl and map, and serve's jobs, against sites made for it: python3 tests/live/api_live.py target/release/newscrawler

Loopback only.
"""
import base64, http.client, http.server, json, os, re, socket, subprocess, sys, threading, time
# A client that goes away is no news.
http.server.ThreadingHTTPServer.handle_error = lambda *a: None
NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL"))} | {"FIRECRAWL_CLOUD": "off"}
results = []
def check(name, ok, got=""): results.append(bool(ok)); print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:700]}"), flush=True)

class Site:
    """`pages` gives (status, headers, body), or a body, or None, for a path; a request is logged as (time, path, headers)."""
    def __init__(self, pages, robots=""):
        self.log, site = [], self
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *a): pass
            def do_GET(self):
                site.log.append((time.time(), self.path, dict(self.headers))); p = robots if self.path == "/robots.txt" else pages(self.path)
                st, h, b = p if isinstance(p, tuple) else (200, {}, p) if p is not None else (404, {}, "<p>Not here</p>"); b = b if isinstance(b, bytes) else b.encode()
                try:
                    self.send_response(st); [self.send_header(k, v) for k, v in ({"Content-Type": "text/html; charset=utf-8"} | h).items()]; self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
                except OSError: pass
        s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); s.daemon_threads = True; threading.Thread(target=s.serve_forever, daemon=True).start(); self.url = f"http://127.0.0.1:{s.server_address[1]}"
    def paths(self): return [p for _, p, _ in self.log if p not in ("/robots.txt", "/sitemap.xml", "/sitemap_index.xml")]
def slow(p):
    if p.startswith("/slow"): time.sleep(0.6)
    return f"<title>{p}</title><main><h1>Page</h1><p class=note>A note</p><p id=b>The body of {p}</p></main><footer>Foot</footer>"
def cli(*a, **env): t = time.time(); r = subprocess.run([NEWSCRAWLER, *a], env=ENV | env, capture_output=True, text=True, timeout=60, encoding="utf-8"); r.took = time.time() - t; return r
def J(s):
    try: return json.loads(s)
    except ValueError: return {}

def limited(each_s, n):
    """A site that gives `each_s` pages a second."""
    has, last, lock = [float(each_s)], [time.time()], threading.Lock()
    def page(p):
        with lock:
            t = time.time(); has[0] = min(each_s, has[0] + (t - last[0]) * each_s); last[0] = t
            if p.startswith("/never"): return 429, {"Retry-After": "3600"}, "too many"
            if has[0] < 1: return 429, {}, "too many"
            has[0] -= 1
        time.sleep(0.05); return "<main><h1>Page</h1>" + ("".join(f'<a href="/p{i}">x</a>' for i in range(1, n)) if p == "/" else f"<p>{p}</p>") + "</main>"
    return Site(page)

# scrape
s, free, never = limited(10, 0), Site(slow), limited(10, 0); asked = [u for i in range(30) for u in [f"{s.url}/p{i}", f"{free.url}/p{i}"] + ([f"{never.url}/never{i}"] if i < 6 else [])]
r = cli("scrape", *asked); v = J(r.stdout); good = [d for d in v if d["success"]]; last = lambda x: max(t for t, _, _ in x.log)
check("scrape: several pages wait for a site that says too many requests, and for no other, and come in order", r.returncode == 1 and len(v) == len(asked) and [d["data"]["metadata"]["sourceURL"] for d in good] == [u for u in asked if "/never" not in u] and all(d["data"]["metadata"]["statusCode"] == 200 for d in good) and [d["url"] for d in v if not d["success"]] == [u for u in asked if "/never" in u] and len(s.paths()) < 60 and len(never.paths()) == 6 and last(free) + 1 < last(s), (r.returncode, len(v), len(good), len(s.paths()), never.paths(), last(s) - last(free), r.stderr[-300:]))
r = cli("scrape", never.url + "/never"); check("scrape: of one page the answer is shown at once", r.took < 2 and J(r.stdout)["data"]["metadata"]["statusCode"] == 429, (r.took, r.stdout))
s = Site(slow); r = cli("scrape", *[f"{s.url}/slow{i}" for i in range(8)]); v = J(r.stdout); check("scrape: eight URLs at once, answered in order", r.returncode == 0 and r.took < 2.5 and [d["data"]["metadata"]["title"] for d in v] == [f"/slow{i}" for i in range(8)], (r.took, r.stdout[:300]))
r = cli("scrape", s.url + "/a", "http://127.0.0.1:1/", s.url + "/b"); v = J(r.stdout); check("scrape: one of several fails", r.returncode == 1 and [d["success"] for d in v] == [True, False, True] and v[1]["code"] == "FETCH_FAILED" and v[1]["url"] == "http://127.0.0.1:1/", r.stdout[:400])
s.log.clear(); r = cli("scrape", s.url + "/h", "-H", "X-One: 1", "--header", "accept-language: de", "--header", "Host: evil.example"); h = s.log[0][2]; check("scrape: headers reach the site, and cannot change where it goes", h.get("X-One") == "1" and h.get("accept-language", h.get("Accept-Language")) == "de" and "evil" not in str(h), h)
far = Site(slow); near = Site(lambda p: (302, {"Location": far.url + "/x"}, "")); cli("scrape", near.url + "/", "-H", "Authorization: Bearer secret", "-H", "Cookie: a=b"); check("scrape: secrets are not taken along to another site", near.log[0][2].get("Authorization") and not {"Authorization", "Cookie"} & set(far.log[0][2]), far.log)
r = cli("scrape", s.url + "/f", "--format", "links,rawHtml", "--format", "html"); d = J(r.stdout)["data"]; check("scrape: only the formats that were asked for", {k for k in d if k not in ("metadata", "source")} == {"links", "rawHtml", "html"} and "<title>" in d["rawHtml"] and "<title>" not in d["html"], d)
blob = bytes(range(256)) * 9; f = Site(lambda p: (200, {"Content-Type": "application/zip"}, blob)); r = cli("scrape", f.url + "/x.zip", "--format", "rawBase64"); q = cli("scrape", s.url + "/f", "--format", "rawBase64,markdown"); d, e = J(r.stdout).get("data", {}), J(q.stdout).get("data", {}); check("scrape: a file as it is", base64.b64decode(d.get("rawBase64", "")) == blob and "markdown" not in d and b"<title>/f" in base64.b64decode(e.get("rawBase64", "")) and "body of" in e.get("markdown", ""), (r.stdout[:200], r.stderr, q.stdout[:200]))
r = cli("scrape", s.url + "/t", "--include-tags", ".note, footer", "--markdown"); q = cli("scrape", s.url + "/t", "--exclude-tags", "#b,h1", "--markdown"); check("scrape: tags in and out", "A note" in r.stdout and "body of" not in r.stdout and "A note" in q.stdout and "body of" not in q.stdout and "# Page" not in q.stdout, (r.stdout, q.stdout))
r = cli("scrape", s.url + "/t", "--include-tags", "p[", "--markdown"); check("scrape: a selector that cannot be read is an error", r.returncode == 1 and "p[" in r.stderr, r)
r = cli("scrape", s.url + "/t", "--format", "screenshot,markdown"); check("scrape: what it cannot make is said", r.returncode == 0 and "screenshot" in J(r.stdout)["data"].get("warning", ""), r.stdout)
r = [cli(*a).returncode for a in (["scrape", "--help"], ["help"], [], ["scrape"], ["crawl", "a", "b"], ["scrape", "x", "--nope"], ["map"], ["login", "x"])]; check("exit codes for help and for commands that make no sense", r == [0, 0, 2, 2, 2, 2, 2, 2], r)
r = cli("map", s.url + "/", "--markdown"); check("a flag that does nothing is mentioned", r.returncode == 0 and "--markdown does nothing" in r.stderr, r)

class Breaks:
    """Hangs up on the first `n` connections."""
    def __init__(self, n):
        self.seen, self.s = 0, socket.create_server(("127.0.0.1", 0)); self.url = f"http://127.0.0.1:{self.s.getsockname()[1]}/"
        def loop():
            while True:
                c = self.s.accept()[0]; self.seen += 1; c.settimeout(5)
                try:
                    c.recv(65536)
                    if self.seen > n: c.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 12\r\nConnection: close\r\n\r\n<p>there</p>")
                    else: c.sendall(b"HTTP/1.1 200 OK\r\nContent-Le")
                except OSError: pass
                c.close()
        threading.Thread(target=loop, daemon=True).start()
a, b = Breaks(1), Breaks(9); r, q = cli("scrape", a.url, "--markdown"), cli("scrape", b.url, "--markdown"); check("a connection that breaks is tried once more", "there" in r.stdout and a.seen == 2 and q.returncode == 1 and b.seen == 2, (r, q, a.seen, b.seen))

# crawl --include, --exclude, --delay
TREE = ["/", "/blog/", "/blog/2024/one", "/blog/2025/two", "/docs/", "/docs/a", "/docs/b.html", "/Docs/C", "/über"]
tree = Site(lambda p: "<main><p>Text</p>" + "".join(f'<a href="{x}">x</a>' for x in TREE) + "</main>" if p.split("?")[0] in TREE + ["/%C3%BCber"] else None)
def crawled(*a): tree.log.clear(); r = cli("crawl", tree.url + "/", *a); return r, sorted(set(re.sub("%C3%BC", "ü", p) for p in tree.paths()))
CASES = [(["--include", "/blog/"], [0, 1, 2, 3]), (["--exclude", "2025"], [0, 1, 2, 4, 5, 6, 7, 8]), (["--include", "/blog/", "--include", "/docs/", "--exclude", r"\.html$"], [0, 1, 2, 3, 4, 5]), (["--include", r"/\d{4}/"], [0, 2, 3]), (["--include", "(?i)^/docs/[a-c]$"], [0, 5, 7]), (["--include", "^/docs/a|one$"], [0, 2, 5]), (["--exclude", "^/(blog|docs)"], [0, 7, 8]), (["--exclude", ".*"], [0]), (["--include", "ber$"], [0, 8])]
got = {" ".join(a): (crawled(*a)[1], sorted(TREE[i] for i in want)) for a, want in CASES}; check(f"crawl: {len(CASES)} filters", all(x == y for x, y in got.values()), {k: v for k, v in got.items() if v[0] != v[1]})
got = [crawled("--include", x) for x in ("(", "[z-a]", "(?=x)y", "a{9999999}", "\\")]; check("crawl: a pattern that cannot be used is an error, before anything is fetched", all(r.returncode == 1 and x[:9] in r.stderr and not p for (r, p), x in zip(got, ("(", "[z-a]", "(?=x)y", "a{9999999}", "\\"))), [(r.returncode, r.stderr[:120], p) for r, p in got])
evil = Site(lambda p: "<main><p>x</p>" + "".join(f'<a href="/{"a" * 3000}{i}">x</a>' for i in range(40)) + "</main>" if p == "/" else "<p>y</p>"); r = cli("crawl", evil.url + "/", "--include", "(a+)+$", "--limit", "50"); check("crawl: no pattern takes for ever", r.returncode == 0 and r.took < 10, r.took)
def gaps(site): t = [x for x, p, _ in site.log if p not in ("/robots.txt", "/sitemap.xml", "/sitemap_index.xml")]; return [b - a for a, b in zip(t, t[1:])]
s = Site(lambda p: "<main>" + "".join(f'<a href="/{i}">x</a>' for i in range(4)) + "</main>"); r = cli("crawl", s.url + "/", "--delay", "0.3"); check("crawl: --delay", len(gaps(s)) == 4 and min(gaps(s)) >= 0.29 and "robots" not in r.stderr, (gaps(s), r.stderr))
s = Site(lambda p: "<main>" + "".join(f'<a href="/{i}">x</a>' for i in range(4)) + "</main>", "User-agent: *\nCrawl-delay: 0.4\n"); r = cli("crawl", s.url + "/", "--delay", "0"); a = gaps(s); s.log.clear(); cli("crawl", s.url + "/", "--delay", "0.05"); b = gaps(s); s.log.clear(); q = cli("crawl", s.url + "/", "--ignore-robots"); check("crawl: the site's own pace is kept, and said once", min(a) >= 0.39 and r.stderr.count("0.4 s between pages") == 1 and max(b) < 0.39 and "between pages" not in q.stderr, (a, r.stderr, b, q.stderr))

# serve
port = socket.create_server(("127.0.0.1", 0)); P = port.getsockname()[1]; port.close(); srv = subprocess.Popen([NEWSCRAWLER, "serve", "--port", str(P), "--allow-private"], env=ENV, stderr=subprocess.PIPE, text=True); srv.stderr.readline()
def ask(method, path, body=None):
    c = http.client.HTTPConnection("127.0.0.1", P, timeout=60)
    try: c.request(method, path.replace(f"http://127.0.0.1:{P}", ""), None if body is None else json.dumps(body), {"Content-Type": "application/json"} if body is not None else {}); a = c.getresponse(); b = a.read(); return a.status, J(b)
    except (OSError, http.client.HTTPException) as e: return 0, {"error": repr(e)}
    finally: c.close()
def finish(path, limit=30):
    t = time.time()
    while time.time() - t < limit:
        a = ask("GET", path)
        if a[1].get("status") != "scraping": return a
        time.sleep(0.05)
    return a
try:
    st, a = ask("POST", "/v2/crawl", {"url": tree.url + "/", "scrapeOptions": {"formats": ["links"]}}); st2, d = finish(f"/v2/crawl/{a.get('id')}"); st3, e = ask("GET", f"/v2/crawl/{a.get('id')}/errors")
    check("serve: a crawl from start to end", (st, st2, st3) == (200, 200, 200) and a["url"].endswith(f"/v2/crawl/{a['id']}") and d["status"] == "completed" and d["total"] == d["completed"] == len(d["data"]) == len(TREE) and all("links" in x and "markdown" not in x for x in d["data"]) and (e.get("errors"), e.get("robotsBlocked")) == ([], []), (a, str(d)[:300], e))
    big = Site(lambda p: "<main>" + "".join(f'<a href="/{i}">x</a>' for i in range(24)) + "<p>" + "word " * 200_000 + "</p></main>"); st, a = ask("POST", "/v2/crawl", {"url": big.url + "/", "limit": 24}); finish(f"/v2/crawl/{a['id']}"); at, seen, hops = f"/v2/crawl/{a['id']}", [], 0
    while at and hops < 30: st, d = ask("GET", at); seen += [x["metadata"]["sourceURL"] for x in d["data"]]; at = d.get("next"); hops += 1
    check("serve: a large result comes in parts that add up", 2 <= hops < 10 and len(seen) == len(set(seen)) == 24, (hops, len(seen)))
    st, d = ask("GET", f"/v2/crawl/{a['id']}?skip=3&limit=2"); check("serve: a part of a result", len(d["data"]) == 2 and d["data"][0]["metadata"]["sourceURL"] == seen[3], str(d)[:200])
    st, a = ask("POST", "/v2/batch/scrape", {"urls": [tree.url + "/docs/a", "nonsense://", tree.url + "/gone", "http://127.0.0.1:1/"], "ignoreInvalidURLs": True}); st2, d = finish(f"/v2/batch/scrape/{a.get('id')}"); st3, e = ask("GET", f"/v2/batch/scrape/{a.get('id')}/errors")
    # Pages of a batch come in the order they are ready.
    check("serve: a batch says what became of every URL", a.get("invalidURLs") == ["nonsense://"] and d["status"] == "completed" and sorted((x["metadata"]["sourceURL"], x["metadata"]["statusCode"]) for x in d["data"]) == [(tree.url + "/docs/a", 200), (tree.url + "/gone", 404)] and [x["url"] for x in e["errors"]] == ["http://127.0.0.1:1/"], (a, str(d)[:300], e))
    ids = [ask("POST", "/v2/crawl", {"url": tree.url + "/", "limit": 5})[1].get("id") for _ in range(60)]; done = [finish(f"/v2/crawl/{i}")[1] for i in ids]; check("serve: 60 crawls at once", len(set(ids)) == 60 and all(d["status"] == "completed" and len(d["data"]) == 5 for d in done), [str(d)[:100] for d in done if d.get("status") != "completed"][:3])
    s = Site(slow); st, a = ask("POST", "/v2/crawl", {"url": s.url + "/slow", "delay": 5}); time.sleep(0.2); st, act = ask("GET", "/v2/crawl/active"); st1, c = ask("DELETE", f"/v2/crawl/{a['id']}"); st2, d = ask("GET", f"/v2/crawl/{a['id']}"); st3, again = ask("DELETE", f"/v2/crawl/{a['id']}"); n = len(s.log); time.sleep(1); check("serve: a crawl that is stopped stays stopped", a["id"] in str(act) and st1 == 200 and d["status"] == "cancelled" and len(s.log) == n and (st3, again.get("status")) == (200, "cancelled"), (act, c, d, st3, again))
    s = limited(10, 100); st, a = ask("POST", "/v2/crawl", {"url": s.url + "/", "limit": 100}); st, d = finish(f"/v2/crawl/{a['id']}", 60); got = len(s.paths())
    check("serve: a crawl gives way to a site that says too many requests, and loses no page", d["status"] == "completed" and d["completed"] == 100 and d["errors"] == [] and got < 150 and "pages a minute" in d.get("warning", "") and len(d["warning"]) < 900, (d["status"], d["completed"], d["errors"][:2], got, d.get("warning")))
    s, free = limited(10, 40), Site(slow); st, a = ask("POST", "/v2/batch/scrape", {"urls": [f"{x.url}/p{i}" for i in range(40) for x in (s, free)]}); st, d = finish(f"/v2/batch/scrape/{a['id']}", 60); last = lambda x: max(t for t, _, _ in x.log); got = len(s.paths())
    check("serve: a batch waits for a site that says too many requests, and for no other", d["status"] == "completed" and d["completed"] == 80 and d["errors"] == [] and all(x["metadata"]["statusCode"] == 200 for x in d["data"]) and got < 70 and last(free) + 1 < last(s) and "too many requests" in d.get("warning", ""), (d["status"], d["completed"], d["errors"][:2], got, last(free) - last(s), d.get("warning")))
    s = Site(lambda p: "<main>" + "".join(f'<a href="/{i}">x</a>' for i in range(3)) + "</main>"); t = time.time(); st, a = ask("POST", "/v2/crawl", {"url": s.url + "/", "delay": 0.3}); st, d = finish(f"/v2/crawl/{a['id']}"); check("serve: a crawl with a delay", len(d["data"]) == 4 and min(gaps(s)) >= 0.29, (gaps(s), str(d)[:200]))
    s = Site(slow); st, d = ask("POST", "/v2/scrape", {"url": s.url + "/slow", "timeout": 200, "waitFor": 0}); check("serve: a page that takes too long", (st, d.get("code")) == (408, "SCRAPE_TIMEOUT"), (st, d))
    st, d = ask("POST", "/v2/scrape", {"url": s.url + "/x", "waitFor": 10, "mobile": True, "actions": [{"type": "wait", "milliseconds": 1}], "formats": ["markdown", {"type": "json", "prompt": "x"}, "summary"]}); w = d.get("data", {}).get("warning", ""); check("serve: what it cannot do is said", st == 200 and all(x in w for x in ("waitFor", "mobile", "actions", "json", "summary")), d)
    st, d = ask("POST", "/v2/map", {"url": tree.url + "/", "search": "blog"}); check("serve: map", st == 200 and [x["url"][len(tree.url):] for x in d["links"]] == ["/blog", *TREE[2:4]], d)
    bad = [("/v2/crawl", {"url": tree.url, "includePaths": ["("]}), ("/v2/crawl", {"url": tree.url, "scrapeOptions": {"includeTags": ["p["]}}), ("/v2/crawl", {}), ("/v2/batch/scrape", {"urls": []}), ("/v2/batch/scrape", {"urls": ["nonsense://"]}), ("/v2/map", {"url": 5}), ("/v2/scrape", {"url": s.url, "timeout": "x"})]; got = [ask("POST", *x)[0] for x in bad]; check("serve: calls that make no sense", got == [400] * len(bad), got)
    check("serve: still there", srv.poll() is None and ask("GET", "/health")[0] == 200)
finally: srv.kill(); srv.wait()
print(f"{sum(results)}/{len(results)} passed"); sys.exit(0 if all(results) else 1)
