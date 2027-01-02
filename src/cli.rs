//! The commands of `newscrawler`.

use crate::api::{self, Call, Fault, Fields, JobCall, Reply, Request, Scraped, Sites, Turn};
use crate::args::{Args, has_control};
use crate::browser::{Browser, When};
use crate::cloud::{Cloud, CloudCfg, text_at};
use crate::crawl::{CrawlOutcome, CrawlPage, file_name_for, run_crawl, run_map};
use crate::documents::Converter;
use crate::fetch::{UA, VERSION, Web};
use crate::folder::{Folder, Shelf, page_text};
use crate::known::Known;
use crate::login::{cmd_login, login_path, open_browser};
use crate::mcp::{Said, cmd_mcp, init};
use crate::net::{Names, Net, NetConfig, Trust, certificates_in};
use crate::news;
use crate::page::{Conversion, LinkUse, convert};
use crate::scrape::{Tools, read_call, scrape_page};
use crate::serve::{api_config, cmd_serve};
use crate::text::{env, one_line, why};
use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HELP: &str = concat!(
    "newscrawler ",
    env!("CARGO_PKG_VERSION"),
    ": Firecrawl Local's scrape, crawl and map, in Rust.

usage:
  newscrawler scrape <url>... [--format markdown,html,rawHtml,links] [--markdown] [--full-page]
                          [--include-tags TAGS] [--exclude-tags TAGS] [--no-same-page-links]
                          [--header 'Name: value']... [--timeout MS] [--concurrency 16]
  newscrawler crawl <url> [--limit N] [--max-depth N] [--entire-domain] [--include REGEX]...
                          [--exclude REGEX]... [--no-sitemap] [--delay SECONDS]
                          [--concurrency 8 | --concurrency auto]
                          [--out DIR [--resume | --update]] [--ignore-robots] and the page options
                          of scrape; --update fetches again only what changed since the last --update
  newscrawler map <url>   [--limit N] [--search TEXT] [--entire-domain] [--include REGEX]...
                          [--exclude REGEX]... [--no-sitemap] [--ignore-robots]
  newscrawler serve       [--host 127.0.0.1] [--port 3002] [--token TOKEN] [--allow-private]
                          [--allowed-host NAME]...
                          the Firecrawl v2 API, for its SDKs
  newscrawler mcp [--public-only] [--max-chars N]
                          Firecrawl's tools for AI agents, over MCP on stdin and stdout
  newscrawler init [--agent NAME]... [--public-only] [--dry-run]
                          adds those tools to Claude Code, Claude Desktop, Cursor, Windsurf,
                          Gemini CLI and Codex

news, chosen and summarised in English by an LLM, with links to the articles:
  newscrawler today [--last 24h] [--limit 5]  the important news, with up to 5 stories per section
  newscrawler topic <topic> [--last 7d | --from 2026-01-01 [--to 2026-01-31]] [--limit 25]
                                             what happened about a topic; reads up to 25 articles
                                             both: [--site FOLDER [--open]] [--out FILE] [--sources FILE] [--model NAME]
                                             [--llm on|off] [--llm-command COMMAND]
The LLM is Claude Code, unless ~/.config/newscrawler/config.toml or a flag names another command or
turns it off. Without one, both list headlines. --site adds the report to a website in a folder, which
that file can name as well; --out - prints the report all the same.
  newscrawler site [FOLDER] [--open]         makes the pages of that website anew from its reports

on Firecrawl cloud:
  newscrawler login [--no-browser]           signs you in; the Firecrawl CLI shares the login
  newscrawler search <query> [--limit 5]     searches the web
  newscrawler find-tools <query> [--limit 10]
                                             finds data providers
  newscrawler data <provider> <capability> [--options JSON]
                                             asks one of them

scrape, crawl, map and mcp reach this machine and its network unless --public-only is given;
serve does not unless --allow-private is. --user-agent TEXT replaces newscrawler's own.

--browser auto loads pages that build their content with JavaScript in the Chrome, Edge, Brave or
Chromium on this machine, and --browser always loads every page there. Without it, none is used.

--ca-file FILE (repeatable; also NEWSCRAWLER_CA_FILE=a.pem:b.pem, with ; instead of : on Windows) adds
certificate authorities to the trusted ones, for servers that send an incomplete chain.

Pages this machine cannot get (bot checks, sites that are down, PDFs with a password) are retried
through Firecrawl cloud, as Firecrawl Local does. So are scans, PDFs without text on any page.
serve passes the parts of the API on that run there.
FIRECRAWL_CLOUD=search keeps that to searches, and FIRECRAWL_CLOUD=off sends nothing. Your account
is used when FIRECRAWL_API_KEY is set or you are logged in. Private addresses are never sent.
"
);

