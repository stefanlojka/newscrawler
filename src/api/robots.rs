//! robots.txt: what it asks of this crawler, and whether a path is allowed (RFC 9309).

#[derive(Clone, Debug, Default)]
struct Rules {
    allow: Vec<String>,
    disallow: Vec<String>,
    delay_ms: u64,
}

/// What a robots.txt asks of newscrawler, plus its Sitemap lines.
#[derive(Clone, Debug, Default)]
pub struct Robots {
    /// The group that names newscrawler, or else the one for `*`.
    rules: Rules,
    /// Groups for Firecrawl's crawlers, from which this one comes, when none names newscrawler. Being
    /// let in as one of them is not ours to use, so these can forbid more than `rules` and never allow more.
    kin: Rules,
    pub sitemaps: Vec<String>,
    /// The Crawl-delay asked of us, at most 30 s; 0 when there is none.
    pub delay_ms: u64,
}

/// Whether a group is for newscrawler: by the name at the end of its User-Agent.
fn our_name(agent: &str) -> bool {
    agent.split('/').next() == Some("newscrawler")
}

const DELAY_MAX_MS: u64 = 30_000;

/// Seconds, perhaps with a fraction, as milliseconds. `None` when not a valid non-negative number.
fn delay_of(text: &str) -> Option<u64> {
    let s: f64 = text.trim().parse().ok()?;
    if s.is_nan() || s < 0.0 {
        return None;
    }
    Some(((s * 1000.0) as u64).min(DELAY_MAX_MS))
}

impl Rules {
    fn add(&mut self, key: &str, rule: &str) {
        match key {
            "crawl-delay" => {
                if let Some(ms) = delay_of(rule) {
                    self.delay_ms = ms;
                }
            }
            "allow" if !rule.is_empty() => self.allow.push(rule.to_owned()),
            "allow" => {}
            _ if rule.is_empty() => {}
            _ => self.disallow.push(rule.to_owned()),
        }
    }

    /// The longest matching rule wins; Allow wins a tie.
    fn allows(&self, path: &str) -> bool {
        let best = |rules: &[String]| rules.iter().filter(|p| robots_match(p, path)).map(String::len).max();
        match best(&self.disallow) {
            None => true,
            Some(deny) => best(&self.allow).unwrap_or(0) >= deny,
        }
    }
}

/// The most of a robots.txt that is read (RFC 9309 asks for at least 500 KiB).
const ROBOTS_MAX: usize = 524_288;

/// One spelling for a path or a rule (RFC 9309 §2.2.2): `%7E` becomes `~`, `é` and `%c3%a9` become
/// `%C3%A9`. `*` stays as it is in a rule, where it is a wildcard; elsewhere it is a character.
pub fn robots_form(s: &str, rule: bool) -> String {
    use std::fmt::Write;
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let hex = |i: usize| b.get(i).and_then(|&x| (x as char).to_digit(16));
    let mut i = 0;
    while i < b.len() {
        let (v, coded) = match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => ((h * 16 + l) as u8, true),
            (x, ..) => (x, false),
        };
        i += if coded { 3 } else { 1 };
        let unreserved = v.is_ascii_alphanumeric() || matches!(v, b'-' | b'.' | b'_' | b'~');
        // Characters that a URL never carries as they are: links arrive with them encoded.
        let url_coded = matches!(v, b'"' | b'<' | b'>' | b'^' | b'`' | b'{' | b'|' | b'}' | b'\'');
        if (coded && !unreserved) || v <= 32 || v >= 128 || url_coded || v == b'$' || (!rule && v == b'*') {
            let _ = write!(out, "%{v:02X}");
        } else {
            out.push(v as char);
        }
    }
    out
}

/// A rule in that spelling. Only a `$` at its very end is an anchor.
fn rule_form(r: &str) -> String {
    match r.strip_suffix('$') {
        Some(start) => robots_form(start, true) + "$",
        None => robots_form(r, true),
    }
}

