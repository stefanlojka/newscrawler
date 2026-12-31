"""Random broken pages, headers, robots.txt files, sitemaps, API requests and MCP messages: newscrawler
must survive every one.

usage: python3 tests/live/fuzz.py target/release/newscrawler [--seconds 60] [--from SEED], or --show SEED to see one page
"""
import argparse, asyncio, gzip, json, os, random, re, socket, subprocess, sys, tempfile, threading, time, zlib

ODD = ["é", "İ", "K", "ß", "ﬁ", "漢", "\U0001f600", "\u2028", "\ufeff", "\u00a0", "\u0301", "\0", "\x85", "\x1b", "\r", "\t", "\n", " ", "", "\ufffd", "ſ", "Ω", "\u200b"]
RAW = [b"\xff", b"\xc3", b"\xe9", b"\xf0\x9f", b"\x80", b"\xed\xa0\x80", b"\xc0\xaf", b"\xfe\xff", b"\x1b$B"]
TAGS = """html head body main article section nav header footer aside div p span a b i em strong code pre kbd h1 h2 h3 h6 ul ol li dl dt dd table thead tbody tr td th
caption colgroup col blockquote br hr img picture source svg math mi mo annotation title style script noscript template textarea select option button form input label iframe video audio
details summary figure figcaption meta link base time sup sub del ins mark small abbr q cite var samp tt center font frameset frame plaintext xmp noframes marquee object embed param ruby rt rp""".split()
ATTRS = """id class href src srcset data-src data-srcset alt title name content property http-equiv charset lang dir rel type value role aria-hidden aria-label hidden style colspan rowspan
headers scope start reversed itemprop itemscope datetime language data-lang data-language highlight width height sizes media cite target onclick""".split()
VALUES = ["", "x", "0", "1", "-1", "99999999999999999999", "1e309", "javascript:void(0)", "#", "#a", "?", "//", "///", "http://", "http://[::1", "https://e.com/a b", "/a/../b", "..", "mailto:a@b", "tel:1",
    "data:image/png;base64,AA", "refresh", "0;url=/p/1", "0; URL='/x'", "5,url=", "content-type", "text/html; charset=", "description", "og:title", "og:image", "article:tag", "none", "display:none", "visibility:hidden",
    "navigation", "main", "dialog", "tabpanel", "presentation", "true", "language-python", "lang-c++ hljs", "highlight-source-js", "cookie-consent banner", "sidebar", "header nav menu", "a.jpg 1x, b.jpg 2x", "a.jpg 100w,, b.jpg 9999999999999999w",
    "&amp;", "&#0;", "&#x110000;", "&#xD800;", "&lt", "&notit;", "&", "utf-8", "shift_jis", "gb18030", "euc-kr", "iso-2022-jp", "utf-16", "windows-1252", "x-user-defined", "utf-7", "canonical", "icon", "alternate", "en"]
TEXT = ["word", "Hello there", "a|b", "`", "```", "~~~", "*", "**", "_", "[", "](", "](x)", "<", ">", "&", "&nbsp;", "&copy", "\\", "#", "1.", "-", "+", "|", "---", "===", "$", "=", "!", "![", "<!", "<!--", "-->", "--!>", "<![CDATA[", "]]>", "<?xml", "?>", "</", "/>", "//", "http://e.com/", "Skip to content",
    "Accept all cookies", "enable javascript", "Verify you are human", "captcha", "long " * 40, "x" * 300]
