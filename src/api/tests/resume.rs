//! Crawls that go on from the notes of an earlier run.
use super::*;

/// What a run fetched, the pages that came with their index, and its notes in the order a host keeps
/// them: a page's own comes after what was found on it.
#[derive(Default)]
struct Run {
    fetched: Vec<String>,
    pages: Vec<(usize, String)>,
    notes: Vec<Note>,
}

/// Runs a crawl to its end, or until `most` fetches have landed.
fn follow(c: &mut Crawl, site: &Site, width: usize, most: u64) -> Run {
    let mut r = Run::default();
    let mut out: Vec<Task> = vec![];
    let mut now = 0;
    while now < most {
        match if out.len() < width { c.next(now) } else { Step::Busy } {
            Step::Fetch(t) => {
                if t.purpose == Purpose::Page {
                    r.fetched.push(short(&t.url));
                }
                out.push(t);
            }
            Step::Wait { ms } => now += ms,
            Step::Busy => {
                let t = out.remove(0);
                now += 1;
                let came = c.landed(&t, answer(site, &t), now);
                r.notes.append(&mut c.notes);
                if came {
                    r.pages.push((t.index, short(&t.url)));
                    r.notes.push(Note::Kept { index: t.index });
                }
            }
            Step::Done => break,
        }
    }
    r
}

fn spec() -> CrawlSpec {
    CrawlSpec { url: "https://e.com/".into(), ..CrawlSpec::default() }
}

fn noting(spec: CrawlSpec) -> Crawl {
    let mut c = Crawl::new(spec).unwrap();
    c.take_notes();
    c
}

/// A crawl with these notes taken back. Every one of them has to be good.
fn going_on(spec: CrawlSpec, notes: &[Note]) -> Crawl {
    let mut c = noting(spec);
    for n in notes {
        assert!(c.recall(n), "{n:?}");
    }
    c
}

fn kept(notes: &[Note]) -> Vec<usize> {
    notes.iter().filter_map(|n| if let Note::Kept { index } = n { Some(*index) } else { None }).collect()
}

fn winding() -> Site {
    site_of(&[
        ("/robots.txt", "User-agent: *\nDisallow: /secret\n"),
        ("/sitemap.xml", "<urlset><url><loc>https://e.com/map/only</loc></url><url><loc>https://e.com/secret/map</loc></url></urlset>"),
        ("/", "/a /old /b/ /secret/x /gone"),
        ("/a", "/b /c /a#top /old2"),
        ("/old", "-> /new"),
        ("/old2", "-> /new"),
        ("/new", "/d /slash"),
        ("/slash", "-> /slash/"),
        ("/slash/", "/e"),
        ("/b/", ""),
        ("/c", "/secret/y /"),
        ("/d", ""),
        ("/e", ""),
        ("/map/only", "/f"),
        ("/f", ""),
    ])
}

#[test]
fn a_crawl_that_ends_after_any_note_goes_on_to_the_same_pages_in_the_same_order_and_fetches_none_twice() {
    let mut whole = noting(spec());
    let mut all = follow(&mut whole, &winding(), 1, 1000);
    assert_eq!(all.pages.len(), 10);
    assert_eq!(whole.settled(), whole.found());
    all.pages.sort();
    for cut in 0..=all.notes.len() {
        let before = &all.notes[..cut];
        let mut c = going_on(spec(), before);
        let rest = follow(&mut c, &winding(), 1, 1000);
        let had: Vec<_> = all.pages.iter().filter(|p| kept(before).contains(&p.0)).cloned().collect();
        assert!(had.iter().all(|(_, url)| !rest.fetched.contains(url)));
        let mut together = [had, rest.pages].concat();
        together.sort();
        assert_eq!(together, all.pages, "cut at {cut}");
        assert!(rest.fetched.contains(&"/gone".to_owned()));
        assert_eq!((c.blocked.len(), c.errors.len()), (whole.blocked.len(), 1));
    }
}

#[test]
fn however_often_a_crawl_is_stopped_and_however_many_pages_it_fetches_at_once_it_gets_all_of_them() {
    for width in 1..9 {
        for step in 1..12 {
            let mut notes = vec![];
            let mut came = vec![];
            for _ in 0..60 {
                let mut c = going_on(CrawlSpec { concurrency: width, ..spec() }, &notes);
                // robots.txt, the sitemap and the page that is always missing land first.
                let r = follow(&mut c, &winding(), width, step + 3);
                notes.extend(r.notes);
                for (_, url) in r.pages {
                    assert!(!came.contains(&url));
                    came.push(url);
                }
            }
            assert_eq!(came.len(), 10, "width {width}, step {step}");
        }
    }
}

#[test]
fn a_login_in_a_link_or_a_redirect_is_in_no_note_and_the_link_is_followed_without_it() {
    let site = site_of(&[
        ("/robots.txt", "User-agent: *\nDisallow: /no\n"),
        ("/sitemap.xml", "<urlset><url><loc>https://user:secret@e.com/map</loc></url></urlset>"),
        ("/", "https://user:secret@e.com/a /a https://secret@e.com/no https://user:secret@other.com/ /old /@b"),
        ("/map", ""),
        ("/a", ""),
        ("/@b", ""),
        ("/old", "-> https://user:secret@e.com/new"),
        ("/new", ""),
    ]);
    let mut c = noting(spec());
    let r = follow(&mut c, &site, 1, 1000);
    assert_eq!(r.fetched, ["/", "/map", "/a", "/old", "/@b"]);
    assert_eq!(c.blocked, ["https://e.com/no"]);
    assert!(c.errors.len() == 1 && c.errors[0].url == "https://e.com/old");
    assert!(c.errors[0].error.contains("https://e.com/new with a login"));
    assert!(!format!("{:?}", r.notes).contains("secret"));
}

