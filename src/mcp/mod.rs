//! `newscrawler mcp` and `newscrawler init`: Firecrawl's tools for AI agents. The ones that run on this machine become
//! calls to the Firecrawl API; the Cloud's own are passed on to Firecrawl's hosted MCP server.

mod answer;
mod args;
mod batch;
mod batch_calls;
mod calls;
mod catalog;
mod exports;
mod fit;
mod hosted;
mod init;
mod json;
mod program;
mod requests;
mod session;
mod settings;

pub use init::{Said, init};
pub use program::cmd_mcp;

#[cfg(test)]
mod tests;
