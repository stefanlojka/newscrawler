use super::super::scope::{any_match, patterns};
use super::*;

/// Runs a job to its end, with at most `width` fetches out at once, and answers the pages in the
/// order they were fetched. The oldest fetch lands first.
fn drive(c: &mut Crawl, site: &Site, width: usize) -> Vec<String> {
    let mut out: Vec<Task> = vec![];
    let mut pages = vec![];
    let mut now = 0;
    for _ in 0..10_000 {
        match if out.len() < width { c.next(now) } else { Step::Busy } {
            Step::Fetch(t) => out.push(t),
            Step::Wait { ms } => now += ms,
            Step::Busy => {
                let t = out.remove(0);
                now += 1;
                if c.landed(&t, answer(site, &t), now) {
                    pages.push(short(&t.url));
                }
            }
            Step::Done => return pages,
        }
    }
    panic!("the crawl does not end")
}

fn site() -> Site {
    site_of(&[
        ("/robots.txt", "User-agent: *\nDisallow: /secret\n"),
        ("/", "/a /b/ /secret/x /gone https://other.com/ https://docs.e.com/d /logo.png"),
        ("/a", "/b /c /a#top"),
        ("/b/", ""),
        ("/c", "/"),
        ("https://docs.e.com/d", ""),
        ("https://other.com/", ""),
    ])
}

fn spec() -> CrawlSpec {
    CrawlSpec { url: "https://e.com/".into(), ..CrawlSpec::default() }
}

fn new(spec: CrawlSpec) -> Crawl {
    Crawl::new(spec).unwrap()
}

fn run(spec: CrawlSpec, site: &Site) -> Vec<String> {
    drive(&mut new(spec), site, 1)
}

#[test]
fn a_crawl_visits_each_page_once_in_order_and_keeps_out_of_what_robots_txt_forbids() {
    let mut c = new(CrawlSpec { url: "e.com".into(), ..CrawlSpec::default() });
    assert_eq!(drive(&mut c, &site(), 1), ["/", "/a", "/b/", "/c"]);
    assert_eq!(c.blocked, ["https://e.com/secret/x"]);
    assert!(c.errors.len() == 1 && c.errors[0].url == "https://e.com/gone");
    assert!(c.is_done() && c.counts().0 == 4);
    assert_eq!(drive(&mut new(spec()), &site(), 8).len(), 4);
}

#[test]
fn a_failed_page_gives_its_place_back_and_the_limit_holds_at_any_width() {
    for concurrency in 1..9 {
        for limit in 1..5 {
            assert_eq!(drive(&mut new(CrawlSpec { limit, concurrency, ..spec() }), &site(), 64).len(), limit);
        }
    }
}

#[test]
fn depth_subdomains_and_other_sites() {
    assert_eq!(run(CrawlSpec { max_depth: 0, ..spec() }, &site()), ["/"]);
    assert_eq!(run(CrawlSpec { max_depth: 1, ..spec() }, &site()), ["/", "/a", "/b/"]);
    assert!(run(CrawlSpec { subdomains: true, ..spec() }, &site()).contains(&"https://docs.e.com/d".to_owned()));
    assert!(run(CrawlSpec { external: true, ..spec() }, &site()).contains(&"https://other.com/".to_owned()));
}

#[test]
fn a_crawl_stays_under_its_start_path_unless_the_entire_domain_is_asked_for() {
    let pages = site_of(&[("/docs", "/docs/a /blog/b"), ("/docs/a", ""), ("/blog/b", "")]);
    let docs = || CrawlSpec { url: "https://e.com/docs".into(), ..CrawlSpec::default() };
    assert_eq!(run(docs(), &pages), ["/docs", "/docs/a"]);
    assert_eq!(run(CrawlSpec { entire_domain: true, ..docs() }, &pages), ["/docs", "/docs/a", "/blog/b"]);
}