/// Blanks people paste around a rule: the ASCII ones, and no-break and wide spaces.
fn is_blank(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// The key in lower case and the value of a line. `Disallow /p` is read as `Disallow: /p`.
fn robots_line(raw: &str) -> (String, &str) {
    let line = raw.split('#').next().unwrap_or_default().trim_matches(is_blank);
    let end = line.find(|c| c == ':' || is_blank(c)).unwrap_or(line.len());
    let rest = line[end..].trim_start_matches(is_blank);
    (line[..end].to_lowercase(), rest.strip_prefix(':').unwrap_or(rest).trim_matches(is_blank))
}

/// Splits on `\r\n`, `\n`, or `\r` without producing spurious empty lines for CRLF.
fn robots_lines(body: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let b = body.as_bytes();
    let (mut start, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'\n' || b[i] == b'\r' {
            lines.push(&body[start..i]);
            if b[i] == b'\r' && b.get(i + 1) == Some(&b'\n') {
                i += 1;
            }
            start = i + 1;
        }
        i += 1;
    }
    if start < b.len() {
        lines.push(&body[start..]);
    }
    lines
}

pub fn parse_robots(text: &str) -> Robots {
    let (mut star, mut ours, mut kin) = (Rules::default(), Rules::default(), Rules::default());
    let mut sitemaps = Vec::new();
    let mut have_ours = false;
    // A file that names no crawler is for all of them, as Local reads it.
    let mut agents = vec!["*".to_owned()];
    let (mut named, mut in_rules, mut saw_delay) = (false, false, false);
    let mut body = text.strip_prefix('\u{feff}').unwrap_or(text);
    if body.len() > ROBOTS_MAX {
        // Whole lines only: half a rule can forbid far more than the rule did.
        body = &body[..body.floor_char_boundary(ROBOTS_MAX)];
        body = &body[..body.rfind(['\n', '\r']).unwrap_or(0)];
    }
    for raw in robots_lines(body) {
        if raw.trim_matches(is_blank).is_empty() {
            // A blank line ends a Crawl-delay-only group so it does not merge into the next User-agent block.
            if saw_delay {
                in_rules = true;
            }
            continue;
        }
        let (key, val) = robots_line(raw);
        match key.as_str() {
            "sitemap" => sitemaps.push(val.to_owned()),
            "user-agent" => {
                if !named {
                    named = true;
                    star = Rules::default();
                    agents.clear();
                }
                if in_rules {
                    agents.clear();
                    in_rules = false;
                }
                saw_delay = false;
                let agent = val.to_lowercase();
                have_ours |= our_name(&agent);
                agents.push(agent);
            }
            "allow" | "disallow" | "crawl-delay" => {
                // A Crawl-delay directly between User-agent lines does not end the list of agents,
                // while a blank line after it does.
                let pace = key == "crawl-delay";
                in_rules |= !pace;
                saw_delay |= pace;
                let val = if pace { val.to_owned() } else { rule_form(val) };
                for a in &agents {
                    if our_name(a) {
                        ours.add(&key, &val);
                    } else if a.starts_with("firecrawl") {
                        kin.add(&key, &val);
                    } else if a == "*" {
                        star.add(&key, &val);
                    }
                }
            }
            _ => {}
        }
    }
    if have_ours {
        return Robots { delay_ms: ours.delay_ms, rules: ours, sitemaps, ..Robots::default() };
    }
    Robots { delay_ms: star.delay_ms.max(kin.delay_ms), rules: star, kin, sitemaps }
}

/// Whether `path` matches a robots pattern (prefix, with * wildcards and a trailing $). Walks both
/// once per star and copies nothing: a robots.txt may hold thousands of rules for every link.
fn robots_match(pattern: &str, path: &str) -> bool {
    let anchored = pattern.ends_with('$');
    let pattern = pattern.strip_suffix('$').unwrap_or(pattern).as_bytes();
    let path = path.as_bytes();
    let (m, n) = (pattern.len(), path.len());
    let (mut p, mut t, mut star, mut mark) = (0, 0, m, 0);
    loop {
        if p == m && (!anchored || t == n) {
            return true;
        }
        if p < m && pattern[p] == b'*' {
            star = p;
            mark = t;
            p += 1;
        } else if p < m && t < n && pattern[p] == path[t] {
            p += 1;
            t += 1;
        } else if star < m && mark < n {
            mark += 1;
            t = mark;
            p = star + 1;
        } else {
            return false;
        }
    }
}

/// `target` is the path with its query.
pub fn robots_allowed(r: &Robots, target: &str) -> bool {
    if r.rules.disallow.is_empty() && r.kin.disallow.is_empty() {
        return true;
    }
    let path = robots_form(target, false);
    r.rules.allows(&path) && r.kin.allows(&path)
}
