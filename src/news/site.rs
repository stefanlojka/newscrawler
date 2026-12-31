//! The reports as a website: a folder with a page for each report and a first page that leads to them.
//!
//! A report is kept as Markdown, `2026-12-31.md` for a day and `topic-...md` for a topic, and all pages are
//! made from these files. The pages need no server. Their one script switches between day and
//! night, and their policy forbids any other,
//! as much of what is on them was written by websites.

use super::settings::own_site;
use crate::text::why;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use jiff::civil::Date;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use sha2::{Digest, Sha256};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use url::Url;

/// An article, as a report names it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub title: String,
    pub url: String,
    pub from: String,
    pub note: String,
    pub teaser: String,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Story {
    pub title: String,
    pub text: Vec<String>,
    pub links: Vec<Link>,
}

/// What stands under one heading. The first may have none.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Section {
    pub title: String,
    pub text: Vec<String>,
    pub links: Vec<Link>,
    pub stories: Vec<Story>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub title: String,
    /// How it was made.
    pub about: String,
    pub lead: Vec<String>,
    pub sections: Vec<Section>,
}

/// Text without the backslashes that Markdown needs.
fn bare(s: &str) -> String {
    let mut out = String::new();
    let mut c = s.chars().peekable();
    while let Some(x) = c.next() {
        if x == '\\' && c.peek().is_some_and(|n| matches!(n, '[' | ']' | '<' | '>' | '\\')) { out.extend(c.next()) } else { out.push(x) }
    }
    out
}

/// "[Title](https://...), BBC News, 3 November 2026 (headline only)"
fn link_in(s: &str) -> Option<Link> {
    let s = s.strip_prefix('[')?;
    let end = s.match_indices("](").map(|(at, _)| at).find(|&at| (at - s[..at].trim_end_matches('\\').len()).is_multiple_of(2))?;
    let (url, rest) = s[end + 2..].split_once(')')?;
    let is_web = Url::parse(url).is_ok_and(|u| crate::api::is_web(&u));
    let rest = rest.trim_start_matches(',').trim();
    let (from, note) = rest.strip_suffix("(headline only)").map_or((rest, ""), |r| (r.trim_end(), "headline only"));
    // The date is that of the report or close to it.
    let from = from.rsplit_once(", ").filter(|(_, d)| Date::strptime("%d %B %Y", d).is_ok()).map_or(from, |(name, _)| name);
    is_web.then(|| Link { title: bare(&s[..end]), url: url.into(), from: bare(from), note: note.into(), teaser: String::new() })
}

/// Reads a report as `today` and `topic` write it.
pub fn read(md: &str) -> Report {
    let mut r = Report::default();
    for l in md.lines() {
        if let Some(teaser) = l.strip_prefix("  ") {
            let section = r.sections.last_mut();
            let links = section.map(|s| s.stories.last_mut().map_or(&mut s.links, |s| &mut s.links));
            if let Some(link) = links.and_then(|l| l.last_mut()) {
                link.teaser = bare(teaser.trim());
            }
        } else if let Some(title) = l.strip_prefix("### ") {
            if r.sections.is_empty() {
                r.sections.push(Section::default());
            }
            r.sections.last_mut().expect("there is one now").stories.push(Story { title: bare(title), ..Story::default() });
        } else if let Some(title) = l.strip_prefix("## ") {
            r.sections.push(Section { title: bare(title), ..Section::default() });
        } else if let Some(title) = l.strip_prefix("# ") {
            r.title = bare(title);
        } else if let Some(link) = l.strip_prefix("- ").and_then(link_in) {
            if r.sections.is_empty() {
                r.sections.push(Section::default());
            }
            let s = r.sections.last_mut().expect("there is one now");
            s.stories.last_mut().map_or(&mut s.links, |s| &mut s.links).push(link);
        } else if r.about.is_empty() && r.lead.is_empty() && l.len() > 2 && l.starts_with('*') && l.ends_with('*') {
            r.about = bare(&l[1..l.len() - 1]);
        } else if !l.trim().is_empty() {
            let text = match r.sections.last_mut() {
                None => &mut r.lead,
                Some(s) => s.stories.last_mut().map_or(&mut s.text, |s| &mut s.text),
            };
            text.push(bare(l.trim()));
        }
    }
    r
}

/// Text for HTML, also between quotes.
fn html(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;")
}

const IN_PATH: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_');

/// The address of a report's page, from another page.
fn page_of(name: &str) -> String {
    format!("{}.html", utf8_percent_encode(name, IN_PATH))
}

