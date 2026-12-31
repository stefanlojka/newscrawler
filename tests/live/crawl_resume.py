#!/usr/bin/env python3
"""crawl --out and --resume, stopped at any moment and in folders that aren't as expected:
python3 tests/live/crawl_resume.py target/release/newscrawler [--kills 60]

Loopback only. Each case has its own site and folder; cases run in parallel.
"""
import concurrent.futures, http.server, json, os, random, shutil, subprocess, sys, tempfile, threading, time
from crawl_hostile import ENV, NEWSCRAWLER, Site, check, links, results, run

KILLS = int(sys.argv[sys.argv.index("--kills") + 1]) if "--kills" in sys.argv else 60
TMP = tempfile.mkdtemp(prefix="newscrawler-resume-")
WINDOWS = os.name == "nt"
# A crawl that is killed leaves its connections open.
http.server.ThreadingHTTPServer.handle_error = lambda *a: None
# With Python's 5, Windows turns away some of 16 connections at once.
http.server.ThreadingHTTPServer.request_queue_size = 128

def folder():
    """A folder to crawl into, alone in another one, so that what lands beside it is seen."""
    return os.path.join(tempfile.mkdtemp(dir=TMP), "out")
def crawl(s, out, *a, start="/", **k): return run("crawl", s.url + start, "--out", out, *a, **k)
def begin(s, out, *a): return subprocess.Popen([NEWSCRAWLER, "crawl", s.url + "/", "--out", out, *a], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=ENV)
def read(p):
    with open(p, "rb") as f: return f.read()
def write(p, b):
    with open(p, "wb") as f: f.write(b if isinstance(b, bytes) else b.encode())
def files(out): return {n: read(os.path.join(out, n)) for n in sorted(os.listdir(out)) if not n.startswith(".")} if os.path.isdir(out) else {}
def count(out):
    """How many pages are there. It doesn't open them, which on Windows would be in the crawl's way."""
    return len([n for n in os.listdir(out) if not n.startswith(".")]) if os.path.isdir(out) else 0
def hidden(out): return [n for n in sorted(os.listdir(out)) if n.startswith(".")]
def journal(out): return os.path.join(out, next(n for n in hidden(out) if n.endswith(".jsonl")))
def paths(s, out): return {json.loads(b.split(b"\n")[1][5:])[len(s.url):] for b in files(out).values()}
def asked(s):
    """What was fetched, but for the page that is always missing, which each run tries again."""
    return [p for p in s.log if p not in ("/robots.txt", "/sitemap.xml", "/gone")]
