//! The command line.

use crate::api::{self, Fields};
use crate::news::Wish;
use crate::serve::ServeConfig;

#[derive(Clone, Debug)]
pub struct Args {
    pub cmd: String,
    pub help: bool,
    pub targets: Vec<String>,
    /// The flags that were given, by their long names.
    flags: Vec<String>,
    pub markdown: bool,
    formats: Vec<String>,
    include_tags: Vec<String>,
    exclude_tags: Vec<String>,
    headers: Vec<(String, String)>,
    pub full: bool,
    pub no_same_page: bool,
    pub public_only: bool,
    pub allow_private: bool,
    allowed_hosts: Vec<String>,
    timeout_ms: u64,
    pub limit: Option<u64>,
    max_depth: Option<u64>,
    entire_domain: bool,
    includes: Vec<String>,
    excludes: Vec<String>,
    delay_s: Option<f64>,
    pub concurrency: Option<u64>,
    /// Whether a crawl finds out how many pages to fetch at once.
    pub auto: bool,
    pub out: String,
    ignore_robots: bool,
    no_sitemap: bool,
    pub resume: bool,
    pub update: bool,
    pub ca_files: Vec<String>,
    search: String,
    pub repeat: u64,
    host: String,
    port: u16,
    pub token: String,
    pub user_agent: String,
    pub max_chars: usize,
    /// JSON for a data provider.
    pub options: String,
    pub no_browser: bool,
    /// Which news to look for.
    pub from: String,
    pub to: String,
    pub last: String,
    pub sources: String,
    pub model: String,
    /// The folder of the website for the reports.
    pub site: String,
    pub open: bool,
    pub llm: Option<bool>,
    pub llm_command: Option<String>,
    /// When Local would use its browser: auto, never or always.
    pub browser: String,
    /// What is wrong with the command, if anything.
    pub bad: Option<String>,
}

impl Default for Args {
    fn default() -> Self {
        Args {
            cmd: String::new(),
            help: false,
            targets: vec![],
            flags: vec![],
            markdown: false,
            formats: vec![],
            include_tags: vec![],
            exclude_tags: vec![],
            headers: vec![],
            full: false,
            no_same_page: false,
            public_only: false,
            allow_private: false,
            allowed_hosts: vec![],
            timeout_ms: 30_000,
            limit: None,
            max_depth: None,
            entire_domain: false,
            includes: vec![],
            excludes: vec![],
            delay_s: None,
            concurrency: None,
            auto: false,
            out: String::new(),
            ignore_robots: false,
            no_sitemap: false,
            resume: false,
            update: false,
            ca_files: vec![],
            search: String::new(),
            repeat: 1,
            host: "127.0.0.1".into(),
            port: 3002,
            token: String::new(),
            user_agent: String::new(),
            max_chars: 40_000,
            options: "{}".into(),
            no_browser: false,
            from: String::new(),
            to: String::new(),
            last: String::new(),
            sources: String::new(),
            model: String::new(),
            site: String::new(),
            open: false,
            llm: None,
            llm_command: None,
            browser: String::new(),
            bad: None,
        }
    }
}

const MS_MAX: u64 = 3_600_000;
const COUNT_MAX: u64 = 100_000_000;

pub fn has_control(s: &str) -> bool {
    s.bytes().any(|b| b.is_ascii_control())
}