CHARSETS = ["utf-8", "UTF-8", "iso-8859-1", "shift_jis", "euc-jp", "gb2312", "big5", "euc-kr", "utf-16", "utf-16be", "iso-2022-jp", "windows-1251", "koi8-r", "x", ""]
SELECTORS = ["main", ".x", "#a", "div > p", "a[href^='/']", "li:nth-child(2n+1)", "*", "p:not(.x)", "h1, h2", "[class~=nav]"]
OPTIONS = """url urls formats onlyMainContent includeTags excludeTags samePageLinks headers waitFor timeout mobile skipTlsVerification location blockAds proxy maxAge minAge parsers actions storeInCache removeBase64Images jsonOptions
limit maxDiscoveryDepth maxConcurrency includePaths excludePaths delay sitemap allowSubdomains allowExternalLinks crawlEntireDomain ignoreQueryParameters regexOnFullURL scrapeOptions webhook prompt search ignoreInvalidURLs
query sources categories scrape_options arguments alexandria provider capability options name cursor id maxResults""".split()
WORTHS = ["markdown", "html", "links", "rawHtml", "json", "screenshot", "file", "skip", "include", "only", "(", "[a-", "(a+)+$", "^/p/.*", "\\\\", "(?=x)", "\\p{L}", "x{99999}", "169.254.0.1", "http://169.254.169.254/", "%", "%zz", "%31%30", "\ud800"]
NUMBERS = [0, 1, -1, 0.5, 1e308, -1e-308, 2 ** 53, 2 ** 63, 2 ** 64, 2 ** 64 - 1, -(2 ** 63), 10 ** 40, 1000, 60000]
PATHS = ["/v2/scrape", "/v1/scrape", "/v2/crawl", "/v2/batch/scrape", "/v2/map", "/v2/search", "/v2/crawl/active", "/v2/crawl/%s", "/v2/crawl/%s/errors", "/v2/batch/scrape/%s", "/v2/batch/scrape/%s/errors", "/v2/parse", "/v2/monitor", "/health", "/", "/v2", "//", "/v2/crawl/", "/v2/crawl//errors"]
MCP = ["initialize", "tools/list", "tools/call", "ping", "notifications/initialized", "notifications/cancelled", "resources/list", "prompts/list", ""]
TOOLS = ["firecrawl_scrape", "firecrawl_map", "firecrawl_crawl", "firecrawl_check_crawl_status", "firecrawl_search", "firecrawl_parse", "firecrawl_find_tools", "x", ""]


