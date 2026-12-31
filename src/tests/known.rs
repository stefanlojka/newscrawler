//! What `crawl --update` keeps between two crawls.

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        let path = std::env::temp_dir().join(format!("newscrawler-known-{:016x}", u64::from_ne_bytes(crate::login::random())));
        fs::create_dir(&path).unwrap();
        Dir(path)
    }

    fn at(&self) -> PathBuf {
        self.0.join(".newscrawler-crawl-e.com.known")
    }

    fn open(&self) -> Known {
        Known::open(self.at(), &ScrapeSpec::default(), "").unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn stamp(etag: &str) -> Option<Stamp> {
    Some(Stamp { etag: etag.into(), modified: String::new() })
}

fn landing(url: &str, status: u16, text: &str) -> Landing {
    Before { url: url.into(), title: "T \"x\"".into(), links: vec!["https://e.com/l".into()], markdown: text.into(), ..Before::default() }
        .landing()
        .with_status(status)
}

impl Landing {
    fn with_status(mut self, status: u16) -> Landing {
        if let Scraped::Page(p) = &mut self.got {
            p.status = status;
        }
        self
    }
}

const A: &str = "https://e.com/a";
const B: &str = "https://e.com/b";

#[test]
fn a_page_comes_back_as_it_was() {
    let dir = Dir::new();
    let k = dir.open();
    k.keep(A, stamp("\"1\""), true, &landing(A, 200, "one\nline \u{1f600} \\ end"));
    k.keep(B, stamp("\"b\""), false, &landing(B, 200, "b"));
    k.keep(A, stamp("\"2\""), true, &landing(A, 200, "two\nlines"));
    for k in [k, dir.open()] {
        let p = k.page(A, true).unwrap();
        assert_eq!((p.stamp.etag.as_str(), p.markdown.as_str(), p.title.as_str(), p.links.len()), ("\"2\"", "two\nlines", "T \"x\"", 1));
        assert_eq!(p.stamp.headers(), [("If-None-Match".to_owned(), "\"2\"".to_owned())]);
        // Its links were not looked for, so it is of no use where they are.
        assert!(k.page(B, false).is_some() && k.page(B, true).is_none() && k.page("https://e.com/c", false).is_none());
    }
}

#[test]
fn a_page_is_forgotten_when_it_is_gone_and_not_when_the_site_is_busy() {
    let dir = Dir::new();
    let k = dir.open();
    let has = |k: &Known| k.page(A, true).is_some();
    let first = || k.keep(A, stamp("1"), true, &landing(A, 200, "one"));
    first();
    for status in [429, 500, 503, 403] {
        k.keep(A, stamp("2"), true, &landing(A, status, "no"));
        assert_eq!(k.page(A, true).unwrap().markdown, "one", "{status}");
    }
    k.keep(A, None, true, &landing(A, 404, "gone"));
    assert!(!has(&k));
    first();
    k.keep(A, None, true, &landing(A, 200, "another, of which the site tells no version"));
    assert!(!has(&k));
    k.close(&[]);
    assert!(!has(&dir.open()));
}

#[test]
fn closing_leaves_only_what_counts_and_says_which_files_are_left_over() {
    let dir = Dir::new();
    let k = dir.open();
    for n in 0..50 {
        k.keep(A, stamp(&n.to_string()), true, &landing(A, 200, &"x".repeat(1000)));
    }
    k.keep(B, stamp("b"), true, &landing(B, 200, "b"));
    assert_eq!(k.close(&[A, B]), []);
    assert!(fs::metadata(dir.at()).unwrap().len() < 2500);
    let k = dir.open();
    assert_eq!((k.page(A, true).unwrap().stamp.etag, k.page(B, true).unwrap().markdown), ("49".into(), "b".into()));
    // A page that isn't there this time keeps its number.
    assert_eq!(k.close(&["https://e.com/new", A]), [(A.to_owned(), 1)]);
    assert_eq!(dir.open().close(&[B]), [(B.to_owned(), 2)]);
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn other_options_make_other_pages_of_the_same_files() {
    let dir = Dir::new();
    let k = dir.open();
    k.keep(A, stamp("1"), true, &landing(A, 200, "one"));
    k.close(&[B, A]);
    let secret = ScrapeSpec { headers: vec![("Cookie".into(), "s3cret".into())], ..ScrapeSpec::default() };
    let k = Known::open(dir.at(), &secret, "").unwrap();
    assert!(k.page(A, false).is_none());
    assert_eq!(k.close(&[A]), [(A.to_owned(), 2)]);
    assert!(!fs::read_to_string(dir.at()).unwrap().contains("s3cret"));
    let full = ScrapeSpec { only_main_content: false, ..ScrapeSpec::default() };
    let of = |spec: &ScrapeSpec, agent: &str| made(spec, agent);
    let all = [of(&ScrapeSpec::default(), ""), of(&secret, ""), of(&full, ""), of(&full, "me")];
    assert!((0..4).all(|i| (0..i).all(|j| all[i] != all[j])));
}

#[test]
fn what_is_cut_off_or_damaged_costs_only_what_comes_after_it() {
    let dir = Dir::new();
    let k = dir.open();
    k.keep(A, stamp("1"), true, &landing(A, 200, "one"));
    k.keep(B, stamp("1"), true, &landing(B, 200, "b"));
    drop(k);
    let whole = fs::read(dir.at()).unwrap();
    let lines: Vec<usize> = whole.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| i + 1).collect();
    for cut in 0..=whole.len() {
        fs::write(dir.at(), &whole[..cut]).unwrap();
        let k = dir.open();
        assert_eq!((k.page(A, true).is_some(), k.page(B, true).is_some()), (cut >= lines[1], cut >= lines[2]), "cut at {cut}");
        k.keep(B, stamp("2"), true, &landing(B, 200, "again"));
        assert_eq!(dir.open().page(B, true).unwrap().markdown, "again", "cut at {cut}");
    }
    for junk in [&b"\xff\xfe\n\n"[..], b"[]\n", b"{\"newscrawler-known\":2}\n", b"# notes\n"] {
        fs::write(dir.at(), junk).unwrap();
        assert!(dir.open().page(A, false).is_none());
    }
}

#[cfg(unix)]
#[test]
fn a_link_is_replaced_and_not_followed() {
    let dir = Dir::new();
    let other = dir.0.join("other");
    fs::write(&other, "precious").unwrap();
    for name in [dir.at(), dir.0.join(".newscrawler-crawl-e.com.known-next")] {
        std::os::unix::fs::symlink(&other, name).unwrap();
    }
    let k = dir.open();
    k.keep(A, stamp("1"), true, &landing(A, 200, "one"));
    k.close(&[A]);
    assert!(dir.open().page(A, true).is_some());
    assert_eq!(fs::read_to_string(&other).unwrap(), "precious");
}

#[test]
fn a_file_with_another_name_is_replaced_and_not_written_to() {
    let dir = Dir::new();
    let other = dir.0.join("other");
    fs::write(&other, "precious").unwrap();
    fs::hard_link(&other, dir.at()).unwrap();
    let k = dir.open();
    k.keep(A, stamp("1"), true, &landing(A, 200, "one"));
    assert!(dir.open().page(A, true).is_some());
    assert_eq!(fs::read_to_string(&other).unwrap(), "precious");
}