#[test]
fn patterns_match_anywhere_in_the_path_exclude_wins_and_the_start_page_is_always_fetched() {
    let pages = site_of(&[("/", "/blog/a /blog/draft-b /about /x?p=blog"), ("/blog/a", ""), ("/blog/draft-b", ""), ("/about", ""), ("/x?p=blog", "")]);
    let c = CrawlSpec { include_paths: strings(&["blog"]), exclude_paths: strings(&["/draft-\\w+$"]), ..spec() };
    assert_eq!(run(c, &pages), ["/", "/blog/a"]);
    assert_eq!(run(CrawlSpec { exclude_paths: strings(&["^/blog"]), ..spec() }, &pages), ["/", "/about", "/x?p=blog"]);
    assert_eq!(run(CrawlSpec { include_paths: strings(&["p=blog$"]), patterns_on_url: true, ..spec() }, &pages), ["/", "/x?p=blog"]);
}

#[test]
fn a_pattern_that_cannot_be_read_or_would_take_long_is_refused() {
    for p in ["(", "a(?=b)", "(?<!a)b", "(a)\\1", "[z-a]", &"a".repeat(2001)] {
        assert_eq!(patterns(&[p]).unwrap_err().code, "BAD_REQUEST", "{p}");
    }
    assert_eq!(patterns(&["("]).unwrap_err().error, "Invalid path pattern '(': unclosed group.");
    let list = patterns(&["(a+)+$", "(a|aa)*b", "(.*)*x"]).unwrap();
    assert!(!any_match(&list, &format!("/{}!", "a".repeat(20_000))));
}

#[test]
fn sitemaps_read_first_followed_through_an_index_used_alone_or_not_at_all() {
    let pages = site_of(&[
        ("/robots.txt", "Sitemap: https://e.com/index.xml\nSitemap: https://e.com/index.xml\n"),
        ("/index.xml", "<sitemapindex><sitemap><loc> https://e.com/s1.xml </loc></sitemap></sitemapindex>"),
        (
            "/s1.xml",
            "<urlset><url><loc><![CDATA[https://e.com/hidden?a=1&b=2]]></loc></url><url><loc>https://e.com/x&amp;y</loc></url><url><loc>https://other.com/no</loc></url></urlset>",
        ),
        ("/", "/linked"),
        ("/linked", ""),
        ("/hidden?a=1&b=2", "/deep"),
        ("/x&y", ""),
        ("/deep", ""),
    ]);
    assert_eq!(run(spec(), &pages), ["/", "/hidden?a=1&b=2", "/x&y", "/linked", "/deep"]);
    assert_eq!(run(CrawlSpec { sitemap: SitemapUse::Only, ..spec() }, &pages), ["/hidden?a=1&b=2", "/x&y"]);
    assert_eq!(run(CrawlSpec { sitemap: SitemapUse::Skip, ..spec() }, &pages), ["/", "/linked"]);
}

#[test]
fn sitemap_text_entities_and_what_only_looks_like_one() {
    let s = read_sitemap("<loc>a&lt;&#65;&#x42;&bogus;&&amp;&#xD800;&#0;</loc><loc>cut");
    assert_eq!(s.urls, ["a<AB&bogus;&&&#xD800;&#0;"]);
}

#[test]
fn redirects_followed_in_scope_reported_out_of_it_and_never_for_ever() {
    let pages = site_of(&[
        ("/", "/old /away /loop /self"),
        ("/old", "-> /new"),
        ("/new", ""),
        ("/away", "-> .evil.com/"),
        ("/loop", "-> /loop"),
        ("/self", "-> /self/"),
        ("/self/", ""),
    ]);
    let mut c = new(spec());
    assert_eq!(drive(&mut c, &pages, 1), ["/", "/new", "/self/"]);
    assert!(c.errors.len() == 1 && c.errors[0].error.contains("outside this crawl"));
    let mut chain = site_of(&[("/", "-> /1")]);
    chain.extend((1..40).map(|i| (format!("/{i}"), format!("-> /{}", i + 1))));
    let mut d = new(spec());
    assert!(drive(&mut d, &chain, 1).is_empty());
    assert!(d.errors.len() == 1 && d.errors[0].error.contains("more than 10 redirects"));
}

fn waits(step: Step, want: u64) -> bool {
    matches!(step, Step::Wait { ms } if ms == want)
}

