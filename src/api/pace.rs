//! How many pages of a site to fetch at once, found out while they come: more as long as that brings
//! more of them in the same time, and fewer when the site refuses. A site may also count the pages in a
//! time, however few come at once. Then this finds out how many it allows, and keeps just below.

use std::collections::{HashMap, HashSet};

/// Where it begins, which is also what a crawl does without this. It goes below only when the site says
/// that there are too many requests.
pub const PACE_START: usize = 8;
pub const PACE_MOST: usize = 32;
/// The fewest pages that say how fast a site is.
const SAMPLE: usize = 8;
/// How often a page that gives no answer is tried again at one width.
const TRIES: usize = 2;
/// After so many samples without a refusal, a site that refused even the start gets one page more again.
const CALM: usize = 4;

/// After so many refusals in a row, each with twice the wait, the site is left alone.
const FRUITLESS_MAX: u32 = 6;
/// After so long without a refusal the rate goes up, and after each refusal it takes longer, up to the most.
const PATIENCE_MS: u64 = 20_000;
const PATIENCE_MOST_MS: u64 = 240_000;

/// How many pages a site allows in a time.
#[derive(Clone, Debug)]
struct Rate {
    per_s: f64,
    next_ms: f64,
    /// The rate that was refused last. Near it, it goes up in small steps.
    refused: f64,
    /// The last one that went well for a while.
    good: f64,
    raised_ms: u64,
    patience_ms: u64,
}

impl Rate {
    fn new(per_s: f64, now_ms: u64) -> Rate {
        Rate { per_s: per_s.max(0.1), next_ms: 0.0, refused: per_s, good: 0.0, raised_ms: now_ms, patience_ms: PATIENCE_MS }
    }

    /// The site gave a page.
    fn goes_well(&mut self, now_ms: u64) {
        if now_ms.saturating_sub(self.raised_ms) < self.patience_ms {
            return;
        }
        self.raised_ms = now_ms;
        self.good = self.per_s;
        let near = (0.8..1.1).contains(&(self.per_s / self.refused));
        self.per_s = (self.per_s * if near { 1.1 } else { 1.25 }).min(1000.0);
    }

    /// It refused one, after it had given as many as `allowed` in a second.
    fn goes_down(&mut self, allowed: f64, now_ms: u64) {
        self.refused = self.per_s;
        // A site that blocks for a while seems to allow less than it does, so it goes back to what went
        // well, and to less each time.
        self.good *= 0.9;
        self.per_s = (self.per_s * 0.9).min(allowed).max(self.good).min(self.per_s * 0.95).max(0.1);
        self.raised_ms = now_ms;
        self.patience_ms = (self.patience_ms * 3 / 2).min(PATIENCE_MOST_MS);
    }
}

/// A page on its way.
#[derive(Clone, Copy, Debug)]
struct Began {
    at_ms: u64,
    /// Which width it was, by number, and the widest since: a page may be tried again on its way.
    turn: usize,
    width: usize,
    /// Whether as many were on their way as may be. If not, the time it takes says nothing about the width.
    full: bool,
}

/// What went wrong with a page, as far as it may be for too many requests.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Strain {
    /// The site said so: 429, or a pause it asked for.
    TooMany,
    /// It gave no answer, or one that a site gives that can't keep up. It may also be the page.
    Failing,
}

#[derive(Clone, Debug)]
pub struct Pace {
    /// Where it began. It goes below only when the site refuses.
    start: usize,
    width: usize,
    most: usize,
    peak: usize,
    turn: usize,
    /// How long the pages of this turn took.
    took: Vec<u64>,
    /// Which pages failed since the width last went down, or lately once it is found.
    failed: HashSet<usize>,
    /// How often each was tried since then.
    tries: HashMap<usize, usize>,
    /// The width before this one and its pages per ms, while it is open whether more is better.
    before: Option<(usize, f64)>,
    /// The usual time of a page once the width is found.
    settled: Option<u64>,
    /// Samples since the site last refused, and how many it takes to go on.
    calm: usize,
    calm_wanted: usize,
    /// The widest at which a whole round came without a refusal. If that is refused later, it is not for
    /// the width.
    proved: usize,
    rate: Option<Rate>,
    /// When the site last refused after it had given pages, and how many it gave since.
    since: Option<u64>,
    given: usize,
    /// When it last refused at all, and how often in a row.
    refused_at: Option<u64>,
    fruitless: u32,
    out: HashMap<usize, Began>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
            start: PACE_START,
            width: PACE_START,
            most: PACE_MOST,
            peak: PACE_START,
            turn: 0,
            took: vec![],
            failed: HashSet::new(),
            tries: HashMap::new(),
            before: None,
            settled: None,
            calm: 0,
            calm_wanted: CALM,
            proved: 0,
            rate: None,
            since: None,
            given: 0,
            refused_at: None,
            fruitless: 0,
            out: HashMap::new(),
        }
    }
}

impl Pace {
    /// One that the user has set: `width` at once, and fewer only when the site says that there are too many
    /// requests.
    pub fn up_to(width: usize) -> Pace {
        Pace { start: width, width, most: width, peak: width, ..Pace::default() }
    }

    pub fn width(&self) -> usize {
        self.width
    }

    /// The most it came to.
    pub fn peak(&self) -> usize {
        self.peak
    }

    /// Before when the next page is too early.
    pub fn next_ms(&self) -> u64 {
        self.rate.as_ref().map_or(0, |r| r.next_ms.ceil() as u64)
    }