impl Args {
    pub fn parse(argv: &[String]) -> Args {
        let mut a = Args::default();
        let mut rest = argv.iter();
        let mut literal = false;
        while let Some(x) = rest.next() {
            if !literal && x == "--" {
                literal = true;
            } else if !literal && (x == "--help" || x == "-h") {
                a.help = true;
            } else if !literal && (x == "--version" || x == "-V") && a.cmd.is_empty() {
                a.cmd = "version".into();
            } else if literal || !x.starts_with('-') || x == "-" {
                if a.cmd.is_empty() { a.cmd.clone_from(x) } else { a.targets.push(x.clone()) }
            } else if a.plain(x) {
                a.flags.push(long_name(x));
            } else {
                let (flag, given) = match x.split_once('=') {
                    Some((flag, v)) if x.starts_with("--") => (flag, Some(v)),
                    _ => (x.as_str(), None),
                };
                a.flags.push(long_name(flag));
                if !Args::default().valued(flag, "1") {
                    a.reject(format!("unknown flag {flag}"));
                } else if let Some(v) = given.or_else(|| rest.next().map(String::as_str)) {
                    a.valued(flag, v);
                } else {
                    a.reject(format!("{flag} needs a value"));
                }
            }
        }
        if a.cmd == "crawl" && a.resume && a.out.is_empty() {
            a.reject("--resume needs --out with the folder of the crawl to go on with");
        }
        if a.cmd == "crawl" && a.update && a.out.is_empty() {
            a.reject("--update needs --out with the folder of the crawl to bring up to date");
        }
        if a.auto && a.cmd != "crawl" {
            a.reject("--concurrency auto is for crawl; give a number here");
        }
        // It would keep the pages of the last crawl without a look at the site.
        if a.cmd == "crawl" && a.update && a.resume {
            a.reject("--update and --resume don't go together: after a crawl that was stopped, --update alone fetches only what is missing or has changed");
        }
        a
    }

    pub fn reject(&mut self, why: impl Into<String>) {
        self.bad.get_or_insert_with(|| why.into());
    }