#[test]
fn a_crawl_delay_means_one_page_at_a_time_spaced_out() {
    let mut slow = site();
    slow.extend(site_of(&[("/robots.txt", "User-agent: *\nCrawl-delay: 2.5\n")]));
    let mut c = new(CrawlSpec { sitemap: SitemapUse::Skip, ..spec() });
    let robots = fetch(c.next(0));
    c.landed(&robots, answer(&slow, &robots), 10);
    let first = fetch(c.next(20));
    assert!(matches!(c.next(20), Step::Busy));
    assert!(c.landed(&first, answer(&slow, &first), 100));
    assert!(waits(c.next(100), 2500) && waits(c.next(2599), 1));
    fetch(c.next(2600));
    assert_eq!(c.site_delay_ms(), 2500);
    let mut own = new(CrawlSpec { delay_ms: 100, sitemap: SitemapUse::Skip, ..spec() });
    for _ in 0..2 {
        let t = fetch(own.next(0));
        own.landed(&t, answer(&slow, &t), 0);
    }
    assert!(own.width() == 1 && own.site_delay_ms() == 0 && waits(own.next(0), 100));
}

#[test]
fn pages_that_differ_in_their_query_are_one_page_when_asked() {
    let pages = site_of(&[("/", "/p?a=1 /p?a=2 /p"), ("/p?a=1", ""), ("/p?a=2", ""), ("/p", "")]);
    assert_eq!(run(CrawlSpec { ignore_query: true, ..spec() }, &pages), ["/", "/p?a=1"]);
}

fn batch(urls: &[&str]) -> Crawl {
    Crawl::batch(BatchSpec { urls: strings(urls), ..BatchSpec::default() })
}

#[test]
fn a_batch_fetches_what_it_is_given_and_nothing_else() {
    let mut c = batch(&["https://e.com/a", "https://e.com/gone", "https://e.com/a"]);
    assert_eq!(drive(&mut c, &site(), 4), ["/a", "/a"]);
    assert_eq!(c.errors.len(), 1);
    assert!(matches!(batch(&[]).next(0), Step::Done));
}

fn map_spec() -> MapSpec {
    MapSpec { url: "https://e.com/".into(), ..MapSpec::default() }
}

fn mapped(spec: MapSpec, site: &Site, search: &str) -> Vec<String> {
    let mut m = Crawl::map(spec).unwrap();
    drive(&mut m, site, 1);
    m.links(search)
}

#[test]
fn a_map_lists_the_sites_links_once_subdomains_included_unless_told_otherwise() {
    let all = [
        "https://e.com/",
        "https://e.com/a",
        "https://e.com/b",
        "https://e.com/secret/x",
        "https://e.com/gone",
        "https://docs.e.com/d",
        "https://e.com/logo.png",
    ];
    assert_eq!(mapped(map_spec(), &site(), ""), all);
    assert_eq!(mapped(MapSpec { subdomains: false, limit: 2, ..map_spec() }, &site(), ""), all[..2]);
    assert_eq!(mapped(map_spec(), &site(), "DOCS"), ["https://docs.e.com/d"]);
}

#[test]
fn a_job_that_was_stopped_ignores_what_still_comes_in() {
    let mut c = new(CrawlSpec { sitemap: SitemapUse::Skip, ignore_robots: true, ..spec() });
    let t = fetch(c.next(0));
    c.stop();
    assert!(matches!(c.next(0), Step::Done));
    assert!(!c.landed(&t, answer(&site(), &t), 1));
    assert_eq!(c.counts().1, 0);
}

#[test]
fn a_callers_headers_are_for_the_site_it_names() {
    for (from, to, same) in [
        ("https://e.com/a", "https://e.com/x?y", true),
        ("https://e.com/a", "https://e.com:443/", true),
        ("https://e.com/a", "https://E.com/", true),
        ("https://e.com/a", "http://e.com/", false),
        ("https://e.com/a", "https://www.e.com/", false),
        ("https://e.com/a", "https://e.com:8443/", false),
        ("https://e.com/a", "https://e.com.evil.com/", false),
        ("https://e.com/a", "https://e.com@evil.com/", false),
        ("https://e.com/a", "file:///e.com", false),
        ("https://e.com/a", "", false),
        ("http://e.com/", "https://e.com/", true),
        ("http://e.com:80/", "https://e.com:443/", true),
        ("http://e.com:8080/", "https://e.com:8080/", false),
        ("http://e.com/", "https://e.com:8443/", false),
        ("http://e.com/", "https://evil.com/", false),
        ("http://[::1]/", "https://[::1]/", true),
    ] {
        assert_eq!(is_same_site(from, to), same, "{from} {to}");
    }
    assert!(["Authorization", "cookie", "X-Api-Key", "Referer", "X-Anything"].iter().all(|n| is_private_header(n)));
    assert!(!["User-Agent", "accept-language", "Accept"].iter().any(|n| is_private_header(n)));
}

