use super::super::*;
use std::collections::{HashMap, VecDeque};

/// Pages take 100 ms. Site s allows `a_second(s)` pages a second, at most as many at once, and 0 for none.
/// Answers the pages of each site that came, and when its last one did, and the crawl.
fn run(urls: Vec<String>, width: usize, a_second: impl Fn(&str) -> f64) -> (HashMap<String, (usize, u64)>, Crawl) {
    let mut c = Crawl::batch(BatchSpec { urls, concurrency: width, page: ScrapeSpec::default() });
    let mut has: HashMap<String, (f64, u64)> = HashMap::new();
    let mut came: HashMap<String, (usize, u64)> = HashMap::new();
    let mut out: VecDeque<(u64, Task, bool)> = VecDeque::new();
    let mut now = 0;
    loop {
        let wait = match c.next(now) {
            Step::Fetch(t) => {
                let most = a_second(&host_key(&t.url));
                let (left, at) = has.entry(host_key(&t.url)).or_insert((most, now));
                *left = (*left + (now - *at) as f64 * most / 1000.0).min(most);
                *at = now;
                let gives = *left >= 1.0;
                *left -= if gives { 1.0 } else { 0.0 };
                out.push_back((now + 100, t, gives));
                assert!(out.len() <= width);
                continue;
            }
            Step::Done => return (came, c),
            Step::Wait { ms } => now + ms,
            Step::Busy => u64::MAX,
        };
        if out.front().is_none_or(|o| o.0 > wait) {
            now = wait;
            continue;
        }
        let (at, t, gives) = out.pop_front().unwrap();
        now = now.max(at);
        if gives {
            c.landed(&t, Landed::Page { url: t.url.clone(), links: vec![] }, now);
            let of = came.entry(host_key(&t.url)).or_default();
            *of = (of.0 + 1, now);
        } else {
            let got = Landed::Failed(Fault::new("HTTP_ERROR", "HTTP 429"));
            if !c.once_more(&t, &got, now) {
                c.landed(&t, got, now);
            }
        }
    }
}

fn pages(sites: &[&str], each: usize) -> Vec<String> {
    (0..each).flat_map(|i| sites.iter().map(move |s| format!("https://{s}/{i}"))).collect()
}

#[test]
fn a_batch_loses_no_page_to_a_limit_and_other_sites_are_as_fast_as_ever() {
    let sites = ["a.com", "slow.com", "b.com"];
    let (came, c) = run(pages(&sites, 100), 16, |s| if s == "slow.com" { 5.0 } else { 1e9 });
    assert!(c.errors.is_empty() && came.values().all(|s| s.0 == 100), "{came:?}");
    // 200 pages, 16 at once, 100 ms each: 1.3 s.
    assert!(came["a.com"].1 < 2500 && came["b.com"].1 < 2500, "{came:?}");
    // At 5 a second, 100 pages take 20 s.
    assert!(came["slow.com"].1 < 60_000, "{came:?}");
    assert_eq!(c.told.len(), 1);
}

#[test]
fn a_site_that_gives_nothing_is_left_alone_and_the_rest_comes() {
    let (came, c) = run(pages(&["a.com", "never.com"], 50), 16, |s| if s == "a.com" { 1e9 } else { 0.0 });
    assert!(came.len() == 1 && came["a.com"].0 == 50 && came["a.com"].1 < 2500, "{came:?}");
    assert!(c.errors.len() == 50 && c.errors.iter().all(|e| e.url.contains("never.com")));
    assert!(c.errors.iter().any(|e| e.error == "HTTP 429") && c.errors.iter().any(|e| e.error == LEFT_ALONE));
    assert!(c.told.len() == 2 && c.told[1].starts_with("never.com asks for a longer pause"), "{:?}", c.told);
}

#[test]
fn many_pages_of_a_site_that_rests_cost_no_time() {
    // 100,000 pages, which is the most that a batch takes. Looking through all of them for each would take minutes.
    let mut urls: Vec<String> = (0..50_000).map(|i| format!("https://never.com/{i}")).collect();
    urls.extend((0..50_000).map(|i| format!("https://s{}.com/{i}", i % 20_000)));
    let (came, c) = run(urls, 64, |s| if s == "never.com" { 0.0 } else { 1e9 });
    assert_eq!((came.len(), c.errors.len()), (20_000, 50_000));
}

#[test]
fn one_page_that_is_always_refused_ends_and_a_long_pause_is_not_waited_for() {
    let mut s = Sites::new(4);
    (0..3).for_each(|i| s.add(i, "https://a.com/x", 0));
    s.add(3, "https://a.com:8443/x", 0);
    let (mut now, mut tries, mut others) = (0, 0, 0);
    loop {
        match s.take(now) {
            Turn::Page(0) => {
                tries += 1;
                if !s.refused(0, 1000, now).again {
                    break;
                }
            }
            Turn::Page(p) => {
                others += 1;
                s.came(p, now);
            }
            Turn::Rest { until_ms } => now = until_ms,
            Turn::Nothing => panic!(),
        }
    }
    assert!((5..=11).contains(&tries) && others == 3 && s.waiting() == 0, "{tries}");
    // An hour is too long: three such answers, and the site is left alone.
    (10..15).for_each(|i| s.add(i, "https://b.com/", now));
    let hour = |s: &mut Sites| {
        let Turn::Page(p) = s.take(now) else { panic!() };
        s.refused(p, 3_600_000, now)
    };
    assert!(hour(&mut s).left.is_empty() && hour(&mut s).left.is_empty());
    assert_eq!(hour(&mut s).left, [13, 14]);
    assert_eq!(s.take(now), Turn::Nothing);
    // Whoever asks again gets another try.
    s.add(15, "https://b.com/", now);
    assert_eq!(s.take(now), Turn::Page(15));
}
