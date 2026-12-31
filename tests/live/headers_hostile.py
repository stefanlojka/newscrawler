#!/usr/bin/env python3
"""Who gets the headers a caller gives for one site: python3 tests/live/headers_hostile.py target/release/newscrawler   Loopback only."""
import http.server, json, os, socket, subprocess, sys, threading, time, urllib.error, urllib.request

NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL"))} | {"FIRECRAWL_CLOUD": "off"}
SECRET = {"Authorization": "Bearer s3cret", "Cookie": "session=s3cret", "Proxy-Authorization": "Basic s3cret", "X-Api-Key": "s3cret", "X-Auth-Token": "s3cret"}
OPEN = {"Accept-Language": "tlh"}
results = []


def check(name, ok, got=""):
    results.append(bool(ok))
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:500]}"), flush=True)


class Site:
    """`pages[path]` is (status, headers, body). `asked` has the headers of each request but those for robots.txt and sitemaps."""

    def __init__(self, host="127.0.0.1"):
        self.pages, self.asked = {}, []
        site = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def do_GET(self):
                status, headers, body = site.pages.get(self.path, (404, {}, "none"))
                if "robots" not in self.path and "sitemap" not in self.path:
                    site.asked.append((self.path, dict(self.headers)))
                self.send_response(status)
                for k, v in ({"Content-Type": "text/html", "Content-Length": str(len(body))} | headers).items():
                    self.send_header(k, v)
                self.end_headers()
                self.wfile.write(body.encode())

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://{host}:{self.server.server_port}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def got(self, path):
        """The secrets that came with the requests for `path`, or None if there were none."""
        seen = [h for p, h in self.asked if p == path]
        return sorted({k for h in seen for k, v in h.items() if "s3cret" in v}) if seen else None

    def language(self, path):
        return {h.get("Accept-Language") for p, h in self.asked if p == path}


ALL = sorted(SECRET)
PAGE = "<p>hello there</p>"
mine, other = Site(), Site("localhost")
mine.pages = {
    "/": (200, {}, PAGE), "/stay": (302, {"Location": "/"}, ""),
    "/away": (302, {"Location": f"{other.url}/away"}, ""), "/307": (307, {"Location": f"{other.url}/307"}, ""),
    "/twice": (302, {"Location": "/away"}, ""), "/back": (302, {"Location": f"{other.url}/back"}, ""), "/end": (200, {}, PAGE),
    "/meta": (200, {}, f'<meta http-equiv="refresh" content="0; url={other.url}/meta">'),
    "/meta-stay": (200, {}, '<meta http-equiv="refresh" content="0; url=/">'),
    "/links": (200, {}, f'{PAGE}<a href="/links/a">a</a><a href="{other.url}/linked">b</a>'), "/links/a": (200, {}, PAGE),
}
other.pages = {p: (200, {}, PAGE) for p in ("/", "/away", "/307", "/meta", "/linked", "/named", "/start")} | {"/back": (302, {"Location": f"{mine.url}/end"}, "")}
FLAGS = [x for k, v in (SECRET | OPEN).items() for x in ("--header", f"{k}: {v}")]


def run(*args):
    mine.asked.clear(), other.asked.clear()
    r = subprocess.run([NEWSCRAWLER, *args], capture_output=True, encoding="utf-8", env=ENV, timeout=60)
    return r.stdout + r.stderr


with socket.create_server(("127.0.0.1", 0)) as free:
    PORT = free.getsockname()[1]


def api(path, body=None):
    if body is not None and path != "/v2/map":
        mine.asked.clear(), other.asked.clear()
    ask = urllib.request.Request(f"http://127.0.0.1:{PORT}{path}", json.dumps(body).encode() if body is not None else None, {"Content-Type": "application/json"})
    try:
        return json.load(urllib.request.urlopen(ask, timeout=60))
    except urllib.error.HTTPError as e:
        return json.load(e)


def job(path, body):
    started = api(path, body)
    for _ in range(300):
        r = api(f"{path}/{started['id']}")
        if r["status"] != "scraping":
            return r
        time.sleep(0.05)