/// Prints to stdout. Whoever reads it may have gone, which is no error.
fn say(s: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(s.as_bytes()).and_then(|()| out.flush());
}

/// Reads one call the way the server does, so that both take the same options.
fn call_of(c: &api::Config, path: &str, o: &Fields) -> Call {
    read_call(c, &Request { method: "POST".into(), path: path.into(), body: o.object(), ..Request::default() })
}

fn json_of(body: &str) -> Value {
    serde_json::from_str(body).unwrap_or(Value::Null)
}

/// The reply of a call that was refused, with the URL it was about but no login.
fn refusal(reply: &Reply, url: &str) -> String {
    let v = json_of(&reply.body);
    let mut o = Fields::default();
    o.flag("success", false);
    o.text("url", &api::without_login(url));
    o.text("code", text_at(&v, "code"));
    o.text("error", text_at(&v, "error"));
    o.object()
}

fn error_in(r: &Reply) -> String {
    text_at(&json_of(&r.body), "error").to_owned()
}

/// What `newscrawler scrape` prints for one URL.
#[derive(Default)]
struct Printed {
    json: String,
    markdown: String,
    warning: String,
    error: Option<String>,
    /// What the site answered, and how long it asks to be left alone, in ms.
    status: u16,
    pause_ms: u64,
}

impl Printed {
    fn failed(r: &Reply, url: &str) -> Printed {
        Printed { json: refusal(r, url), error: Some(error_in(r)), ..Printed::default() }
    }
}

async fn scrape_one(url: &str, a: &Args, c: &api::Config, tools: &Tools, cloud: &Cloud) -> Printed {
    let mut o = a.page_options();
    o.text("url", url);
    let mut status = 0;
    let r = match call_of(c, "/v2/scrape", &o) {
        Call::Scrape { url: target, spec } => {
            let spec = Arc::new(spec);
            let got = scrape_page(tools, cloud, &target, &spec).await;
            if let Scraped::Page(p) = &got {
                status = p.status;
            }
            api::scrape_reply(&target, &spec, &got)
        }
        Call::Reply(r) => r,
        _ => api::not_served("/v2/scrape"),
    };
    if r.status != 200 {
        return Printed::failed(&r, url);
    }
    let pause_ms = r.pause_ms;
    if !a.markdown {
        return Printed { json: r.body, status, pause_ms, ..Printed::default() };
    }
    let v = json_of(&r.body);
    let d = v.get("data").unwrap_or(&Value::Null);
    Printed { markdown: text_at(d, "markdown").into(), warning: text_at(d, "warning").into(), status, pause_ms, ..Printed::default() }
}

