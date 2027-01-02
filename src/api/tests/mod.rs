//! The original's own tests of its API package, in Rust.

mod crawl;
mod jobs;
mod pace;
mod read;
mod reply;
mod resume;
mod robots;
mod sites;

use super::*;

type Site = Vec<(String, String)>;

fn site_of(pages: &[(&str, &str)]) -> Site {
    pages.iter().map(|(p, w)| ((*p).to_owned(), (*w).to_owned())).collect()
}

/// A site: a path, and what is there. "-> /x" is a redirect, "!" a failure, anything else the links
/// of a page or, for the two files, their text.
fn answer(site: &Site, t: &Task) -> Landed {
    let here = |path: &str| t.url == format!("https://e.com{path}") || t.url == path;
    let there = site.iter().rev().find(|(p, _)| here(p)).map(|(_, w)| w.as_str());
    match t.purpose {
        Purpose::Robots => Landed::Robots(parse_robots(there.unwrap_or(""))),
        Purpose::Sitemap => Landed::Sitemap(read_sitemap(there.unwrap_or(""))),
        Purpose::Page => {
            let full = |l: &str| if l.starts_with("http") { l.to_owned() } else { format!("https://e.com{l}") };
            match there {
                None | Some("!") => Landed::Failed(Fault::new("FETCH_FAILED", "HTTP 404")),
                Some(what) => match what.strip_prefix("-> ") {
                    Some(to) => Landed::Moved { to: full(to) },
                    None => {
                        let links = if t.want_links { what.split(' ').filter(|l| !l.is_empty()).map(full).collect() } else { vec![] };
                        Landed::Page { url: t.url.clone(), links }
                    }
                },
            }
        }
    }
}

fn short(url: &str) -> String {
    url.replace("https://e.com", "")
}

fn fetch(step: Step) -> Task {
    match step {
        Step::Fetch(t) => t,
        other => panic!("not a fetch: {other:?}"),
    }
}

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}
