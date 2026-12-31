//! `crawl --out`: each page is in the folder soon after it came, and a journal beside them holds what
//! the crawl knows, so that --resume can go on from there.
//!
//! The journal of a crawl of e.com is `.newscrawler-crawl-e.com.jsonl`. Its first line says which crawl it is.
//! The others say what happened, in that order:
//!
//! ```text
//! {"found":"https://e.com/a","depth":1}           a page was found; the first one has index 0
//! {"page":0,"url":"...","title":"A","number":1}   page 0 is here, as 0001-e.com_a.md
//! {"page":0,"from":1,"number":2}                  its file gets another number
//! {"moved":3}                                     page 3 only led to another address
//! {"blocked":"https://e.com/b","depth":1}         robots.txt forbids a link
//! {"lost":0}                                      the file of page 0 is gone, so it is fetched again
//! ```
//!
//! A page is first written as `.newscrawler-crawl-e.com-<index>.md`, then its line, and then it gets its name.
//! So whenever the program ends, a page with a line is whole, under its old name or its new one.
//! The crawl does not wait for the new names (see `Movers`), but a page gets no other line before it has
//! the name that its last one gives it.
//! No name is read from the journal, only numbers, so it can't point out of the folder.

use crate::api::{self, Crawl, Fields, Note, quoted};
use crate::cloud::text_at;
use crate::crawl::{CrawlPage, file_name_for, slug_of};
use crate::text::{one_line, why};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

const MARK: &str = ".newscrawler-crawl-";
const JOURNAL_VERSION: u64 = 1;
const FIRST: &str = "{\"newscrawler-crawl\":";

/// Why the pages of a crawl can't be saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsaved(pub String);

/// Why a crawl can't go into a folder, and what the program ends with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub why: String,
    pub code: u8,
}

fn refused(code: u8, why: String) -> Refused {
    Refused { why, code }
}

/// Where a crawl keeps its files.
#[derive(Debug)]
pub struct Folder {
    dir: PathBuf,
    /// What the names of its own files start with.
    stem: String,
    /// How often to try again what the system denies, `PATIENCE` apart.
    pub tries: usize,
    #[cfg(test)]
    pub faults: tests::Faults,
}

const PATIENCE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 100 });
const LOCK_TRIES: usize = 20;
const START_OVER: &str = "or leave out --resume to start over.";

/// Options that open a file itself, never what a link leads to, and do not wait for the other end of a pipe.
pub(crate) fn no_links(how: &mut OpenOptions) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(how, libc::O_NOFOLLOW | libc::O_NONBLOCK);
    // FILE_FLAG_OPEN_REPARSE_POINT
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::custom_flags(how, 0x0020_0000);
    how
}

/// How many names a file has.
pub(crate) fn links_to(f: &File) -> u64 {
    #[cfg(unix)]
    return f.metadata().map_or(0, |m| std::os::unix::fs::MetadataExt::nlink(&m));
    #[cfg(windows)]
    return winapi_util::file::information(f).map_or(0, |i| i.number_of_links());
    #[cfg(not(any(unix, windows)))]
    return u64::from(f.metadata().is_ok());
}

/// Whether the system denies something that it may allow in a moment. Windows has codes of its own for a
/// file that another program holds open: ERROR_SHARING_VIOLATION and ERROR_LOCK_VIOLATION.
fn is_denied(e: &io::Error) -> bool {
    e.kind() == ErrorKind::PermissionDenied || (cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)))
}

/// Every change to a file goes through here, where the tests can stop it halfway.
impl Folder {
    /// On Windows a file that a virus scanner or another program holds open can't be renamed or removed,
    /// and the lock of a program that was killed can outlive it. Both pass. Elsewhere no means no.
    pub fn named(dir: impl Into<PathBuf>, start: &str) -> Folder {
        Folder {
            dir: dir.into(),
            stem: format!("{MARK}{}", slug_of(start)),
            tries: if cfg!(windows) { 100 } else { 0 },
            #[cfg(test)]
            faults: tests::Faults::default(),
        }
    }

    fn may(&self) -> io::Result<()> {
        #[cfg(test)]
        self.faults.next()?;
        Ok(())
    }

