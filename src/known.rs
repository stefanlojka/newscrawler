//! `crawl --out --update`: what the last crawl of a site knows of its pages, so that the next one asks
//! only whether they changed, and gets nothing but a yes or no for those that did not.
//!
//! It is in `.newscrawler-crawl-e.com.known`, beside the journal. The first line says how the pages were
//! made, and the others what is known, the last one about a page being the one that counts:
//!
//! ```text
//! {"newscrawler-known":1,"made":"5c0f..."}
//! {"page":"https://e.com/a","etag":"\"1\"","modified":"","url":"...","title":"A","linked":true,"links":[...],"markdown":"..."}
//! {"file":"https://e.com/a","number":1}           its file was 0001-e.com_a.md when the crawl ended
//! ```
//!
//! While a crawl runs, lines are only added, so one that is stopped leaves what it learned. It is
//! never needed: without it, or when it is damaged, pages are fetched whole.

use crate::api::{Fields, Page, ScrapeSpec, Scraped};
use crate::folder::{links_to, no_links};
use crate::net::Response;
use crate::scrape::Landing;
use crate::text::why;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

const FORMAT: u64 = 1;
/// Longer ones are no use to anybody.
const STAMP_MAX: usize = 1000;

/// What a site says of a page to tell its versions apart.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub etag: String,
    pub modified: String,
}

impl Stamp {
    /// `None` when the site says nothing.
    pub fn of(r: &Response) -> Option<Stamp> {
        let read = |name| Some(r.header(name)).filter(|v| v.len() <= STAMP_MAX && !v.contains(char::REPLACEMENT_CHARACTER)).unwrap_or_default();
        Some(Stamp { etag: read("etag"), modified: read("last-modified") }).filter(|s| !s.etag.is_empty() || !s.modified.is_empty())
    }

    /// The headers that ask for the page only if it is another by now.
    pub fn headers(&self) -> Vec<(String, String)> {
        let both = [("If-None-Match", &self.etag), ("If-Modified-Since", &self.modified)];
        both.into_iter().filter(|(_, v)| !v.is_empty()).map(|(n, v)| (n.to_owned(), v.clone())).collect()
    }
}

/// A page as it was.
#[derive(Clone, Debug, Default)]
pub struct Before {
    pub stamp: Stamp,
    url: String,
    title: String,
    links: Vec<String>,
    markdown: String,
}

impl Before {
    pub fn landing(self) -> Landing {
        let page = Page { url: self.url, markdown: Some(self.markdown), ..Page::default() };
        Landing { got: Scraped::Page(Box::new(page)), moved: None, links: self.links, title: self.title, pause_ms: 0 }
    }
}

struct Inside {
    file: File,
    end: u64,
    /// Where the line of each page is, and its length.
    pages: HashMap<String, (u64, usize)>,
    /// The number of each page's file.
    numbers: HashMap<String, usize>,
    /// Whether nothing more can be written.
    full: bool,
}

pub struct Known {
    path: PathBuf,
    first: String,
    inside: Mutex<Inside>,
    unchanged: AtomicUsize,
}

