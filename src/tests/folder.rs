//! `crawl --out` and `--resume`, in folders where the program can stop at any operation.

use super::*;
use crate::api::{CrawlSpec, Landed, Purpose, Sitemap, Step, Task, parse_robots};
use crate::crawl::{CrawlOutcome, Run};
use std::sync::atomic::{AtomicU64, Ordering};

/// What goes wrong with the files.
#[derive(Debug)]
pub struct Faults {
    /// How many operations that change something still work. The one after them is done by half, as when
    /// the program is killed, and then none is.
    left: AtomicU64,
    /// How often in a row each operation is denied first, as Windows does while a file is held open.
    denied: u64,
    /// By thread, because several rename at once and each tries again on its own.
    denials: Mutex<HashMap<std::thread::ThreadId, u64>>,
    lock: Option<ErrorKind>,
    /// How long each rename takes.
    slow: Duration,
}

impl Default for Faults {
    fn default() -> Self {
        Faults { left: AtomicU64::new(u64::MAX), denied: 0, denials: Mutex::default(), lock: None, slow: Duration::ZERO }
    }
}

impl Faults {
    fn denies(&self) -> bool {
        let mut all = self.denials.lock().unwrap();
        let n = all.entry(std::thread::current().id()).or_default();
        *n = if *n < self.denied { *n + 1 } else { 0 };
        *n > 0
    }

    pub fn next(&self) -> io::Result<()> {
        let mut n = self.left.load(Ordering::SeqCst);
        while n > 1 {
            match self.left.compare_exchange(n, n - 1, Ordering::SeqCst, Ordering::SeqCst) {
                Ok(_) => return Ok(()),
                Err(now) => n = now,
            }
        }
        Err(ErrorKind::BrokenPipe.into())
    }

    pub fn at_edge(&self) -> bool {
        self.left.swap(0, Ordering::SeqCst) == 1
    }

    pub fn rename(&self) -> io::Result<()> {
        std::thread::sleep(self.slow);
        if self.denies() { Err(ErrorKind::PermissionDenied.into()) } else { Ok(()) }
    }

    pub fn lock(&self) -> Result<(), TryLockError> {
        match self.lock {
            _ if self.denies() => Err(TryLockError::WouldBlock),
            Some(ErrorKind::WouldBlock) => Err(TryLockError::WouldBlock),
            Some(kind) => Err(TryLockError::Error(kind.into())),
            None => Ok(()),
        }
    }
}

/// A folder of its own, removed in the end.
struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let path = std::env::temp_dir().join(format!("newscrawler-test-{:016x}", u64::from_ne_bytes(crate::login::random())));
        fs::create_dir(&path).unwrap();
        Dir(path)
    }

    fn out(&self) -> PathBuf {
        self.0.join("out")
    }

    fn journal(&self) -> PathBuf {
        self.out().join(".newscrawler-crawl-e.com.jsonl")
    }

    fn names(&self) -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(self.out()).into_iter().flatten().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        all.sort();
        all
    }

    /// The files of the folder that a person sees, with their text.
    fn seen(&self) -> Files {
        self.names().into_iter().filter(|n| !n.starts_with('.')).map(|n| (n.clone(), fs::read_to_string(self.out().join(n)).unwrap())).collect()
    }

    fn hidden(&self) -> Vec<String> {
        self.names().into_iter().filter(|n| n.starts_with('.')).collect()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

type Files = Vec<(String, String)>;

/// A site: of each page its path, what it links to, and `->` before that when it redirects there.
#[derive(Clone)]
struct Pages {
    pages: Vec<(&'static str, &'static str)>,
    listed: &'static [&'static str],
}

const E: &str = "https://e.com";

fn page_at(url: &str, links: &str) -> CrawlPage {
    CrawlPage { url: url.into(), title: format!("Of {url}"), markdown: format!("# {url}\n\n{links}\nThe end of {url}"), ..CrawlPage::default() }
}