    /// Writes all of `bytes`, or half of them when the program is to end here.
    #[cfg_attr(not(test), allow(clippy::question_mark))]
    fn write(&self, f: &mut File, bytes: &[u8]) -> io::Result<()> {
        if let Err(e) = self.may() {
            #[cfg(test)]
            if self.faults.at_edge() {
                f.write_all(&bytes[..bytes.len() / 2])?;
            }
            return Err(e);
        }
        f.write_all(bytes)
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.insist(|| {
            #[cfg(test)]
            self.faults.rename()?;
            self.may()?;
            fs::rename(from, to)
        })
    }

    fn remove(&self, path: &Path) -> io::Result<()> {
        self.may()?;
        fs::remove_file(path)
    }

    /// Writes a file that isn't there yet. What has its name, which only a crawl that was stopped can have
    /// left, is removed and never opened, for it may be a link.
    fn write_new(&self, path: &Path, text: &str) -> io::Result<()> {
        let make = || {
            self.may()?;
            OpenOptions::new().write(true).create_new(true).open(path)
        };
        let mut f = match make() {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                self.remove(path)?;
                make()?
            }
            other => other?,
        };
        self.write(&mut f, text.as_bytes()).inspect_err(|_| _ = self.remove(path))
    }

    /// Does something to a file, and again while the system denies it.
    fn insist(&self, act: impl Fn() -> io::Result<()>) -> io::Result<()> {
        for _ in 0..self.tries {
            match act() {
                Err(e) if is_denied(&e) => std::thread::sleep(PATIENCE),
                done => return done,
            }
        }
        act()
    }

    fn try_lock(&self, f: &File) -> Result<(), TryLockError> {
        #[cfg(test)]
        self.faults.lock()?;
        f.try_lock()
    }

    fn journal(&self) -> PathBuf {
        self.dir.join(format!("{}.jsonl", self.stem))
    }

    /// Where a page waits for its name.
    fn waiting(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{}-{index}.md", self.stem))
    }

    /// Where it is kept what the next crawl can use.
    pub fn known(&self) -> PathBuf {
        self.dir.join(format!("{}.known", self.stem))
    }

    /// Removes files that an earlier crawl made of the pages in `left`, under the numbers there, when none
    /// of the files of this one, which are of `urls`, has the same name.
    pub fn tidy(&self, left: &[(String, usize)], urls: &[&str]) {
        let names: HashSet<String> = urls.iter().enumerate().map(|(k, url)| name_key(url, k + 1)).collect();
        for (url, n) in left {
            let path = self.page(url, *n);
            if !names.contains(&name_key(url, *n)) && is_page(&path, url) {
                let _ = self.remove(&path);
            }
        }
    }

    fn page(&self, url: &str, number: usize) -> PathBuf {
        self.dir.join(file_name_for(url, number))
    }

    /// Puts away what a page holds, before the crawl knows that it came.
    pub fn put(&self, p: &CrawlPage) -> Result<(), Unsaved> {
        let path = self.waiting(p.order);
        self.insist(|| self.write_new(&path, &page_text(p))).map_err(|e| unsaved(&self.page(&p.url, p.order + 1), &e))
    }

    /// Forgets a page that was put away and doesn't count.
    pub fn forget(&self, order: usize) {
        let _ = self.remove(&self.waiting(order));
    }

    fn names(&self) -> Vec<String> {
        let entries = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        entries.filter_map(|e| e.file_name().into_string().ok()).collect()
    }

    /// The journals of other crawls in the folder.
    fn others(&self) -> Vec<String> {
        let mut all: Vec<String> = self.names().into_iter().filter(|n| n.starts_with(MARK) && n.ends_with(".jsonl")).collect();
        all.sort();
        all
    }

    /// Opens or makes the journal. A link could lead anywhere, so none is followed: a new crawl puts a
    /// file in its place.
    fn open_journal(&self, resume: bool) -> Result<File, Refused> {
        let path = self.journal();
        if let Ok(f) = no_links(OpenOptions::new().read(true).write(true).create(true)).open(&path)
            && f.metadata().is_ok_and(|m| m.is_file())
            && links_to(&f) <= 1
        {
            return Ok(f);
        }
        if resume {
            return Err(refused(1, format!("{} is a link or can't be opened, so it is not read. Remove it, {START_OVER}", path.display())));
        }
        let anew = self.remove(&path).and_then(|()| OpenOptions::new().read(true).write(true).create_new(true).open(&path));
        anew.map_err(|e| refused(1, format!("{}: {}", path.display(), why(&e))))
    }
}