#[test]
fn a_sitemap_that_could_not_be_read_at_first_is_read_later() {
    let without = winding().into_iter().filter(|x| x.0 != "/sitemap.xml").collect();
    let first = follow(&mut noting(spec()), &without, 1, 1000);
    assert!(!first.fetched.contains(&"/map/only".to_owned()));
    let again = follow(&mut going_on(spec(), &first.notes), &winding(), 1, 1000);
    assert_eq!(again.fetched, ["/gone", "/map/only", "/f"]);
}

#[test]
fn a_higher_limit_goes_on_where_the_lower_one_ended() {
    let limit = |limit| CrawlSpec { limit, ..spec() };
    let first = follow(&mut noting(limit(3)), &winding(), 1, 1000);
    assert_eq!(first.pages.len(), 3);
    assert!(follow(&mut going_on(limit(3), &first.notes), &winding(), 1, 1000).fetched.is_empty());
    assert_eq!(follow(&mut going_on(limit(5), &first.notes), &winding(), 1, 1000).pages.len(), 2);
    assert_eq!(follow(&mut going_on(spec(), &first.notes), &winding(), 1, 1000).pages.len(), 7);
}

#[test]
fn robots_txt_counts_as_it_is_now_not_as_it_was() {
    let first = follow(&mut noting(spec()), &winding(), 1, 4);
    let mut other = winding();
    other.extend(site_of(&[("/robots.txt", "User-agent: *\nDisallow: /b\n"), ("/secret/x", "")]));
    let mut again = going_on(spec(), &first.notes);
    let r = follow(&mut again, &other, 1, 1000);
    assert!(r.fetched.contains(&"/secret/x".to_owned()));
    assert!(!r.fetched.contains(&"/b/".to_owned()));
    assert_eq!(again.blocked, ["https://e.com/b/"]);
}

#[test]
fn a_page_that_was_lost_is_fetched_again_and_keeps_its_place() {
    let all = follow(&mut noting(spec()), &winding(), 1, 1000);
    let mut again = going_on(spec(), &all.notes);
    assert!(again.recall(&Note::Lost { index: 2 }));
    assert!(!again.recall(&Note::Lost { index: 2 }));
    let there: Vec<_> = all.pages.into_iter().filter(|p| p.0 == 2).collect();
    assert_eq!(follow(&mut again, &winding(), 1, 1000).pages, there);
}

fn found(url: &str, hops: usize) -> Note {
    Note::Found { url: url.into(), depth: 1, hops }
}

#[test]
fn a_note_that_this_crawl_cant_have_made_is_refused() {
    let mut c = noting(CrawlSpec { url: "https://e.com/docs/".into(), exclude_paths: strings(&["/no"]), ..CrawlSpec::default() });
    assert!(!c.recall(&found("https://other.com/docs/", 0)));
    assert!(!c.recall(&found("https://e.com/elsewhere", 0)));
    assert!(!c.recall(&Note::Kept { index: 0 }));
    assert!(c.recall(&found("https://e.com/docs/", 0)));
    // Each page is found once, unless it redirected to its own address.
    assert!(!c.recall(&found("https://e.com/docs/", 0)));
    assert!(c.recall(&found("https://e.com/docs/", 1)));
    assert!(!c.recall(&found("https://e.com/docs/", 1)));
    assert!(c.recall(&found("https://e.com/docs/a", 0)));
    for bad in ["https://e.com/docs/no", "http://169.254.169.254/docs/", "file:///docs/a", "", "docs", "https://e.com/docs/x.zip"] {
        assert!(!c.recall(&found(bad, 0)), "{bad}");
    }
    assert!(!c.recall(&found("https://e.com/docs/b", 11)));
    assert!(c.recall(&Note::Kept { index: 0 }));
    assert!(!c.recall(&Note::Kept { index: 0 }));
    assert!(!c.recall(&Note::Moved { index: 0 }));
    assert!(c.recall(&Note::Moved { index: 1 }));
    assert!(!c.recall(&Note::Lost { index: 1 }));
    for index in [3, 1 << 40, usize::MAX] {
        assert!(!c.recall(&Note::Kept { index }) && !c.recall(&Note::Moved { index }) && !c.recall(&Note::Lost { index }));
    }
    assert!(c.found() == 3 && c.settled() == 2);
}

#[test]
fn a_pages_place_counts_the_pages_before_it_that_still_may_come() {
    let mut c = noting(spec());
    for p in ["", "1", "2", "3", "4", "5"] {
        assert!(c.recall(&found(&format!("https://e.com/{p}"), 0)));
    }
    assert_eq!(c.place(5), 5);
    assert!(c.recall(&Note::Moved { index: 3 }) && c.recall(&Note::Moved { index: 1 }));
    assert_eq!([5, 3, 2, 1, 0].map(|i| c.place(i)), [3, 2, 1, 1, 0]);
    assert_eq!(c.settled(), 0);
    assert!(c.recall(&Note::Kept { index: 0 }));
    assert_eq!(c.settled(), 2);
}

#[test]
fn without_notes_nothing_is_kept_for_later() {
    let r = follow(&mut Crawl::new(spec()).unwrap(), &winding(), 1, 1000);
    assert_eq!((r.pages.len(), r.notes.len()), (10, 10));
    assert_eq!(kept(&r.notes).len(), 10);
}
