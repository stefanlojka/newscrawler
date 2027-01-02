# newscrawler

A news reader and web crawler for the command line, in Rust.

- **News.** `newscrawler today` sums up the important news of the day, and `newscrawler topic` what happened about a topic in a time frame, with links to every article. The reports can be a website on your own machine.
- **Crawling.** It turns web pages, whole sites and documents into Markdown, serves the Firecrawl v2 API, and gives Firecrawl's tools to AI agents over MCP.

![The first page of the website, with made-up news: the overview of a day, and its headlines in three sections](media/website.png)

The crawler is [firecrawl-blood](https://github.com/firecrawl/firecrawl-blood) 0.6.0, rewritten in Rust and extended by [stefanlojka](https://github.com/stefanlojka) in December 2026. firecrawl-blood is itself a port of [Firecrawl Local](https://github.com/firecrawl/firecrawl/tree/main/apps/local), Firecrawl's own Rust program. If you want the supported one, use that. This is not an official release, and has no connection with Firecrawl.

**What is tested:** every change is tested on macOS, Linux and Windows by GitHub, against sites on the same machine. Real sites have only been tried on macOS. Requests and logins to the real Firecrawl Cloud are untried as well; the tests use a stand-in.

## Install

Download the program for your system from the [latest release](https://github.com/stefanlojka/newscrawler/releases/latest) and unpack it. For a Mac with an Apple chip, in the terminal:

```sh
curl -L https://github.com/stefanlojka/newscrawler/releases/latest/download/newscrawler-aarch64-apple-darwin.tar.gz | tar xz
./newscrawler-aarch64-apple-darwin/newscrawler help
```

| System | File |
|---|---|
| Mac, Apple chip | `newscrawler-aarch64-apple-darwin.tar.gz` |
| Mac, Intel | `newscrawler-x86_64-apple-darwin.tar.gz` |
| Linux, x86-64 | `newscrawler-x86_64-unknown-linux-gnu.tar.gz` |
| Linux, ARM | `newscrawler-aarch64-unknown-linux-gnu.tar.gz` |
| Windows | `newscrawler-x86_64-pc-windows-msvc.zip` |

`SHA256SUMS` has their checksums. The programs are not signed, so macOS refuses one that a browser downloaded. The `curl` command above avoids that, and so does Homebrew.

### With Homebrew

On macOS or Linux:

```sh
brew tap stefanlojka/newscrawler https://github.com/stefanlojka/newscrawler
brew install stefanlojka/newscrawler/newscrawler
```

`brew upgrade newscrawler` brings a newer version.

### From the source

You need [Rust](https://rustup.rs) 1.91 or newer and a C compiler (on macOS: `xcode-select --install`).

```sh
cargo install --locked --git https://github.com/stefanlojka/newscrawler
```

Or from a copy of the source:

```sh
git clone https://github.com/stefanlojka/newscrawler
cd newscrawler
cargo build --release      # the program is target/release/newscrawler
```

## News

```sh
newscrawler today                                                # the important news of the last 24 hours
newscrawler topic "EU AI Act" --from 2026-11-01 --to 2026-11-30  # what happened about a topic
newscrawler topic Austrian tax changes --last 7d --out taxes.md  # the last 7 days, into a file
```

Both print a report in English, as Markdown, with links to the articles. They take about half a minute to a minute. An LLM chooses the news and writes the summaries: [Claude Code](https://claude.com/claude-code), which has to be installed and signed in and counts towards your plan or bill there, or [another one](#the-llm).

| Flag | |
|---|---|
| `--last 24h` | The time up to now: `h`, `d`, `w`, `m` (months) or `y`. `today` starts with 24h, `topic` with 7d |
| `--from`, `--to` | Whole days, for `topic` |
| `--limit N` | `today`: stories per section (5). `topic`: articles to read in full (25) |
| `--site FOLDER` | Adds the report to a [website](#the-website) in that folder |
| `--open` | Opens the new page in your browser |
| `--out FILE` | Writes the report into a file, and replaces what was in it. `-` prints it |
| `--sources FILE` | Another list of feeds |
| `--model NAME` | Another Claude model, such as `sonnet` or `haiku` |
| `--llm on\|off` | Turns the LLM on or off for this run |
| `--llm-command COMMAND` | Another LLM for this run; `""` is Claude Code |

- **Sources.** `today` reads the RSS feeds in `~/.config/newscrawler/sources.toml`, which it writes when it first runs. Change the sections and feeds there. `topic` searches the web with Claude Code, those feeds, and [GDELT](https://www.gdeltproject.org), a news archive. GDELT often refuses requests or is slow; the report says when its answer is missing.
- **Links** are those of the articles that were found. An address that Claude writes itself is never one. The summaries are Claude's: follow the links before you rely on them.
- **"headline only"** stands at articles whose text was not used, because of a paywall, a robots.txt that keeps this program out, a site that did not answer in time, or enough others. The BBC keeps programs out, so it is not in the first list.
- **What leaves your machine:** headlines and texts of the articles, and your topic, go to Claude or to the LLM you choose, unless it is off. Your topic, or words for it, also goes to GDELT. Nothing goes to Firecrawl Cloud.

### The website

```sh
newscrawler today --site ~/Documents/news --open
newscrawler site ~/Documents/news --open   # makes all pages anew, and opens the first
```

Open `index.html` in the folder: it shows the newest day, and leads to the topics and earlier days. Each report has a page with its contents, its stories and the links to their articles. The pages are plain files, so there is no server to run. The symbols at the top choose the theme: the half circle follows your system, the sun is day and the moon is night. That switch is the only script on the pages, and the browser is told to run no other.

To always get this, name the folder in `~/.config/newscrawler/config.toml`, and leave out `--site`:

```toml
[site]
folder = "~/Documents/news"
```

The pages are made from the `.md` files beside them. To remove a report, delete its `.md` file and run `newscrawler site`. A second `today` on the same day replaces the first. Files that newscrawler did not make are left alone.

### The LLM

`~/.config/newscrawler/config.toml` is written when `today` or `topic` first runs:

```toml
[llm]
enabled = true   # false: no LLM is asked
command = ""     # empty: Claude Code
```

**Off**, `today` lists the 20 newest headlines of each section and `topic` the articles that have all its words, both with links and teasers. That takes seconds, and nothing is chosen or summarised.

**A command** is any that reads a prompt from its standard input and prints the answer. It runs in your shell, so quotes and pipes work:

```sh
newscrawler today --llm-command "codex exec --skip-git-repo-check --sandbox read-only --ephemeral -"
newscrawler today --llm-command "gemini --approval-mode plan -p 'Do what is asked above.'"
newscrawler today --llm-command "ollama run llama3.3"
```

- It is asked for JSON, and a second time when the answer has another form. A small model may fail at that, and one with a short context does not see all articles: a request can have about 100,000 tokens.
- `topic` finds much less with it, because only Claude Code can search the web here. The feeds and GDELT are left.
- When none of several articles of a source could be read, `today` and `topic` say so as they run, with the reason. Of such a source, only headlines and teasers are used.
- What it reads was written by websites. Claude Code gets no tools here; for your own command that is up to you, so do not let it run commands or change files without asking.

## Use

```sh
newscrawler scrape https://example.com --markdown
newscrawler scrape https://example.com https://example.org        # several at once, as JSON
newscrawler scrape https://example.com --format markdown,html,rawHtml,links --include-tags 'main, .price'

newscrawler crawl https://docs.firecrawl.dev --limit 100 --out docs            # a Markdown file per page
newscrawler crawl https://docs.firecrawl.dev --limit 100 --out docs --resume   # goes on where that one stopped
newscrawler crawl https://docs.firecrawl.dev --limit 100 --out docs --update   # brings that folder up to date
newscrawler crawl https://docs.firecrawl.dev --limit 1000 --out docs --concurrency auto   # as fast as the site takes well
newscrawler map https://docs.firecrawl.dev --search scrape

newscrawler scrape https://quotes.toscrape.com/js/ --markdown --browser auto   # a page that needs JavaScript

newscrawler serve --port 3002      # the Firecrawl v2 API on 127.0.0.1, for its SDKs
newscrawler init --dry-run         # what it would add to Claude Code, Cursor, Codex and others
newscrawler mcp                    # the MCP server that `newscrawler init` sets up

newscrawler search "rust web crawler"                             # on Firecrawl Cloud
```

**`--update`** keeps what it knows of each page in a hidden file in the folder. From the second time on it asks the site only whether a page has changed, and an unchanged one is not sent or converted again. Sites that don't tell versions apart are fetched whole. When a page gets another number, its old file is removed. Files of pages that the site has no more stay. A crawl with other page options, or with another version of newscrawler, starts anew.

**`--concurrency auto`** starts with 8 pages at once, and goes up to 32 while that is faster.

**When a site says that there are too many requests** (HTTP 429, or with a pause it asks for), any crawl slows down and fetches those pages again, also one through `serve` or `mcp`. It asks for fewer at once. If that does not help, the site counts the pages in a time: then newscrawler finds out about how many it allows, and keeps to that. It gives up only after about 5 minutes in which hardly a page came. Without `--concurrency auto` there are never more at once than usual: 8, or the number you give. In a batch through `serve` or `mcp`, and in `scrape` with several addresses, each site has a pace of its own, so the pages of other sites do not wait. A page that a site never gives is an error there, with HTTP 429.

**`--browser auto`** loads pages that build their content with JavaScript a second time, in the Chrome, Edge, Brave or Chromium that is installed on your Mac or Linux computer. `--browser always` does so with every page. Without it, such a page comes with a warning. `NEWSCRAWLER_BROWSER` names another program. Good to know:

- It opens no window, and has an empty profile of its own: no site sees your logins, history or extensions.
- A page also fetches scripts and data from other addresses, as in any browser. Pictures, videos and fonts are left out. robots.txt and `--delay` count for the pages, not for what they fetch.
- It takes longer, and more memory: 4 pages are open at once at most.
- Pages that refuse automated visitors are not tried again in the browser.
- The browser trusts your system's certificate authorities, not those of `--ca-file`.

`newscrawler help` lists every flag. It exits with 0 when all went well, 1 when something failed and 2 when the command line makes no sense. Apart from the program's name, the commands, flags, API and files are the original's, so its [guide](https://github.com/firecrawl/firecrawl-blood/blob/main/GUIDE.md) applies, except for what is listed under [Differences](#differences).

## What leaves your machine

Pages are fetched and converted here. By default, `scrape` and `serve` also **send the full address of a page that this machine can't get to Firecrawl Cloud** and retry it there: after a failed connection, a bot check, or a PDF without text. `crawl` and `map` never do. Searches and the tools that need an account always run there.

| `FIRECRAWL_CLOUD` | |
|---|---|
| `auto` (default) | Searches, retries and data providers use the Cloud |
| `search` | Only searches do |
| `off` | Nothing does |

Addresses that only your machine or network knows are never sent. An API key goes over TLS 1.3 or not at all.

## Safety

- `crawl` and `map` obey robots.txt, and wait when a site asks for it, unless you pass `--ignore-robots`.
- `today` and `topic` read public addresses only, unless you pass `--allow-private`. Claude Code gets no tools there except a web search for `topic`, so a page can't make it do anything. What an LLM command of your own may do is up to you.
- `scrape`, `crawl`, `map` and `mcp` can reach your own network. `--public-only` turns that off. `serve` can't, unless you pass `--allow-private`.
- With `--browser`, scripts of a page run in the browser's sandbox. All of the browser's connections go through newscrawler, and a page from the internet can't reach your own network with them, even where newscrawler itself can.
- Addresses of cloud metadata services are always refused.
- `serve` listens on 127.0.0.1. For another address it asks for a `--token`.
- Markdown from a page is still untrusted. Sanitize it before you render it.

## Differences

The original writes everything by hand, because Blood has no packages. Here, packages do what isn't about crawling:

| Part | Package |
|---|---|
| HTTP client and server | reqwest, hyper, tokio |
| TLS and certificates | rustls, webpki-roots, rustls-native-certs |
| PDF | pdf-inspector |
| Office files and EPUB | anydoc |
| Charsets, Public Suffix List, regular expressions, TOML | encoding_rs, psl, regex, toml_edit |

What you may notice:

- **The program is called `newscrawler`**, not `fcb`. So its variables are `NEWSCRAWLER_CA_FILE` and `NEWSCRAWLER_KEYCHAIN`, and the journal of a crawl is `.newscrawler-crawl-….jsonl`: `--resume` does not go on with a crawl that `fcb` began.
- **TLS 1.2 is on.** The original leaves it off because its own client for it has had no audit. rustls is used here, so `--tls12` is accepted and changes nothing.
- **Sitemaps are read faster.** `crawl` and `map` fetch up to 4 of them at once. A site whose robots.txt has a Crawl-delay still gets one request at a time.
- **PDF and Office files can come out differently** in headings, tables and spacing. A line that is alone in a PDF becomes a heading.
- **Sites see `Newscrawler`**, not `FirecrawlBlood`, and a robots.txt group for `newscrawler` is the one that counts. Without one, groups for Firecrawl's crawlers can still forbid pages, but not allow them.
- **Error texts of the network** have other words. The codes are the same.
- **A browser is used only if you ask for it**, as described above, and not at all on Windows.
- **`today`, `topic`, `crawl --update` and `crawl --concurrency auto`** are new.
- The HTML cleaning and Markdown rules are ported one by one, with their tests.

There is no OCR, as in the original. Sites see `Newscrawler/0.9.3` at the end of the User-Agent; `--user-agent` changes it.

## Tests

```sh
cargo test                                               # no network needed
python3 tests/live/crawl_hostile.py target/release/newscrawler   # and the others in tests/live: the program against sites on this machine
```

`tests/live` has the original's scripts, `news_live.py` for `today` and `topic`, which asks no real site and no Claude, `crawl_update.py` for `--update`, `crawl_auto.py` for `--concurrency auto`, and `browser_live.py` for `--browser`, which needs Chrome. These expectations were changed:

- `headers_hostile` and `cloud_hostile`: the case of header names, which has no meaning in HTTP. `cloud_hostile` also expects `Newscrawler` in the User-Agent.
- `tls12_hostile`: TLS 1.2 also works without `--tls12`, and a crawl may open a few more connections.

## License

[AGPL-3.0](LICENSE), as firecrawl-blood and Firecrawl Local, from which this is derived. It is a modified version: stefanlojka rewrote it in Rust and added the news reports in December 2026. [Differences](#differences) lists the changes. If you pass the program on or let others use a changed version over a network, you have to offer them its source. The descriptions of the MCP tools come from [firecrawl-mcp](https://github.com/firecrawl/firecrawl-mcp-server) 3.47.0 ([MIT](licenses/firecrawl-mcp-LICENSE.txt), Copyright (c) 2025 vrknetha).