/// Says that a page is one of ours, which may be written over.
const OURS: &str = "<meta name=\"generator\" content=\"newscrawler\">";
const STYLE: &str = include_str!("site.css");
const SCRIPT: &str = include_str!("site.js");
/// Shown by the script, as it does nothing without it.
const THEME: &str = include_str!("theme.html");

/// The bar at the top of a page.
fn bar(home: &str, rest: &str) -> String {
    format!("<header class=\"bar\"><div><a class=\"home\" href=\"index.html\">{home}</a>{rest}{}</div></header>\n", THEME.trim_end())
}

fn page(title: &str, bar: &str, main: &str) -> String {
    // Normalize CRLF -> LF so CSP script hashes match browser HTML line-ending normalization on Windows builds.
    let script = SCRIPT.replace("\r\n", "\n");
    // The browser runs only the script with this fingerprint.
    let ours = STANDARD.encode(Sha256::digest(script.as_bytes()));
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n{OURS}\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-{ours}'; base-uri 'none'; form-action 'none'\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<title>{}</title>\n<style>\n{STYLE}</style>\n<script>{script}</script>\n</head>\n<body>\n{bar}{main}</body>\n</html>\n",
        html(title)
    )
}

fn texts(all: &[String]) -> String {
    all.iter().map(|p| format!("<p>{}</p>\n", html(p))).collect()
}

fn links(all: &[Link]) -> String {
    if all.is_empty() {
        return String::new();
    }
    let one = |l: &Link| {
        let note = if l.note.is_empty() { String::new() } else { format!(" <span class=\"note\">({})</span>", html(&l.note)) };
        let teaser = if l.teaser.is_empty() { String::new() } else { format!("<span class=\"teaser\">{}</span>", html(&l.teaser)) };
        let (url, title) = (html(&l.url), html(&l.title));
        format!(
            "<li><span class=\"from\">{}</span><span><a href=\"{url}\" target=\"_blank\" rel=\"noopener noreferrer\">{title}</a>{note}</span>{teaser}</li>\n",
            html(&l.from)
        )
    };
    format!("<ul class=\"links\">\n{}</ul>\n", all.iter().map(one).collect::<String>())
}

/// The day of a report, by its name.
fn day_of(name: &str) -> Option<Date> {
    name.parse().ok().filter(|_| name.len() == 10)
}

fn day_text(d: Date) -> String {
    d.strftime("%A, %-d %B %Y").to_string()
}

fn title_of(name: &str, r: &Report) -> String {
    day_of(name).map(day_text).unwrap_or_else(|| r.title.clone())
}

/// The page of a report. `earlier` and `later` are the days next to it.
pub fn report_page(name: &str, r: &Report, earlier: Option<&str>, later: Option<&str>) -> String {
    let title = html(&title_of(name, r));
    let to = |name: Option<&str>, what: &str, rel: &str| name.map(|n| format!("<a rel=\"{rel}\" href=\"{}\">{what}</a>", page_of(n))).unwrap_or_default();
    let days = format!("<nav aria-label=\"Days\">{}{}</nav>", to(earlier, "Previous day", "prev"), to(later, "Next day", "next"));
    let bar = bar("All reports", &days);
    let (mut contents, mut body, mut n) = (String::new(), String::new(), 0);
    for (k, s) in r.sections.iter().enumerate() {
        let k = k + 1;
        let _ = writeln!(body, "<section class=\"section\" id=\"section-{k}\">");
        if !s.title.is_empty() {
            let _ = writeln!(contents, "<h2><a href=\"#section-{k}\">{}</a></h2>", html(&s.title));
            let _ = writeln!(body, "<h2>{}</h2>", html(&s.title));
        }
        if !s.text.is_empty() {
            let _ = write!(body, "<div class=\"text\">\n{}</div>\n", texts(&s.text));
        }
        body += &links(&s.links);
        if !s.stories.is_empty() {
            contents += "<ul>\n";
        }
        for story in &s.stories {
            n += 1;
            let heading = html(&story.title);
            let _ = writeln!(contents, "<li><a href=\"#story-{n}\">{heading}</a></li>");
            let _ = write!(body, "<article class=\"story\" id=\"story-{n}\">\n<h3>{heading}</h3>\n{}{}</article>\n", texts(&story.text), links(&story.links));
        }
        if !s.stories.is_empty() {
            contents += "</ul>\n";
        }
        body += "</section>\n";
    }
    let about = html(&r.about);
    // A plain list of articles has no contents to show.
    let (class, nav) = if contents.is_empty() {
        ("", String::new())
    } else {
        (" class=\"report\"", format!("<nav class=\"contents\" aria-label=\"In this report\">\n{contents}</nav>\n"))
    };
    let lead = if r.lead.is_empty() { String::new() } else { format!("<div class=\"lead\">\n{}</div>\n", texts(&r.lead)) };
    let main = format!("<main{class}>\n{nav}<div>\n<h1>{title}</h1>\n<p class=\"about\">{about}</p>\n{lead}{body}</div>\n</main>\n");
    page(&title_of(name, r), &bar, &main)
}