    /// A numeric flag, cut to `max`; anything that is not a number is reported.
    fn number(&mut self, flag: &str, text: &str, max: u64) -> u64 {
        if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
            self.reject(format!("{flag} {text}: not a number"));
            return 0;
        }
        text.parse().unwrap_or(max).min(max)
    }

    /// newscrawler has no browser, so only `always` asks for something it can't do.
    pub fn set_browser(&mut self, from: &str, v: &str) {
        self.browser = v.to_lowercase();
        if !matches!(self.browser.as_str(), "auto" | "never" | "off" | "always") {
            self.reject(format!("{from} must be auto, never or always, not '{v}'"));
        }
    }

    /// Flags that take a value.
    fn valued(&mut self, flag: &str, v: &str) -> bool {
        match flag {
            "--format" | "-f" => self.formats.extend(v.split(',').map(str::trim).filter(|f| !f.is_empty()).map(Into::into)),
            "--include-tags" => self.include_tags.push(v.into()),
            "--exclude-tags" => self.exclude_tags.push(v.into()),
            "--header" | "-H" => match v.split_once(':') {
                Some((name, value)) if !name.is_empty() => self.headers.push((name.trim().into(), value.trim().into())),
                _ => self.reject(format!("{flag} {v}: write it as 'Name: value'")),
            },
            "--timeout" => self.timeout_ms = self.number(flag, v, MS_MAX),
            "--limit" | "-l" => self.limit = Some(self.number(flag, v, COUNT_MAX)),
            "--max-depth" => self.max_depth = Some(self.number(flag, v, COUNT_MAX)),
            "--concurrency" | "-c" => {
                self.auto = v.eq_ignore_ascii_case("auto");
                self.concurrency = if self.auto { None } else { Some(self.number(flag, v, 64)) };
            }
            "--include" => self.includes.push(v.into()),
            "--exclude" => self.excludes.push(v.into()),
            "--delay" => match v.parse::<f64>() {
                Ok(s) if (0.0..=60.0).contains(&s) => self.delay_s = Some(s),
                _ => self.reject(format!("--delay {v}: seconds, from 0 to 60")),
            },
            "--ca-file" => self.ca_files.push(v.into()),
            "--out" | "-o" => self.out = v.into(),
            "--search" => self.search = v.into(),
            "--host" => self.host = v.into(),
            "--port" | "-p" => match u16::try_from(self.number(flag, v, 65_536)) {
                Ok(n) => self.port = n,
                Err(_) => self.reject(format!("--port {v}: ports end at 65535")),
            },
            "--token" => self.token = v.into(),
            "--user-agent" => {
                if has_control(v) {
                    self.reject("--user-agent: control characters cannot be sent");
                }
                self.user_agent = v.trim().into();
            }
            "--options" => self.options = v.into(),
            "--from" => self.from = v.trim().into(),
            "--to" => self.to = v.trim().into(),
            "--last" => self.last = v.trim().into(),
            "--sources" => self.sources = v.into(),
            "--model" => self.model = v.trim().into(),
            "--site" => self.site = v.into(),
            "--llm" => match v.to_lowercase().as_str() {
                "on" => self.llm = Some(true),
                "off" => self.llm = Some(false),
                _ => self.reject(format!("--llm {v}: on or off")),
            },
            "--llm-command" => self.llm_command = Some(v.into()),
            "--allowed-host" => {
                let name = api::host_name(v);
                if name.is_empty() || v.contains(['/', '*']) {
                    self.reject(format!("--allowed-host {v}: give one host name, such as host.docker.internal"));
                }
                self.allowed_hosts.push(name);
            }
            "--browser" => self.set_browser(flag, v),
            "--max-chars" => self.max_chars = self.number(flag, v, COUNT_MAX) as usize,
            "--repeat" => self.repeat = self.number(flag, v, COUNT_MAX),
            _ => return false,
        }
        true
    }

    fn plain(&mut self, flag: &str) -> bool {
        match flag {
            "--markdown" => self.markdown = true,
            "--full-page" | "--full" => self.full = true,
            "--no-same-page-links" => self.no_same_page = true,
            "--public-only" => self.public_only = true,
            "--allow-private" => self.allow_private = true,
            "--entire-domain" => self.entire_domain = true,
            "--ignore-robots" => self.ignore_robots = true,
            "--no-sitemap" => self.no_sitemap = true,
            "--resume" => self.resume = true,
            "--update" => self.update = true,
            "--no-browser" => self.no_browser = true,
            "--open" => self.open = true,
            // JSON is what it prints anyway, and TLS 1.2 is always on.
            "--json" | "--tls12" => {}
            _ => return false,
        }
        true
    }

    /// The flags that were given and do nothing for this command.
    pub fn idle_flags(&self) -> Vec<&str> {
        self.flags.iter().map(String::as_str).filter(|f| !takes(&self.cmd, f)).collect()
    }

    /// How to scrape a page, as the API's options.
    pub fn page_options(&self) -> Fields {
        let mut o = Fields::default();
        let mut formats = self.formats.clone();
        if (self.markdown || !self.out.is_empty() || formats.is_empty()) && !formats.iter().any(|f| f == "markdown") {
            formats.push("markdown".into());
        }
        o.texts("formats", &formats);
        o.flag("onlyMainContent", !self.full);
        if self.no_same_page {
            o.flag("samePageLinks", false);
        }
        o.number("timeout", self.timeout_ms);
        if !self.include_tags.is_empty() {
            o.texts("includeTags", &self.include_tags);
        }
        if !self.exclude_tags.is_empty() {
            o.texts("excludeTags", &self.exclude_tags);
        }
        if !self.headers.is_empty() {
            let mut h = Fields::default();
            self.headers.iter().for_each(|(name, value)| h.text(name, value));
            o.raw("headers", &h.object());
        }
        o
    }

    /// Which pages of a site to take, as the API's options.
    pub fn site_options(&self) -> Fields {
        let mut o = Fields::default();
        if let Some(n) = self.limit {
            o.number("limit", n);
        }
        if let Some(n) = self.max_depth {
            o.number("maxDiscoveryDepth", n);
        }
        if !self.includes.is_empty() {
            o.texts("includePaths", &self.includes);
        }
        if !self.excludes.is_empty() {
            o.texts("excludePaths", &self.excludes);
        }
        if self.entire_domain {
            o.flag("crawlEntireDomain", true);
        }
        if self.ignore_robots {
            o.flag("ignoreRobotsTxt", true);
        }
        if self.no_sitemap {
            o.text("sitemap", "skip");
        }
        if let Some(s) = self.delay_s {
            o.raw("delay", &s.to_string());
        }
        if let Some(n) = self.concurrency {
            o.number("maxConcurrency", n);
        }
        if !self.search.is_empty() {
            o.text("search", &self.search);
        }
        o
    }

    /// What makes a crawl another crawl: the options that say which pages it takes, and what of a page.
    /// The same whatever their order.
    pub fn crawl_terms(&self) -> Vec<String> {
        let mut t: Vec<String> = self.max_depth.iter().map(|n| format!("--max-depth {n}")).collect();
        let switches = [
            (self.entire_domain, "--entire-domain"),
            (self.ignore_robots, "--ignore-robots"),
            (self.no_sitemap, "--no-sitemap"),
            (self.full, "--full-page"),
            (self.no_same_page, "--no-same-page-links"),
        ];
        t.extend(switches.iter().filter(|(on, _)| *on).map(|(_, flag)| (*flag).to_owned()));
        let lists =
            [("--include", &self.includes), ("--exclude", &self.excludes), ("--include-tags", &self.include_tags), ("--exclude-tags", &self.exclude_tags)];
        t.extend(lists.iter().flat_map(|(flag, values)| values.iter().map(move |v| format!("{flag} {v}"))));
        t.sort();
        t.dedup();
        t
    }

    /// What `today` and `topic` are asked for.
    pub fn wish(&self) -> Wish {
        Wish {
            topic: self.targets.join(" "),
            from: self.from.clone(),
            to: self.to.clone(),
            last: self.last.clone(),
            sources: self.sources.clone(),
            model: self.model.clone(),
            llm: self.llm,
            llm_command: self.llm_command.clone(),
            limit: self.limit,
        }
    }

    pub fn serve_config(&self) -> ServeConfig {
        ServeConfig { host: self.host.clone(), port: self.port, gate: api::Gate { token: self.token.clone(), hosts: self.allowed_hosts.clone() } }
    }
}