class Page:
    def __init__(self, seed):
        self.r = random.Random(seed)

    def odd(self):
        return self.r.choice(ODD)

    def mix(self, s):
        """`s` with something odd put into it, sometimes."""
        r = self.r
        while r.random() < 0.25:
            i = r.randint(0, len(s))
            s = s[:i] + self.odd() + s[i + (r.random() < 0.3):]
        if r.random() < 0.03:
            s = s[: r.randint(0, len(s))]
        return s

    def attr(self, name=None, value=None):
        r = self.r
        name = self.mix(name or r.choice(ATTRS))
        value = self.mix(value if value is not None else r.choice(VALUES))
        if r.random() < 0.3:
            name = name.upper()
        q = r.choice(['"', '"', "'", "", "", " "])
        end = "" if r.random() < 0.04 else q
        return name + r.choice(["=", "=", "=", " = ", "", "=="]) + q + value + end

    def tag(self, name=None):
        r = self.r
        name = self.mix(name or r.choice(TAGS))
        if r.random() < 0.15:
            name = name.upper()
        return "<" + name + "".join(r.choice([" ", " ", "\n", "/", ""]) + self.attr() for _ in range(r.choice([0, 0, 1, 1, 2, 5]))) + r.choice([">", ">", ">", ">", " />", "", ">>"])

    def meta(self):
        r = self.r
        k = r.randint(0, 4)
        if k == 0:
            return "<meta " + self.attr("charset", r.choice(CHARSETS)) + ">"
        if k == 1:
            return "<meta " + self.attr("http-equiv", r.choice(["refresh", "Content-Type"])) + " " + self.attr("content", r.choice(["0;url=/p/%d" % r.randint(0, 99), "0", "text/html; charset=" + r.choice(CHARSETS)])) + ">"
        if k == 2:
            return "<meta " + self.attr("property", r.choice(["og:title", "og:url", "article:published_time"])) + " " + self.attr("content") + ">"
        if k == 3:
            return '<script type="application/ld+json">' + self.mix(r.choice(['{"@type":"Article","headline":"x","author":{"name":"é"}}', '[{"@graph":[', '{"a":"\\ud800"}', "{" * 50, '{"@type":["NewsArticle"],"articleBody":"%s"}' % ("b " * 30)])) + r.choice(["</script>", "</script", ""])
        return "<" + r.choice(["title", "base", "link"]) + " " + self.attr("href") + ">" + self.mix("A title") + "</title>"

    def nest(self):
        """A few elements in every wrong order, spelled right so that all of them count."""
        r = self.r
        tags = r.sample(TAGS, r.choice([2, 4, 8])) + r.choice([[], ["html", "head", "body"]])
        out = []
        for _ in range(r.choice([3, 8, 20, 60])):
            x = r.random()
            if x < 0.8:
                out.append(r.choice(["<", "<", "</"]) + r.choice(tags) + r.choice(["", "", "", "/", " " + self.attr()]) + ">")
            else:
                out.append(r.choice(["x", "x", " ", "\n", "<!--x-->"]))
        return "".join(out)

    def html(self):
        r = self.r
        if r.random() < 0.5:
            return self.nest()
        out = []
        if r.random() < 0.3:
            out.append(self.mix(r.choice(["<!doctype html>", '<?xml version="1.0" encoding="%s"?>' % r.choice(CHARSETS), "<!DOCTYPE"])))
        if r.random() < 0.7:
            out.append("<html><head>")
            out += [self.meta() for _ in range(r.randint(0, 4))]
            out.append("</head><body>")
        open_ = []
        for _ in range(r.choice([0, 1, 5, 20, 60, 200])):
            x = r.random()
            if x < 0.4:
                t = r.choice(TAGS)
                open_.append(t)
                out.append(self.tag(t))
            elif x < 0.6 and open_:
                out.append("</" + (open_.pop() if r.random() < 0.8 else r.choice(TAGS)) + r.choice([">", ">", "", " x>"]))
            else:
                out.append(self.mix(r.choice(TEXT)))
        if r.random() < 0.02:
            out.append(("<" + r.choice(TAGS) + ">") * r.choice([600, 3000]))
        return "".join(out)

    def coded(self, s):
        r = self.r
        how = r.choice(["utf-8"] * 6 + ["utf-16", "utf-16-le", "shift_jis", "gb18030", "cp1252", "euc_kr", "iso2022_jp"])
        b = s.encode(how, "replace")
        for _ in range(r.choice([0, 0, 0, 1, 3])):
            i = r.randint(0, len(b))
            b = b[:i] + r.choice(RAW) + b[i:]
        return b

    def header(self, s):
        return self.mix(s).encode("latin-1" if self.r.random() < 0.5 else "utf-8", "replace").replace(b"\r", b"").replace(b"\n", b"").replace(b"\0", b"")

    def answer(self, body, ctype=None):
        """The whole reply to a request, as bytes."""
        r = self.r
        heads = []
        if r.random() < 0.95:
            ctype = ctype or r.choice(["text/html", "text/html; charset=" + r.choice(CHARSETS), "text/html;charset='%s'" % r.choice(CHARSETS), "application/xhtml+xml", "text/plain", "application/json", "text/xml", "TEXT/HTML ; Charset", ""])
            heads.append(b"Content-Type: " + self.header(ctype))
        if r.random() < 0.08:
            coded = r.choice([gzip.compress, zlib.compress, lambda b: b])(body)
            if r.random() < 0.2:
                coded = coded[: len(coded) // 2]
            body = coded
            heads.append(b"Content-Encoding: " + self.header(r.choice(["gzip", "deflate", "x-gzip", "br", "none"])))
        status = r.choice([200] * 20 + [404, 403, 500, 204, 302, 999])
        if status == 302:
            heads.append(b"Location: " + self.header(r.choice(["/p/%d" % r.randint(0, 99), "http://[", "//", "?", "javascript:1", ""])))
        for _ in range(r.choice([0, 0, 1])):
            heads.append(self.header(r.choice(["Link: </a>; rel=x", "X-Robots-Tag: noindex", "Refresh: 0;url=/x", "Set-Cookie: a=b"])))
        return b"HTTP/1.1 %d Fine\r\n" % status + b"".join(h + b"\r\n" for h in heads) + b"Content-Length: %d\r\nConnection: close\r\n\r\n" % len(body) + body

    def robots(self):
        r = self.r
        lines = [self.mix(r.choice(["User-agent: *", "User-agent: firecrawl", "Disallow: /", "Disallow: /*.pdf$", "Allow: /p", "Disallow /x", "Crawl-delay: 0", "Crawl-delay: 1e99", "Crawl-delay: -1", "Sitemap: /sitemap.xml", "Sitemap: http://[", "# note", ":", "Disallow: %E2%82", "Disallow: /%", "Disallow: ****$"])) for _ in range(r.randint(0, 12))]
        return self.coded(r.choice(["\n", "\r\n", "\r"]).join(re.sub("[1-9]", "0", l) if "elay" in l else l for l in lines))

    def sitemap(self, host, seed):
        r = self.r
        locs = [self.mix(r.choice(["http://%s/s/%d/a%d" % (host, seed, i), "/s/%d/b" % seed, "&amp;", "&#x110000;", "&#;", "&éé;", "<![CDATA[http://%s/s/%d/c]]>" % (host, seed), "http://["])) for i in range(r.randint(0, 6))]
        s = "<urlset>" + "".join("<url><loc>%s</loc></url>" % l for l in locs) + "</urlset>"
        return self.coded(self.mix(s))

    def worth(self, depth=0):
        """Any JSON value, of a kind that an option may have or not."""
        r = self.r
        x = r.random()
        if x < 0.35:
            return r.choice([lambda: r.choice(WORTHS), lambda: r.choice(VALUES), lambda: "http://127.0.0.1:%d/p/%d" % (PORT, r.randint(0, 9999)), lambda: self.mix(r.choice(TEXT))])()
        if x < 0.5:
            return r.choice(NUMBERS)
        if x < 0.6:
            return r.choice([True, False, None])
        if depth > 3:
            return []
        if x < 0.8:
            return [self.worth(depth + 1) for _ in range(r.choice([0, 1, 2, 5]))]
        return self.options(depth + 1)

    def options(self, depth=0):
        r = self.r
        return {(r.choice(OPTIONS) if r.random() < 0.95 else self.mix("type")): self.worth(depth) for _ in range(r.choice([0, 1, 3, 6]))}

    def body(self):
        r = self.r
        v = self.options()
        if r.random() < 0.8:
            url = "http://127.0.0.1:%d/p/%d" % (PORT, r.randint(0, 9999))
            v = {"url": url, "urls": [url], "limit": r.choice([1, 2, 3]), "timeout": 2000, **v}
        return self.damaged(json.dumps(v, ensure_ascii=r.random() < 0.5))

    def damaged(self, text):
        r = self.r
        b = text.encode("utf-8", "surrogatepass")
        if r.random() < 0.15:
            i = r.randint(0, len(b))
            # A digit less could make 127.0.0.1 an address that never answers.
            gone = i + (b[i : i + 1] not in (b"0", b"1", b"2", b"7", b"."))
            b = r.choice([b[:i], b[:i] + r.choice(RAW) + b[i:], b[:i] + b[gone:], b"[" * 5000 + b])
        return b

    def call(self, ids):
        """A request to the API, as bytes."""
        r = self.r
        path = r.choice(PATHS)
        if "%s" in path:
            path %= r.choice(ids or ["x"]) if r.random() < 0.8 else self.mix("0-1").replace("/", "")
        path += r.choice(["", "", "", "?skip=1&limit=1", "?skip=-1", "?limit=99999999999999999999", "?skip=18446744073709551615&limit=1", "?", "/"])
        method = "POST" if path[:4] in ("/v2/", "/v1/") and "-" not in path and "active" not in path else r.choice(["GET", "GET", "DELETE"])
        if r.random() < 0.1:
            method = r.choice(["GET", "POST", "PUT", "OPTIONS", "HEAD"])
        body = self.body() if method in ("POST", "PUT") else b""
        kind = r.choice(["application/json"] * 6 + ["text/plain", "application/json; charset=utf-8", "multipart/form-data; boundary=x", ""])
        path = path.encode("utf-8").replace(b" ", b"").replace(b"\r", b"").replace(b"\n", b"")
        return b"%s %s HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Type: %s\r\nContent-Length: %d\r\n\r\n" % (method.encode(), path, kind.encode(), len(body)) + body

    def messages(self):
        """What a client sends to the MCP server, as bytes."""
        r = self.r
        out = [json.dumps({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "x", "version": "1"}}}).encode()] if r.random() < 0.9 else []
        for i in range(r.choice([1, 5, 20])):
            m = {"jsonrpc": "2.0", "id": r.choice([i, str(i), None, 1.5, [], -1]), "method": r.choice(MCP[2:3] * 9 + MCP)}
            m["params"] = {"name": r.choice(TOOLS), "arguments": {"url": "http://127.0.0.1:%d/p/%d" % (PORT, r.randint(0, 9999)), **self.options()}} if r.random() < 0.8 else self.worth()
            out.append(self.damaged(json.dumps(m, ensure_ascii=r.random() < 0.5)))
        return b"\n".join(out) + b"\n"


