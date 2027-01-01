//! How many pages of a site to fetch at once, found out while they come: more as long as that brings
//! more of them in the same time, and fewer when the site refuses.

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

#[derive(Debug)]
pub struct Pace {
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
    out: HashMap<usize, Began>,
}

impl Default for Pace {
    fn default() -> Self {
        Pace {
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
            out: HashMap::new(),
        }
    }
}

impl Pace {
    pub fn width(&self) -> usize {
        self.width
    }

    /// The most it came to.
    pub fn peak(&self) -> usize {
        self.peak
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
    }

    /// The site answered.
    pub fn came(&mut self, page: usize, now_ms: u64) {
        let Some(b) = self.out.remove(&page).filter(|b| b.full && b.turn == self.turn) else { return };
        self.took.push(now_ms.saturating_sub(b.at_ms).max(1));
        if self.took.len() < SAMPLE.max(self.width) {
            return;
        }
        // The mean of a whole round, because the first that come are the fastest.
        let usual = (self.took.iter().sum::<u64>() / self.took.len() as u64).max(1);
        let speed = self.width as f64 / usual as f64;
        self.took.clear();
        if self.width < PACE_START.min(self.most) {
            return self.go(self.width + 1);
        }
        if self.width < PACE_START {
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
            if self.width > PACE_START && usual > settled.saturating_mul(2) {
                self.go((self.width * 2 / 3).max(PACE_START));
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
    pub fn strained(&mut self, page: usize, how: Strain) -> bool {
        let Some(b) = self.out.remove(&page) else { return false };
        let wide = b.width > PACE_START;
        if self.width < b.width {
            // It is one of those for which the width went down already.
            return wide || how == Strain::TooMany;
        }
        // It may come late, when the width has gone up since: then that one is too much as well.
        self.failed.insert(page);
        let tries = self.tries.entry(page).or_default();
        *tries += 1;
        let worth = how == Strain::TooMany || (wide && *tries <= TRIES);
        let fewer = match how {
            Strain::TooMany => true,
            // A few pages of a site may be broken for everybody.
            Strain::Failing => wide && self.failed.len() >= (b.width / 8).max(2),
        };
        if fewer {
            let width = (b.width / 2).max(1);
            // It does not try again what the site has refused.
            self.most = self.most.min(if wide { width.max(PACE_START) } else { b.width - 1 }).max(1);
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
            return wide || how == Strain::TooMany;
        }
        worth
    }
}
