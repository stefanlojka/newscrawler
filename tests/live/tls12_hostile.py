#!/usr/bin/env python3
"""Sites that can't do TLS 1.3, well-behaved and not: python3 tests/tls12_hostile.py ./newscrawler

Loopback only. Needs `openssl` to make a certificate authority of its own, which SSL_CERT_FILE names.
"""
import concurrent.futures, gzip, json, os, shutil, socket, ssl, struct, subprocess, sys, threading, time, urllib.request
from pki import DIR, authority, certificate, curve

NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL"))} | {"FIRECRAWL_CLOUD": "off", "SSL_CERT_FILE": f"{DIR}/ca.pem"}
results, lock = [], threading.Lock()


def check(name, ok, got=""):
    with lock:
        results.append(bool(ok))
        print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:400]}"), flush=True)


def context(cert="site", newest=ssl.TLSVersion.TLSv1_2, ciphers=None, alpn=None):
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    c.load_cert_chain(f"{DIR}/{cert}.pem", f"{DIR}/{cert}.key")
    c.minimum_version, c.maximum_version = min(newest, ssl.TLSVersion.TLSv1_2), newest
    if ciphers:
        c.set_ciphers(ciphers)
    if alpn:
        c.set_alpn_protocols(alpn)
    return c


def head(c):
    got = b""
    while b"\r\n\r\n" not in got:
        more = c.recv(65536)
        if not more:
            break
        got += more
    return got


class Site:
    """`talk(connection, request)` answers once the handshake is over; `raw(socket, n)` takes the n-th connection as it comes and may keep it.
    `ctx` may be a function of n. A site that `stays` takes more than one request on a connection."""

    def __init__(self, talk=None, ctx=None, raw=None, stays=False):
        self.talk, self.ctx, self.raw, self.stays = talk, ctx or context(), raw, stays
        self.greeted, self.spoke, self.asked = 0, [], []
        self.s = socket.create_server(("127.0.0.1", 0), backlog=256)
        self.port = self.s.getsockname()[1]
        self.url = f"https://localhost:{self.port}"
        threading.Thread(target=self.serve, daemon=True).start()

    def serve(self):
        while True:
            c, _ = self.s.accept()
            self.greeted += 1
            threading.Thread(target=self.one, args=(c, self.greeted), daemon=True).start()

    def one(self, c, n):
        try:
            if self.raw and self.raw(c, n):
                return
            ctx = self.ctx(n) if callable(self.ctx) else self.ctx
            with ctx.wrap_socket(c, server_side=True) as t:
                self.spoke.append(t.version())
                while request := head(t):
                    self.asked.append(request)
                    self.talk(t, request)
                    if not self.stays:
                        break
        except OSError:
            pass
        finally:
            c.close()


def page(body, headers="", status="200 OK"):
    body = body if isinstance(body, bytes) else body.encode()
    return f"HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {len(body)}\r\n{headers}\r\n".encode() + body


def says(*parts, goodbye=True):
    def talk(c, _request):
        for p in parts:
            c.sendall(p)
        if goodbye:
            try:
                c.unwrap()
            except OSError:
                pass
        else:
            c.shutdown(socket.SHUT_WR)
    return talk


def run(*args, env={}, timeout=40, tls12=True):
    if tls12:
        args = (*args, "--tls12")
    try:
        return subprocess.run([NEWSCRAWLER, *args], capture_output=True, encoding="utf-8", errors="replace", env=ENV | env, timeout=timeout)
    except subprocess.TimeoutExpired:
        return subprocess.CompletedProcess(args, "HUNG", "{}", "killed")


def scrape(site, *args, path="/", **more):
    r = run("scrape", site.url + path, *args, **more)
    try:
        return json.loads(r.stdout)
    except ValueError:
        return {"success": None, "error": f"exit {r.returncode}: {r.stdout[:200]} {r.stderr[:200]}"}


def text(answer):
    return (answer.get("data") or {}).get("markdown", "")


HELLO = "<main><p>hello there</p></main>"


