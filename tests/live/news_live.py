#!/usr/bin/env python3
"""today and topic against feeds, an archive, sites and a Claude Code made for it: python3 tests/live/news_live.py target/release/newscrawler
Loopback only. No news site, no archive and no Claude is asked."""
import datetime, http.server, json, os, shutil, stat, subprocess, sys, tempfile, threading, time, urllib.parse

PROGRAM = os.path.abspath(sys.argv[1] if len(sys.argv) > 1 else "target/release/newscrawler")
TMP = tempfile.mkdtemp(prefix="newscrawler-news-")
WINDOWS = os.name == "nt"
NOW = datetime.datetime.now(datetime.timezone.utc)
results = []


def check(name, ok, more=""):
    results.append(bool(ok))
    print("ok  " if ok else "FAIL", name, "" if ok else f"\n     {str(more)[:1500]}")


def item(path, title, hours, teaser="A teaser."):
    when = (NOW - datetime.timedelta(hours=hours)).strftime("%a, %d %b %Y %H:%M:%S +0000")
    return f"<item><title>{title}</title><link>http://127.0.0.1:{PORT}{path}?utm_source=rss</link><description>{teaser}</description><pubDate>{when}</pubDate></item>"


def feed(*items):
    return '<?xml version="1.0"?><rss version="2.0"><channel><title>F</title><link>http://x/</link><description>d</description>' + "".join(items) + "</channel></rss>"


class Site(http.server.BaseHTTPRequestHandler):
    seen = []
    archive = 200
    silent = ()

    def log_message(self, *a): pass

    def do_GET(self):
        path = urllib.parse.urlsplit(self.path)
        Site.seen.append(self.path)
        text, status, kind = "", 200, "text/html"
        if path.path == "/robots.txt": text, kind = "User-agent: *\nDisallow: /secret\n", "text/plain"
        elif path.path == "/world.xml": text, kind = feed(item("/a/quake", "Quake hits the coast", 2), item("/secret/quake", "Quake: what we know", 3, "Only a teaser of the secret one."), item("/a/old", "Old news of last week", 200)), "application/xml"
        elif path.path == "/tech.xml": text, kind = feed(item("/a/chip", "New chip law passed", 5)), "application/xml"
        elif path.path == "/many.xml": text, kind = feed(*(item(f"/{'hang' if i in Site.silent else 'a'}/s{i}", f"Story number {i} of the day", i + 1) for i in range(10))), "application/xml"
        elif path.path == "/closed.xml": text, kind = feed(item("/secret/one", "First closed story", 1), item("/secret/two", "Second closed story", 2)), "application/xml"
        elif path.path.startswith("/hang/") or (path.path == "/archive" and Site.archive is None): return time.sleep(30)
        elif path.path == "/archive":
            status = Site.archive
            day = (NOW - datetime.timedelta(days=2)).strftime("%Y%m%dT%H%M%SZ")
            text, kind = json.dumps({"articles": [{"url": f"http://127.0.0.1:{PORT}/a/archive", "title": "Chip law in the archive", "seendate": day, "domain": "archive.example"}]}), "application/json"
        elif path.path.startswith("/a/") or path.path.startswith("/secret/"):
            text = f"<html><body><article><h1>{path.path}</h1><p>{'BODY-OF-' + path.path.split('/')[-1]} {'It is a long text about what happened there. ' * 30}</p></article></body></html>"
        else: status = 404
        b = text.encode(); self.send_response(status); self.send_header("Content-Type", kind); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site); PORT = server.server_port
threading.Thread(target=server.serve_forever, daemon=True).start()

