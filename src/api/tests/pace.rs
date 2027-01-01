use super::super::pace::{Pace, Strain};
use super::*;

const PAGES: usize = 1500;

/// A site that works on `cores` pages at a time, `ms` each, and refuses with `no` what is over `most`.
struct Model {
    cores: usize,
    ms: u64,
    most: usize,
    no: &'static str,
    /// How long it takes until a refusal is known.
    late: u64,
    /// Until when it refuses everything, from the 200th page on.
    sulks_ms: u64,
    /// A page that is broken for everybody.
    broken: &'static str,
    /// How many pages it allows in so many ms, and whether it gives them all at the start of that time.
    allows: (usize, u64),
    at_start: bool,
    /// For how long it then refuses everything. After that it allows them anew.
    blocks_ms: u64,
}

struct Ran {
    ms: u64,
    peak: usize,
    asked: usize,
    failed: usize,
    told: Vec<String>,
}

/// Crawls the site, at the pace it takes well or `fixed` pages at once.
fn crawl(m: &Model, fixed: Option<usize>, robots: &str) -> Ran {
    let mut c = Crawl::new(CrawlSpec { url: "https://e.com/".into(), limit: PAGES, concurrency: fixed.unwrap_or(8), ..CrawlSpec::default() }).unwrap();
    if fixed.is_none() {
        c.find_pace()
    } else {
        c.give_way()
    }
    let all: Vec<String> = (1..PAGES).map(|i| format!("https://e.com/{i}")).collect();
    // What is on its way, when it comes, and whether the site refuses it.
    let mut out: Vec<(u64, Task, bool)> = vec![];
    let mut free = vec![0u64; m.cores];
    let mut told = vec![];
    let (mut now, mut peak, mut asked, mut sulks) = (0, 0, 0, 0);
    let (mut has, mut window) = (m.allows.0 as f64, 0);
    loop {
        let step = c.next(now);
        told.append(&mut c.told);
        let until = match step {
            Step::Fetch(t) => {
                asked += usize::from(t.purpose == Purpose::Page);
                if asked == 200 {
                    sulks = now + m.sulks_ms;
                }
                let over = t.purpose == Purpose::Page && (out.len() >= m.most || now < sulks || t.url == m.broken);
                let over = over || {
                    if m.at_start && now / m.allows.1 > window / m.allows.1 {
                        has = m.allows.0 as f64;
                    } else if !m.at_start {
                        has = (has + (now - window) as f64 * m.allows.0 as f64 / m.allows.1 as f64).min(m.allows.0 as f64);
                    }
                    window = now;
                    let none = t.purpose == Purpose::Page && m.allows.0 > 0 && has < 1.0;
                    has -= f64::from(u8::from(t.purpose == Purpose::Page && !none));
                    if none && m.blocks_ms > 0 {
                        sulks = now + m.blocks_ms;
                        has = m.allows.0 as f64;
                    }
                    none
                };
                let at = if over {
                    now + m.late
                } else {
                    let core = free.iter_mut().min().unwrap();
                    // Not every page takes the same time.
                    *core = now.max(*core) + m.ms * (80 + (asked as u64 * 7) % 40) / 100;
                    *core
                };
                out.push((at, t, over));
                peak = peak.max(out.len());
                continue;
            }
            Step::Done => return Ran { ms: now, peak, asked, failed: c.errors.len(), told },
            Step::Wait { ms } => now + ms,
            Step::Busy => u64::MAX,
        };
        let next = out.iter().enumerate().min_by_key(|(_, o)| o.0).map(|(i, o)| (i, o.0));
        let Some((i, at)) = next.filter(|n| n.1 <= until) else {
            now = until;
            continue;
        };
        now = now.max(at);
        let (_, t, over) = out.remove(i);
        let got = match t.purpose {
            Purpose::Robots => Landed::Robots(parse_robots(robots)),
            Purpose::Sitemap => Landed::Sitemap(Sitemap::default()),
            Purpose::Page if over && t.url == m.broken => Landed::Failed(Fault::new("HTTP_ERROR", "HTTP 503")),
            Purpose::Page if over => Landed::Failed(Fault::new(if m.no.starts_with("HTTP") { "HTTP_ERROR" } else { "FETCH_FAILED" }, m.no)),
            Purpose::Page => Landed::Page { url: t.url.clone(), links: if t.url == "https://e.com/" { all.clone() } else { vec![] } },
        };
        if !c.once_more(&t, &got, now) {
            c.landed(&t, got, now);
        }
    }
}