def answers():
    chunked = b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\n"
    chunks = b"".join(b"%x;ext=1\r\n%s\r\n" % (len(p), p) for p in (b"<main><p>hello", b" ", b"there</p></main>"))
    zipped = gzip.compress(HELLO.encode())
    good = {
        "a page with its length": says(page(HELLO)),
        "a page in chunks": says(chunked + chunks + b"0\r\nX-Trailer: 1\r\n\r\n"),
        "a page one byte at a time": says(*[bytes([b]) for b in page(HELLO)]),
        "a page that ends with a goodbye": says(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n" + HELLO.encode()),
        "a page with its length and no goodbye": says(page(HELLO), goodbye=False),
        "interim answers first": says(b"HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\n", b"HTTP/1.1 100 Continue\r\n\r\n" + page(HELLO)),
        "a gzipped page": says(page(zipped, "Content-Encoding: gzip\r\n")),
        "more than it said it would send": says(page(HELLO) + b"HTTP/1.1 200 OK\r\n\r\nand more"),
    }
    for name, talk in good.items():
        a = scrape(Site(talk))
        check(f"answers: {name}", text(a) == "hello there", a)
    bad = {
        "a page cut off before its length": says(page(HELLO)[:-5]),
        "a page cut off between chunks": says(chunked + chunks),
        "a page without a length, cut off": says(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n" + HELLO.encode(), goodbye=False),
        "chunks that make no sense": says(chunked + b"zz\r\nhello\r\n0\r\n\r\n"),
        "something that isn't HTTP": says(b"SSH-2.0-OpenSSH_9.6\r\n\r\n"),
        "two lengths": says(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello!"),
        "nothing": says(),
        "interim answers without end": says(b"HTTP/1.1 100 Continue\r\n\r\n" * 50),
        "headers without end": says(b"HTTP/1.1 200 OK\r\n" + b"X-A: b\r\n" * 300_000),
        "a switch of protocols": says(b"HTTP/1.1 101 Switching Protocols\r\nConnection: upgrade\r\nUpgrade: websocket\r\n\r\n"),
    }
    for name, talk in bad.items():
        a = scrape(Site(talk))
        check(f"answers: {name} is an error", a["success"] is False and a.get("code") == "FETCH_FAILED", a)


def sizes():
    big = "<main>" + "<p>%s</p>" % ("word " * 200) * 9000 + "</main>"
    a = scrape(Site(says(page(big))))
    check("sizes: a page of 9 MB", text(a).count("word") == 200 * 9000, (a.get("error"), len(text(a))))
    a = scrape(Site(says(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999\r\n\r\nx")))
    check("sizes: a length above 32 MB is refused at once", a.get("code") == "RESPONSE_TOO_LARGE", a)
    lump = b"x" * 1_000_000
    endless = says(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n", *[b"%x\r\n%s\r\n" % (len(lump), lump)] * 40)
    a = scrape(Site(endless))
    check("sizes: more than 32 MB in chunks is refused", a.get("code") == "RESPONSE_TOO_LARGE", a)
    a = scrape(Site(says(b"HTTP/1.1 200 OK\r\n\r\n", *[lump] * 40)))
    check("sizes: more than 32 MB without a length is refused", a.get("code") == "RESPONSE_TOO_LARGE", a)


def certificates():
    for cert, words in {"stranger": "unknown CA", "other": "hostname", "past": "expired", "early": "not valid yet"}.items():
        s = Site(says(page(HELLO)), context(cert))
        a = scrape(s)
        check(f"certificates: {cert}", a["success"] is False and words in a["error"] and not s.asked, a)
    a = scrape(Site(says(page(HELLO)), context("rsa")))
    check("certificates: an RSA key", text(a) == "hello there", a)
    a = scrape(Site(says(page(HELLO)), context("p384")))
    check("certificates: a P-384 key", text(a) == "hello there", a)
    s = Site(says(page(HELLO)), context("numbered"))
    a = json.loads(run("scrape", f"https://127.0.0.1:{s.port}/").stdout)
    check("certificates: an address instead of a name", text(a) == "hello there", a)


def ciphers():
    for cert in ("site", "rsa"):
        for c in ("AES128-GCM-SHA256", "AES256-GCM-SHA384", "CHACHA20-POLY1305"):
            name = f"ECDHE-{'RSA' if cert == 'rsa' else 'ECDSA'}-{c}"
            a = scrape(Site(says(page(HELLO)), context(cert, ciphers=name)))
            check(f"ciphers: {name}", text(a) == "hello there", a)
    for c in ("ECDHE-RSA-AES128-SHA", "ECDHE-RSA-AES256-SHA384", "AES128-GCM-SHA256", "DHE-RSA-AES128-GCM-SHA256"):
        s = Site(says(page(HELLO)), context("rsa", ciphers=c + ":@SECLEVEL=0"))
        a = scrape(s)
        check(f"ciphers: {c} is not taken", a["success"] is False and not s.asked, a)


def record(kind, body, version=b"\x03\x03"):
    return bytes([kind]) + version + struct.pack(">H", len(body)) + body


def meddling():
    # Somebody in the middle breaks greetings for TLS 1.3, which name it in an extension.
    def meddler(times):
        def raw(c, _n):
            hello = c.recv(65536, socket.MSG_PEEK)
            if b"\x00\x2b\x00" not in hello or not times:
                return False
            times.pop()
            c.recv(65536)
            c.sendall(record(21, b"\x02\x46"))
            c.close()
            return True
        return raw
    s = Site(says(page(HELLO)), context(newest=ssl.TLSVersion.TLSv1_3), raw=meddler([1]))
    a = scrape(s)
    check("meddling: one broken greeting does not keep a site from TLS 1.3", text(a) == "hello there" and s.spoke == ["TLSv1.3"], (a, s.spoke))
    s = Site(says(page(HELLO)), context(newest=ssl.TLSVersion.TLSv1_3), raw=meddler([1] * 1000))
    a = scrape(s)
    check("meddling: a site that can do TLS 1.3 is never talked down to 1.2", a["success"] is False and not s.asked and s.greeted < 25, (a, s.spoke, s.greeted))

    def always(reply):
        def raw(c, _n):
            c.recv(65536)
            if reply:
                c.sendall(reply)
            c.close()
            return True
        return raw
    for name, reply in {"an alert": record(21, b"\x02\x28"), "nothing": b"", "an empty record": record(22, b""), "a giant record": b"\x16\x03\x03\xff\xff" + b"a" * 70000,
                        "a page over plain http": page(HELLO), "a greeting cut off": record(22, b"\x02\x00\x00\x50\x03\x03" + b"a" * 10), "noise": os.urandom(5000),
                        "warnings without end": record(21, b"\x01\x5a") * 5000}.items():
        s = Site(raw=always(reply))
        t = time.time()
        a = scrape(s)
        check(f"meddling: {name} instead of a handshake", a["success"] is False and a["code"] == "FETCH_FAILED" and time.time() - t < 10, (time.time() - t, a))


def deadlines():
    def refuse_then_stall(c, n):
        c.recv(65536)
        if n == 1:
            c.sendall(record(21, b"\x02\x46"))
            c.close()
        else:
            time.sleep(30)
        return True

    def drip(c, _request):
        c.sendall(b"HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n")
        for _ in range(100):
            c.sendall(b"x")
            time.sleep(0.2)
    for name, s in {"silent in the handshake": Site(raw=refuse_then_stall), "silent after the request": Site(lambda c, _r: time.sleep(30)), "a page that drips": Site(drip)}.items():
        t = time.time()
        a = scrape(s, "--timeout", "2000")
        took = time.time() - t
        check(f"deadlines: {name}", a.get("code") == "SCRAPE_TIMEOUT" and 1.5 < took < 4, (took, a))


def crawls():
    def talk(c, request):
        path = request.split()[1].decode()
        body = HELLO + "".join(f'<a href="/p{i}">{i}</a>' for i in range(links)) if path[:2] in ("/", "/p") else "no"
        c.sendall(page(body, "", "200 OK" if path == "/" or path[:2] == "/p" else "404 Not Found"))
    def crawl(name, **how):
        s = Site(talk, **how)
        r = json.loads(run("crawl", s.url + "/", "--limit", str(links)).stdout)
        check(f"crawls: every page is read{name}", r.get("total") == links and all("hello there" in p["markdown"] for p in r["data"]), str(r)[:300])
        return s
    links = 20
    # The HTTP package may open a connection while it waits for one that is in use, so the limits leave room for some.
    s = crawl("")
    check("crawls: the site is not asked for TLS 1.3 each time", s.greeted - len(s.asked) <= 12, (s.greeted, len(s.asked)))
    # Those stay as well. A busy computer opens up to 70 or so for 200 pages; without reuse it would be one each.
    links = 200
    s = crawl(" over connections that stay", stays=True)
    check("crawls: a connection that stays is used again", len(s.spoke) <= 120 and len(s.asked) >= 200, (s.greeted, len(s.spoke), len(s.asked)))
    old, new = context(), context(newest=ssl.TLSVersion.TLSv1_3)
    s = crawl(" when servers with TLS 1.3 and without it take turns", ctx=lambda n: (old, new)[n % 2])
    s = crawl(" when it is all but one of them", ctx=lambda n: (old, new, new)[n % 3])
    moved = Site(lambda c, _r: c.sendall(page("", f"Location: {s.url}/p1\r\n", "302 Found")))
    a = scrape(moved)
    check("crawls: a redirect from one such site to another", "hello there" in text(a) and a["data"]["metadata"]["url"] == s.url + "/p1", a)
    a = scrape(s, "--public-only")
    check("crawls: --public-only still refuses", a.get("code") == "BLOCKED_TARGET", a)
    s = Site(lambda c, r: c.sendall(page(HELLO) + b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nwrong"), stays=True)
    lines = run("scrape", s.url + "/1", s.url + "/2", s.url + "/3", "--concurrency", "1").stdout
    check("crawls: what is left over is not the next answer", lines.count("hello there") == 3 and "wrong" not in lines, lines)
    s = Site(lambda c, r: c.sendall(page(HELLO)))
    scrape(s, "--header", "X-Mine: yes")
    check("crawls: the request is a browser's, with your header", b"X-Mine: yes" in s.asked[0] and b"Accept-Encoding: gzip" in s.asked[0] and s.asked[0].count(b"Host:") == 1 and s.asked[0].startswith(b"GET / HTTP/1.1\r\n"), s.asked)
    s = Site(lambda c, r: c.sendall(page(HELLO)), context(alpn=["h2"]))
    a = scrape(s)
    check("crawls: a site that only offers HTTP/2 ends in an answer or an error", a["success"] is not None, a)


def served(url, *flags):
    """What `newscrawler serve` answers for a scrape of `url`."""
    with socket.create_server(("127.0.0.1", 0)) as free:
        port = free.getsockname()[1]
    p = subprocess.Popen([NEWSCRAWLER, "serve", "--port", str(port), "--allow-private", *flags], env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    ask = urllib.request.Request(f"http://127.0.0.1:{port}/v2/scrape", json.dumps({"url": url}).encode(), {"Content-Type": "application/json"})
    try:
        for _ in range(100):
            try:
                return json.load(urllib.request.urlopen(ask, timeout=30))
            except urllib.error.HTTPError as e:
                return json.load(e)
            except OSError:
                time.sleep(0.1)
        return {}
    finally:
        p.kill()
        p.wait()


def keys():
    """A Firecrawl key goes out over TLS 1.3 or not at all."""
    # This program reads such sites with and without the switch, which it takes for the sake of older scripts.
    s = Site(lambda c, _r: c.sendall(page(HELLO)))
    a = scrape(s, tls12=False)
    check("keys: a site is read over TLS 1.2 without --tls12 as well", text(a) == "hello there" and s.spoke == ["TLSv1.2"], (a, s.spoke))
    for switch, wanted in ((["--tls12"], True), ([], True)):
        s = Site(lambda c, _r: c.sendall(page(HELLO)))
        check(f"keys: serve {switch} reads it, {wanted}", served(s.url, *switch).get("success") is wanted and bool(s.asked) is wanted, s.spoke)
        s = Site(lambda c, _r: c.sendall(page(HELLO)))
        calls = [{"id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}},
                 {"method": "notifications/initialized"}, {"id": 2, "method": "tools/call", "params": {"name": "firecrawl_scrape", "arguments": {"url": s.url}}}]
        said = subprocess.run([NEWSCRAWLER, "mcp", *switch], input="".join(json.dumps({"jsonrpc": "2.0"} | c) + "\n" for c in calls), capture_output=True, encoding="utf-8", env=ENV, timeout=40).stdout
        check(f"keys: mcp {switch} reads it, {wanted}", ("hello there" in said) is wanted and '"id":2' in said.replace(" ", "") and bool(s.asked) is wanted, said[-300:])
    for name, newest, wanted in (("only TLS 1.2", ssl.TLSVersion.TLSv1_2, False), ("TLS 1.3", ssl.TLSVersion.TLSv1_3, True)):
        cloud = Site(lambda c, _r: c.sendall(page('{"success":true,"data":{"web":[],"markdown":"from the cloud"}}')), context(newest=newest))
        env = {"FIRECRAWL_CLOUD": "auto", "FIRECRAWL_API_URL": cloud.url, "FIRECRAWL_API_KEY": "fc-secret"}
        for args in (["search", "words"], ["find-tools", "words"], ["data", "a", "b"], ["scrape", "https://nosuchhost.example.com/"], ["login", "--no-browser"]):
            run(*args, env=env, timeout=8 if args[0] == "login" else 40)
        got = b"fc-secret" in b"".join(cloud.asked)
        check(f"keys: a Cloud with {name} {'gets' if wanted else 'never gets'} it", got == wanted and bool(cloud.asked) == wanted, (cloud.greeted, cloud.asked[:1]))


def crowd():
    slow = Site(lambda c, _r: (time.sleep(0.5), c.sendall(page(HELLO))))
    urls = [f"{slow.url}/{i}" for i in range(60)]
    t = time.time()
    r = run("scrape", *urls)
    lines = [json.loads(x) for x in r.stdout.splitlines() if x.strip()]
    flat = [y for x in lines for y in (x if isinstance(x, list) else x.get("data") if isinstance(x.get("data"), list) else [x])]
    check("a crowd: 60 slow pages side by side", r.returncode == 0 and r.stdout.count("hello there") == 60 and time.time() - t < 20, (r.returncode, time.time() - t, len(flat), r.stdout[:200]))


if not shutil.which("openssl"):
    print("skipped: openssl is not here to make certificates")
    sys.exit(0)
authority("ca")
authority("unknown")
certificate("site", "ca", "DNS:localhost")
certificate("numbered", "ca", "IP:127.0.0.1")
certificate("rsa", "ca", "DNS:localhost", key=("rsa:2048",))
certificate("p384", "ca", "DNS:localhost", key=curve("secp384r1"))
certificate("stranger", "unknown", "DNS:localhost")
certificate("other", "ca", "DNS:elsewhere.example")
certificate("past", "ca", "DNS:localhost", dates=("20240101000000Z", "20240201000000Z"))
certificate("early", "ca", "DNS:localhost", dates=("20900101000000Z", "20910101000000Z"))
with concurrent.futures.ThreadPoolExecutor(8) as pool:
    for job in [pool.submit(f) for f in (answers, sizes, certificates, ciphers, meddling, deadlines, crawls, keys, crowd)]:
        job.result()
shutil.rmtree(DIR, ignore_errors=True)
print(f"{sum(results)} of {len(results)}")
sys.exit(0 if all(results) else 1)