/// Runs a job on its own clock, as `drive` does, against a site that puts tasks off: `waits` says for how
/// long, by path and by how often that path was asked for before. Answers what was fetched, and when it was over.
fn drive_slowly(c: &mut Crawl, site: &Site, width: usize, waits: impl Fn(&str, usize, u64) -> u64) -> (Vec<String>, u64) {
    let mut out: Vec<(Task, usize)> = vec![];
    let mut asked: Vec<String> = vec![];
    let mut now = 0;
    for _ in 0..10_000 {
        match if out.len() < width { c.next(now) } else { Step::Busy } {
            Step::Fetch(t) => {
                let path = short(&t.url);
                let before = asked.iter().filter(|a| **a == path).count();
                asked.push(path);
                out.push((t, before));
            }
            Step::Done => return (asked, now),
            Step::Wait { ms } if out.is_empty() => now += ms,
            Step::Wait { .. } | Step::Busy => {
                let (t, before) = out.remove(0);
                now += 1;
                let wait = waits(&short(&t.url), before, now);
                if wait > 0 && c.put_off(&t, wait, now) {
                    continue;
                }
                let got = if wait > 0 { Landed::Failed(Fault::new("HTTP_ERROR", "HTTP 429")) } else { answer(site, &t) };
                c.landed(&t, got, now);
            }
        }
    }
    panic!("the crawl does not end")
}

fn once(_path: &str, before: usize, _now: u64) -> u64 {
    if before == 0 { 1500 } else { 0 }
}

fn twenty() -> Site {
    let mut pages: Site = (0..20).map(|i| (format!("/p{i}"), String::new())).collect();
    pages.push(("/".into(), (0..20).map(|i| format!(" /p{i}")).collect()));
    pages
}

fn plain(concurrency: usize) -> Crawl {
    new(CrawlSpec { concurrency, sitemap: SitemapUse::Skip, ignore_robots: true, ..spec() })
}

#[test]
fn a_sites_retry_after_holds_the_whole_crawl_once_and_no_page_is_lost() {
    let mut c = plain(8);
    // The start page, then everything until second 2 is put off: eight pages at once, for one pause.
    let (asked, over) = drive_slowly(&mut c, &twenty(), 8, |path, _, now| if path != "/" && now < 2000 { 2000 } else { 0 });
    assert!(c.counts().1 == 21 && c.errors.is_empty());
    assert_eq!(asked.len(), 21 + 8);
    assert!(over > 2000 && over < 2100);
    assert_eq!(c.told, ["The site asks for a pause, so nothing is fetched for 2 s."]);
}

#[test]
fn a_pause_that_is_too_long_ends_the_crawl_with_errors_not_with_a_request_for_every_page() {
    let mut c = plain(2);
    let (asked, over) = drive_slowly(&mut c, &twenty(), 2, |path, _, _| if path == "/" { 0 } else { 31_000 });
    assert!(asked.len() <= 5 && over < 100);
    assert!(c.counts().1 == 1 && c.errors.len() == 20);
    assert_eq!(c.errors[0].error, "HTTP 429");
    assert_eq!(c.errors.iter().filter(|e| e.error.starts_with("not fetched")).count(), 16);
    assert!(c.told.len() == 1 && c.told[0].contains("so 16 more page(s) were not fetched"));
}

#[test]
fn all_pauses_together_have_a_limit_whatever_a_site_answers() {
    let mut c = plain(8);
    let (asked, over) = drive_slowly(&mut c, &twenty(), 8, |path, _, _| u64::from(path != "/"));
    assert!(over <= 31_000 && asked.len() < 300 && c.errors.len() == 20);
}