/// Scrapes several URLs, in their order. Each site has a pace of its own: one that says that there are too
/// many requests is asked again, and the others do not wait for it.
async fn scrape_all(a: &Args, c: &api::Config, tools: &Tools, cloud: &Cloud) -> Vec<Printed> {
    let at_once = a.concurrency.unwrap_or(16).clamp(1, 64) as usize;
    let started = Instant::now();
    let now = || started.elapsed().as_millis() as u64;
    let mut sites = Sites::new(at_once);
    for (i, url) in a.targets.iter().enumerate() {
        sites.add(i, &api::page_url(url).unwrap_or_default(), 0);
    }
    let failed = |i: usize, why: &str| Printed::failed(&api::fault_reply(&Fault::new("HTTP_ERROR", why)), &a.targets[i]);
    let mut done: Vec<Printed> = a.targets.iter().map(|_| Printed::default()).collect();
    let mut out = FuturesUnordered::new();
    loop {
        let mut rest = None;
        while out.len() < at_once {
            match sites.take(now()) {
                Turn::Page(i) => out.push(async move { (i, scrape_one(&a.targets[i], a, c, tools, cloud).await) }),
                Turn::Rest { until_ms } => {
                    rest = Some(Duration::from_millis(until_ms.saturating_sub(now())));
                    break;
                }
                Turn::Nothing => break,
            }
        }
        tokio::select! {
            Some((i, p)) = out.next(), if !out.is_empty() => {
                if p.status != 429 && p.pause_ms == 0 {
                    sites.came(i, now());
                    done[i] = p;
                    continue;
                }
                let r = sites.refused(i, p.pause_ms, now());
                r.told.iter().for_each(|l| eprintln!("{}", one_line(l)));
                r.left.into_iter().for_each(|k| done[k] = failed(k, api::LEFT_ALONE));
                if !r.again {
                    done[i] = if p.status == 429 { failed(i, api::TOO_MANY) } else { p };
                }
            }
            () = tokio::time::sleep(rest.unwrap_or_default()), if rest.is_some() => {}
            else => return done,
        }
    }
}

async fn cmd_scrape(a: &Args, tools: &Tools, cloud: &Cloud) -> u8 {
    let c = api_config();
    let done = match &a.targets[..] {
        // Whoever asks for one page sees what the site answers, and at once.
        [url] => vec![scrape_one(url, a, &c, tools, cloud).await],
        _ => scrape_all(a, &c, tools, cloud).await,
    };
    if a.markdown {
        for p in &done {
            if !p.warning.is_empty() {
                eprintln!("warning: {}", p.warning);
            }
            match &p.error {
                Some(e) => eprintln!("{e}"),
                None => say(&format!("{}\n\n", p.markdown)),
            }
        }
    } else if let [only] = &done[..] {
        say(&format!("{}\n", only.json));
    } else {
        say(&format!("[{}]\n", done.iter().map(|p| p.json.as_str()).collect::<Vec<_>>().join(",")));
    }
    u8::from(done.iter().any(|p| p.error.is_some()))
}

async fn cmd_map(a: &Args, tools: &Tools) -> u8 {
    let mut o = a.site_options();
    o.text("url", &a.targets[0]);
    match call_of(&api_config(), "/v2/map", &o) {
        Call::Map { crawl, search, mut warnings } => {
            let links = run_map(tools, *crawl, &search, &mut warnings, true).await;
            warnings.iter().for_each(|w| eprintln!("warning: {w}"));
            let mut out = Fields::default();
            out.flag("success", true);
            out.texts("links", &links);
            say(&format!("{}\n", out.object()));
            0
        }
        Call::Reply(r) => {
            eprintln!("{}", error_in(&r));
            1
        }
        _ => 1,
    }
}