/// The headlines of a section with the addresses they lead to. `first` is the number of its first story.
fn headlines(s: &Section, k: usize, first: usize) -> Vec<(String, &str)> {
    if s.stories.is_empty() {
        return s.links.iter().take(5).map(|l| (format!("section-{k}"), l.title.as_str())).collect();
    }
    s.stories.iter().enumerate().map(|(i, s)| (format!("story-{}", first + i), s.title.as_str())).collect()
}

/// The first page. `days` and `topics` begin with the newest.
pub fn first_page(days: &[(String, Report)], topics: &[(String, Report)]) -> String {
    let mut main = String::from("<main>\n");
    if let Some((name, r)) = days.first() {
        let at = page_of(name);
        let _ = write!(
            main,
            "<h1><a href=\"{at}\">{}</a></h1>\n<div class=\"lead\">\n{}</div>\n<div class=\"newest\">\n",
            html(&title_of(name, r)),
            texts(&r.lead)
        );
        let mut n = 1;
        for (k, s) in r.sections.iter().enumerate() {
            let items: String = headlines(s, k + 1, n).iter().map(|(id, t)| format!("<li><a href=\"{at}#{id}\">{}</a></li>\n", html(t))).collect();
            let _ = write!(main, "<section>\n<h2><a href=\"{at}#section-{}\">{}</a></h2>\n<ul>\n{items}</ul>\n</section>\n", k + 1, html(&s.title));
            n += s.stories.len();
        }
        main += "</div>\n";
    } else {
        main += "<h1>News</h1>\n";
    }
    let mut rows = |title: &str, all: &[(String, Report)], more: fn(&Report) -> String| {
        if !all.is_empty() {
            let one = |(name, r): &(String, Report)| {
                format!("<li><a href=\"{}\"><strong>{}</strong><span>{}</span></a></li>\n", page_of(name), html(&title_of(name, r)), html(&more(r)))
            };
            let _ =
                write!(main, "<section class=\"more\">\n<h2>{title}</h2>\n<ul class=\"rows\">\n{}</ul>\n</section>\n", all.iter().map(one).collect::<String>());
        }
    };
    rows("Topics", topics, |r| r.about.split(". ").next().unwrap_or_default().trim_end_matches('.').to_owned());
    rows("Earlier days", days.get(1..).unwrap_or_default(), |r| {
        // The most important story of each section.
        r.sections
            .iter()
            .filter_map(|s| s.stories.first().map(|s| s.title.as_str()).or(s.links.first().map(|l| l.title.as_str())))
            .collect::<Vec<_>>()
            .join(" · ")
    });
    main += "</main>\n";
    page("Newscrawler", &bar("Newscrawler", ""), &main)
}

/// The name of a report about a topic: "topic-eu-ai-act-2026-11-01-to-2026-11-30".
pub fn topic_name(topic: &str, from: &str, to: &str) -> String {
    let words: String = topic.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    let mut slug = String::from("topic");
    for w in words.split_whitespace() {
        if slug.len() + 1 + w.len() > 80 {
            if slug == "topic" {
                let cut = w.floor_char_boundary(74);
                if cut > 0 {
                    slug = format!("{slug}-{}", &w[..cut]);
                }
            }
            break;
        }
        slug = format!("{slug}-{w}");
    }
    format!("{slug}-{from}-to-{to}")
}

fn is_report(name: &str) -> bool {
    day_of(name).is_some() || name.starts_with("topic-")
}

fn told(path: &Path, e: &std::io::Error) -> String {
    format!("{}: {}", path.display(), why(e))
}

/// The names of the regular files in `dir` that end in `ending`, without it.
fn names_in(dir: &Path, ending: &str) -> Result<Vec<String>, String> {
    let all = std::fs::read_dir(dir).map_err(|e| told(dir, &e))?;
    let mut names: Vec<String> = all
        .filter_map(|f| {
            let f = f.ok()?;
            f.file_type().ok()?.is_file().then_some(())?;
            f.file_name().to_str()?.strip_suffix(ending).map(Into::into)
        })
        .filter(|n: &String| is_report(n))
        .collect();
    names.sort();
    Ok(names)
}