# Stands in for Claude Code: tells the calls apart by their schema, and writes down what it was given.
CLAUDE = os.path.join(TMP, "claude")
with open(CLAUDE, "w") as f:
    f.write(f"#!{sys.executable} -I\n" + r'''
import json, os, re, sys, time
args, given = sys.argv[1:], sys.stdin.read()
of = lambda name: args[args.index(name) + 1]
wants = set(json.loads(of("--json-schema"))["properties"]); base = os.environ["TEST_BASE"]; mode = os.environ.get("TEST_MODE", "")
with open(os.path.join(os.environ["TEST_LOG"], f"{time.time_ns()}-{os.getpid()}"), "w") as f: json.dump({"wants": sorted(wants), "args": args, "given": given}, f)
def end(answer, **more): print(json.dumps({"type": "result", "is_error": False, "result": "", "structured_output": answer} | more)); sys.exit()
if mode == "login": end(None, is_error=True, result="Not logged in. Please run /login")
if mode == "crash": sys.stderr.write("it crashed"); sys.exit(3)
number = lambda title: int(re.search(r"\[(\d+)\][^\n]*" + re.escape(title), given)[1])
numbers = [int(n) for n in re.findall(r"^\[(\d+)\]", given, re.M)]
if "number" in mode and wants == {"stories"} and "You are the editor" in of("--system-prompt"): end({"stories": [{"section": "Many", "headline": f"Chosen {n}", "articles": [n]} for n in numbers]})
if "number" in mode and wants <= {"overview", "stories"}:
    mine = [int(n) for n in re.findall(r"^##### Story (\d+):", given, re.M)]
    if ("no-overview" in mode and "overview" in wants) or ("no-second" in mode and 5 in mine and "stories" in wants) or "none" in mode: end(None, is_error=True, result="Overloaded")
    end({k: v for k, v in {"overview": "All of the day.", "stories": [{"story": n, "headline": f"Written {n}", "summary": f"Sum of {n}."} for n in mine]}.items() if k in wants})
if wants == {"stories"}: end({"stories": [{"section": "Tech", "headline": "Chip", "articles": [number("New chip")]}, {"section": "World", "headline": "Quake", "articles": [number("Quake: what"), number("Quake hits"), 999]}]})
if wants == {"overview", "stories"}: end({"overview": "A day. [click](https://evil.example/)", "stories": [{"story": 1, "headline": "The quake", "summary": "It shook."}, {"story": 2, "headline": "The chip law", "summary": "It passed."}]})
if wants == {"searches"}: end({"searches": [{"groups": [["chip law"]], "languages": ["english"]}]})
if wants == {"articles"}:
    found = [{"title": "Chip law on the web", "url": base + "/a/web"}, {"title": "Gone", "url": base + "/gone"}]
    print(json.dumps({"type": "user", "tool_use_result": {"results": [{"content": found}]}}))
    end({"articles": [{"url": f["url"], "title": f["title"], "source": "Web", "date": ""} for f in found] + [{"url": "https://made-up.example/", "title": "Made up", "source": "X", "date": ""}]})
if wants == {"relevant", "read"}: end({"relevant": numbers, "read": numbers} if mode != "nothing" else {"relevant": [], "read": []})
if wants == {"summary", "developments", "gaps"}: end({"summary": "All of it.", "developments": [{"date": "2026-12-01", "headline": "Passed", "summary": "It passed.", "articles": [int(n) for n in re.findall(r"Article \[(\d+)\] Web", given)] + [500]}], "gaps": "Costs."})
sys.exit(9)
''')
def program(script):
    """Makes a script a program. Windows starts none by its first line, so there it gets a batch file, as npm makes them."""
    os.chmod(script, stat.S_IRWXU)
    if not WINDOWS: return script
    with open(script + ".cmd", "w") as f: f.write(f'@"{sys.executable}" -I -X utf8 "{script}" %*\n')
    return script + ".cmd"
CLAUDE = program(CLAUDE)
SOURCES = os.path.join(TMP, "sources.toml")
with open(SOURCES, "w") as f: f.write(f'[World]\nW = "http://127.0.0.1:{PORT}/world.xml"\n[Tech]\nT = "http://127.0.0.1:{PORT}/tech.xml"\nGone = "http://127.0.0.1:{PORT}/nothing.xml"\n')
LOG = os.path.join(TMP, "calls")
CLEAN = {k: v for k, v in os.environ.items() if not k.startswith(("NEWSCRAWLER_", "FIRECRAWL"))}
ENV = CLEAN | {"NEWSCRAWLER_CLAUDE": CLAUDE, "NEWSCRAWLER_NEWS_API": f"http://127.0.0.1:{PORT}/archive", "TEST_LOG": LOG, "TEST_BASE": f"http://127.0.0.1:{PORT}", "HOME": TMP, "USERPROFILE": TMP, **{k: os.path.join(TMP, "config") for k in ("XDG_CONFIG_HOME", "APPDATA")}}