fn unsaved(path: &Path, e: &io::Error) -> Unsaved {
    Unsaved(format!("{}: {}", path.display(), why(e)))
}

/// The first lines of a page's file, by which it is known again.
fn head_of(url: &str) -> String {
    format!("---\nurl: {}\n", quoted(&one_line(url)))
}

/// The text of a page's file.
pub fn page_text(p: &CrawlPage) -> String {
    format!("{}title: {}\n---\n\n{}\n", head_of(&p.url), quoted(&one_line(&p.title)), p.markdown)
}

/// Whether the file at `path` is of the page at `url`. A link is not.
fn is_page(path: &Path, url: &str) -> bool {
    let head = head_of(url);
    let Ok(mut f) = no_links(OpenOptions::new().read(true)).open(path) else { return false };
    let mut b = vec![0; head.len()];
    f.metadata().is_ok_and(|m| m.is_file()) && f.read_exact(&mut b).is_ok() && b == head.as_bytes()
}

/// A page that came.
#[derive(Debug, Default)]
struct Kept {
    index: usize,
    url: String,
    title: String,
    /// What its file name starts with, or 0 while it waits.
    number: usize,
    /// The number before that, under which its file is until it is renamed.
    from: usize,
    /// Whether the journal knows it.
    noted: bool,
}

impl Kept {
    /// The number under which its file is there, or 0 when it waits. Its last line may tell of a change
    /// that never came about, so the old name comes first.
    fn where_is(&self, at: &Folder) -> Option<usize> {
        if is_page(&at.waiting(self.index), &self.url) {
            return Some(0);
        }
        [self.from, self.number].into_iter().find(|&n| n > 0 && is_page(&at.page(&self.url, n), &self.url))
    }
}

/// What to write in the journal, and then which files to rename.
#[derive(Default)]
struct Plan {
    lines: String,
    moves: Vec<Move>,
}

impl Plan {
    fn line(&mut self, o: &Fields) {
        self.lines.push_str(&o.object());
        self.lines.push('\n');
    }

    fn note(&mut self, n: &Note) {
        let mut o = Fields::default();
        match n {
            Note::Found { url, depth, hops } => {
                o.text("found", url);
                o.number("depth", *depth as u64);
                if *hops > 0 {
                    o.number("hops", *hops as u64);
                }
            }
            Note::Blocked { url, depth } => {
                o.text("blocked", url);
                o.number("depth", *depth as u64);
            }
            Note::Moved { index } => o.number("moved", *index as u64),
            Note::Lost { index } => o.number("lost", *index as u64),
            Note::Kept { index } => o.number("page", *index as u64),
        }
        self.line(&o);
    }
}

/// How many files are renamed at once.
const MOVERS: usize = 4;

/// A file's path before and after.
type Move = (PathBuf, PathBuf);