impl Pages {
    fn answer(&self, t: &Task) -> (Landed, Option<CrawlPage>) {
        match t.purpose {
            Purpose::Robots => return (Landed::Robots(parse_robots("User-agent: *\nDisallow: /secret\n")), None),
            Purpose::Sitemap => return (Landed::Sitemap(Sitemap { urls: self.listed.iter().map(|p| format!("{E}{p}")).collect(), is_index: false }), None),
            Purpose::Page => {}
        }
        let Some((_, links)) = self.pages.iter().find(|(p, _)| t.url == format!("{E}{p}")) else {
            return (Landed::Failed(api::Fault::new("HTTP_ERROR", "HTTP 404")), None);
        };
        if let Some(to) = links.strip_prefix("-> ") {
            return (Landed::Moved { to: format!("{E}{to}") }, None);
        }
        let page = CrawlPage { order: t.index, ..page_at(&t.url, links) };
        (Landed::Page { url: t.url.clone(), links: links.split_whitespace().map(|l| format!("{E}{l}")).collect() }, Some(page))
    }

    /// The files that a listing promises, as `Dir::seen` gives them.
    fn promised(&self, out: &CrawlOutcome) -> Files {
        let text = |url: &str| self.pages.iter().find(|(p, _)| url == format!("{E}{p}")).map(|(_, links)| page_text(&page_at(url, links))).unwrap_or_default();
        out.pages.iter().enumerate().map(|(k, p)| (file_name_for(&p.url, k + 1), text(&p.url))).collect()
    }
}

/// How a run fetches: so many pages at once, and of those the last one lands first or the first one.
struct Way {
    width: usize,
    last_first: bool,
    resume: bool,
    limit: usize,
    terms: Vec<String>,
    start: &'static str,
    tries: usize,
    faults: Faults,
}

impl Default for Way {
    fn default() -> Self {
        Way { width: 1, last_first: false, resume: false, limit: 100, terms: vec![], start: "https://e.com/", tries: 0, faults: Faults::default() }
    }
}

fn resumed() -> Way {
    Way { resume: true, ..Way::default() }
}

/// How one run went.
struct Ran {
    fetched: Vec<String>,
    out: CrawlOutcome,
}

fn crawl_into(dir: &Dir, site: &Pages, w: Way) -> Result<Ran, Refused> {
    let mut crawl = Crawl::new(CrawlSpec { url: w.start.into(), limit: w.limit, concurrency: w.width, ..CrawlSpec::default() }).unwrap();
    let at = Folder { tries: w.tries, faults: w.faults, ..Folder::named(dir.out(), crawl.start()) };
    let shelf = Shelf::open(at, w.resume, &w.terms, &mut crawl)?.ok_or(refused(0, "late".into()))?;
    let at = shelf.at.clone();
    let mut run = Run::new(crawl, Some(shelf));
    let mut fetched = vec![];
    let mut under_way: Vec<Task> = vec![];
    loop {
        if under_way.len() < w.width
            && let Step::Fetch(t) = run.crawl.next(0)
        {
            if t.purpose == Purpose::Page {
                fetched.push(t.url[E.len()..].to_owned());
            }
            under_way.push(t);
            continue;
        }
        if under_way.is_empty() {
            return Ok(Ran { fetched, out: run.close() });
        }
        let t = under_way.remove(if w.last_first { under_way.len() - 1 } else { 0 });
        let (landed, page) = site.answer(&t);
        let put = page.as_ref().map_or(Ok(()), |p| at.put(p));
        run.bring_in(&t, landed, page, put, 0);
    }
}

/// Every address is in the sitemap, so whatever happens they are found in the same order. Three have
/// the same file name but for its number, one only for its capitals.
fn listed_site() -> Pages {
    Pages {
        pages: vec![("/", "/x/y"), ("/x/y", ""), ("/x_y", "/"), ("/gone2", "-> /x_y"), ("/X/y", ""), ("/x%y", ""), ("/z", "/x/y"), ("/secret/z", "")],
        listed: &["/x/y", "/gone", "/x_y", "/gone2", "/secret/z", "/X/y", "/x%y", "/z"],
    }
}

/// The pages of this one are found by their links alone.
fn linked_site() -> Pages {
    let pages = vec![
        ("/", "/a /b /old /gone /secret/a"),
        ("/a", "/c /d /a"),
        ("/b", "/d /e"),
        ("/old", "-> /new"),
        ("/new", "/f"),
        ("/c", ""),
        ("/d", "/secret/b"),
        ("/e", "/f /g"),
        ("/f", ""),
        ("/g", ""),
    ];
    Pages { pages, listed: &[] }
}

const JOURNAL: &str = ".newscrawler-crawl-e.com.jsonl";

