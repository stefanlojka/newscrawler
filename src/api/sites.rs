//! The sites that the pages of a batch are on. Each is asked at its own pace, so that one that refuses
//! holds up no other. A page is a number that the host chooses.

use super::pace::{Pace, Strain};
use super::scope::{bare_host, clip};
use super::{PAUSE_EARNED_MS, PAUSES_AT_OWN_PACE_MS, PUT_OFF_MAX, REFUSALS_MAX};
use std::collections::{BTreeSet, HashMap, VecDeque};
use url::Url;

/// Why a page of a site that is left alone did not come.
pub const LEFT_ALONE: &str = "not fetched, because the site asks for a longer pause than newscrawler makes";

/// Why a page did not come whose site refused it to the end.
pub const TOO_MANY: &str = "The site says that there are too many requests (HTTP 429).";

/// What to do now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Turn {
    Page(usize),
    /// Nothing before this time, unless a page lands.
    Rest {
        until_ms: u64,
    },
    /// Nothing until a page lands. If none is on its way, there is nothing left.
    Nothing,
}

/// What follows from a refusal.
#[derive(Debug, Default)]
pub struct Refused {
    /// Whether the page is fetched again.
    pub again: bool,
    /// Pages that will not be fetched, because their site is left alone from here on.
    pub left: Vec<usize>,
    /// What a person who waits for the pages should hear.
    pub told: Option<String>,
}

/// Where a site is listed.
#[derive(Clone, Copy, Debug)]
enum Spot {
    Ready(usize),
    Resting(u64),
}

#[derive(Clone, Debug)]
struct Site {
    name: String,
    pace: Pace,
    queue: VecDeque<usize>,
    active: usize,
    /// Until when it is left alone, how long that was for in all, and how many answers in a row asked for
    /// more than there is.
    until_ms: u64,
    paused_ms: u64,
    refusals: usize,
    gave_up: bool,
    spot: Option<Spot>,
}

#[derive(Clone, Debug)]
pub struct Sites {
    /// The most pages of one site at once.
    width: usize,
    all: Vec<Site>,
    places: HashMap<String, usize>,
    /// Sites that can be asked now, by the page that is next there, and those that rest, by until when. A
    /// site that has enough to do is in neither.
    ready: BTreeSet<(usize, usize)>,
    resting: BTreeSet<(u64, usize)>,
    /// The site of each page that is on its way.
    out: HashMap<usize, usize>,
    /// How often a page was refused.
    tries: HashMap<usize, usize>,
    waiting: usize,
}

/// The host of `url`, with its port if it names one. Where a redirect leads is not known beforehand, so
/// a refusal there counts for the site that leads to it.
fn name_of(url: &str) -> String {
    let Ok(u) = Url::parse(url) else { return String::new() };
    let host = bare_host(u.host_str().unwrap_or_default());
    u.port().map_or_else(|| host.clone(), |p| format!("{host}:{p}"))
}

impl Sites {
    pub fn new(width: usize) -> Sites {
        Sites {
            width: width.max(1),
            all: vec![],
            places: HashMap::new(),
            ready: BTreeSet::new(),
            resting: BTreeSet::new(),
            out: HashMap::new(),
            tries: HashMap::new(),
            waiting: 0,
        }
    }

    /// How many pages wait for their turn.
    pub fn waiting(&self) -> usize {
        self.waiting
    }

    pub fn add(&mut self, page: usize, url: &str, now_ms: u64) {
        let name = name_of(url);
        let at = match self.places.get(&name) {
            Some(&at) => at,
            None => {
                let pace = Pace::up_to(self.width);
                let (queue, name) = (VecDeque::new(), name);
                self.places.insert(name.clone(), self.all.len());
                self.all.push(Site { name, pace, queue, active: 0, until_ms: 0, paused_ms: 0, refusals: 0, gave_up: false, spot: None });
                self.all.len() - 1
            }
        };
        let site = &mut self.all[at];
        if site.gave_up {
            // Who asks again wants another try.
            (site.pace, site.paused_ms, site.refusals, site.gave_up) = (Pace::up_to(self.width), 0, 0, false);
        }
        site.queue.push_back(page);
        self.waiting += 1;
        self.list(at, now_ms);
    }

    /// Forgets the waiting pages that are not to `stay`.
    pub fn keep(&mut self, stay: impl Fn(usize) -> bool, now_ms: u64) {
        for site in &mut self.all {
            site.queue.retain(|&p| stay(p));
        }
        self.waiting = self.all.iter().map(|s| s.queue.len()).sum();
        (0..self.all.len()).for_each(|at| self.list(at, now_ms));
    }