/// Threads that rename files while the crawl goes on. macOS looks into every new Markdown file when it
/// is renamed, which takes milliseconds, and the crawl would fetch nothing meanwhile.
struct Movers {
    /// `None` once no more will come.
    jobs: Option<Sender<Move>>,
    /// How each rename went.
    done: Receiver<Result<(), Unsaved>>,
    threads: Vec<JoinHandle<()>>,
    /// How many renames are under way, and the names they are about, in lower case, because some systems
    /// take A for a.
    under_way: usize,
    names: HashSet<String>,
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl Movers {
    fn new(at: &Arc<Folder>) -> Movers {
        let (jobs, todo) = channel::<Move>();
        let (tell, done) = channel();
        let todo = Arc::new(Mutex::new(todo));
        let work = |_| {
            let (at, todo, tell) = (at.clone(), todo.clone(), tell.clone());
            std::thread::spawn(move || {
                loop {
                    let next = todo.lock().unwrap_or_else(PoisonError::into_inner).recv();
                    let Ok((from, to)) = next else { return };
                    if tell.send(at.rename(&from, &to).map_err(|e| unsaved(&to, &e))).is_err() {
                        return;
                    }
                }
            })
        };
        Movers { jobs: Some(jobs), done, threads: (0..MOVERS).map(work).collect(), under_way: 0, names: HashSet::new() }
    }

    fn is_busy_with(&self, (from, to): &Move) -> bool {
        self.under_way > 0 && (self.names.contains(&path_key(from)) || self.names.contains(&path_key(to)))
    }

    fn came(&mut self, one: Result<(), Unsaved>) -> Result<(), Unsaved> {
        self.under_way -= 1;
        if self.under_way == 0 {
            self.names.clear();
        }
        one
    }

    /// Says what went wrong with those that are done, without waiting for the others.
    fn look(&mut self) -> Result<(), Unsaved> {
        while let Ok(one) = self.done.try_recv() {
            self.came(one)?;
        }
        Ok(())
    }

    /// Waits until all are done.
    fn wait(&mut self) -> Result<(), Unsaved> {
        while self.under_way > 0 {
            let one = self.done.recv().unwrap_or_else(|_| Err(Unsaved("the pages can't be renamed any more".into())));
            self.came(one)?;
        }
        Ok(())
    }

    /// Renames a file soon, or after all others when one of them has to do with it.
    fn start(&mut self, m: Move) -> Result<(), Unsaved> {
        if self.is_busy_with(&m) {
            self.wait()?;
        }
        self.names.extend([path_key(&m.0), path_key(&m.1)]);
        self.under_way += 1;
        // Without its threads, `wait` says so.
        self.jobs.as_ref().map(|j| j.send(m));
        Ok(())
    }
}

impl Drop for Movers {
    /// What was begun is finished: the journal has it already.
    fn drop(&mut self) {
        self.jobs = None;
        self.threads.drain(..).for_each(|t| _ = t.join());
    }
}

/// The pages of a crawl that are in its folder.
#[derive(Default)]
struct Contents {
    pages: Vec<Kept>,
    /// By a page's index, its place in `pages`.
    at: Vec<Option<usize>>,
    /// The names that may still change, each with its page's place in `pages`. In lower case, because
    /// some systems take A for a.
    names: HashMap<String, usize>,
    /// All pages before this index are settled and have their final number, and `placed` of them came.
    passed: usize,
    placed: usize,
    /// Where the journal ends.
    end: u64,
}

fn name_key(url: &str, number: usize) -> String {
    file_name_for(url, number).to_lowercase()
}

/// A member that has to be a number.
fn count_at(v: &Value, key: &str) -> Option<usize> {
    v.get(key)?.as_u64().and_then(|n| usize::try_from(n).ok())
}

impl Contents {
    fn find(&self, index: usize) -> Option<usize> {
        self.at.get(index).copied().flatten()
    }

    fn add(&mut self, p: Kept) {
        if self.at.len() <= p.index {
            self.at.resize(p.index + 1, None);
        }
        self.at[p.index] = Some(self.pages.len());
        self.pages.push(p);
    }

    /// Gives page `k` the number `n`. A page that has that name moves out first; its own turn comes later.
    fn give(&mut self, k: usize, n: usize, at: &Folder, plan: &mut Plan) {
        let key = name_key(&self.pages[k].url, n);
        if let Some(&other) = self.names.get(&key).filter(|&&o| o != k) {
            let p = &mut self.pages[other];
            plan.moves.push((at.page(&p.url, p.number), at.waiting(p.index)));
            p.from = p.number;
            p.number = 0;
        }
        let p = &mut self.pages[k];
        let old = p.number;
        let now = if old == 0 {
            at.waiting(p.index)
        } else {
            self.names.remove(&name_key(&p.url, old));
            p.from = old;
            at.page(&p.url, old)
        };
        plan.moves.push((now, at.page(&p.url, n)));
        p.number = n;
        self.names.insert(key, k);
        self.note(k, plan);
    }

    /// The journal's line about where page `k` is.
    fn note(&mut self, k: usize, plan: &mut Plan) {
        let p = &mut self.pages[k];
        let mut o = Fields::default();
        o.number("page", p.index as u64);
        if !p.noted {
            o.text("url", &p.url);
            o.text("title", &p.title);
        }
        if p.from > 0 {
            o.number("from", p.from as u64);
        }
        if p.number > 0 {
            o.number("number", p.number as u64);
        }
        p.noted = true;
        plan.line(&o);
    }