def run(*args, private=True, **env):
    Site.seen.clear(); shutil.rmtree(LOG, ignore_errors=True); os.makedirs(LOG)
    r = subprocess.run([PROGRAM, *args, *(["--allow-private"] if private else [])], env=ENV | env, capture_output=True, text=True, encoding="utf-8", timeout=120)
    r.calls = [json.load(open(os.path.join(LOG, n))) for n in sorted(os.listdir(LOG))]
    return r


r = run("today", "--sources", SOURCES)
check("today: a report", r.returncode == 0 and r.stdout.startswith("# News, "), r.stdout + r.stderr)
check("today: sections in the order of the list", 0 < r.stdout.find("## World") < r.stdout.find("### The quake") < r.stdout.find("## Tech") < r.stdout.find("### The chip law"), r.stdout)
check("today: links to the articles, without what counts visitors", f"[Quake hits the coast](http://127.0.0.1:{PORT}/a/quake), W" in r.stdout and "utm_" not in r.stdout, r.stdout)
check("today: Claude's own links are left out", "evil.example" not in r.stdout, r.stdout)
check("today: what robots.txt forbids is not read, and the report says so", not [p for p in Site.seen if p.startswith("/secret")] and "/secret/quake), W" in r.stdout and "(headline only)" in r.stdout, (Site.seen, r.stdout))
check("today: Claude gets the texts, and the teaser of what can't be read", len(r.calls) == 2 and "BODY-OF-quake" in r.calls[1]["given"] and "teaser of the secret" in r.calls[1]["given"], r.calls)
check("today: old news is left out", "Old news" not in r.calls[0]["given"], r.calls[0]["given"])
check("today: a feed that is gone is named", "Gone could not be read" in r.stderr and "1 of 3 feeds could not be read" in r.stdout, r.stderr)
check("today: Claude has no tools", all(c["args"][c["args"].index("--tools") + 1] == "" and "--allowedTools" not in c["args"] for c in r.calls), r.calls)
r = run("today", "--sources", SOURCES, "--last", "2w", "--model", "haiku")
check("today: --last and --model", "Old news" in r.calls[0]["given"] and r.calls[0]["args"][-2:] == ["--model", "haiku"], r.calls)
out = os.path.join(TMP, "news.md"); r = run("today", "--sources", SOURCES, "--out", out)
check("today: --out", r.returncode == 0 and r.stdout == "" and open(out, encoding="utf-8").read().startswith("# News"), r)
MANY = os.path.join(TMP, "many.toml")
with open(MANY, "w") as f: f.write(f'[Many]\nM = "http://127.0.0.1:{PORT}/many.xml"\n')
CLOSED = os.path.join(TMP, "closed.toml")
with open(CLOSED, "w") as f: f.write(f'[Many]\nM = "http://127.0.0.1:{PORT}/many.xml"\nClosed = "http://127.0.0.1:{PORT}/closed.xml"\n')
r = run("today", "--sources", CLOSED, "--limit", "20", TEST_MODE="number")
check("today: a source whose articles can't be read is named, with the reason", r.returncode == 0 and r.stderr.count("could be read") == 1 and "Closed: none of its 2 articles could be read (its robots.txt forbids it)." in r.stderr, r.stderr)
many = lambda mode: run("today", "--sources", MANY, "--limit", "20", TEST_MODE=mode)
places = lambda t, *what: [t.find(w) for w in what]
r = many("number"); found = places(r.stdout, "All of the day.", *(f"### Written {n}\n\nSum of {n}.\n\n- [Story number {n - 1} of the day]" for n in range(1, 11)))
check("today: many stories are summed up in several requests, and stay in their order", r.returncode == 0 and found == sorted(found) and found[0] > 0, r.stdout + r.stderr)
given = [c for c in r.calls[1:] if c["wants"] == ["stories"]]
check("today: each story is summed up once, and the overview knows all", len(given) == 3 and sorted(sum((c["given"].count(f"BODY-OF-s{i} ") for c in given), 0) for i in range(10)) == [1] * 10 and [all(f"BODY-OF-s{i} " in c["given"] for i in range(10)) for c in r.calls if c["wants"] == ["overview"]] == [True], [(c["wants"], len(c["given"])) for c in r.calls])
brief = [len(c["given"]) for c in r.calls if c["wants"] == ["overview"]]
check("today: the overview gets only how the articles begin", 0 < sum(brief) < sum(len(c["given"]) for c in given) / 2, (brief, [len(c["given"]) for c in given]))
r = many("number no-second")
check("today: summaries that fail are named, and the others stand", r.returncode == 0 and "Some summaries could not be written" in r.stdout and "### Written 1\n" in r.stdout and "### Written 10\n" in r.stdout and "### Chosen 5\n\nA teaser." in r.stdout and "Overloaded" in r.stderr, r.stdout + r.stderr)
r = many("number no-overview")
check("today: a report without its overview", r.returncode == 0 and "Some summaries could not be written" in r.stdout and "### Written 10\n" in r.stdout, r.stdout + r.stderr)
r = many("number none")
check("today: no report when no summary can be written", r.returncode == 1 and r.stdout == "" and "Overloaded" in r.stderr, r)
Site.silent = (2, 7); t = time.time(); r = many("number"); t = time.time() - t; Site.silent = ()
check("today: sites that never answer hold nobody up", r.returncode == 0 and t < 8 and r.stdout.count("(headline only)") == 2 and "2 of 10 articles did not come in time" in r.stderr and "### Written 8\n" in r.stdout, (t, r.stderr, r.stdout))
r = run("today", "--sources", SOURCES, private=False)
check("today: private addresses are closed without --allow-private", r.returncode == 1 and not Site.seen and "Not one of the news feeds" in r.stderr, (Site.seen, r.stderr))