#[test]
fn a_crawl_leaves_its_pages_in_the_order_they_were_found_and_only_its_journal_beside_them() {
    for site in [listed_site(), linked_site()] {
        for width in 1..7 {
            for last_first in [false, true] {
                let dir = Dir::new();
                let ran = crawl_into(&dir, &site, Way { width, last_first, ..Way::default() }).unwrap();
                assert!(ran.out.unsaved.is_none() && ran.out.pages.len() > 5);
                assert_eq!(dir.seen(), site.promised(&ran.out));
                assert_eq!(dir.hidden(), [JOURNAL]);
            }
        }
    }
}

fn sorted_texts(files: &Files) -> Vec<&String> {
    let mut texts: Vec<_> = files.iter().map(|(_, t)| t).collect();
    texts.sort();
    texts
}

/// Stops a crawl at each of its operations, and goes on with it. `before` are the pages of the run
/// before that one, which left some that couldn't be had.
fn stop_everywhere(site: &Pages, before: Option<&Pages>, width: usize, last_first: bool, same_order: bool, slow: Duration) {
    let way = |resume| Way { width, last_first, resume, ..Way::default() };
    let dir = Dir::new();
    crawl_into(&dir, site, way(false)).unwrap();
    let whole = dir.seen();
    let texts = sorted_texts(&whole);
    for at in 1..500 {
        let here = format!("{width} at once, last first {last_first}, stopped at {at}");
        let dir = Dir::new();
        if let Some(b) = before {
            crawl_into(&dir, b, way(false)).unwrap();
        }
        let faults = Faults { left: AtomicU64::new(at), slow, ..Faults::default() };
        let first = crawl_into(&dir, site, Way { faults, ..way(before.is_some()) });
        for (name, text) in dir.seen() {
            assert!(texts.contains(&&text), "{here}: {name} is not whole");
        }
        let journal = fs::read_to_string(dir.journal()).unwrap_or_default();
        let again = crawl_into(&dir, site, way(true)).unwrap_or_else(|r| panic!("{here}: {}", r.why));
        assert_eq!(again.out.unsaved, None, "{here}");
        // A line that was cut short doesn't count.
        let lines = &journal[..journal.rfind('\n').unwrap_or(0)];
        for url in &again.fetched {
            assert!(!lines.contains(&format!("\"url\":\"{E}{url}\",\"title\"")), "{here}: {url} fetched again");
        }
        let files = dir.seen();
        assert_eq!(files, site.promised(&again.out), "{here}");
        assert_eq!(dir.hidden(), [JOURNAL], "{here}");
        if same_order {
            assert_eq!(files, whole, "{here}");
        } else {
            assert_eq!(sorted_texts(&files), texts, "{here}");
        }
        if first.is_ok_and(|r| r.out.unsaved.is_none()) {
            return;
        }
    }
    panic!("it never ended");
}

#[test]
fn a_crawl_stopped_at_any_operation_goes_on_to_the_same_files_and_fetches_no_page_twice() {
    std::thread::scope(|s| {
        for width in 1..6 {
            s.spawn(move || {
                for last_first in [false, true] {
                    stop_everywhere(&listed_site(), None, width, last_first, true, Duration::ZERO);
                    stop_everywhere(&linked_site(), None, width, last_first, width == 1, Duration::ZERO);
                }
            });
        }
    });
}

#[test]
fn it_does_so_too_when_the_crawl_is_far_ahead_of_the_renames() {
    let mut part = listed_site();
    part.pages.retain(|(p, _)| !matches!(*p, "/x/y" | "/X/y"));
    let slow = Duration::from_millis(1);
    std::thread::scope(|s| {
        for (width, last_first) in [(1, false), (4, true)] {
            let part = &part;
            s.spawn(move || stop_everywhere(&listed_site(), None, width, last_first, true, slow));
            s.spawn(move || stop_everywhere(&listed_site(), Some(part), width, last_first, true, slow));
        }
    });
}

#[test]
fn so_does_one_that_goes_on_with_a_crawl_whose_pages_failed_which_gives_others_new_numbers() {
    let mut part = listed_site();
    part.pages.retain(|(p, _)| !matches!(*p, "/x/y" | "/X/y"));
    for width in 1..6 {
        for last_first in [false, true] {
            stop_everywhere(&listed_site(), Some(&part), width, last_first, true, Duration::ZERO);
        }
    }
}

