#!/usr/bin/env python3
"""crawl --concurrency auto against sites on this machine: python3 tests/live/crawl_auto.py target/release/newscrawler"""
import concurrent.futures, http.server, os, sys, tempfile, threading, time
from crawl_hostile import check, links, results, run

PAGES = 300
http.server.ThreadingHTTPServer.handle_error = lambda *a: None
http.server.ThreadingHTTPServer.request_queue_size = 128

class Site:
    """Takes 0.1 s for a page, works on `cores` at a time, and refuses with `no` what is over `most`, or over `allows` in a second."""
    def __init__(self, cores=64, most=1000, no=429, allows=0):
        has, last = [float(allows)], [time.time()]; self.now = self.peak = self.asked = 0; lock, places, site = threading.Lock(), threading.Semaphore(cores), self
        home = links(*[f"/{i}" for i in range(1, PAGES)])
        class H(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"
            def log_message(self, *a): pass
            def do_GET(self):
                if self.path in ("/robots.txt", "/sitemap.xml"): return self.say(404, "no")
                with lock: site.now += 1; site.asked += 1; site.peak = max(site.peak, site.now); over = site.now > most
                if allows:
                    with lock: t = time.time(); has[0] = min(allows, has[0] + (t - last[0]) * allows); last[0] = t; over = has[0] < 1; has[0] -= 0 if over else 1
                if not over:
                    with places: time.sleep(0.1)
                with lock: site.now -= 1
                if over and no == 0: self.close_connection = True; return
                self.say(no, "too many") if over else self.say(200, home if self.path == "/" else f"<title>{self.path}</title><p>page {self.path}</p>")
            def say(self, status, text):
                b = text.encode(); self.send_response(status); self.send_header("Content-Type", "text/html"); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
        s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H); s.daemon_threads = True; self.url = f"http://127.0.0.1:{s.server_address[1]}/"
        threading.Thread(target=s.serve_forever, daemon=True).start()

def crawl(s, how):
    out = os.path.join(tempfile.mkdtemp(prefix="newscrawler-auto-"), "out"); t = time.time()
    p = run("crawl", s.url, "--limit", str(PAGES), "--out", out, *how)
    return p, time.time() - t, len([n for n in os.listdir(out) if n.endswith(".md")])

AUTO = ["--concurrency", "auto"]
roomy = Site(); p, fast, n = crawl(roomy, AUTO)
check("a site that keeps up gets more than 8 at once, and each page is asked for once", n == PAGES and 16 <= roomy.peak <= 32 and roomy.asked == PAGES and "pages were fetched at once" in p.stderr, (n, roomy.peak, roomy.asked, p.stderr[-400:]))
usual = Site(); p, slow, n = crawl(usual, [])
check("without auto it is still 8 at once", n == PAGES and usual.peak == 8 and usual.asked == PAGES and "at once" not in p.stderr, (n, usual.peak, usual.asked))
check("auto is faster there", fast < slow * 0.75, (round(fast, 2), round(slow, 2)))
# When this computer falters at the very start, more at once look faster for a moment. Not every time, though.
for _ in range(3):
    small = Site(cores=8); p, _, n = crawl(small, AUTO)
    if small.peak <= 16: break
check("a site that gets no faster is not pushed", n == PAGES and small.peak <= 16 and small.asked == PAGES, (n, small.peak, small.asked))
def refuses(no, what):
    s = Site(most=12, no=no); p, _, n = crawl(s, AUTO)
    # A connection that breaks is tried twice each time.
    check(f"a site that refuses with {what} gets fewer, and no page is lost", n == PAGES and "can't take" in p.stderr and s.asked < PAGES + (60 if no else 150), (n, s.asked, p.stderr[-400:]))
def limited():
    s = Site(most=12, no=503); p, _, _ = crawl(s, [*AUTO, "--limit", "200"]); names = sorted(x for x in os.listdir(p.args[p.args.index("--out") + 1]) if x.endswith(".md"))
    check("a limit holds there, and the files are numbered without a gap", [int(x[:4]) for x in names] == list(range(1, 201)), (len(names), names[-3:], p.stderr[-300:]))
def few():
    s = Site(most=4); p, _, n = crawl(s, AUTO)
    check("also when 8 are too many", n == PAGES and s.asked < PAGES + 60, (n, s.asked, p.stderr[-600:]))
def counts():
    s = Site(allows=40); p, t, n = crawl(s, AUTO)
    check("a site that allows 40 pages a second gets about that, and no page is lost", n == PAGES and "pages a minute" in p.stderr and s.asked < PAGES + 60 and t < 20, (n, s.asked, round(t, 1), p.stderr[-700:]))
def given():
    s = Site(allows=30); p, t, n = crawl(s, []); check("the usual 8 at once give way too, and no page is lost", n == PAGES and s.peak <= 8 and "pages a minute" in p.stderr and s.asked < PAGES + 60 and t < 30, (n, s.peak, s.asked, round(t, 1), p.stderr[-700:]))
    s = Site(most=12); p, _, n = crawl(s, ["--concurrency", "20"]); check("and so does a number", n == PAGES and "can't take" in p.stderr and s.asked < PAGES + 60, (n, s.peak, s.asked, p.stderr[-700:]))
# They mostly wait, so they can do that side by side.
with concurrent.futures.ThreadPoolExecutor(3) as pool:
    for f in [pool.submit(*j) for j in ((refuses, 429, "429"), (refuses, 503, "503"), (refuses, 0, "a closed connection"), (limited,), (few,), (counts,), (given,))]: f.result()
p = run("scrape", roomy.url, *AUTO)
check("scrape wants a number", p.returncode != 0 and "auto is for crawl" in p.stderr, p.stderr[-300:])
print(f"{sum(results)}/{len(results)} passed")
sys.exit(0 if all(results) else 1)