    /// Gives all pages before the index `upto` their final number. A file of an earlier crawl that has the
    /// name is replaced, as it always was.
    fn pass(&mut self, upto: usize, at: &Folder, plan: &mut Plan) {
        while self.passed < upto {
            let here = self.find(self.passed);
            self.passed += 1;
            let Some(k) = here else { continue };
            self.placed += 1;
            if self.pages[k].number != self.placed {
                self.give(k, self.placed, at, plan);
            }
            self.names.remove(&name_key(&self.pages[k].url, self.placed));
        }
    }

    /// Writes the plan's lines, and then has the files renamed. The lines wait for earlier renames of the
    /// same files: a line tells only of the last name before, where the file has to be by then.
    fn carry_out(&mut self, plan: Plan, at: &Folder, journal: &mut File, movers: &mut Movers) -> Result<(), Unsaved> {
        movers.look()?;
        if plan.moves.iter().any(|m| movers.is_busy_with(m)) {
            movers.wait()?;
        }
        if !plan.lines.is_empty() {
            let wrote = journal.seek(SeekFrom::Start(self.end)).and_then(|_| at.write(journal, plan.lines.as_bytes()));
            wrote.map_err(|e| unsaved(&at.journal(), &e))?;
            self.end += plan.lines.len() as u64;
        }
        plan.moves.into_iter().try_for_each(|m| movers.start(m))
    }

    /// Takes back one line. Answers whether it is one that this crawl can have written.
    fn recall(&mut self, line: &[u8], c: &mut Crawl) -> bool {
        self.recalled(line, c).unwrap_or(false)
    }

    fn recalled(&mut self, line: &[u8], c: &mut Crawl) -> Option<bool> {
        let v: Value = serde_json::from_slice(line).ok()?;
        if let Some(u) = v.get("found") {
            let hops = count_at(&v, "hops").unwrap_or(0);
            return Some(c.recall(&Note::Found { url: u.as_str()?.to_owned(), depth: count_at(&v, "depth")?, hops }));
        }
        if let Some(u) = v.get("blocked") {
            return Some(c.recall(&Note::Blocked { url: u.as_str()?.to_owned(), depth: count_at(&v, "depth")? }));
        }
        if let Some(index) = count_at(&v, "moved") {
            return Some(c.recall(&Note::Moved { index }));
        }
        if let Some(index) = count_at(&v, "lost") {
            self.find(index)?;
            self.at[index] = None;
            return Some(c.recall(&Note::Lost { index }));
        }
        let index = count_at(&v, "page")?;
        let number = count_at(&v, "number").unwrap_or(0);
        let from = count_at(&v, "from").unwrap_or(0);
        if let Some(k) = self.find(index) {
            self.pages[k].number = number;
            self.pages[k].from = from;
            return Some(number > 0);
        }
        if !c.recall(&Note::Kept { index }) {
            return Some(false);
        }
        self.add(Kept { index, url: text_at(&v, "url").into(), title: text_at(&v, "title").into(), number, from, noted: true });
        Some(true)
    }

    /// Finds the file of each page that the journal has. A page without one is fetched again.
    fn look(&mut self, at: &Folder, c: &mut Crawl, plan: &mut Plan) {
        for index in 0..self.at.len() {
            let Some(k) = self.find(index) else { continue };
            if let Some(n) = self.pages[k].where_is(at) {
                let key = name_key(&self.pages[k].url, n);
                if n == 0 || !self.names.contains_key(&key) {
                    self.pages[k].number = n;
                    self.pages[k].from = 0;
                    if n > 0 {
                        self.names.insert(key, k);
                    }
                    continue;
                }
            }
            self.at[index] = None;
            let lost = Note::Lost { index };
            c.recall(&lost);
            plan.note(&lost);
        }
    }

    /// Removes pages that a stopped crawl left waiting, except those that this one goes on with.
    fn sweep(&self, at: &Folder) {
        for name in at.names() {
            let index = name.strip_prefix(&at.stem).and_then(|n| n.strip_prefix('-')).and_then(|n| n.strip_suffix(".md"));
            let Some(Ok(index)) = index.map(str::parse::<usize>) else { continue };
            if !self.find(index).is_some_and(|k| self.pages[k].number == 0) {
                let _ = at.remove(&at.dir.join(name));
            }
        }
    }