    /// The pages a minute that the site seems to allow, if it counts them.
    pub fn a_minute(&self) -> Option<u64> {
        self.rate.as_ref().map(|r| (r.per_s * 60.0).round().max(1.0) as u64)
    }

    /// How long to leave the site alone after a refusal that names no time, or `None` when that has been
    /// of no use.
    pub fn wait_ms(&self) -> Option<u64> {
        (self.fruitless < FRUITLESS_MAX).then(|| 1000 << self.fruitless)
    }

    #[cfg(test)]
    pub fn widen(&mut self, width: usize) {
        self.go(width);
    }

    fn go(&mut self, width: usize) {
        self.width = width;
        self.peak = self.peak.max(width);
        self.out.values_mut().for_each(|b| b.width = b.width.max(width));
        self.turn += 1;
        self.took.clear();
    }

    /// A page is fetched, `active` of them now.
    pub fn began(&mut self, page: usize, active: usize, now_ms: u64) {
        self.out.insert(page, Began { at_ms: now_ms, turn: self.turn, width: self.width, full: active >= self.width });
        if let Some(r) = &mut self.rate {
            r.next_ms = r.next_ms.max(now_ms as f64) + 1000.0 / r.per_s;
        }
    }

    /// The site answered.
    pub fn came(&mut self, page: usize, now_ms: u64) {
        let Some(b) = self.out.remove(&page) else { return };
        self.given += 1;
        self.fruitless = 0;
        if let Some(r) = &mut self.rate {
            r.goes_well(now_ms);
            return;
        }
        if !b.full || b.turn != self.turn {
            return;
        }
        self.took.push(now_ms.saturating_sub(b.at_ms).max(1));
        if self.took.len() < SAMPLE.max(self.width) {
            return;
        }
        // The mean of a whole round, because the first that come are the fastest.
        let usual = (self.took.iter().sum::<u64>() / self.took.len() as u64).max(1);
        let speed = self.width as f64 / usual as f64;
        self.took.clear();
        self.proved = self.proved.max(self.width);
        if self.width < self.start.min(self.most) {
            return self.go(self.width + 1);
        }
        if self.width < self.start {
            self.calm += 1;
            if self.calm >= self.calm_wanted {
                self.calm = 0;
                self.most += 1;
                self.go(self.most);
            }
            return;
        }
        if let Some(settled) = self.settled {
            self.failed.clear();
            // The site has become slower, with these pages or with other visitors.
            if self.width > self.start && usual > settled.saturating_mul(2) {
                self.go((self.width * 2 / 3).max(self.start));
            }
            return;
        }
        match self.before.take() {
            Some((width, was)) if speed < was * 1.1 => {
                self.settled = Some(usual);
                self.go(width);
            }
            Some((_, was)) if speed < was * 1.3 => self.settled = Some(usual),
            _ if self.width >= self.most => self.settled = Some(usual),
            _ => {
                self.before = Some((self.width, speed));
                self.go((self.width * 2).min(self.most));
            }
        }
    }

    /// The site did not give the page. Answers whether it may be for too many requests of this crawl, so
    /// that the page is worth another try.
    pub fn strained(&mut self, page: usize, how: Strain, now_ms: u64) -> bool {
        let Some(b) = self.out.remove(&page) else { return false };
        if how == Strain::TooMany {
            self.refused(b, now_ms);
            return true;
        }
        let wide = b.width > self.start;
        if self.width < b.width {
            // It is one of those for which the width went down already.
            return wide;
        }
        // It may come late, when the width has gone up since: then that one is too much as well.
        self.failed.insert(page);
        let tries = self.tries.entry(page).or_default();
        *tries += 1;
        let worth = wide && *tries <= TRIES;
        // A few pages of a site may be broken for everybody.
        if wide && self.failed.len() >= (b.width / 8).max(2) {
            self.narrow(b.width);
            return true;
        }
        worth
    }

    /// The site can't take this width.
    fn narrow(&mut self, from: usize) {
        let width = (from / 2).max(1);
        let wide = from > self.start;
        // It does not try again what the site has refused.
        self.most = self.most.min(if wide { width.max(self.start) } else { from - 1 }).max(1);
        if !wide {
            self.calm = 0;
            self.calm_wanted *= 2;
        }
        self.before = None;
        self.settled = None;
        self.failed.clear();
        // What failed until now may have done so for the width alone.
        self.tries.clear();
        self.go(width);
    }

    /// The site says that there are too many requests: at once, or in a time.
    fn refused(&mut self, b: Began, now_ms: u64) {
        if self.refused_at.is_some_and(|t| b.at_ms <= t) {
            // It was on its way when another was refused.
            return;
        }
        self.refused_at = Some(now_ms);
        if self.since.is_some() && self.given == 0 {
            // It gives nothing at all, so it needs time and not another pace.
            self.fruitless += 1;
            return;
        }
        // What it allows was used up at both refusals, so what it gave between them is what it allows in
        // that time.
        let allowed = self.since.map(|t| self.given as f64 * 1000.0 / now_ms.saturating_sub(t).max(1) as f64 * 0.9);
        self.since = Some(now_ms);
        self.given = 0;
        if let Some(r) = &mut self.rate {
            r.goes_down(allowed.unwrap_or(r.per_s), now_ms);
        } else if b.width > self.proved && self.width > 1 {
            self.narrow(b.width);
        } else {
            let width = self.proved.max(self.start);
            self.before = None;
            self.settled = None;
            if let Some(per_s) = allowed {
                self.rate = Some(Rate::new(per_s, now_ms));
                self.most = width;
                self.go(width);
            } else {
                self.most = self.start;
                self.go(self.start);
            }
        }
    }
}