#[test]
fn one_page_that_is_always_put_off_or_for_very_long_does_not_cost_the_others() {
    let mut c = plain(4);
    let (asked, over) = drive_slowly(&mut c, &twenty(), 4, |path, _, _| match path {
        "/p3" => 1000,
        "/p9" => 3_600_000,
        _ => 0,
    });
    assert!(c.counts().1 == 19 && over < 6000);
    let mut bad: Vec<_> = c.errors.iter().map(|e| e.url.as_str()).collect();
    bad.sort_unstable();
    assert_eq!(bad, ["https://e.com/p3", "https://e.com/p9"]);
    assert_eq!(asked.iter().filter(|a| *a == "/p3").count(), 6);
}

#[test]
fn robots_txt_and_sitemaps_are_asked_for_again_too_in_a_crawl_and_in_a_map() {
    let pages = site_of(&[
        ("/robots.txt", "User-agent: *\nDisallow: /no\n"),
        ("/sitemap.xml", "<urlset><loc>https://e.com/a</loc><loc>https://e.com/no</loc></urlset>"),
        ("/", ""),
        ("/a", ""),
    ]);
    let mut c = new(CrawlSpec { concurrency: 1, ..spec() });
    let (asked, over) = drive_slowly(&mut c, &pages, 1, once);
    assert_eq!(asked, ["/robots.txt", "/robots.txt", "/sitemap.xml", "/sitemap.xml", "/", "/", "/a", "/a"]);
    assert!(over >= 6000 && c.told.len() == 4 && c.errors.is_empty());
    let mut m = Crawl::map(map_spec()).unwrap();
    drive_slowly(&mut m, &pages, 1, once);
    assert_eq!(m.links(""), ["https://e.com/a", "https://e.com/no", "https://e.com/"]);
}

#[test]
fn a_pause_leaves_the_sites_crawl_delay_as_it_is_and_a_sitemap_that_cant_be_waited_for_is_named() {
    let pages = site_of(&[("/robots.txt", "User-agent: *\nCrawl-delay: 5\n"), ("/", "/a"), ("/a", "")]);
    let mut c = new(spec());
    let (asked, over) = drive_slowly(&mut c, &pages, 8, |path, before, _| match (path, before) {
        ("/sitemap.xml", _) => 60_000,
        ("/a", 0) => 1000,
        _ => 0,
    });
    assert_eq!(asked, ["/robots.txt", "/sitemap.xml", "/", "/a", "/a"]);
    assert!((10_000..11_000).contains(&over));
    assert!(c.told.len() == 2 && c.told[0].starts_with("https://e.com/sitemap.xml asks for a longer pause"));
}

#[test]
fn a_site_of_a_batch_that_asks_for_a_pause_gets_it_and_the_others_go_on() {
    let mut c = batch(&["https://e.com/a", "https://e.com/b/", "https://other.com/", "https://docs.e.com/d"]);
    let (asked, over) = drive_slowly(&mut c, &site(), 1, |path, before, _| if path == "/a" && before == 0 { 5000 } else { 0 });
    assert_eq!(asked, ["/a", "https://other.com/", "https://docs.e.com/d", "/b/", "/a"]);
    assert!((5000..5100).contains(&over) && c.errors.is_empty() && c.counts() == (4, 4), "{over} {:?}", c.errors);
    assert_eq!(c.told, ["e.com says that there are too many requests, so it is asked for fewer."]);
}

/// A site with `n` sitemaps of ten pages each. Page 3 of each is a guide.
fn many_sitemaps(n: usize) -> Site {
    let mut pages = site_of(&[("/", "")]);
    let mut index = String::from("<sitemapindex>");
    for s in 0..n {
        index += &format!("<loc>https://e.com/s{s}.xml</loc>");
        let page = |p| if p == 3 { format!("<loc>https://e.com/Guide/{s}</loc>") } else { format!("<loc>https://e.com/x/{s}/{p}</loc>") };
        pages.push((format!("/s{s}.xml"), format!("<urlset>{}", (0..10).map(page).collect::<String>())));
    }
    pages.push(("/sitemap.xml".into(), index));
    pages
}

/// Runs a job to its end and answers how many sitemaps it asked for.
fn sitemaps_read(c: &mut Crawl, site: &Site) -> usize {
    let mut n = 0;
    while let Step::Fetch(t) = c.next(0) {
        n += usize::from(t.purpose == Purpose::Sitemap);
        c.landed(&t, answer(site, &t), 0);
    }
    n
}