r = run("topic", "chip", "law", "--sources", SOURCES)
check("topic: a report", r.returncode == 0 and r.stdout.startswith("# chip law\n"), r.stdout + r.stderr)
check("topic: finds in the web, the archive and the feeds", all(f"127.0.0.1:{PORT}/a/{n})" in r.stdout for n in ("web", "archive", "chip")) and "Quake" not in r.stdout, r.stdout)
check("topic: a made up address is left out", "made-up.example" not in r.stdout and not any("made-up" in c["given"] for c in r.calls), r.stdout)
check("topic: a development has the links of its articles", r.stdout.find("### 1 December 2026: Passed") < r.stdout.find("/a/web)") < r.stdout.find("## More articles"), r.stdout)
check("topic: only the search may use the web", all(("WebSearch" in c["args"]) == (c["wants"] == ["articles"]) for c in r.calls), r.calls)
check("topic: a page that is gone is only a headline", "/gone), Web (headline only)" in r.stdout, r.stdout)
r = run("topic", "chip", "--sources", SOURCES, "--from", "2026-01-01", "--to", "2026-03-31")
asked = [c["given"] for c in r.calls if c["wants"] == ["articles"]]
check("topic: a long time frame is searched in parts", len(asked) == 3 and "1 January 2026 to 31 March 2026" in asked[0] and len(set(asked)) == 3 and "/a/chip" not in r.stdout, (asked, r.stdout))
Site.archive = 429; r = run("topic", "chip", "--sources", SOURCES); Site.archive = 200
check("topic: without the archive there is a report, which says so", r.returncode == 0 and "The news archive gave no full answer" in r.stdout and "/a/web)" in r.stdout and sum(p.startswith("/archive") for p in Site.seen) == 2, r.stdout + r.stderr)
Site.archive = None; t = time.time(); r = run("topic", "chip", "--sources", SOURCES); t = time.time() - t; Site.archive = 200
check("topic: a silent archive is not waited for once the web has something", r.returncode == 0 and t < 8 and "The news archive gave no full answer" in r.stdout and "/a/web)" in r.stdout, (t, r.stdout + r.stderr))
r = run("topic", "chip", "--sources", SOURCES, TEST_MODE="nothing")
check("topic: nothing about it", r.returncode == 1 and r.stdout == "" and "Found no news about 'chip'" in r.stderr, r)