    /// Reads the journal back. Leaves `end` at 0 when it has no crawl.
    fn go_on(&mut self, at: &Folder, journal: &mut File, terms: &[String], c: &mut Crawl, plan: &mut Plan) -> Result<(), Refused> {
        let path = at.journal();
        let mut b = Vec::new();
        journal.read_to_end(&mut b).map_err(|e| refused(1, format!("{}: {}", path.display(), why(&e))))?;
        let Some(to) = memchr::memchr(b'\n', &b) else {
            // A run that was stopped at once has written less than a line.
            let short = FIRST.as_bytes().starts_with(&b) || b.starts_with(FIRST.as_bytes());
            return if short { Ok(()) } else { is_same_crawl(at, &b, c.start(), terms) };
        };
        is_same_crawl(at, &b[..to], c.start(), terms)?;
        let mut from = to + 1;
        let mut number = 2;
        while let Some(n) = memchr::memchr(b'\n', &b[from..]) {
            if !self.recall(&b[from..from + n], c) {
                eprintln!("warning: line {number} of {} is damaged. What came after it is fetched again.", path.display());
                break;
            }
            from += n + 1;
            number += 1;
        }
        self.end = from as u64;
        self.look(at, c, plan);
        let here = self.at.iter().flatten().count();
        eprintln!("Going on with the crawl in {}: {here} pages are there, and {} more are known.", at.dir.display(), c.place(c.found()) - here);
        Ok(())
    }
}

/// Whether the first line of a journal is of a crawl of `start` with these options.
fn is_same_crawl(at: &Folder, first: &[u8], start: &str, terms: &[String]) -> Result<(), Refused> {
    let path = at.journal();
    let (path, dir) = (path.display(), at.dir.display());
    let v: Value = serde_json::from_slice(first).unwrap_or(Value::Null);
    let Some(version) = v.get("newscrawler-crawl").and_then(Value::as_u64) else {
        return Err(refused(2, format!("{path} is not a journal of newscrawler. Remove it, {START_OVER}")));
    };
    if version != JOURNAL_VERSION {
        return Err(refused(2, format!("{path} was written by another version of newscrawler. Use that one, {START_OVER}")));
    }
    let was = text_at(&v, "url");
    if api::canonical(was) != api::canonical(start) {
        return Err(refused(2, format!("The crawl in {dir} is of {}, not of {}. Give that address, {START_OVER}", one_line(was), one_line(start))));
    }
    let had: Vec<String> = v["options"].as_array().into_iter().flatten().map(|o| o.as_str().unwrap_or_default().to_owned()).collect();
    if had != terms {
        return Err(refused(
            2,
            format!("The crawl in {dir} was started with {}, and this one has {}. Give the same ones, {START_OVER}", terms_text(&had), terms_text(terms)),
        ));
    }
    Ok(())
}

fn terms_text(terms: &[String]) -> String {
    if terms.is_empty() { "no options that choose pages".into() } else { one_line(&terms.join(" ")) }
}

/// The first line of a journal, for a crawl of `start` with these options.
fn first_line(start: &str, terms: &[String]) -> String {
    let mut o = Fields::default();
    o.number("newscrawler-crawl", JOURNAL_VERSION);
    o.text("url", start);
    o.texts("options", terms);
    format!("{}\n", o.object())
}

/// A folder that takes the pages of a crawl when they come.
pub struct Shelf {
    pub at: Arc<Folder>,
    journal: File,
    contents: Contents,
    movers: Movers,
}

impl Shelf {
    /// Opens the folder of a crawl, before its first fetch: anew, or with `resume` where the last run
    /// stopped. `None` when a new crawl can't have a journal here. Then its pages are saved at its end.
    pub fn open(at: Folder, resume: bool, terms: &[String], c: &mut Crawl) -> Result<Option<Shelf>, Refused> {
        let dir = at.dir.display().to_string();
        at.may().and_then(|()| fs::create_dir_all(&at.dir)).map_err(|e| refused(1, format!("{dir}: {}", why(&e))))?;
        if resume && fs::symlink_metadata(at.journal()).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
            let others = at.others();
            if !others.is_empty() {
                return Err(refused(
                    2,
                    format!(
                        "{dir} has no crawl of {} to go on with. It has {}. Give the same address as before, {START_OVER}",
                        one_line(c.start()),
                        others.join(", ")
                    ),
                ));
            }
        }
        let late = |why: &str| {
            eprintln!("warning: {}, so the pages are saved when the crawl has ended, and --resume can't go on with it", one_line(why));
            Ok(None)
        };
        let mut journal = match at.open_journal(resume) {
            Ok(f) => f,
            Err(e) if resume => return Err(e),
            Err(e) => return late(&e.why),
        };
        let mut lock = at.try_lock(&journal);
        for _ in 0..at.tries.min(LOCK_TRIES) {
            if !matches!(lock, Err(TryLockError::WouldBlock)) {
                break;
            }
            std::thread::sleep(PATIENCE);
            lock = at.try_lock(&journal);
        }
        match lock {
            Err(TryLockError::WouldBlock) if resume => {
                return Err(refused(1, format!("Another crawl is writing to {dir}. Use --resume when it has ended.")));
            }
            Err(TryLockError::WouldBlock) => return late(&format!("another crawl of this site is writing to {dir}")),
            // Some network drives have no locks.
            Err(TryLockError::Error(_)) if resume => eprintln!("warning: {dir} can't be locked, so make sure that no other crawl is writing to it"),
            _ => {}
        }
        let mut contents = Contents::default();
        let mut plan = Plan::default();
        c.take_notes();
        if resume {
            contents.go_on(&at, &mut journal, terms, c, &mut plan)?;
        }
        if contents.end == 0 {
            if resume {
                eprintln!("{dir} has no crawl to go on with yet, so this one starts from the beginning.");
            }
            plan.lines.push_str(&first_line(c.start(), terms));
        }
        // Whatever stood after the lines that count goes.
        let cut = at.may().and_then(|()| journal.set_len(contents.end));
        cut.map_err(|e| refused(1, format!("{}: {}", at.journal().display(), why(&e))))?;
        let at = Arc::new(at);
        let mut movers = Movers::new(&at);
        let began = contents.carry_out(plan, &at, &mut journal, &mut movers).and_then(|()| movers.wait());
        began.map_err(|Unsaved(why)| refused(1, why))?;
        contents.sweep(&at);
        Ok(Some(Shelf { at, journal, contents, movers }))
    }