#[test]
fn what_a_search_or_a_pattern_drops_does_not_use_up_the_limit_and_without_them_nothing_more_is_read() {
    let site = many_sitemaps(20);
    let mut plain = Crawl::map(MapSpec { limit: 10, ..map_spec() }).unwrap();
    assert!(sitemaps_read(&mut plain, &site) == 3 && plain.links("").len() == 10);
    let mut m = Crawl::map(MapSpec { limit: 10, search: "guide".into(), ..map_spec() }).unwrap();
    assert!(sitemaps_read(&mut m, &site) == 21 && m.links("guide").len() == 10);
    let mut few = Crawl::map(MapSpec { limit: 4, include_paths: strings(&["^/Guide/"]), ..map_spec() }).unwrap();
    assert!(sitemaps_read(&mut few, &site) == 9 && few.links("").len() == 4 && few.told.is_empty());
    assert_eq!(sitemaps_read(&mut new(CrawlSpec { limit: 5, exclude_paths: strings(&["^/x/"]), ..spec() }), &site), 21);
    assert_eq!(sitemaps_read(&mut new(CrawlSpec { limit: 5, ..spec() }), &site), 3);
}

#[test]
fn a_search_ends_after_50_sitemaps_or_ten_seconds_and_says_so() {
    let mut m = Crawl::map(MapSpec { limit: 100, search: "guide".into(), ..map_spec() }).unwrap();
    assert_eq!(sitemaps_read(&mut m, &many_sitemaps(80)), 50);
    assert_eq!(m.links("guide").len(), 49);
    assert!(m.told.len() == 1 && m.told[0].contains("more sitemaps"));
    let mut slow = Crawl::map(MapSpec { limit: 5, search: "guide".into(), ..map_spec() }).unwrap();
    let (mut now, mut read) = (0, 0);
    while let Step::Fetch(t) = slow.next(now) {
        if t.purpose == Purpose::Sitemap {
            read += 1;
            now += t.timeout_ms.min(4000);
        }
        slow.landed(&t, answer(&many_sitemaps(80), &t), now);
    }
    // The index and one sitemap at their own pace, then ten seconds.
    assert_eq!((read, now), (5, 18_000));
    assert_eq!(slow.links("guide").len(), 4);
}

/// Everything a job asks for before any of it comes.
fn asked_now(c: &mut Crawl) -> Vec<Task> {
    std::iter::from_fn(|| if let Step::Fetch(t) = c.next(0) { Some(t) } else { None }).collect()
}

/// `c`, after it has read robots.txt, the index and the first sitemap, each of which is fetched alone.
fn past_the_first_sitemap(mut c: Crawl, site: &Site) -> Crawl {
    for path in ["/robots.txt", "/sitemap.xml", "/s0.xml"] {
        let asked = asked_now(&mut c);
        assert_eq!(asked.iter().map(|t| short(&t.url)).collect::<Vec<_>>(), [path]);
        c.landed(&asked[0], answer(site, &asked[0]), 0);
    }
    c
}

#[test]
fn sitemaps_are_fetched_side_by_side_and_read_in_their_order() {
    let site = many_sitemaps(12);
    let map = || Crawl::map(MapSpec { limit: 100, ..map_spec() }).unwrap();
    let mut one_by_one = map();
    sitemaps_read(&mut one_by_one, &site);
    let mut c = past_the_first_sitemap(map(), &site);
    let mut widest = 0;
    loop {
        let mut asked = asked_now(&mut c);
        if asked.is_empty() {
            break;
        }
        widest = widest.max(asked.len());
        // The last one that was asked for comes first.
        while let Some(t) = asked.pop() {
            c.landed(&t, answer(&site, &t), 0);
        }
    }
    let links = c.links("");
    assert!(c.is_done() && widest == 4 && links.len() == 100);
    assert_eq!(links, one_by_one.links(""));
}

#[test]
fn no_more_sitemaps_are_asked_for_than_the_limit_or_the_site_allows() {
    let site = many_sitemaps(12);
    let asked = |spec| asked_now(&mut past_the_first_sitemap(new(spec), &site)).len();
    // 4 times the limit are listed, and each sitemap has 10.
    assert_eq!(asked(CrawlSpec { limit: 5, ..spec() }), 1);
    assert_eq!(asked(CrawlSpec { limit: 6, ..spec() }), 2);
    assert_eq!(asked(CrawlSpec { limit: 100, ..spec() }), 4);
    assert_eq!(asked(CrawlSpec { concurrency: 1, ..spec() }), 1);
    assert_eq!(asked(CrawlSpec { delay_ms: 100, ..spec() }), 1);
}