def scrape_api(path):
    return json.dumps(api("/v2/scrape", {"url": mine.url + path, "headers": SECRET | OPEN}))


def scrape_mcp(path):
    mine.asked.clear(), other.asked.clear()
    calls = [{"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}}, {"method": "notifications/initialized"},
             {"id": 2, "method": "tools/call", "params": {"name": "firecrawl_scrape", "arguments": {"url": mine.url + path, "headers": SECRET | OPEN}}}]
    return subprocess.run([NEWSCRAWLER, "mcp"], input="".join(json.dumps({"jsonrpc": "2.0"} | c) + "\n" for c in calls), capture_output=True, encoding="utf-8", env=ENV, timeout=60).stdout


def scrapes(name, scrape):
    said = scrape("/")
    check(f"{name}: the site that was named gets them all", mine.got("/") == ALL and "were not sent" not in said, (mine.asked, said))
    scrape("/stay")
    check(f"{name}: so does another page of it", mine.got("/") == ALL, mine.asked)
    scrape("/meta-stay")
    check(f"{name}: and one its page moves on to", mine.got("/") == ALL, mine.asked)
    for path in ("/away", "/307", "/meta", "/twice"):
        said, at = scrape(path), "/away" if path == "/twice" else path
        check(f"{name}: {path} leads to another site, which gets none", other.got(at) == [] and "hello there" in said, (other.asked, said))
        check(f"{name}: {path} still brings the harmless ones", other.language(at) == {"tlh"}, other.asked)
        check(f"{name}: {path} says so", "Authorization" in said and "were not sent" in said, said)
    scrape("/back")
    check(f"{name}: a site that sends us back gets nothing done with them", other.got("/back") == [] and mine.got("/end") == [], (mine.asked, other.asked))


scrapes("scrape", lambda path: run("scrape", mine.url + path, *FLAGS))
server = subprocess.Popen([NEWSCRAWLER, "serve", "--port", str(PORT), "--allow-private"], env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
try:
    for _ in range(100):
        try:
            socket.create_connection(("127.0.0.1", PORT), 1).close()
            break
        except OSError:
            time.sleep(0.05)
    scrapes("serve", scrape_api)
    scrape_mcp("/away")
    check("mcp: its tools take no headers, so none go anywhere", mine.got("/away") == [] and other.got("/away") == [], (mine.asked, other.asked))

    r = job("/v2/batch/scrape", {"urls": [mine.url + "/", other.url + "/named", mine.url + "/away"], "headers": SECRET})
    check("batch: every site that was named gets them", mine.got("/") == ALL and other.got("/named") == ALL, (mine.asked, other.asked))
    check("batch: one that a redirect leads to does not", other.got("/away") == [], other.asked)

    r = job("/v2/crawl", {"url": mine.url + "/links", "allowExternalLinks": True, "scrapeOptions": {"headers": SECRET}})
    check("crawl: the site gets them on every page", mine.got("/links") == ALL and mine.got("/links/a") == ALL, mine.asked)
    check("crawl: a site that a link leads to does not", other.got("/linked") == [], (other.asked, r))
    run("crawl", mine.url + "/links", *FLAGS)
    check("crawl: the same on the command line", mine.got("/links/a") == ALL and other.got("/linked") in (None, []), (mine.asked, other.asked))
    other.pages["/start"] = (200, {}, f'{PAGE}<a href="/start/a">a</a>')
    other.pages["/start/a"] = (200, {}, PAGE)
    mine.pages["/start"] = (301, {"Location": f"{other.url}/start"}, "")
    for name, crawl in (("serve", lambda: job("/v2/crawl", {"url": mine.url + "/start", "scrapeOptions": {"headers": SECRET}, "allowExternalLinks": True})), ("the command line", lambda: run("crawl", mine.url + "/start", *FLAGS))):
        r = crawl()
        check(f"crawl: a start page that moved to another site, on {name}", not other.got("/start") and not other.got("/start/a"), (other.asked, r))
finally:
    server.kill()
print(f"{sum(results)} of {len(results)} checks passed")
sys.exit(0 if all(results) else 1)