    /// Follows the crawl, after each fetch, with the page that it brought.
    pub fn follow(&mut self, c: &mut Crawl, page: Option<CrawlPage>) -> Result<(), Unsaved> {
        let (s, at) = (&mut self.contents, &*self.at);
        let mut plan = Plan::default();
        c.notes.drain(..).for_each(|n| plan.note(&n));
        let new = page.map(|p| {
            s.add(Kept { index: p.order, url: p.url, title: p.title, ..Kept::default() });
            s.pages.len() - 1
        });
        s.pass(c.settled(), at, &mut plan);
        if let Some(k) = new.filter(|&k| s.pages[k].number == 0) {
            // A page before it is still to come, so its number may change. Until then it has the
            // likely one, unless a file has that name.
            let n = c.place(s.pages[k].index) + 1;
            let url = &s.pages[k].url;
            let free = !s.names.contains_key(&name_key(url, n)) && fs::symlink_metadata(at.page(url, n)).is_err_and(|e| e.kind() == ErrorKind::NotFound);
            if free { s.give(k, n, at, &mut plan) } else { s.note(k, &mut plan) }
        }
        s.carry_out(plan, at, &mut self.journal, &mut self.movers)
    }

    /// The pages it kept, in their order, once the crawl is over.
    pub fn finish(&mut self, c: &mut Crawl) -> Result<Vec<CrawlPage>, Unsaved> {
        let s = &mut self.contents;
        let mut plan = Plan::default();
        c.notes.drain(..).for_each(|n| plan.note(&n));
        // What didn't come by now doesn't count.
        s.pass(c.found(), &self.at, &mut plan);
        s.carry_out(plan, &self.at, &mut self.journal, &mut self.movers)?;
        self.movers.wait()?;
        let kept = (0..s.at.len()).filter_map(|i| s.find(i)).map(|k| &s.pages[k]);
        Ok(kept.map(|p| CrawlPage { url: p.url.clone(), title: p.title.clone(), order: p.index, ..CrawlPage::default() }).collect())
    }
}

#[cfg(test)]
#[path = "tests/folder.rs"]
mod tests;
