#!/usr/bin/env python3
"""Certificates that --ca-file and NEWSCRAWLER_CA_FILE add to the system's: python3 tests/live/ca_file.py target/release/newscrawler

Needs `openssl` to make them, and the network for one page that the system's own certificates vouch for.
"""
import http.server, os, shutil, ssl, subprocess, sys, threading
from pki import DIR, authority, certificate, path

NEWSCRAWLER = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
ENV = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL")) and k != "SSL_CERT_FILE"} | {"FIRECRAWL_CLOUD": "off"}
results = []


def check(name, ok, got=""):
    results.append(bool(ok))
    print(("ok   " if ok else "FAIL ") + name + ("" if ok else f"\n     got: {str(got)[:400]}"), flush=True)


class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200)
        body = b"<main><p>hello there</p></main>"
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *_):
        pass


class Site(http.server.ThreadingHTTPServer):
    def handle_error(self, *_):
        pass


def site(cert, *sent):
    """A site that shows `cert`, and the certificates `sent` along with it."""
    with open(path(f"{cert}.shown"), "w") as f:
        for name in (cert, *sent):
            f.write(open(path(f"{name}.pem")).read())
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    c.load_cert_chain(path(f"{cert}.shown"), path(f"{cert}.key"))
    s = Site(("127.0.0.1", 0), Page)
    s.socket = c.wrap_socket(s.socket, server_side=True, do_handshake_on_connect=False)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return f"https://127.0.0.1:{s.server_port}/"


def scrape(url, *files, env={}):
    flags = [x for name in files for x in ("--ca-file", path(f"{name}.pem"))]
    return subprocess.run([NEWSCRAWLER, "scrape", url, "--markdown", *flags], capture_output=True, encoding="utf-8", errors="replace", env=ENV | env, timeout=60)


def reads(name, r, words="hello there"):
    check(name, r.returncode == 0 and words in r.stdout, (r.returncode, r.stdout, r.stderr))


def refuses(name, r, words):
    check(name, r.returncode != 0 and "hello" not in r.stdout and words in r.stdout + r.stderr, (r.returncode, r.stdout, r.stderr))


authority("root")
authority("between", signer="root")
authority("unknown")
certificate("site", "between", "IP:127.0.0.1")
certificate("elsewhere", "between", "DNS:elsewhere.example")
certificate("direct", "unknown", "IP:127.0.0.1")

short, whole = site("site"), site("site", "between")
refuses("a site of an unknown authority", scrape(whole), "unknown CA")
reads("the authority in --ca-file", scrape(whole, "root"))
refuses("another authority in --ca-file", scrape(whole, "unknown"), "unknown CA")
refuses("the authority alone, when the site leaves out its intermediate", scrape(short, "root"), "unknown CA")
reads("the intermediate that the site leaves out, in --ca-file", scrape(short, "between"))
reads("the intermediate in NEWSCRAWLER_CA_FILE", scrape(short, env={"NEWSCRAWLER_CA_FILE": path("between.pem")}))
two = {"NEWSCRAWLER_CA_FILE": os.pathsep.join([path("unknown.pem"), path("between.pem")])}
reads("two files in NEWSCRAWLER_CA_FILE: the second", scrape(short, env=two))
reads("two files in NEWSCRAWLER_CA_FILE: the first", scrape(site("direct"), env=two))
reads("--ca-file and NEWSCRAWLER_CA_FILE together", scrape(short, "between", env={"NEWSCRAWLER_CA_FILE": path("unknown.pem")}))
refuses("a site with another name", scrape(site("elsewhere", "between"), "root", "between"), "hostname")
reads("--ca-file added to SSL_CERT_FILE: the site of the one", scrape(short, "between", env={"SSL_CERT_FILE": path("unknown.pem")}))
reads("--ca-file added to SSL_CERT_FILE: the site of the other", scrape(site("direct"), "between", env={"SSL_CERT_FILE": path("unknown.pem")}))
reads("a site that the system's certificates vouch for, with --ca-file", scrape("https://example.com/", "between"), "documentation examples")

shutil.rmtree(DIR, ignore_errors=True)
print(f"{sum(results)} of {len(results)}")
sys.exit(0 if all(results) else 1)