    /// Lists a site where it belongs.
    fn list(&mut self, at: usize, now_ms: u64) {
        let site = &mut self.all[at];
        match site.spot.take() {
            Some(Spot::Ready(page)) => _ = self.ready.remove(&(page, at)),
            Some(Spot::Resting(until)) => _ = self.resting.remove(&(until, at)),
            None => {}
        }
        let Some(&page) = site.queue.front() else { return };
        if site.active >= site.pace.width() {
            return;
        }
        let until = site.until_ms.max(site.pace.next_ms());
        if until > now_ms {
            self.resting.insert((until, at));
            site.spot = Some(Spot::Resting(until));
        } else {
            self.ready.insert((page, at));
            site.spot = Some(Spot::Ready(page));
        }
    }

    /// Which page is next: of those whose site can be asked, the first.
    pub fn turn(&mut self, now_ms: u64) -> Turn {
        while let Some(&(until, at)) = self.resting.first()
            && until <= now_ms
        {
            self.list(at, now_ms);
        }
        match (self.ready.first(), self.resting.first()) {
            (Some(&(page, _)), _) => Turn::Page(page),
            (None, Some(&(until_ms, _))) => Turn::Rest { until_ms },
            (None, None) => Turn::Nothing,
        }
    }

    /// The same, and a page is on its way from here on.
    pub fn take(&mut self, now_ms: u64) -> Turn {
        let turn = self.turn(now_ms);
        if let (Turn::Page(page), Some(&(_, at))) = (turn, self.ready.first()) {
            let site = &mut self.all[at];
            site.queue.pop_front();
            site.active += 1;
            site.pace.began(page, site.active, now_ms);
            self.waiting -= 1;
            self.out.insert(page, at);
            self.list(at, now_ms);
        }
        turn
    }

    /// A page landed, whatever it brought. After `refused` this does nothing.
    pub fn came(&mut self, page: usize, now_ms: u64) {
        let Some(at) = self.out.remove(&page) else { return };
        self.tries.remove(&page);
        let site = &mut self.all[at];
        site.active -= 1;
        site.pace.came(page, now_ms);
        site.refusals = 0;
        site.paused_ms = site.paused_ms.saturating_sub(PAUSE_EARNED_MS);
        self.list(at, now_ms);
    }

    /// The site says that there are too many requests, and asks to be left alone for `asked_ms`, or for no
    /// certain time if that is 0.
    pub fn refused(&mut self, page: usize, asked_ms: u64, now_ms: u64) -> Refused {
        let Some(at) = self.out.remove(&page) else { return Refused::default() };
        let site = &mut self.all[at];
        site.active -= 1;
        let mut r = Refused::default();
        if !site.gave_up {
            let first = site.until_ms == 0;
            site.pace.strained(page, Strain::TooMany, now_ms);
            let wait = if asked_ms > 0 { Some(asked_ms.max(1000)) } else { site.pace.wait_ms() };
            let until = wait.map_or(u64::MAX, |w| now_ms.saturating_add(w));
            // Pages that were fetched side by side share one pause.
            let more = until.saturating_sub(site.until_ms.max(now_ms));
            if site.paused_ms.saturating_add(more) <= PAUSES_AT_OWN_PACE_MS {
                site.paused_ms += more;
                site.until_ms = site.until_ms.max(until);
                let tries = self.tries.entry(page).or_default();
                *tries += 1;
                r.again = *tries <= 2 * PUT_OFF_MAX;
                if r.again {
                    // Last, because it may be this page alone that is refused.
                    site.queue.push_back(page);
                    self.waiting += 1;
                }
                if first {
                    r.told = Some(format!("{} says that there are too many requests, so it is asked for fewer.", clip(&site.name)));
                }
            } else {
                site.refusals += 1;
                if site.refusals >= REFUSALS_MAX {
                    site.gave_up = true;
                    r.left = std::mem::take(&mut site.queue).into();
                    self.waiting -= r.left.len();
                    if !r.left.is_empty() {
                        r.told = Some(format!(
                            "{} asks for a longer pause than newscrawler makes ({} s in all), so {} more page(s) were not fetched.",
                            clip(&site.name),
                            PAUSES_AT_OWN_PACE_MS / 1000,
                            r.left.len()
                        ));
                    }
                }
            }
        }
        if !r.again {
            self.tries.remove(&page);
        }
        self.list(at, now_ms);
        r
    }
}