const ROOMY: Model = Model { cores: 64, ms: 200, most: usize::MAX, no: "", late: 5, sulks_ms: 0, broken: "", allows: (0, 1), at_start: false, blocks_ms: 0 };

#[test]
fn a_site_that_keeps_up_gets_more_at_once() {
    let (auto, eight) = (crawl(&ROOMY, None, ""), crawl(&ROOMY, Some(8), ""));
    assert_eq!((auto.peak, auto.asked, auto.failed), (PACE_MOST, PAGES, 0));
    assert!(auto.ms * 5 < eight.ms * 2, "{} ms, and {} ms with 8", auto.ms, eight.ms);
    assert!(auto.told.iter().any(|l| l == "Up to 32 pages were fetched at once."), "{:?}", auto.told);
}

#[test]
fn a_site_that_gets_no_faster_stays_at_eight() {
    let m = Model { cores: 8, ..ROOMY };
    let (auto, eight) = (crawl(&m, None, ""), crawl(&m, Some(8), ""));
    // It has to try 16 once to know.
    assert!(auto.peak == 16 && auto.asked == PAGES && auto.failed == 0);
    assert!(auto.ms < eight.ms * 21 / 20);
}

#[test]
fn a_site_that_refuses_gets_fewer_and_no_page_is_lost() {
    for no in ["HTTP 429", "HTTP 503", "The connection was reset."] {
        for (most, late) in [(9, 5), (12, 5), (15, 5), (20, 5), (31, 5), (9, 250), (12, 250), (15, 250), (12, 500), (20, 500), (12, 3000), (20, 3000)] {
            let r = crawl(&Model { most, no, late, ..ROOMY }, None, "");
            assert_eq!(r.failed, 0, "{no}, {most}, {late} ms");
            assert!(r.asked < PAGES + 100, "{no}, {most}, {late} ms: {} requests", r.asked);
            assert!(r.told.iter().any(|l| l.starts_with("The site can't take ")), "{:?}", r.told);
        }
    }
    // Also when even 8 are too many, if the site says so.
    let r = crawl(&Model { most: 4, no: "HTTP 429", ..ROOMY }, None, "");
    assert!(r.failed == 0 && r.asked < PAGES + 60, "{} failed, {} requests, {:?}", r.failed, r.asked, r.told);
}

#[test]
fn a_crawl_delay_and_a_number_are_kept() {
    let r = crawl(&ROOMY, None, "User-agent: *\nCrawl-delay: 1\n");
    assert!(r.peak == 1 && r.ms >= (PAGES as u64 - 1) * 1000 && r.told.is_empty(), "{:?}", r.told);
    for n in [1, 3, 8, 20, 64] {
        let r = crawl(&ROOMY, Some(n), "");
        assert!(r.peak == n && r.asked == PAGES && r.failed == 0 && r.told.is_empty(), "{n}: {}, {:?}", r.peak, r.told);
    }
}