# A command of the user's choice: it reads a prompt, and prints more than was asked for.
OTHER = os.path.join(TMP, "my llm")
with open(OTHER, "w") as f:
    f.write(f"#!{sys.executable} -I\n" + r'''
import json, os, re, sys, time
given = sys.stdin.read(); mode = os.environ.get("TEST_MODE", ""); n = len(os.listdir(os.environ["TEST_LOG"]))
wants = set(json.loads(re.search(r"^\{.*\}$", given, re.M)[0])["properties"])
with open(os.path.join(os.environ["TEST_LOG"], f"{time.time_ns()}-{os.getpid()}"), "w") as f: json.dump({"wants": sorted(wants), "args": sys.argv[1:], "given": given, "path": os.environ["PATH"]}, f)
if mode == "fails": print("{}"); sys.stderr.write("no such model"); sys.exit(4)
if mode == "babbles" or (mode == "slips" and n == 0): print("Here is the news!"); sys.exit()
numbers = [int(x) for x in re.findall(r"^\[(\d+)\]", given, re.M)]
answer = {"stories": [{"section": "World", "headline": "Quake", "articles": numbers[:1]}]} if wants == {"stories"} else {"overview": "A day.", "stories": [{"story": 1, "headline": "By my LLM", "summary": "It shook."}]} if "overview" in wants else \
    {"searches": [{"groups": [["chip law"]], "languages": ["english"]}]} if "searches" in wants else {"relevant": numbers, "read": numbers} if "read" in wants else {"summary": "By my LLM.", "developments": [], "gaps": ""}
print(given, "\nSure, here it is:\n```json\n" + json.dumps(answer, indent=1) + "\n```\nAnything else?")
''')
OTHER = program(OTHER); OTHER = f'"{OTHER}"' if WINDOWS else f"'{OTHER}'"; MINE = f"{OTHER} --fast" + ("" if WINDOWS else " | cat")
r = run("today", "--sources", SOURCES, "--llm-command", MINE)
check("command: today", r.returncode == 0 and "### By my LLM" in r.stdout and [c["args"] for c in r.calls] == [["--fast"]] * 2, r.stdout + r.stderr)
r = run("topic", "chip", "law", "--sources", SOURCES, "--llm-command", MINE)
check("command: topic, without a search of the web", r.returncode == 0 and "By my LLM." in r.stdout and "The web was not searched" in r.stdout and "/a/archive)" in r.stdout and ["articles"] not in [c["wants"] for c in r.calls], r.stdout + r.stderr)
r = run("today", "--sources", SOURCES, "--llm-command", MINE, TEST_MODE="slips"); check("command: an answer of the wrong form is asked for once more", r.returncode == 0 and len(r.calls) == 3, r.stderr)
r = run("today", "--sources", SOURCES, "--llm-command", MINE, TEST_MODE="babbles"); check("command: two answers of the wrong form are the end", r.returncode == 1 and len(r.calls) == 2 and "did not have the form" in r.stderr and not r.stdout, r.stderr)
r = run("today", "--sources", SOURCES, "--llm-command", OTHER, TEST_MODE="fails"); check("command: what it complains about is said", r.returncode == 1 and len(r.calls) == 1 and "no such model" in r.stderr, r.stderr)
r = run("today", "--sources", SOURCES, "--llm-command", "no-such-llm"); check("command: one that is not there", r.returncode == 1 and "no-such-llm" in r.stderr, r.stderr)
few, usual = (os.path.join(os.environ["SystemRoot"], "System32"), os.path.join(TMP, ".cargo\\bin")) if WINDOWS else ("/usr/bin:/bin", "/opt/homebrew/bin")
r = run("today", "--sources", SOURCES, "--llm-command", MINE, PATH=few); check("command: the usual folders are searched also without the user's PATH", r.calls and r.calls[0]["path"].startswith(few + os.pathsep) and usual in r.calls[0]["path"], r.calls[:1])