/// Reads at most the first 4 KiB of a regular file (never following symlinks) to verify it carries `OURS`.
fn is_ours(path: &Path) -> bool {
    use std::io::Read;
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(f) = std::fs::File::open(path) else { return false };
    let mut head = Vec::with_capacity(512);
    f.take(4096).read_to_end(&mut head).is_ok() && String::from_utf8_lossy(&head).contains(OURS)
}

/// Writes `content` to `path` atomically via a sibling temp file, never following symlinks.
fn write_atomic(path: &Path, content: &str) -> Result<(), String> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{:016x}.new", u64::from_ne_bytes(crate::login::random())));
    let tmp = PathBuf::from(tmp);
    let saved = std::fs::File::create_new(&tmp).and_then(|mut f| f.write_all(content.as_bytes())).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&tmp);
        return Err(told(path, &e));
    }
    Ok(())
}

/// Writes a page atomically, refusing symlinks, folders, or pages that someone else made.
fn put(path: &Path, page: &str) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(m) if !m.is_file() => {
            return Err(format!("{} is a link or folder, so it was left alone. Choose another folder.", path.display()));
        }
        Ok(_) if !is_ours(path) => {
            return Err(format!("{} is not a page of newscrawler, so it was left alone. Choose another folder.", path.display()));
        }
        Ok(_) => {}
        Err(e) => return Err(told(path, &e)),
    }
    write_atomic(path, page)
}

/// Makes sure that `dir` can take the website, before the minutes that a report takes.
pub fn prepare(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| told(dir, &e))?;
    let first = dir.join("index.html");
    match std::fs::symlink_metadata(&first) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(m) if !m.is_file() => Err(format!("{} is a link or folder, so it was left alone. Choose another folder.", first.display())),
        Ok(_) if !is_ours(&first) => Err(format!("{} is not a page of newscrawler, so it was left alone. Choose another folder.", first.display())),
        Ok(_) => Ok(()),
        Err(e) => Err(told(&first, &e)),
    }
}

/// Makes all pages anew from the reports in `dir`, and gives back the first page's path.
pub fn build(dir: &Path) -> Result<PathBuf, String> {
    let names = names_in(dir, ".md")?;
    let mut all = vec![];
    for name in &names {
        let path = dir.join(format!("{name}.md"));
        let md = std::fs::read(&path).map_err(|e| told(&path, &e))?;
        let changed = path.metadata().and_then(|m| m.modified()).ok();
        all.push((name.clone(), read(&String::from_utf8_lossy(&md)), changed));
    }
    let (days, mut topics): (Vec<_>, Vec<_>) = all.into_iter().partition(|(n, ..)| day_of(n).is_some());
    topics.sort_by_key(|(_, _, changed)| *changed);
    let newest_first = |v: Vec<(String, Report, _)>| v.into_iter().rev().map(|(n, r, _)| (n, r)).collect::<Vec<_>>();
    let (days, topics) = (newest_first(days), newest_first(topics));
    for (k, (name, r)) in days.iter().enumerate() {
        let next = |i: Option<usize>| i.and_then(|i| days.get(i)).map(|(n, _)| n.as_str());
        put(&dir.join(format!("{name}.html")), &report_page(name, r, next(Some(k + 1)), next(k.checked_sub(1))))?;
    }
    for (name, r) in &topics {
        put(&dir.join(format!("{name}.html")), &report_page(name, r, None, None))?;
    }
    // The page of a report that was deleted leads nowhere any more.
    for gone in names_in(dir, ".html")?.iter().filter(|n| !names.contains(n)) {
        let path = dir.join(format!("{gone}.html"));
        if is_ours(&path) {
            std::fs::remove_file(&path).map_err(|e| told(&path, &e))?;
        }
    }
    let first = dir.join("index.html");
    put(&first, &first_page(&days, &topics))?;
    Ok(first)
}

/// Adds a report to the website, and gives back the path of its page.
pub fn add(dir: &Path, name: &str, md: &str) -> Result<PathBuf, String> {
    let path = dir.join(format!("{name}.md"));
    if let Ok(m) = std::fs::symlink_metadata(&path)
        && !m.is_file()
    {
        return Err(format!("{} is a link or folder, so it was left alone.", path.display()));
    }
    write_atomic(&path, md)?;
    build(dir)?;
    Ok(dir.join(format!("{name}.html")))
}

/// The folder of the website: the one given, or else that of the settings, if any.
pub fn folder(given: &str) -> Result<Option<PathBuf>, String> {
    if given.is_empty() { own_site() } else { Ok(Some(given.into())) }
}

/// What a browser takes to open a page.
pub fn address(page: &Path) -> String {
    let path = std::fs::canonicalize(page).unwrap_or_else(|_| page.into());
    Url::from_file_path(&path).map(String::from).unwrap_or_else(|()| path.display().to_string())
}