#[test]
fn a_journal_cut_at_any_byte_or_with_a_line_that_is_not_its_own_still_leads_to_every_page() {
    let dir = Dir::new();
    crawl_into(&dir, &listed_site(), Way::default()).unwrap();
    let (files, journal) = (dir.seen(), fs::read_to_string(dir.journal()).unwrap());
    let goes_on = |broken: &str, what: &str| {
        let dir = Dir::new();
        fs::create_dir(dir.out()).unwrap();
        files.iter().for_each(|(name, text)| fs::write(dir.out().join(name), text).unwrap());
        fs::write(dir.journal(), broken).unwrap();
        crawl_into(&dir, &listed_site(), resumed()).unwrap_or_else(|r| panic!("{what}: {}", r.why));
        assert_eq!(dir.seen(), files, "{what}");
    };
    for cut in 0..journal.len() {
        goes_on(&journal[..cut], &format!("cut at {cut}"));
    }
    let lines: Vec<&str> = journal.split('\n').collect();
    for bad in [
        "",
        "{}",
        "[]",
        "null",
        "7",
        "\"found\"",
        "{\"found\":7}",
        "{\"found\":\"https://e.com/q\"}",
        "{\"found\":\"https://e.com/q\",\"depth\":-1}",
        "{\"found\":\"https://other.com/\",\"depth\":1}",
        "{\"found\":\"file:///etc/passwd\",\"depth\":1}",
        "{\"found\":\"https://e.com/\",\"depth\":0}",
        "{\"page\":0,\"url\":\"https://e.com/\",\"number\":0}",
        "{\"page\":99,\"url\":\"https://e.com/\",\"number\":1}",
        "{\"page\":18446744073709551615,\"number\":1}",
        "{\"page\":1.5,\"number\":1}",
        "{\"moved\":99}",
        "{\"moved\":\"0\"}",
        "{\"lost\":99}",
        "{\"lost\":4}",
        "{\"page\":",
        "\0\0\0",
        "../../etc/passwd",
    ] {
        for at in 1..lines.len() {
            let mut broken = lines.clone();
            broken.insert(at, bad);
            goes_on(&broken.join("\n"), &format!("{bad} as line {}", at + 1));
        }
    }
}

#[test]
fn what_a_journal_says_about_its_files_is_not_believed() {
    for number in ["0", "2", "7", "9999", "18446744073709551615"] {
        let dir = Dir::new();
        let first = crawl_into(&dir, &listed_site(), Way::default()).unwrap();
        let files = dir.seen();
        let j = fs::read_to_string(dir.journal()).unwrap();
        let odd = j.replace("\"number\":1}", &format!("\"number\":{number}}}")).replace("\"number\":3}", &format!("\"from\":{number},\"number\":1}}"));
        fs::write(dir.journal(), odd).unwrap();
        let again = crawl_into(&dir, &listed_site(), resumed()).unwrap();
        assert_eq!(again.out.pages.len(), first.out.pages.len());
        assert_eq!(dir.seen(), files);
    }
}

#[test]
fn resume_goes_on_only_with_the_crawl_it_is_asked_for() {
    let (dir, site) = (Dir::new(), linked_site());
    let out = dir.out().display().to_string();
    let terms = || vec!["--exclude /z".to_owned()];
    crawl_into(&dir, &site, Way { terms: terms(), ..Way::default() }).unwrap();
    let refusal = |w: Way| crawl_into(&dir, &site, w).err().unwrap();
    let r = refusal(resumed());
    assert_eq!(
        (r.code, r.why),
        (
            2,
            format!(
                "The crawl in {out} was started with --exclude /z, and this one has no options that choose pages. Give the same ones, or leave out --resume to start over."
            )
        )
    );
    let r = refusal(Way { start: "http://e.com/", terms: terms(), ..resumed() });
    assert!(r.code == 2 && r.why.starts_with(&format!("The crawl in {out} is of https://e.com/, not of http://e.com/. ")), "{}", r.why);
    let r = refusal(Way { start: "https://other.com/", ..resumed() });
    assert!(
        r.code == 2 && r.why.starts_with(&format!("{out} has no crawl of https://other.com/ to go on with. It has .newscrawler-crawl-e.com.jsonl. ")),
        "{}",
        r.why
    );
    let same = crawl_into(&dir, &site, Way { width: 9, limit: 1000, terms: terms(), ..resumed() }).unwrap();
    assert_eq!(same.fetched, ["/gone"]);
    for (text, says) in [
        ("Dear diary\n", "is not a journal of newscrawler"),
        ("{\"newscrawler-crawl\":2,\"url\":\"https://e.com/\"}\n", "was written by another version of newscrawler"),
        ("{\"url\":\"https://e.com/\"}\n", "is not a journal of newscrawler"),
        ("x", "is not a journal of newscrawler"),
    ] {
        fs::write(dir.journal(), text).unwrap();
        let r = refusal(resumed());
        assert!(r.code == 2 && r.why.contains(says), "{}", r.why);
        assert_eq!(fs::read_to_string(dir.journal()).unwrap(), text);
    }
}