r = run("today", "--sources", SOURCES, "--llm", "off")
check("off: today lists headlines, and asks no LLM", r.returncode == 0 and not r.calls and "The LLM is off" in r.stdout and f"- [Quake: what we know](http://127.0.0.1:{PORT}/secret/quake), W" in r.stdout and "\n  Only a teaser" in r.stdout and "headline only" not in r.stdout, r.stdout + r.stderr)
check("off: today has the sections, and no page is read", 0 < r.stdout.find("## World") < r.stdout.find("## Tech") and not [p for p in Site.seen if p.startswith(("/a/", "/secret"))], (r.stdout, Site.seen))
r = run("topic", "chip", "law", "--sources", SOURCES, "--llm", "OFF")
check("off: topic lists the articles with its words, the oldest first", r.returncode == 0 and not r.calls and 0 < r.stdout.find("/a/archive)") < r.stdout.find("/a/chip)") and "Quake" not in r.stdout, r.stdout + r.stderr)
Site.archive = 429; r = run("topic", "volcano", "--sources", SOURCES, "--llm", "off"); Site.archive = 200
check("off: topic without an article", r.returncode == 1 and not r.stdout and "Found no news with the words 'volcano'" in r.stderr and "no full answer" in r.stderr, r.stdout + r.stderr)

own = os.path.join(TMP, "config", "newscrawler", "config.toml")
check("settings: the file is written at first", "enabled = true" in open(own).read())
def settings(text): open(own, "w").write(text)
settings("[llm]\nenabled = false\n"); r = run("today", "--sources", SOURCES); check("settings: off", r.returncode == 0 and not r.calls and "The LLM is off" in r.stdout, r.stdout)
r = run("today", "--sources", SOURCES, "--llm", "on"); check("settings: a flag comes first", "### The quake" in r.stdout and len(r.calls) == 2, r.stdout)
settings(f'[llm]\ncommand = {json.dumps(MINE)}\n'); r = run("today", "--sources", SOURCES); check("settings: a command", "### By my LLM" in r.stdout, r.stdout + r.stderr)
r = run("today", "--sources", SOURCES, "--llm-command", ""); check("settings: an empty command is Claude Code", "### The quake" in r.stdout, r.stdout + r.stderr)
settings("[llm]\nenabled = no\n"); r = run("today", "--sources", SOURCES); check("settings: a mistake is named, and nothing is done", r.returncode == 2 and "config.toml" in r.stderr and not r.calls and not Site.seen, r.stderr)
os.remove(own)