async def serve(reader, writer):
    try:
        head = await reader.readuntil(b"\r\n\r\n")
        path = head.split(b" ", 2)[1].decode("latin-1")
        host = "127.0.0.1:%d" % PORT
        parts = path.strip("/").split("/")
        if path == "/robots.txt" or len(parts) < 2 or not parts[1].isdigit():
            reply = b"HTTP/1.1 404 No\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        else:
            p = Page(path)
            reply = p.answer(p.coded(p.html()))
        writer.write(reply)
        await writer.drain()
    except (asyncio.IncompleteReadError, ConnectionError, IndexError, asyncio.LimitOverrunError):
        pass
    finally:
        writer.close()


async def serve_site(reader, writer, seed_of):
    try:
        head = await reader.readuntil(b"\r\n\r\n")
        path = head.split(b" ", 2)[1].decode("latin-1")
        seed = seed_of()
        p = Page("%s %s" % (seed, path))
        host = "127.0.0.1:%d" % writer.get_extra_info("sockname")[1]
        if path.startswith("/robots.txt"):
            reply = p.answer(p.robots(), "text/plain")
        elif "sitemap" in path:
            reply = p.answer(p.sitemap(host, seed), "application/xml")
        else:
            reply = p.answer(p.coded(p.html()))
        writer.write(reply)
        await writer.drain()
    except (asyncio.IncompleteReadError, ConnectionError, IndexError, asyncio.LimitOverrunError):
        pass
    finally:
        writer.close()