def listing(r): return [l.split("\t")[0] for l in r.stdout.splitlines()]
def until(true, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if true(): return True
        time.sleep(0.01)
    return False

def tree(n):
    """Pages found by links alone, each with text of its own, a redirect, and one that is missing."""
    p = {"/": links("/old", "/gone", *[f"/a{i}" for i in range(n)]), "/old": (302, {"Location": "/new"}, ""), "/new": links("/a1", "/late")}
    p |= {f"/a{i}": links(f"/b{i}", "/", f"/b{(i * 7) % n}") + f"<p>Text of a{i}. {'word ' * (i * 13 % 400)}</p>" for i in range(n)}
    return p | {f"/b{i}": f"<p>Text of b{i}</p>" for i in range(n)} | {"/late": "<p>late</p>"}
def with_map(s, pages): return "<urlset>" + "".join(f"<url><loc>{s.url}{p}</loc></url>" for p in pages if p not in ("/new", "/late")) + "<url><loc>" + s.url + "/late</loc></url></urlset>"

def as_they_come():
    go = threading.Event(); pages = {"/": links("/slow", "/a", "/b", "/c"), "/a": "<p>a</p>", "/b": links("/d"), "/c": "<p>c</p>", "/d": "<p>d</p>"}
    s = Site(lambda p: (go.wait(30), "<p>slow</p>")[1] if p == "/slow" else pages.get(p)); out = folder(); p = begin(s, out, "--concurrency", "4")
    came = until(lambda: count(out) == 5) and p.poll() is None; early = files(out); go.set(); p.wait(30)
    check("pages are in the folder while the crawl still runs", came, early)
    check("they are whole, and have the names that they had before once it has ended", p.returncode == 0 and paths(s, out) == {"/slow", *pages} and set(early.values()) < set(files(out).values()) and [n[:4] for n in files(out)] == ["0001", "0002", "0003", "0004", "0005", "0006"], list(files(out)))
    check("only the journal stays beside them", len(hidden(out)) == 1 and hidden(out)[0].endswith(".jsonl"), hidden(out))

def watched():
    """Something opens each new file for a moment, as virus scanners do. On Windows nobody can rename it meanwhile."""
    pages = tree(12); s = Site(lambda p: (time.sleep(0.01), pages.get(p))[1]); out = folder(); p = begin(s, out); held = {}; seen = set()
    while p.poll() is None:
        for n in os.listdir(out) if os.path.isdir(out) else []:
            if n in seen or n.endswith(".jsonl"): continue
            try: held[n] = open(os.path.join(out, n), "rb"), time.time() + 0.3; seen.add(n)
            except OSError: pass
        for n in [n for n, (f, end) in held.items() if time.time() > end]: held.pop(n)[0].close()
        time.sleep(0.002)
    for f, _ in held.values(): f.close()
    check("a program that opens each new file for a moment doesn't end the crawl", p.returncode == 0 and paths(s, out) == set(pages) - {"/old"} and len(hidden(out)) == 1, (p.returncode, len(seen), count(out), hidden(out)))

def kills():
    """A crawl killed at random moments and resumed until it is done has the files of one that ran through."""
    r = random.Random(int(os.environ.get("SEED", "5"))); lock = threading.Lock(); done = {"kills": 0, "crawls": 0, "bad": []}
    def one(seed):
        r = random.Random(seed); pages = tree(r.choice([5, 20, 40])); mapped = r.random() < 0.5; width = r.choice([1, 2, 8, 16]); pace = r.choice([0, 0.001, 0.004])
        def answer(p):
            time.sleep(pace * r.random())
            return with_map(s, pages) if mapped and p == "/sitemap.xml" else pages.get(p)
        s = Site(answer); more = ["--concurrency", str(width), "--limit", "500"]; whole = folder(); t = time.time(); crawl(s, whole, *more); took = time.time() - t
        want = files(whole); texts = sorted(want.values()); out = folder(); stops = 0; bad = []
        for turn in range(200):
            had = paths(s, out); s.log.clear(); p = begin(s, out, *more, *["--resume"] * (turn > 0))
            try: p.wait(r.random() * took * 0.8 if turn < 12 else 60); killed = False
            except subprocess.TimeoutExpired: p.kill(); p.wait(); killed = True
            time.sleep(0.02); again = had & set(asked(s))
            if again: bad.append(f"fetched again: {again}")
            if set(files(out).values()) - set(texts): bad.append("a file is not whole")
            if not killed and p.returncode == 0: break
            if not killed: bad.append(f"exit {p.returncode} in turn {turn}"); break
            stops += 1
        now = files(out)
        # What links lead to is found in the order in which pages land, which only one at a time makes certain.
        if (now != want) if mapped or width == 1 else (sorted(now.values()) != texts): bad.append(f"other files: {len(now)} of {len(want)}")
        if len(hidden(out)) != 1: bad.append(f"left behind: {hidden(out)}")
        s.s.shutdown(); s.s.server_close(); shutil.rmtree(os.path.dirname(out)); shutil.rmtree(os.path.dirname(whole))
        with lock: done["kills"] += stops; done["crawls"] += 1; done["bad"] += [f"seed {seed}, {width} at once, sitemap {mapped}: {b}" for b in bad]
    with concurrent.futures.ThreadPoolExecutor(4) as ex:
        seeds = iter(range(r.randrange(10**6) * 1000, 10**12))
        while done["kills"] < KILLS and not done["bad"]:
            for f in [ex.submit(one, next(seeds)) for _ in range(4)]: f.result()
    check(f"{done['crawls']} crawls killed {done['kills']} times end with the same files, and no page is fetched twice", not done["bad"], done["bad"][:5])

def outage():
    pages = tree(30); down = threading.Event(); n = [0]
    def answer(p):
        n[0] += 1
        if down.is_set() or n[0] > 25: down.set(); return 500, {}, "down"
        return pages.get(p)
    s = Site(answer); out = folder(); a = crawl(s, out); some = paths(s, out); down.clear(); n[0] = -10**6; s.log.clear(); b = crawl(s, out, "--resume")
    check("pages that failed while the site was down are fetched later, and only they", a.returncode == b.returncode == 0 and 0 < len(some) < 60 and paths(s, out) == set(pages) - {"/old"} and not some & set(asked(s)), (a.stderr[-200:], b.stderr[-200:], len(some), len(paths(s, out))))
    check("the listing has all pages, also those of the first run", listing(b) == list(files(out)), b.stdout[:300])
    ready = threading.Event(); s = Site(lambda p: (with_map(s, ["/x", "/y"]) if ready.is_set() else (500, {}, "")) if p == "/sitemap.xml" else {"/": "<p>x</p>", "/x": "<p>x</p>", "/y": "<p>y</p>", "/late": "<p>z</p>"}.get(p))
    out = folder(); crawl(s, out); one = paths(s, out); ready.set(); crawl(s, out, "--resume"); check("pages that only the sitemap has are found once it can be read", one == {"/"} and paths(s, out) == {"/", "/x", "/y", "/late"}, paths(s, out))

def more():
    s = Site(tree(20)); out = folder(); crawl(s, out, "--limit", "7", "--concurrency", "1"); seven = files(out); s.log.clear()
    crawl(s, out, "--limit", "20", "--concurrency", "4", "--delay", "0", "--resume"); now = files(out)
    check("a higher --limit goes on after the lower one, and other speeds are fine", len(seven) == 7 and len(now) == 20 and set(seven.values()) < set(now.values()) and len(asked(s)) == 13, (len(seven), len(now), asked(s)))
    s.log.clear(); r = crawl(s, out, "--limit", "20", "--resume"); check("one that is complete fetches nothing", r.returncode == 0 and asked(s) == [] and files(out) == now, (r, s.log))
    names = list(now); os.remove(os.path.join(out, names[3])); s.log.clear(); crawl(s, out, "--limit", "20", "--resume"); check("a page whose file was deleted comes back", files(out) == now and len(asked(s)) == 1, (asked(s), list(files(out))))
    r = crawl(s, folder(), "--resume"); check("--resume in a new folder starts a crawl, and says so", r.returncode == 0 and "starts from the beginning" in r.stderr, r.stderr)
    r = run("crawl", s.url + "/", "--resume"); check("--resume without --out is refused", r.returncode == 2 and "--out" in r.stderr, r)

def another():
    s = Site({**tree(5), "/docs/": links("/docs/a", "/docs/b"), "/docs/a": "<p>a</p>", "/docs/b": "<p>b</p>"}); out = folder(); f = ["--exclude", "/b3", "--include", "/", "--exclude", "/b2", "--max-depth", "5"]; crawl(s, out, *f, "--header", "X-Key: hidden-value"); had = files(out); j = read(journal(out)); s.log.clear()
    bad = {"other filters": crawl(s, out, "--exclude", "/b3", "--resume"), "no filters": crawl(s, out, "--resume"), "another depth": crawl(s, out, *f[:-1], "6", "--resume"), "another address": crawl(s, out, *f, "--resume", start="/docs/"), "another site": run("crawl", "http://localhost:1/", "--out", out, "--resume")}
    for name, r in bad.items(): check(f"--resume with {name} is refused before anything is fetched", r.returncode == 2 and s.log == [] and "--resume" in r.stderr and files(out) == had and read(journal(out)) == j, r)
    r = crawl(s, out, *f[4:], *f[2:4], *f[:2], "--resume"); check("the same filters in another order go on", r.returncode == 0 and files(out) == had, r)
    check("the journal has no header, which may be a secret", b"hidden-value" not in j and b"X-Key" not in j, j[:300])

def damaged():
    r = random.Random(9); pages = tree(6); s = Site(lambda p: with_map(s, pages) if p == "/sitemap.xml" else pages.get(p)); out = folder(); crawl(s, out, "--concurrency", "1"); want = files(out); name = os.path.basename(journal(out)); good = read(journal(out)); bad = []; ends = {0: 0, 1: 0, 2: 0}
    def mutate(b):
        b = bytearray(b)
        for _ in range(r.randint(1, 5)):
            i = r.randrange(len(b)); k = r.randrange(6)
            if k == 0: b[i] = r.randrange(256)
            elif k == 1: del b[i:i + r.randint(1, 60)]
            elif k == 2: b[i:i] = r.choice([b"\0" * 40, b"\n", b'"', b"{", b"../", b"9" * 25, b"\xff", b"\xc3", b"\\u0000", b"-", b'{"page":0,"url":"https://e.com/../../x","title":"","number":1}\n'])
            elif k == 3: b[i:i] = b[i:i + 200]
            elif k == 4: b = b[:i + 1]
            else: j = r.randrange(len(b)); b[i:i + 40], b[j:j + 40] = b[j:j + 40], b[i:i + 40]
        return bytes(b)
    odd = [b"", b"\n", b"\0" * 5000, b"[" * 1_000_000, good.split(b"\n")[0] + b"\n" + b'{"found":' * 200_000 + b"\n", good.replace(b"\n", b"\r\n"), good + good, good[:-1], b"\xef\xbb\xbf" + good, good.replace(b'"number":', b'"number":1'), good.replace(b"/a1", b"/../../../../a1"), good.split(b"\n")[0] + b"\n" + b"{}\n" * 50]
    def one(b):
        o = folder(); shutil.copytree(out, o); write(os.path.join(o, name), b); x = crawl(s, o, "--resume", "--concurrency", "4"); now = files(o)
        ends[x.returncode] = ends.get(x.returncode, 0) + 1
        if x.returncode not in (0, 2) or os.listdir(os.path.dirname(o)) != ["out"] or set(now.values()) - set(want.values()) or (x.returncode == 0 and paths(s, o) != paths(s, out)): bad.append((x.returncode, x.stderr[-300:], sorted(paths(s, out) - paths(s, o)), b[:2000]))
        shutil.rmtree(os.path.dirname(o))
    with concurrent.futures.ThreadPoolExecutor(6) as ex: list(ex.map(one, odd + [mutate(good) for _ in range(150)]))
    check(f"{sum(ends.values())} damaged journals: no crash, no hang, no file elsewhere, and every page or an error", not bad and ends[0] > 50, (ends, len(bad), bad[:2]))

def odd_folders():
    pages = tree(4); s = Site(pages); clean = folder(); crawl(s, clean, "--concurrency", "1"); want = files(clean); name = os.path.basename(journal(clean)); stem = name[:-6]
    def case(what, put, resume, new=0):
        """`put` places something; a new crawl has to work around it and --resume has to end with `resume`."""
        for flag, code in ([], new), (["--resume"], resume):
            out = folder(); os.mkdir(out); mine = os.path.join(os.path.dirname(out), "mine.txt"); write(mine, "my notes\n" * 9)
            try: put(out, mine)
            except (OSError, NotImplementedError): return
            x = crawl(s, out, "--concurrency", "1", *flag)
            check(f"{what}{', --resume' if flag else ''}: nothing outside the folder changes", x.returncode == code and os.path.exists(mine) and read(mine) == b"my notes\n" * 9 and sorted(os.listdir(os.path.dirname(out))) == ["mine.txt", "out"] and (code != 0 or files(out) == want), (x, list(files(out))))
    at = lambda n: lambda out, mine: os.symlink(mine, os.path.join(out, n))
    case("the journal is a link", at(name), 1); case("the journal is a hard link", lambda out, mine: os.link(mine, os.path.join(out, name)), 1)
    case("the journal is a link to nothing", lambda out, mine: os.symlink(mine + "x", os.path.join(out, name)), 1)
    case("the journal is a folder", lambda out, mine: os.mkdir(os.path.join(out, name)), 1)
    if not WINDOWS: case("the journal is a pipe", lambda out, mine: os.mkfifo(os.path.join(out, name)), 1)
    case("a page that waits is a link", at(stem + "-1.md"), 0); case("a page is a link", at(list(want)[1]), 0); case("a page is a link to nothing", lambda out, mine: os.symlink(mine + "x", os.path.join(out, list(want)[1])), 0)
    out = folder(); shutil.copytree(clean, out); first = os.path.join(out, list(want)[0]); mine = os.path.join(os.path.dirname(out), "mine.txt"); shutil.move(first, mine)
    try: os.symlink(mine, first)
    except (OSError, NotImplementedError): return
    crawl(s, out, "--resume"); check("a page that became a link is fetched again, and the link is replaced", not os.path.islink(first) and files(out) == want, list(files(out)))
    out = folder(); os.makedirs(os.path.join(out, list(want)[2])); x = crawl(s, out); check("a folder with the name of a page ends the crawl with an error", x.returncode == 1 and list(want)[2] in x.stderr, x)
    os.rmdir(os.path.join(out, list(want)[2])); x = crawl(s, out, "--resume"); check("and once it is gone, --resume goes on", x.returncode == 0 and sorted(files(out).values()) == sorted(want.values()), x)
    out = folder(); write(out, "a file"); x = crawl(s, out); check("a file with the name of the folder is an error", x.returncode == 1 and read(out) == b"a file" and out in x.stderr, x)

def names():
    long = "/" + "d" * 130; pages = {"/": links(long + "/1", long + "/2", "/x/y", "/x_y", "/X/Y", "/x$y"), **{long + f"/{i}": f"<p>long {i}</p>" for i in (1, 2)}, "/x/y": "<p>1</p>", "/x_y": "<p>2</p>", "/X/Y": "<p>3</p>", "/x$y": "<p>4</p>", long + "/": "<p>dir</p>"}
    s = Site(pages); out = folder(); x = crawl(s, out); check("addresses with the same file name but for its number keep apart", x.returncode == 0 and len(files(out)) == 7 and len(set(files(out).values())) == 7, list(files(out)))
    out = folder(); crawl(s, out, start=long + "/1"); had = files(out); x = crawl(s, out, "--resume", start=long + "/2"); check("a crawl whose journal has the same name is another one", x.returncode == 2 and files(out) == had, x)
    s = Site(tree(9)); out = folder(); os.mkdir(out)
    for i in range(1, 60): write(os.path.join(out, f"{i:04}-127.0.0.1_{s.url.rsplit(':')[-1]}_a{i % 9}.md"), "old")
    write(os.path.join(out, "notes.txt"), "mine"); x = crawl(s, out); now = files(out)
    check("a folder with an earlier crawl gets the new pages, and keeps the rest", x.returncode == 0 and all(now[n] != b"old" for n in listing(x)) and now["notes.txt"] == b"mine", x)

def logins():
    """An address with a login is refused, and one that a page or a sitemap has is followed without it."""
    pages = {}; s = Site(pages); at = s.url.replace("://", "://user:secret@")
    for typed in (at + "/", at[7:] + "/", s.url.replace("://", "://user:sec/ret@") + "/"):
        for cmd in ("crawl", "map", "scrape"):
            out = folder(); x = run(cmd, typed, *["--out", out] * (cmd == "crawl"))
            check(f"{cmd} refuses {typed.replace(s.url[7:], 'HOST')} before it asks for anything", x.returncode == 1 and "Authorization header" in x.stdout + x.stderr and not any(w in x.stdout + x.stderr for w in ("secret", "sec/ret")) and s.log == [] and not os.path.exists(out), x)
    pages |= {"/": links("/a", at + "/b", "/old"), "/a": "<p>a</p>", "/b": "<p>b</p>", "/old": (302, {"Location": at + "/new"}, ""), "/map": "<p>map</p>", "/sitemap.xml": f"<urlset><url><loc>{at}/map</loc></url></urlset>"}
    out = folder(); x = crawl(s, out)
    check("a login in a link, a sitemap or a redirect gets into no file name and not into the journal", x.returncode == 0 and paths(s, out) == {"/", "/a", "/b", "/map"} and "secret" not in x.stdout + x.stderr + "".join(os.listdir(out)) and b"secret" not in read(journal(out)) and "/new" not in s.log, (x, s.log))
    s.log.clear(); x = crawl(s, out, "--resume"); check("and --resume tries only that redirect again", x.returncode == 0 and asked(s) == ["/old"] and b"secret" not in read(journal(out)), (x, s.log))

def together():
    slow = lambda t: lambda p: (time.sleep(0.02), t.get(p))[1]
    a, b = Site(slow(tree(12))), Site(slow(tree(15))); out = folder(); p, q = begin(a, out), begin(b, out); p.wait(60); q.wait(60); mine = lambda s: {f for f in files(out).values() if s.url.encode() in f.split(b"\n")[1]}
    check("two sites crawled into one folder at once", p.returncode == q.returncode == 0 and len(mine(a)) == 27 and len(mine(b)) == 33 and len(hidden(out)) == 2, (len(mine(a)), len(mine(b)), hidden(out)))
    for s in (a, b): s.log.clear(); x = crawl(s, out, "--resume"); check("each goes on by itself", x.returncode == 0 and asked(s) == [] and "/gone" in s.log, (x, s.log))
    go = threading.Event(); pages = {**tree(12), "/": links("/slow", *[f"/a{i}" for i in range(12)])}; s = Site(lambda q: (go.wait(60), "<p>slow</p>")[1] if q == "/slow" and not go.is_set() else pages.get(q, "<p>slow</p>" if q == "/slow" else None))
    out = folder(); p = begin(s, out); until(lambda: count(out) > 2); x = crawl(s, out, "--resume")
    check("while a crawl runs, --resume in its folder is refused", x.returncode == 1 and "Another crawl" in x.stderr, x)
    q = begin(s, out); time.sleep(3); both = p.poll() is None and q.poll() is None; go.set(); p.wait(60); q.wait(60); texts = [f.split(b"\n")[1] for f in files(out).values()]
    check("the same site twice at once works as before", both and p.returncode == q.returncode == 0 and len(set(texts)) == 26 and len(hidden(out)) == 1, (both, p.returncode, q.returncode, len(set(texts)), hidden(out)))
    s.log.clear(); x = crawl(s, out, "--resume"); check("and the first of them can be gone on with, and fetches nothing again", x.returncode == 0 and asked(s) == [], (s.log, x))

if __name__ == "__main__":
    try:
        with concurrent.futures.ThreadPoolExecutor(4) as ex:
            for f in [ex.submit(j) for j in (as_they_come, watched, outage, more, another, damaged, odd_folders, names, logins, together, kills)]:
                try: f.result()
                except Exception as e: check("case finished", False, repr(e))
    finally: shutil.rmtree(TMP, ignore_errors=True)
    print(f"{sum(results)}/{len(results)} passed"); sys.exit(0 if all(results) else 1)