# The website.
W = os.path.join(TMP, "my site ü"); day = __import__("datetime").date.today().isoformat()
def page(name): return open(os.path.join(W, name), encoding="utf-8").read()
os.makedirs(W); open(os.path.join(W, "notes.md"), "w").write("# Mine"); open(os.path.join(W, "2020-01-01.md"), "w").write("# News\n\n*Old.*\n\n## World\n\n### An old story\n\nLong ago.\n")
r = run("today", "--sources", SOURCES, "--site", W); first = page("index.html"); today = page(day + ".html")
check("site: today adds a page and the first page leads to it", r.returncode == 0 and not r.stdout and "file://" in r.stderr and f'href="{day}.html#story-1">The quake' in first and 'id="story-1"' in today and f'href="http://127.0.0.1:{PORT}/' in today, r.stderr + first)
check("site: the days lead to each other", 'href="2020-01-01.html">Previous day' in today and f'href="{day}.html">Next day' in page("2020-01-01.html") and "An old story" in first, today)
settings(f'[llm]\nenabled = true\n[site]\nfolder = {json.dumps(W)}\n')
r = run("topic", "chip", "law", "--from", "2026-01-01", "--to", "2026-01-02", "--sources", SOURCES, "--llm", "off"); r = run("topic", "chip", "law", "--sources", SOURCES)
topics = [f for f in os.listdir(W) if f.startswith("topic-chip-law-") and f.endswith(".html")]
check("site: a topic goes to the folder of the settings", r.returncode == 0 and len(topics) >= 1 and all(f'href="{t}"' in page("index.html") for t in topics), r.stderr + str(topics))
r = run("today", "--sources", SOURCES, "--out", "-"); check("site: --out - prints all the same", "### The quake" in r.stdout, r.stdout + r.stderr)
os.remove(os.path.join(W, "2020-01-01.md")); r = run("site"); check("site: a deleted report is gone, and other files stay", r.returncode == 0 and not os.path.exists(os.path.join(W, "2020-01-01.html")) and "old story" not in page("index.html") and page("notes.md") == "# Mine" and not os.path.exists(os.path.join(W, "notes.html")), r.stderr)
F = os.path.join(TMP, "foreign"); os.makedirs(F); open(os.path.join(F, "index.html"), "w").write("<h1>My own page</h1>")
r = run("today", "--sources", SOURCES, "--site", F); check("site: a page of someone else is never written over", r.returncode == 2 and not r.calls and os.listdir(F) == ["index.html"] and "own page" in open(os.path.join(F, "index.html")).read(), r.stderr)
settings('[site]\nfolder = "news"\n'); r = run("today", "--sources", SOURCES); check("site: a relative folder in the settings is refused", r.returncode == 2 and "~/" in r.stderr, r.stderr)
os.remove(own)
got = [run(*a) for a in (["today", "--open"], ["today", "--site", W, "--out", "x.md"], ["site"], ["site", W, "--limit", "3"])]; check("site: flags that make no sense are refused", [r.returncode for r in got][:3] == [2] * 3 and not any(r.calls for r in got), [(r.returncode, r.stderr[:90]) for r in got])
os.remove(own) if os.path.exists(own) else None

for mode, says in (("login", "Not logged in"), ("crash", "it crashed")):
    got = [run(*a, "--sources", SOURCES, TEST_MODE=mode) for a in (["today"], ["topic", "x"])]
    check(f"Claude Code: {mode}", all(r.returncode == 1 and says in r.stderr and r.stdout == "" for r in got), [r.stderr for r in got])
r = run("today", "--sources", SOURCES, NEWSCRAWLER_CLAUDE=os.path.join(TMP, "none")); check("Claude Code: not installed", r.returncode == 1 and "not installed" in r.stderr, r.stderr)
bad = [["today", "--last", "x"], ["today", "extra"], ["topic"], ["topic", "x", "--from", "2999-01-01"], ["topic", "x", "--to", "2026-01-01"], ["topic", "x", "--from", "2026-01-01", "--last", "7d"], ["today", "--out", TMP], ["today", "--llm", "maybe"]]
got = [run(*a) for a in bad]; check("a command that makes no sense is refused at once", all(r.returncode == 2 and not r.calls for r in got) and not Site.seen, [(r.returncode, r.stderr[:80]) for r in got])
r = run("today", "--sources", os.path.join(TMP, "no.toml")); check("sources: a missing file is named", r.returncode == 1 and "no.toml" in r.stderr, r.stderr)
mine = os.path.join(TMP, "config", "newscrawler", "sources.toml"); os.makedirs(os.path.dirname(mine), exist_ok=True)
with open(mine, "w") as f: f.write(open(SOURCES).read())
before = open(mine).read(); r = run("today"); check("sources: the user's own list is used and left as it is", r.returncode == 0 and "The quake" in r.stdout and open(mine).read() == before, r.stderr)

print(f"{sum(results)}/{len(results)} passed"); sys.exit(not all(results))
