//! Which LLM works on the news, if any, and where the reports go: a file that the user can edit, and
//! flags for a single run.

use crate::text::{env, why};
use std::io::Write;
use std::path::{Path, PathBuf};
use toml_edit::DocumentMut;

/// What the file has at first.
pub const DEFAULT: &str = r#"# Settings of `newscrawler today` and `newscrawler topic`.

[llm]
# With true, an LLM chooses the important news and summarises it.
# With false, no LLM is asked: you get the newest headlines with their links and teasers.
enabled = true

# The LLM. Empty is Claude Code. Or give any command of the terminal that reads a prompt from its
# standard input and prints the answer, such as:
#   command = "codex exec --skip-git-repo-check --sandbox read-only --ephemeral -"
#   command = "gemini --approval-mode plan -p 'Do what is asked above.'"
#   command = "ollama run llama3.3"
# It can get about 100,000 tokens at once, so a local model needs a large context.
# Web pages are part of what it reads. So do not let it run commands or change files without asking.
command = ""

[site]
# A folder for the reports as a website, such as "~/Documents/news". Its first page is index.html.
# Empty prints the reports in the terminal instead.
folder = ""
"#;

/// Who works on the news.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Llm {
    Off,
    Claude,
    /// A command for the shell.
    Command(String),
}

/// A file of the user's settings.
pub fn path_of(name: &str) -> Option<PathBuf> {
    let folder = |name| env(name).map(PathBuf::from);
    let base = if cfg!(windows) { folder("APPDATA") } else { folder("XDG_CONFIG_HOME").or_else(|| folder("HOME").map(|h| h.join(".config"))) };
    base.map(|b| b.join("newscrawler").join(name))
}

/// The text of a file of settings. When there is none, it is written with what it has at first.
pub fn own_file(name: &str, what: &str, first: &str) -> Result<(String, String), String> {
    // Without a home there is no file to keep.
    let Some(path) = path_of(name) else { return Ok((name.into(), first.into())) };
    let at = path.display().to_string();
    if path.exists() {
        return std::fs::read_to_string(&path).map(|text| (at.clone(), text)).map_err(|e| format!("{at}: {}", why(&e)));
    }
    match write_first(&path, first) {
        Ok(()) => eprintln!("{what} in {at}, for you to edit."),
        Err(e) => eprintln!("warning: {at} could not be written: {}", why(&e)),
    }
    Ok((at, first.into()))
}

fn write_first(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::File::create_new(path)?.write_all(text.as_bytes())
}

/// What the file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub enabled: bool,
    pub command: String,
    /// The folder of the website; empty for none.
    pub site: String,
}

pub fn read(text: &str) -> Result<Settings, String> {
    let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
    let mut s = Settings { enabled: true, command: String::new(), site: String::new() };
    for (section, of) in doc.iter() {
        // A misspelt setting would do nothing, without a word.
        let of = of.as_table_like().ok_or_else(|| format!("'{section}' has to stand under [llm] or [site]"))?;
        for (name, value) in of.iter() {
            let text = || value.as_str().map(|v| v.trim().to_owned()).ok_or_else(|| format!("'{name}' needs quotes"));
            match (section, name) {
                ("llm", "enabled") => s.enabled = value.as_bool().ok_or("'enabled' is true or false, without quotes")?,
                ("llm", "command") => s.command = text()?,
                ("site", "folder") => s.site = text()?,
                _ => {
                    return Err(format!(
                        "'{name}' under [{section}] is not a setting; there are 'enabled' and 'command' under [llm], and 'folder' under [site]"
                    ));
                }
            }
        }
    }
    Ok(s)
}

/// The settings, with what the flags of this run say instead: --llm and --llm-command. Naming a command
/// asks for an LLM.
pub fn choose(own: &Settings, on: Option<bool>, given: Option<&str>) -> Llm {
    if !on.unwrap_or(own.enabled || given.is_some()) {
        return Llm::Off;
    }
    match given.map_or(own.command.as_str(), str::trim) {
        "" => Llm::Claude,
        command => Llm::Command(command.into()),
    }
}

fn own() -> Result<Settings, String> {
    let (at, text) = own_file("config.toml", "The settings are", DEFAULT)?;
    read(&text).map_err(|e| format!("{at}: {e}"))
}

pub fn load(on: Option<bool>, given: Option<&str>) -> Result<Llm, String> {
    Ok(choose(&own()?, on, given))
}

/// The folder of the website, when the user wants one. It can begin with "~/".
pub fn own_site() -> Result<Option<PathBuf>, String> {
    let site = own()?.site;
    let home = || env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let path = match site.strip_prefix("~/").or_else(|| if cfg!(windows) { site.strip_prefix("~\\") } else { None }) {
        Some(rest) => home().map_or_else(|| PathBuf::from(&site), |h| h.join(rest)),
        None => PathBuf::from(&site),
    };
    if site.is_empty() {
        return Ok(None);
    }
    // A relative one would be another folder wherever the program is started.
    if path.is_absolute() {
        Ok(Some(path))
    } else if cfg!(windows) {
        Err(format!("config.toml: the folder '{site}' must be an absolute path or begin with ~/"))
    } else {
        Err(format!("config.toml: the folder '{site}' has to begin with / or ~/"))
    }
}
