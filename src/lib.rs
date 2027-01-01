//! newscrawler: Firecrawl Local's scrape, crawl and map, in Rust.

pub mod addresses;
pub mod api;
pub mod args;
pub mod browser;
pub mod charset;
pub mod cli;
pub mod cloud;
pub mod crawl;
pub mod documents;
pub mod fetch;
pub mod folder;
pub mod known;
pub mod login;
pub mod mcp;
pub mod net;
pub mod news;
pub mod page;
pub mod private;
pub mod scrape;
pub mod serve;
pub mod text;
pub mod workdir;

#[cfg(test)]
mod tests;