async fn cmd_crawl(a: &Args, tools: &Tools) -> u8 {
    let mut o = a.site_options();
    o.text("url", &a.targets[0]);
    o.raw("scrapeOptions", &a.page_options().object());
    let mut crawl = match call_of(&api_config(), "/v2/crawl", &o) {
        Call::Job(JobCall::Start { crawl, warnings, .. }) => {
            warnings.iter().for_each(|w| eprintln!("warning: {w}"));
            crawl
        }
        Call::Reply(r) => {
            eprintln!("{}", error_in(&r));
            return 1;
        }
        _ => return 1,
    };
    if a.auto {
        crawl.find_pace();
    }
    let started = Instant::now();
    let secs = || format!("{:.2}", started.elapsed().as_secs_f64());
    if a.out.is_empty() {
        let res = run_crawl(tools, *crawl, true, true, None).await;
        print_crawl(&res, &secs());
        return 0;
    }
    let at = Folder::named(&a.out, crawl.start());
    let shelf = match Shelf::open(at, a.resume, &a.crawl_terms(), &mut crawl) {
        Ok(shelf) => shelf,
        Err(r) => {
            eprintln!("{}", r.why);
            return r.code;
        }
    };
    let late = shelf.is_none();
    let mut tools = tools.clone();
    let folder = shelf.as_ref().map(|s| s.at.clone());
    // Pages from a browser are not those without one.
    let made_by = if tools.browser.is_some() { format!("{}\n--browser {}", a.user_agent, a.browser.unwrap_or_default().name()) } else { a.user_agent.clone() };
    if let Some(at) = folder.as_ref().filter(|_| a.update) {
        match Known::open(at.known(), crawl.page_spec(), &made_by) {
            Ok(k) => tools.known = Some(Arc::new(k)),
            Err(why) => eprintln!("warning: {why}. So every page is fetched whole."),
        }
    }
    let res = run_crawl(&tools, *crawl, true, false, shelf).await;
    if let Some(why) = &res.unsaved {
        eprintln!("{why}. The crawl ended here, and --resume goes on with it.");
        return 1;
    }
    if late && let Err(why) = save_pages(&res.pages, Path::new(&a.out)) {
        eprintln!("{why}");
        return 1;
    }
    if let (Some(k), Some(at)) = (&tools.known, &folder) {
        let urls: Vec<&str> = res.pages.iter().map(|p| p.url.as_str()).collect();
        at.tidy(&k.close(&urls), &urls);
        eprintln!("{} of {} pages have not changed since the last time.", k.unchanged().min(urls.len()), urls.len());
    }
    print_saved(&res, &a.out, &secs());
    0
}

/// Saves the pages of a crawl that kept them until its end. Each file is there whole or not at all.
fn save_pages(pages: &[CrawlPage], dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {}", dir.display(), why(&e)))?;
    for (k, p) in pages.iter().enumerate() {
        let name = file_name_for(&p.url, k + 1);
        let next = dir.join(format!(".{name}.{:016x}", u64::from_ne_bytes(crate::login::random())));
        let saved =
            std::fs::File::create_new(&next).and_then(|mut f| f.write_all(page_text(p).as_bytes())).and_then(|()| std::fs::rename(&next, dir.join(&name)));
        if let Err(e) = saved {
            let _ = std::fs::remove_file(&next);
            return Err(format!("{name}: {}", why(&e)));
        }
    }
    Ok(())
}

/// How many failed pages `crawl --out` names.
const FAILED_SHOWN: usize = 50;

fn print_saved(res: &CrawlOutcome, dir: &str, secs: &str) {
    for e in res.errors.iter().take(FAILED_SHOWN) {
        eprintln!("failed: {}: {}", one_line(&e.url), one_line(&e.error));
    }
    if res.errors.len() > FAILED_SHOWN {
        eprintln!("failed: {} more, all of which are in the output without --out", res.errors.len() - FAILED_SHOWN);
    }
    eprintln!("{} pages in {secs}s, {} errors, {} skipped by robots.txt, saved to {dir}", res.pages.len(), res.errors.len(), res.robots_blocked.len());
    let lines = res.pages.iter().enumerate().map(|(k, p)| format!("{}\t{}\t{}\n", file_name_for(&p.url, k + 1), one_line(&p.url), one_line(&p.title)));
    say(&lines.collect::<String>());
}

