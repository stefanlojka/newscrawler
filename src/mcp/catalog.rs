//! Which tools a client is shown, and what it is told about the server. The tools are those of
//! firecrawl-mcp 3.47.0 (MIT, licenses/firecrawl-mcp-LICENSE.txt).

use super::json::text;
use serde_json::{Value, json};
use std::sync::LazyLock;

/// Where a tool runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// On this machine.
    Here,
    /// On Firecrawl Cloud, with or without an account.
    Open,
    /// On Firecrawl Cloud, for an account only.
    Account,
}

pub struct Tool {
    pub name: String,
    pub place: Place,
    /// Its entry in tools/list.
    entry: Value,
    /// The same when the account's tools are not listed, so that nothing in it names them.
    alone: Option<Value>,
    /// The JSON Schema that arguments are checked against, for tools that run here.
    pub input: Value,
    /// The members its structured result may have.
    pub output: Vec<String>,
}

/// What Firecrawl Cloud is to this run.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    /// Not used. `ServeOptions::no_cloud` says why.
    Off,
    /// Usable without an account, or for search only.
    Open,
    Account,
}

struct Catalog {
    about: Value,
    tools: Vec<Tool>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    let mut v: Value = serde_json::from_str(include_str!("tools.json")).expect("tools.json is JSON");
    let tools = super::json::items(v["tools"].take()).into_iter().map(|t| {
        let mut t = super::json::members(t);
        Tool {
            name: text(&t, "name").to_owned(),
            place: match text(&t, "place") {
                "Here" => Place::Here,
                "Open" => Place::Open,
                _ => Place::Account,
            },
            output: text(&t, "output").split(' ').map(Into::into).collect(),
            alone: t.shift_remove("alone"),
            input: t.shift_remove("input").unwrap_or_default(),
            entry: t.shift_remove("entry").unwrap_or_default(),
        }
    });
    Catalog { tools: tools.collect(), about: v["about"].take() }
});

pub fn tools() -> &'static [Tool] {
    &CATALOG.tools
}

pub fn tool(name: &str) -> Option<&'static Tool> {
    tools().iter().find(|t| t.name == name)
}

/// The members that the structured result of `name` may have.
pub fn output_of(name: &str) -> &'static [String] {
    tool(name).map_or(&[], |t| &t.output)
}

/// The answer to tools/list.
pub fn tool_list(cloud: Reach) -> Value {
    let listed = tools().iter().filter(|t| match t.place {
        Place::Here => true,
        Place::Open => cloud != Reach::Off,
        Place::Account => cloud == Reach::Account,
    });
    let entries = listed.map(|t| if cloud == Reach::Account { &t.entry } else { t.alone.as_ref().unwrap_or(&t.entry) });
    json!({ "tools": entries.collect::<Vec<_>>() })
}

/// The server's instructions, which clients pass to the model.
pub fn about(cloud: Reach) -> &'static str {
    let key = match cloud {
        Reach::Account => "all",
        Reach::Open => "search",
        Reach::Off => "here",
    };
    CATALOG.about[key].as_str().unwrap_or_default()
}