#[test]
fn a_number_is_not_kept_when_the_site_says_that_it_is_too_much() {
    for n in [2, 8, 16, 64] {
        let r = crawl(&Model { most: n / 2, no: "HTTP 429", ..ROOMY }, Some(n), "");
        assert!(r.peak == n && r.failed == 0 && r.asked < PAGES + 150, "{n}: {} failed, {} requests, {:?}", r.failed, r.asked, r.told);
    }
    // What may be a fault of the page or of the network is no such word.
    for no in ["HTTP 503", "The connection was reset."] {
        let r = crawl(&Model { most: 4, no, ..ROOMY }, Some(8), "");
        assert!(r.asked == PAGES && r.failed > 0 && r.told.is_empty(), "{no}: {:?}", r.told);
    }
}

#[test]
fn a_site_that_refused_everything_for_a_while_is_not_left_at_one_page_for_good() {
    let r = crawl(&Model { no: "HTTP 429", sulks_ms: 8000, ..ROOMY }, None, "");
    let one_by_one = PAGES as u64 * ROOMY.ms;
    assert!(r.failed == 0 && r.ms * 3 < one_by_one, "{} failed, {} ms, {:?}", r.failed, r.ms, r.told);
}

#[test]
fn a_page_that_was_on_its_way_when_the_width_went_up_is_not_lost() {
    let mut p = Pace::default();
    (1..=8).for_each(|i| p.began(i, i, 0));
    // Page 1 takes long. The others bring the width up.
    for i in 9..40 {
        p.came(i - 1, 200);
        p.began(i, 8, 200);
        if p.width() > 8 {
            break;
        }
    }
    assert_eq!(p.width(), 16);
    assert!(p.strained(1, Strain::Failing, 0));
}

#[test]
fn one_broken_page_does_not_slow_the_others() {
    let r = crawl(&Model { broken: "https://e.com/700", ..ROOMY }, None, "");
    assert!(r.failed == 1 && r.peak == PACE_MOST && r.asked == PAGES + 2, "{} failed, {} requests", r.failed, r.asked);
    assert!(!r.told.iter().any(|l| l.contains("can't take")), "{:?}", r.told);
}

#[test]
fn tries_at_a_width_that_was_too_much_do_not_count() {
    let mut p = Pace::default();
    let fail = |p: &mut Pace, i| {
        p.began(i, 32, 0);
        p.strained(i, Strain::Failing, 0)
    };
    p.widen(32);
    assert!(fail(&mut p, 1) && fail(&mut p, 1));
    assert!(fail(&mut p, 2) && fail(&mut p, 3) && fail(&mut p, 4));
    assert_eq!(p.width(), 16);
    assert!(fail(&mut p, 1) && fail(&mut p, 1));
    assert!(!fail(&mut p, 1));
}

#[test]
fn a_site_that_counts_pages_in_a_time_gets_about_what_it_allows() {
    for allows in [(20, 4000), (100, 10_000), (300, 60_000), (40, 1000), (60, 60_000), (600, 60_000)] {
        // Some refuse everything for a while once it was too much. Nobody can know how long.
        for (at_start, blocks_ms, most) in [(false, 0, 1.1), (true, 0, 1.6), (true, 10_000, 2.0), (true, 30_000, 2.5), (false, 14_000, 2.0)] {
            for at_once in [None, Some(8), Some(2)] {
                let r = crawl(&Model { no: "HTTP 429", allows, at_start, blocks_ms, ..ROOMY }, at_once, "");
                let best = (PAGES - allows.0) as f64 * allows.1 as f64 / allows.0 as f64;
                let best = best.max(at_once.map_or(0.0, |n| PAGES as f64 * 200.0 / n as f64));
                // With a number it has less room to make up for a pause.
                let most = if at_once.is_some() { most + 2.0 } else { most };
                let what = format!("{at_once:?} {allows:?} {at_start} {blocks_ms}: {} failed, {} requests, {} ms, at best {best}", r.failed, r.asked, r.ms);
                assert!(r.failed == 0 && r.asked < PAGES + 130 && (r.ms as f64) < best * most, "{what}");
                assert!(at_once.is_some() || r.told.iter().any(|l| l.contains("pages a minute")), "{:?}", r.told);
            }
        }
    }
}