fn print_crawl(res: &CrawlOutcome, secs: &str) {
    let errors: Vec<String> = res
        .errors
        .iter()
        .map(|f| {
            let mut e = Fields::default();
            e.text("url", &f.url);
            e.text("code", &f.code);
            e.text("error", &f.error);
            e.object()
        })
        .collect();
    let data: Vec<&str> = res.pages.iter().map(|p| p.json.as_str()).collect();
    let mut o = Fields::default();
    o.flag("success", true);
    o.text("status", "completed");
    o.number("total", res.pages.len() as u64);
    o.number("completed", res.pages.len() as u64);
    o.number("creditsUsed", 0);
    o.raw("elapsedSeconds", secs);
    o.raw("errors", &format!("[{}]", errors.join(",")));
    o.texts("robotsBlocked", &res.robots_blocked);
    o.raw("data", &format!("[{}]", data.join(",")));
    say(&format!("{}\n", o.object()));
}

/// `newscrawler file <path> <base-url> [--full-page] [--no-same-page-links] [--repeat N]`: converts a saved
/// page, for benchmarks.
fn cmd_file(a: &Args) -> u8 {
    let [path, base, ..] = &a.targets[..] else {
        say(HELP);
        return 2;
    };
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("cannot read {path}");
        return 1;
    };
    let html = String::from_utf8_lossy(&bytes);
    let how = Conversion { main_only: !a.full, links: LinkUse::Follow, same_page_links: !a.no_same_page, ..Conversion::default() };
    let markdown = (0..a.repeat).fold(String::new(), |_, _| convert(&html, base, &how).markdown);
    say(&format!("{markdown}\n"));
    0
}

/// Prints what the cloud answered, or why it did not.
async fn cmd_cloud(a: &Args, cloud: &Cloud) -> u8 {
    if !json_of(&a.options).is_object() {
        eprintln!("--options: give a JSON object, such as '{{\"symbol\":\"AAPL\"}}'");
        return 1;
    }
    let query = a.targets.join(" ");
    let answer = match a.cmd.as_str() {
        "search" => cloud.search(&query, a.limit.unwrap_or(5)).await,
        "find-tools" => cloud.find_tools(&query, a.limit.unwrap_or(10)).await,
        _ => cloud.provider(&a.targets[0], &a.targets[1], &a.options).await,
    };
    match answer {
        Ok(json) => {
            say(&format!("{json}\n"));
            0
        }
        Err(f) => {
            eprintln!("{}", f.error);
            1
        }
    }
}

/// Where a report goes.
enum Place {
    Terminal,
    File(String),
    /// The website in a folder.
    Site(PathBuf),
}

fn place_of(a: &Args) -> Result<Place, String> {
    if !a.out.is_empty() && (a.open || !a.site.is_empty()) {
        return Err("--out writes one file, and --site and --open are for the website: use one or the other.".into());
    }
    if a.out == "-" {
        return Ok(Place::Terminal);
    }
    if !a.out.is_empty() {
        // Known before the minutes that a report takes.
        return if Path::new(&a.out).is_dir() {
            Err(format!("--out {}: this is a folder, and the report is one file. For a website in a folder, use --site.", a.out))
        } else {
            Ok(Place::File(a.out.clone()))
        };
    }
    let Some(folder) = news::site::folder(&a.site)? else {
        return if a.open { Err("--open needs the folder of the website: give --site, or set it in config.toml.".into()) } else { Ok(Place::Terminal) };
    };
    news::site::prepare(&folder)?;
    Ok(Place::Site(folder))
}

/// Says where a page is, and opens it for --open.
async fn show(page: &Path, open: bool) {
    let at = news::site::address(page);
    eprintln!("{at}");
    if open && !open_browser(&at).await {
        eprintln!("The browser did not open. Open that address in it.");
    }
}