#[test]
fn pages_do_not_wait_for_a_sitemap_that_is_not_needed_any_more() {
    let site = many_sitemaps(12);
    // 32 are wanted. The first sitemap had ten, so that takes three more.
    let mut c = past_the_first_sitemap(new(CrawlSpec { limit: 8, concurrency: 3, ..spec() }), &site);
    let maps = asked_now(&mut c);
    assert_eq!(maps.len(), 3);
    c.landed(&maps[0], answer(&site, &maps[0]), 0);
    assert!(asked_now(&mut c).is_empty());
    // This one has more than the others, so the third is not needed.
    let mut big = String::from("<urlset>");
    (0..30).for_each(|i| big += &format!("<loc>https://e.com/big/{i}</loc>"));
    c.landed(&maps[1], Landed::Sitemap(read_sitemap(&big)), 0);
    let pages = asked_now(&mut c);
    assert!(pages.len() == 3 && pages.iter().all(|t| t.purpose == Purpose::Page));
    // The late one changes nothing, whether it comes or asks for a pause.
    let before = c.found();
    assert!(c.put_off(&maps[2], 1000, 0) && c.told.len() == 1);
    assert!(!c.landed(&maps[2], answer(&site, &maps[2]), 0) && c.found() == before);
    for t in &pages {
        c.landed(t, answer(&site, t), 0);
    }
    drive(&mut c, &site, 1);
    assert!(c.is_done());
}

#[test]
fn a_sitemap_that_is_put_off_keeps_its_turn() {
    let site = many_sitemaps(4);
    let map = || Crawl::map(MapSpec { limit: 100, ..map_spec() }).unwrap();
    let mut whole = map();
    sitemaps_read(&mut whole, &site);
    let mut c = past_the_first_sitemap(map(), &site);
    let maps = asked_now(&mut c);
    assert_eq!(maps.len(), 3);
    assert!(c.put_off(&maps[0], 1000, 0));
    c.landed(&maps[2], answer(&site, &maps[2]), 0);
    c.landed(&maps[1], answer(&site, &maps[1]), 0);
    assert!(waits(c.next(0), 1000));
    drive(&mut c, &site, 1);
    assert_eq!(c.links(""), whole.links(""));
}

#[test]
fn the_home_page_with_and_without_its_slash_is_one_page() {
    let pages = site_of(&[
        ("/sitemap.xml", "<urlset><loc>https://e.com</loc><loc>https://e.com/a</loc><loc>https://e.com?q=1</loc></urlset>"),
        ("/", "https://e.com https://docs.e.com https://docs.e.com/ /?q=1"),
        ("/a", ""),
        ("https://e.com?q=1", ""),
    ]);
    assert_eq!(run(spec(), &pages), ["/", "/a", "?q=1"]);
    assert_eq!(mapped(map_spec(), &pages, ""), ["https://e.com", "https://e.com/a", "https://e.com?q=1", "https://docs.e.com"]);
}

#[test]
fn combined_patterns_respect_memory_budget_and_scope_prefix_is_utf8_safe() {
    let heavy: Vec<String> = (0..200).map(|_| ".{400}.{400}".to_owned()).collect();
    let err = patterns(&heavy).unwrap_err();
    assert_eq!(err.code, "BAD_REQUEST");
    assert_eq!(scope_prefix("ä.html"), "");
    assert_eq!(scope_prefix("index.html"), "");
    assert_eq!(scope_prefix("/docs/index.html"), "/docs/");
}