PORT = 0
SITE = {"port": 0, "seed": 0}


def start():
    ready = threading.Event()

    async def main():
        global PORT
        a = await asyncio.start_server(serve, "127.0.0.1", 0, limit=1 << 20, backlog=1024)
        b = await asyncio.start_server(lambda r, w: serve_site(r, w, lambda: SITE["seed"]), "127.0.0.1", 0, limit=1 << 20, backlog=1024)
        PORT, SITE["port"] = a.sockets[0].getsockname()[1], b.sockets[0].getsockname()[1]
        ready.set()
        await asyncio.Event().wait()

    threading.Thread(target=lambda: asyncio.run(main()), daemon=True).start()
    ready.wait()


ENV = {**os.environ, "FIRECRAWL_CLOUD": "off", "FIRECRAWL_API_KEY": "", "NO_PROXY": "*"}


class Server:
    """`newscrawler serve`. With `cloud`, what it doesn't do itself goes to a Cloud that knows nothing."""

    def __init__(self, newscrawler, cloud):
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]
        self.err = tempfile.TemporaryFile()
        env = {**ENV, "FIRECRAWL_CLOUD": "auto", "FIRECRAWL_API_KEY": "fc-x", "FIRECRAWL_API_URL": "http://127.0.0.1:%d" % PORT} if cloud else ENV
        self.p = subprocess.Popen([newscrawler, "serve", "--port", str(self.port), "--allow-private"], env=env, stdout=subprocess.DEVNULL, stderr=self.err)
        self.ids = []
        for _ in range(100):
            try:
                self.ask(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                return
            except OSError:
                time.sleep(0.05)

    def connect(self):
        """A connection, at the fourth try at the latest. The system makes it, not newscrawler, so one that
        hangs is no fault of newscrawler. On macOS, what the system knows of its port is printed."""
        for tries in range(4):
            s = socket.socket()
            s.settimeout(5)
            try:
                s.connect(("127.0.0.1", self.port))
                s.settimeout(20)
                return s
            except TimeoutError:
                pair = [".%d " % s.getsockname()[1], ".%d " % self.port]
                known = subprocess.run(["netstat", "-an"], capture_output=True, text=True).stdout if sys.platform == "darwin" else ""
                print("no connection in 5 seconds:", *[l for l in known.splitlines() if all(x in l + " " for x in pair)], sep="\n  ", flush=True)
                s.close()
            except OSError:
                s.close()
                raise
        raise TimeoutError

    def ask(self, request):
        with self.connect() as s:
            s.sendall(request)
            got = b""
            while part := s.recv(65536):
                got += part
        return got

    def try_out(self, seed):
        """What went wrong with this request, or ""."""
        p = Page("call %d" % seed)
        try:
            got = self.ask(p.call(self.ids))
            made = re.search(rb'"id":"([0-9a-f-]{36})"', got)
            if made:
                self.ids = [*self.ids[-9:], made[1].decode()]
        except TimeoutError:
            return "no answer in 20 seconds"
        except OSError:
            pass
        if self.p.poll() is None:
            return ""
        self.err.seek(0)
        says = self.err.read().decode("utf-8", "replace")
        return next((l for l in says.splitlines() if "trap" in l), "exit %s" % self.p.returncode)


def run(args, limit, said=None):
    try:
        r = subprocess.run(args, input=said, capture_output=True, timeout=limit, env=ENV)
        return r.returncode, r.stderr.decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return "too slow", ""


def bad(code):
    return code not in (0, 1)


def trap(code, err):
    return "exit %s: %s" % (code, next((l for l in err.splitlines() if "trap" in l), ""))


def scrape(newscrawler, seeds):
    r = random.Random(seeds[0])
    more = ["--format", "markdown,html,links,rawHtml"]
    if r.random() < 0.5:
        more += [r.choice(["--include-tags", "--exclude-tags"]), r.choice(SELECTORS)]
    return run([newscrawler, "scrape", *["http://127.0.0.1:%d/p/%d" % (PORT, s) for s in seeds], "--timeout", "5000", *more, *(["--full-page"] if r.random() < 0.3 else [])], 60)


def culprit(newscrawler, seeds):
    for s in seeds:
        code, err = scrape(newscrawler, [s])
        if bad(code):
            return s, code, err
    return None, 0, ""


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("newscrawler")
    a.add_argument("--seconds", type=float, default=60)
    a.add_argument("--from", dest="first", type=int, default=0)
    a.add_argument("--show", type=int)
    o = a.parse_args()
    if o.show is not None:
        p = Page("/p/%d" % o.show)
        sys.stdout.buffer.write(p.answer(p.coded(p.html())))
        sys.exit()
    start()
    end, seed, sites, calls, found = time.time() + o.seconds, o.first, o.first, o.first, 0
    seen = set()

    def report(what, where):
        global found
        if where not in seen:
            seen.add(where)
            found += 1
            print("%s: %s" % (what, where), flush=True)

    servers = [Server(o.newscrawler, False), Server(o.newscrawler, True)]
    while time.time() < end and found < 8:
        seeds = list(range(seed, seed + 200))
        seed += 200
        code, err = scrape(o.newscrawler, seeds)
        if bad(code):
            s, code2, err2 = culprit(o.newscrawler, seeds)
            report("page %s" % s, trap(code2 or code, err2 or err))
        for _ in range(6):
            SITE["seed"] = sites
            code, err = run([o.newscrawler, *random.Random(sites).choice([["crawl", "http://127.0.0.1:%d/s/%d/" % (SITE["port"], sites), "--limit", "12", "--timeout", "3000"], ["map", "http://127.0.0.1:%d/s/%d/" % (SITE["port"], sites)]])], 60)
            if bad(code):
                report("site %d" % sites, trap(code, err))
            sites += 1
        for _ in range(100):
            i = calls % 2
            wrong = servers[i].try_out(calls)
            if wrong:
                report("call %d" % calls, wrong)
                servers[i].p.kill()
                servers[i] = Server(o.newscrawler, i == 1)
            calls += 1
        code, err = run([o.newscrawler, "mcp"], 60, Page("mcp %d" % seed).messages())
        if bad(code):
            report("mcp %d" % seed, trap(code, err))
    for s in servers:
        s.p.kill()
    print("%d pages, %d sites and %d calls, %d ways to break it" % (seed - o.first, sites - o.first, calls - o.first, found))
    sys.exit(1 if found else 0)