#[test]
fn a_page_whose_file_is_gone_is_fetched_again_one_that_a_person_changed_is_not() {
    let (dir, site) = (Dir::new(), linked_site());
    // A folder without a crawl gets one.
    crawl_into(&dir, &site, resumed()).unwrap();
    let files = dir.seen();
    let at = |k: usize| dir.out().join(&files[k].0);
    let mine = format!("{}\nMy own note.\n", files[3].1);
    fs::remove_file(at(2)).unwrap();
    fs::write(at(3), &mine).unwrap();
    fs::write(at(4), "").unwrap();
    let again = crawl_into(&dir, &site, resumed()).unwrap();
    assert_eq!(again.fetched, ["/b", "/gone", "/d"]);
    let now = dir.seen();
    assert!(now[2] == files[2] && now[4] == files[4] && now[3].1 == mine);
}

#[test]
fn a_crawl_into_the_folder_of_an_earlier_one_replaces_its_pages() {
    let (dir, site) = (Dir::new(), linked_site());
    fs::create_dir(dir.out()).unwrap();
    for name in ["0001-e.com.md", "0002-e.com_a.md", "0003-e.com_b.md", "0009-e.com_g.md", "0044-e.com_old.md", "notes.txt"] {
        fs::write(dir.out().join(name), "old").unwrap();
    }
    let ran = crawl_into(&dir, &site, Way { width: 4, last_first: true, ..Way::default() }).unwrap();
    let names: Vec<String> = site.promised(&ran.out).into_iter().map(|(n, _)| n).collect();
    let seen = dir.seen();
    assert!(seen.iter().all(|(name, text)| names.contains(name) == (text != "old")));
    assert!(seen.len() >= names.len() + 2);
}

#[test]
fn a_folder_without_file_locks_takes_a_crawl_and_one_that_is_at_work_is_left_alone() {
    let (dir, site) = (Dir::new(), linked_site());
    let locked = |lock| Faults { lock: Some(lock), ..Faults::default() };
    let cut = Faults { left: AtomicU64::new(12), ..locked(ErrorKind::Unsupported) };
    assert!(crawl_into(&dir, &site, Way { faults: cut, ..Way::default() }).unwrap().out.unsaved.is_some());
    let journal = fs::read_to_string(dir.journal()).unwrap();
    let r = crawl_into(&dir, &site, Way { faults: locked(ErrorKind::WouldBlock), ..resumed() }).err().unwrap();
    assert_eq!((r.code, r.why), (1, format!("Another crawl is writing to {}. Use --resume when it has ended.", dir.out().display())));
    assert_eq!(crawl_into(&dir, &site, Way { faults: locked(ErrorKind::WouldBlock), ..Way::default() }).err().unwrap().why, "late");
    assert_eq!(fs::read_to_string(dir.journal()).unwrap(), journal);
    let again = crawl_into(&dir, &site, Way { faults: locked(ErrorKind::Unsupported), ..resumed() }).unwrap();
    assert_eq!(dir.seen(), site.promised(&again.out));
}

#[test]
fn a_file_that_is_held_open_for_a_while_does_not_end_a_crawl_one_that_stays_so_does() {
    let (dir, site) = (Dir::new(), linked_site());
    let held = |denied| Faults { denied, ..Faults::default() };
    crawl_into(&dir, &site, Way { limit: 4, tries: 3, faults: held(3), ..Way::default() }).unwrap();
    let again = crawl_into(&dir, &site, Way { width: 3, last_first: true, tries: 3, faults: held(3), ..resumed() }).unwrap();
    assert_eq!(again.out.unsaved, None);
    assert_eq!(dir.seen(), site.promised(&again.out));
    assert_eq!(dir.hidden(), [JOURNAL]);
    assert_eq!(crawl_into(&dir, &site, Way { tries: 3, faults: held(5), ..resumed() }).err().unwrap().code, 1);
}