/// `newscrawler today` and `newscrawler topic`.
async fn cmd_news(a: &Args, tools: &Tools) -> u8 {
    let wish = a.wish();
    let now = jiff::Timestamp::now();
    let ready = news::check(&wish).and_then(|()| Ok((news::name_at(&wish, now)?, place_of(a)?)));
    let (name, place) = match ready {
        Ok(ready) => ready,
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    let report = if a.cmd == "today" { news::today_at(tools, &wish, now).await } else { news::topic_at(tools, &wish, now).await };
    let report = match report {
        Ok(report) => report,
        Err(why) => {
            eprintln!("{why}");
            return 1;
        }
    };
    let saved = match place {
        Place::Terminal => {
            say(&report);
            return 0;
        }
        Place::File(path) => std::fs::write(&path, &report).map(|()| eprintln!("Saved to {path}")).map_err(|e| format!("{path}: {}", why(&e))),
        Place::Site(folder) => match news::site::add(&folder, &name, &report) {
            Ok(page) => {
                show(&page, a.open).await;
                Ok(())
            }
            Err(why) => Err(why),
        },
    };
    if let Err(why) = saved {
        // It took a while to make, so it is not lost.
        say(&report);
        eprintln!("{why}");
        return 1;
    }
    0
}

/// `newscrawler site [FOLDER]`: makes the pages anew from the reports.
async fn cmd_site(a: &Args) -> u8 {
    let folder = match news::site::folder(a.targets.first().map_or("", String::as_str)) {
        Ok(Some(folder)) => folder,
        Ok(None) => {
            eprintln!("Name the folder of the website, or set it in config.toml.");
            return 2;
        }
        Err(why) => {
            eprintln!("{why}");
            return 2;
        }
    };
    match news::site::build(&folder) {
        Ok(first) => {
            show(&first, a.open).await;
            0
        }
        Err(why) => {
            eprintln!("{why}");
            1
        }
    }
}

/// How many targets a command needs at least and takes at most.
fn targets_of(cmd: &str) -> (usize, usize) {
    match cmd {
        "serve" | "mcp" | "login" | "today" => (0, 0),
        "crawl" | "map" => (1, 1),
        "site" => (0, 1),
        "data" => (2, 2),
        _ => (1, usize::MAX),
    }
}

/// Settings that were not given as flags and are in the environment, by Local's names.
fn with_environment(a: &mut Args) {
    if a.token.is_empty() {
        a.token = env("FIRECRAWL_LOCAL_TOKEN").unwrap_or_default();
    }
    if a.user_agent.is_empty() {
        a.user_agent = env("FIRECRAWL_LOCAL_USER_AGENT").unwrap_or_default();
        if has_control(&a.user_agent) {
            a.reject("FIRECRAWL_LOCAL_USER_AGENT: control characters cannot be sent");
        }
    }
    if a.browser.is_none() {
        a.set_browser("FIRECRAWL_LOCAL_BROWSER", &env("FIRECRAWL_LOCAL_BROWSER").unwrap_or_else(|| "never".into()));
    }
    let allows = env("FIRECRAWL_LOCAL_ALLOW_PRIVATE").unwrap_or_default().to_lowercase();
    a.allow_private |= !matches!(allows.as_str(), "" | "0" | "f" | "false" | "n" | "no" | "off");
}

/// Version, help and bad arguments are answered before any CA file or network setup.
fn early_exit(a: &Args) -> Option<u8> {
    if a.cmd == "version" {
        say(&format!("newscrawler {VERSION}\n"));
        return Some(0);
    }
    if a.help || a.cmd == "help" {
        say(HELP);
        return Some(0);
    }
    if let Some(why) = &a.bad {
        eprintln!("{why}");
        say(HELP);
        return Some(2);
    }
    let (least, most) = targets_of(&a.cmd);
    if a.cmd.is_empty() || a.targets.len() < least {
        say(HELP);
        return Some(2);
    }
    if a.targets.len() > most {
        eprintln!("{}: '{}' is one too many", a.cmd, a.targets[most]);
        return Some(2);
    }
    None
}

/// The certificate authorities to trust, from the flags and the environment.
fn trust_of(a: &Args) -> Result<Trust, String> {
    let mut paths = a.ca_files.clone();
    let listed = std::env::var_os("NEWSCRAWLER_CA_FILE").unwrap_or_default();
    paths.extend(std::env::split_paths(&listed).filter(|p| !p.as_os_str().is_empty()).map(|p| p.to_string_lossy().into_owned()));
    let only = env("SSL_CERT_FILE").map(|p| certificates_in(&[p])).transpose()?;
    Ok(Trust { only, extra: certificates_in(&paths)?, system: env("NEWSCRAWLER_KEYCHAIN").as_deref() == Some("1") })
}

async fn run(a: Args, trust: Trust) -> u8 {
    for f in a.idle_flags() {
        eprintln!("warning: {f} does nothing for newscrawler {}", a.cmd);
    }
    // As in Local, private networks are open to the command line unless --public-only and closed to
    // `serve` callers unless --allow-private; link-local and metadata addresses never open.
    // What a feed links to is a stranger's choice, so news is not read from private ones either.
    let open = if matches!(a.cmd.as_str(), "serve" | "today" | "topic") { a.allow_private } else { !a.public_only };
    let names = Arc::new(Names::default());
    let net = |open, strict| Net::new(NetConfig::new(open, strict, trust.clone()), names.clone());
    let agent = Some(a.user_agent.clone()).filter(|u| !u.is_empty());
    let pages = Arc::new(net(open, false));
    let when = a.browser.unwrap_or_default();
    let same = agent.clone().unwrap_or_else(|| UA.into());
    let browser = (when != When::Never).then(|| Arc::new(Browser::new(when, pages.clone(), same)));
    let tools = Tools { web: Arc::new(Web::new(pages, agent)), converter: Converter::default(), known: None, browser };
    // FIRECRAWL_API_URL may be on this machine, whatever pages may be read.
    let cloud = Arc::new(Cloud::new(CloudCfg::from_env(), net(true, true), login_path()));
    match a.cmd.as_str() {
        "scrape" => cmd_scrape(&a, &tools, &cloud).await,
        "crawl" => cmd_crawl(&a, &tools).await,
        "map" => cmd_map(&a, &tools).await,
        "today" | "topic" => cmd_news(&a, &tools).await,
        "site" => cmd_site(&a).await,
        "file" => cmd_file(&a),
        "login" => cmd_login(&cloud, a.no_browser).await,
        "search" | "find-tools" | "data" => cmd_cloud(&a, &cloud).await,
        "serve" => cmd_serve(a.serve_config(), tools, cloud).await,
        "mcp" => cmd_mcp(tools, cloud, a.max_chars, a.public_only).await,
        cmd => {
            eprintln!("unknown command {cmd}");
            say(HELP);
            2
        }
    }
}

/// `newscrawler init`.
fn cmd_init(args: &[String]) -> u8 {
    let exe = std::env::current_exe().unwrap_or_else(|_| "newscrawler".into());
    let Said { code, out, err } = init(&exe, args, &|name| std::env::var(name).ok());
    eprint!("{err}");
    say(&out);
    code
}

/// Pages can be nested deeply, and are converted on the runtime's threads.
const STACK: usize = 8 << 20;

pub fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if argv.first().is_some_and(|a| a == "init") {
        return cmd_init(&argv[1..]).into();
    }
    let mut a = Args::parse(&argv);
    with_environment(&mut a);
    if let Some(code) = early_exit(&a) {
        return code.into();
    }
    let trust = match trust_of(&a) {
        Ok(t) => t,
        Err(why) => {
            eprintln!("{why}");
            return 2.into();
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(STACK).build() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("cannot start: {}", why(&e));
            return 1.into();
        }
    };
    let code = runtime.block_on(run(a, trust));
    // Nobody waits for what still runs.
    runtime.shutdown_background();
    code.into()
}