#[test]
fn robots_txt_is_fetched_and_enforced_for_subdomains_and_external_hosts() {
    let pages = site_of(&[
        ("/robots.txt", "User-agent: *\nDisallow: /secret\n"),
        ("/", "https://docs.e.com/ok https://docs.e.com/private https://other.com/ok https://other.com/nope"),
        ("https://docs.e.com/robots.txt", "User-agent: *\nDisallow: /private\n"),
        ("https://docs.e.com/ok", ""),
        ("https://docs.e.com/private", ""),
        ("https://other.com/robots.txt", "User-agent: *\nDisallow: /nope\n"),
        ("https://other.com/ok", ""),
        ("https://other.com/nope", ""),
    ]);
    let mut c = new(CrawlSpec { subdomains: true, external: true, ..spec() });
    let got = drive(&mut c, &pages, 4);
    assert!(got.contains(&"https://docs.e.com/ok".to_owned()));
    assert!(!got.contains(&"https://docs.e.com/private".to_owned()));
    assert!(got.contains(&"https://other.com/ok".to_owned()));
    assert!(!got.contains(&"https://other.com/nope".to_owned()));
    assert!(c.blocked.contains(&"https://docs.e.com/private".to_owned()));
    assert!(c.blocked.contains(&"https://other.com/nope".to_owned()));
}

#[test]
fn canonical_query_redirects_max_depth_zero_subpath_sitemaps_and_cdata_sitemaps() {
    // canonical preserves trailing slash in query values, trims non-root path slashes before query, and normalizes host/port.
    assert_eq!(canonical("https://e.com/page?next=/"), "https://e.com/page?next=/");
    assert_eq!(canonical("https://e.com/docs/?utm=1"), "https://e.com/docs?utm=1");
    assert_eq!(canonical("https://E.COM:443/a/"), "https://e.com/a");

    // Redirect adding a query parameter under ignoreQueryParameters must not drop the page.
    let redir = site_of(&[("/", "-> /?lang=en"), ("/?lang=en", "/next"), ("/next", "")]);
    assert_eq!(run(CrawlSpec { ignore_query: true, sitemap: SitemapUse::Skip, ..spec() }, &redir), ["/?lang=en", "/next"]);

    // maxDepth: 0 must not crawl sitemap URLs at depth 1.
    let with_map =
        site_of(&[("/sitemap.xml", "<urlset><url><loc>https://e.com/from-map</loc></url></urlset>"), ("/", "/linked"), ("/from-map", ""), ("/linked", "")]);
    assert_eq!(run(CrawlSpec { max_depth: 0, ..spec() }, &with_map), ["/"]);

    // Subpath crawl must not drop /docs/ URLs behind out-of-scope /blog/ sitemap URLs.
    let mut sub_entries = String::from("<urlset>");
    for i in 0..50 {
        sub_entries.push_str(&format!("<url><loc>https://e.com/blog/{i}</loc></url>"));
    }
    sub_entries.push_str("<url><loc>https://e.com/docs/guide</loc></url></urlset>");
    let sub_site = site_of(&[("/sitemap.xml", &sub_entries), ("/docs/", ""), ("/docs/guide", "")]);
    assert_eq!(run(CrawlSpec { url: "https://e.com/docs/".into(), limit: 5, ..spec() }, &sub_site), ["/docs/", "/docs/guide"]);

    // Sitemap parser keeps CDATA entities literal, ignores XML comments, handles namespaces, and checks root for is_index.
    let xml = r#"<!-- <sitemapindex><loc>https://e.com/commented</loc></sitemapindex> -->
<sm:urlset xmlns:sm="http://www.sitemaps.org/schemas/sitemap/0.9">
  <sm:url><sm:loc><![CDATA[https://e.com/?a=1&amp;b=2]]></sm:loc></sm:url>
  <sm:url><sm:loc>https://e.com/x&amp;y</sm:loc></sm:url>
</sm:urlset>"#;
    let parsed = read_sitemap(xml);
    assert!(!parsed.is_index);
    assert_eq!(parsed.urls, ["https://e.com/?a=1&amp;b=2", "https://e.com/x&y"]);

    // recall rejects credentialed URLs and requires take_notes().
    let mut plain_c = new(spec());
    assert!(!plain_c.recall(&Note::Found { url: "https://e.com/a".into(), depth: 1, hops: 0 }));
    plain_c.take_notes();
    assert!(!plain_c.recall(&Note::Found { url: "https://u:p@e.com/a".into(), depth: 1, hops: 0 }));
    assert!(!plain_c.recall(&Note::Blocked { url: "https://u:p@e.com/a".into(), depth: 1 }));
}
