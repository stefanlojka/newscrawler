//! The Firecrawl API without its web server. JSON comes in as a `Request`; what must be fetched goes
//! out as data; results come back in; a `Reply` goes out. Nothing here touches the network, the disk
//! or a clock: the host passes the time in.

mod crawl;
mod fields;
mod gate;
mod jobs;
mod pace;
mod read;
mod reply;
mod robots;
mod scope;
mod sites;
mod types;

#[cfg(test)]
mod tests;

pub use crawl::*;
pub use fields::{Fields, quoted, reserved};
pub use gate::*;
pub use jobs::{Jobs, time_text};
pub use pace::PACE_MOST;
pub use read::{Call, Config, JobCall, bad, header_name, read};
pub use reply::{annotated, document, document_of, fault_reply, map_reply, not_served, scrape_reply, status_of};
pub use robots::{Robots, parse_robots, robots_allowed, robots_form};
pub(crate) use scope::is_web;
pub use scope::{bare_host, canonical, clip, host_key, is_private_header, is_same_site, page_url, robots_target, scope_prefix, site_domain, without_login};
pub use sites::{LEFT_ALONE, Sites, TOO_MANY, Turn};
pub use types::*;