/// What the text of a page depends on, apart from the page. Headers can be secret, so only a hash of all
/// this is kept.
fn made(spec: &ScrapeSpec, agent: &str) -> String {
    let all = format!(
        "{:?}",
        (env!("CARGO_PKG_VERSION"), agent, spec.only_main_content, &spec.include_tags, &spec.exclude_tags, spec.same_page_links, &spec.headers)
    );
    Sha256::digest(all.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// The member `key` as text.
fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

/// Opens what is there or makes it. Never what a link leads to, nor a file that has another name as well.
fn open(path: &Path) -> io::Result<File> {
    let how = || {
        let mut o = OpenOptions::new();
        o.read(true).write(true);
        o
    };
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        fs::remove_file(path)?;
    }
    let make = || no_links(how().create_new(true)).open(path);
    match make() {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {
            let f = no_links(&mut how()).open(path)?;
            if links_to(&f) <= 1 {
                return Ok(f);
            }
            drop(f);
            fs::remove_file(path)?;
            make()
        }
        other => other,
    }
}

impl Known {
    /// Reads what is known at `path`, for a crawl with these options.
    pub fn open(path: PathBuf, spec: &ScrapeSpec, agent: &str) -> Result<Known, String> {
        let failed = |e: io::Error| format!("{}: {}", path.display(), why(&e));
        let mut o = Fields::default();
        o.number("newscrawler-known", FORMAT);
        o.text("made", &made(spec, agent));
        let first = format!("{}\n", o.object());
        let file = open(&path).map_err(failed)?;
        let mut inside = Inside { file, end: 0, pages: HashMap::new(), numbers: HashMap::new(), full: false };
        inside.read(&first).map_err(failed)?;
        Ok(Known { path, first, inside: Mutex::new(inside), unchanged: AtomicUsize::new(0) })
    }

    fn inside(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The page at `address` as it was, if it can still be used. `linked` asks for its links as well.
    pub fn page(&self, address: &str, linked: bool) -> Option<Before> {
        let v = {
            let mut s = self.inside();
            let &(at, len) = s.pages.get(address)?;
            let mut line = vec![0; len];
            s.file.seek(SeekFrom::Start(at)).and_then(|_| s.file.read_exact(&mut line)).ok()?;
            serde_json::from_slice::<Value>(&line).ok()?
        };
        if text(&v, "page") != address || (linked && v["linked"] != true) {
            return None;
        }
        Some(Before {
            stamp: Stamp { etag: text(&v, "etag"), modified: text(&v, "modified") },
            url: text(&v, "url"),
            title: text(&v, "title"),
            links: v["links"].as_array()?.iter().filter_map(Value::as_str).map(Into::into).collect(),
            markdown: v["markdown"].as_str()?.to_owned(),
        })
    }

    /// The site says that a page is what it was.
    pub fn same_again(&self) {
        self.unchanged.fetch_add(1, Ordering::Relaxed);
    }

    /// How many pages were what they had been.
    pub fn unchanged(&self) -> usize {
        self.unchanged.load(Ordering::Relaxed)
    }

    /// Remembers a page that came. The one before it is forgotten when the site has it no more, and not
    /// when the site is only busy or refuses.
    pub fn keep(&self, address: &str, stamp: Option<Stamp>, linked: bool, l: &Landing) {
        let Scraped::Page(p) = &l.got else { return };
        let gone = matches!(p.status, 404 | 410);
        if !gone && (p.status != 200 || p.blocked || p.unread) {
            return;
        }
        let mut s = self.inside();
        let (Some(stamp), Some(markdown), false) = (stamp, &p.markdown, gone) else {
            s.pages.remove(address);
            return;
        };
        let mut o = Fields::default();
        o.text("page", address);
        o.text("etag", &stamp.etag);
        o.text("modified", &stamp.modified);
        o.text("url", &p.url);
        o.text("title", &l.title);
        o.flag("linked", linked);
        o.texts("links", &l.links);
        o.text("markdown", markdown);
        let at = s.end;
        let line = o.object();
        if s.add(&line) {
            s.pages.insert(address.to_owned(), (at, line.len()));
        } else {
            s.pages.remove(address);
        }
    }

    /// Ends a crawl whose files are those of `urls`, by their numbers from 1. Gives back the files of the
    /// same pages that the crawl before left under other numbers.
    pub fn close(&self, urls: &[&str]) -> Vec<(String, usize)> {
        let mut s = self.inside();
        let mut left = vec![];
        for (k, url) in urls.iter().enumerate() {
            if let Some(old) = s.numbers.insert((*url).to_owned(), k + 1).filter(|&old| old != k + 1) {
                left.push(((*url).to_owned(), old));
            }
        }
        if let Err(e) = s.write_anew(&self.path, &self.first) {
            eprintln!("warning: {}: {}, so the next --update fetches more than it needs to", self.path.display(), why(&e));
        }
        left
    }
}

impl Inside {
    /// Reads all lines. After one that is damaged, nothing counts. Pages that were made in another way than
    /// `first` says are not of use, but their files are still there.
    fn read(&mut self, first: &str) -> io::Result<()> {
        let mut r = BufReader::new(&self.file);
        let (mut line, mut end, mut same) = (Vec::new(), 0, false);
        loop {
            line.clear();
            let n = r.read_until(b'\n', &mut line)?;
            let Some(Ok(v)) = line.strip_suffix(b"\n").map(serde_json::from_slice::<Value>) else { break };
            if end == 0 {
                if v["newscrawler-known"] != FORMAT {
                    break;
                }
                same = line == first.as_bytes();
            } else if let Some(address) = v["page"].as_str().filter(|_| same) {
                self.pages.insert(address.into(), (end, n - 1));
            } else if let (Some(url), Some(k)) = (v["file"].as_str(), v["number"].as_u64()) {
                self.numbers.insert(url.into(), k as usize);
            }
            end += n as u64;
        }
        self.end = end;
        if !same {
            self.end = 0;
            self.file.set_len(0)?;
            self.file.seek(SeekFrom::Start(0))?;
            self.file.write_all(first.as_bytes())?;
            self.end = first.len() as u64;
            let files: Vec<String> = self.numbers.iter().map(|(url, &n)| file_line(url, n)).collect();
            files.iter().for_each(|l| _ = self.add(l));
        }
        self.file.set_len(self.end)
    }

    /// Adds a line. Answers whether it is there.
    fn add(&mut self, line: &str) -> bool {
        if self.full {
            return false;
        }
        let (at, whole) = (self.end, format!("{line}\n"));
        match self.file.seek(SeekFrom::Start(at)).and_then(|_| self.file.write_all(whole.as_bytes())) {
            Ok(()) => self.end += whole.len() as u64,
            Err(e) => {
                eprintln!("warning: what --update needs could not be saved: {}", why(&e));
                self.full = true;
                let _ = self.file.set_len(at);
            }
        }
        !self.full
    }

    /// Writes only the lines that count into a new file, and puts it in the place of this one.
    fn write_anew(&mut self, path: &Path, first: &str) -> io::Result<()> {
        let next = path.with_extension("known-next");
        if let Err(e) = fs::remove_file(&next)
            && e.kind() != ErrorKind::NotFound
        {
            return Err(e);
        }
        let mut w = BufWriter::new(OpenOptions::new().write(true).create_new(true).open(&next)?);
        let mut all = || {
            w.write_all(first.as_bytes())?;
            let mut lines: Vec<(u64, usize)> = self.pages.values().copied().collect();
            lines.sort_unstable();
            for (at, len) in lines {
                self.file.seek(SeekFrom::Start(at))?;
                let copied = io::copy(&mut (&self.file).take(len as u64 + 1), &mut w)?;
                if copied != len as u64 + 1 {
                    return Err(ErrorKind::UnexpectedEof.into());
                }
            }
            for (url, &n) in &self.numbers {
                writeln!(w, "{}", file_line(url, n))?;
            }
            w.flush()
        };
        let wrote = all();
        drop(w);
        wrote.and_then(|()| fs::rename(&next, path)).inspect_err(|_| _ = fs::remove_file(&next))
    }
}

fn file_line(url: &str, number: usize) -> String {
    let mut o = Fields::default();
    o.text("file", url);
    o.number("number", number as u64);
    o.object()
}

#[cfg(test)]
#[path = "tests/known.rs"]
mod tests;