fn long_name(flag: &str) -> String {
    match flag {
        "-f" => "--format",
        "-H" => "--header",
        "-l" => "--limit",
        "-c" => "--concurrency",
        "-o" => "--out",
        "-p" => "--port",
        "--full" => "--full-page",
        _ => flag,
    }
    .into()
}

const PAGE_FLAGS: [&str; 10] = [
    "--format",
    "--markdown",
    "--full-page",
    "--no-same-page-links",
    "--include-tags",
    "--exclude-tags",
    "--header",
    "--timeout",
    "--public-only",
    "--user-agent",
];
const SITE_FLAGS: [&str; 12] = [
    "--limit",
    "--max-depth",
    "--entire-domain",
    "--include",
    "--exclude",
    "--no-sitemap",
    "--delay",
    "--concurrency",
    "--out",
    "--resume",
    "--update",
    "--ignore-robots",
];
const MAP_FLAGS: [&str; 10] =
    ["--limit", "--search", "--entire-domain", "--include", "--exclude", "--no-sitemap", "--ignore-robots", "--timeout", "--public-only", "--user-agent"];

const NEWS_FLAGS: [&str; 11] =
    ["--site", "--open", "--last", "--limit", "--out", "--sources", "--model", "--llm", "--llm-command", "--allow-private", "--user-agent"];

fn takes(cmd: &str, flag: &str) -> bool {
    if matches!(flag, "--json" | "--browser" | "--ca-file") {
        return true;
    }
    if flag == "--tls12" {
        return matches!(cmd, "scrape" | "crawl" | "map" | "serve" | "mcp");
    }
    match cmd {
        "scrape" => PAGE_FLAGS.contains(&flag) || flag == "--concurrency",
        "crawl" => PAGE_FLAGS.contains(&flag) || SITE_FLAGS.contains(&flag),
        "map" => MAP_FLAGS.contains(&flag),
        "serve" => matches!(flag, "--host" | "--port" | "--token" | "--allowed-host" | "--allow-private" | "--user-agent"),
        "mcp" => matches!(flag, "--public-only" | "--max-chars" | "--user-agent"),
        "search" | "find-tools" => flag == "--limit",
        "data" => flag == "--options",
        "site" => flag == "--open",
        "today" => NEWS_FLAGS.contains(&flag),
        "topic" => NEWS_FLAGS.contains(&flag) || matches!(flag, "--from" | "--to"),
        "login" => flag == "--no-browser",
        _ => true,
    }
}

#[cfg(test)]
#[path = "tests/args.rs"]
mod tests;
