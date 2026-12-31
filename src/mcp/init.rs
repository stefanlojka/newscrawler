//! `newscrawler init`: adds this server to the AI tools on this machine.

use super::settings::{Entry, edit_json, edit_toml};
use crate::text::why;
use serde_json::json;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// What a server that the tool starts sees of the shell's variables.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// All of them.
    All,
    /// Those that the entry names.
    Named,
    /// Perhaps nothing: the tool is not started from a shell.
    Unsure,
}

/// An AI tool and where it keeps its MCP servers.
pub struct App {
    name: &'static str,
    label: &'static str,
    pub config: PathBuf,
    /// The tool is installed when one of these exists.
    signs: Vec<PathBuf>,
    pub shell: Shell,
}

/// The variables that `newscrawler mcp` reads.
const VARIABLES: [&str; 3] = ["FIRECRAWL_API_KEY", "FIRECRAWL_CLOUD", "FIRECRAWL_API_URL"];

const NAMES: &str = "claude-code, claude-desktop, cursor, windsurf, gemini, codex";
const BACKUP: &str = ".firecrawl-bak";

const INIT_HELP: &str = "Usage: newscrawler init [--agent NAME]... [--public-only] [--dry-run]

Adds Firecrawl's tools to the AI tools on this machine: Claude Code, Claude Desktop, Cursor,
Windsurf, Gemini CLI and Codex. Each one's settings file gets an entry `firecrawl` that runs
`newscrawler mcp`, and nothing else in it changes. A copy of the file is kept beside it.

  --agent NAME    Only this tool, also when it was not found. Can be given more than once.
                  Names: claude-code, claude-desktop, cursor, windsurf, gemini, codex
  --public-only   Let the tools read public addresses only, not this machine or its network
  --dry-run       Say what would change and write nothing";

const CLOUD_NOTE: &str = "
What goes to Firecrawl Cloud: searches, the tools that need an account, and the address of a page
that turned this machine away. FIRECRAWL_CLOUD=off stops all of it.";

#[derive(Default)]
struct Choices {
    only: Vec<String>,
    public_only: bool,
    dry_run: bool,
    help: bool,
}

/// What the command asks for; or what is wrong with it, and the exit code for that.
fn choices(args: &[String]) -> Result<Choices, (String, u8)> {
    let mut c = Choices::default();
    let mut rest = args.iter();
    while let Some(a) = rest.next() {
        let names = match a.as_str() {
            "--dry-run" => {
                c.dry_run = true;
                continue;
            }
            "--public-only" => {
                c.public_only = true;
                continue;
            }
            "--help" | "-h" => {
                c.help = true;
                continue;
            }
            "--agent" => rest.next().ok_or((format!("--agent needs a name. Names: {NAMES}."), 2))?,
            a => a.strip_prefix("--agent=").ok_or((format!("unknown argument '{a}'. See newscrawler init --help."), 2))?,
        };
        for n in names.split(',') {
            if !NAMES.split(", ").any(|known| known == n) {
                return Err((format!("unknown tool '{n}'. Names: {NAMES}."), 1));
            }
            c.only.push(n.into());
        }
    }
    Ok(c)
}

/// Reads a variable of the environment.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

pub fn known_tools(home: &Path, env: Env) -> Vec<App> {
    let folder = |name: &str| env(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let app = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Claude")
    } else if cfg!(windows) {
        folder("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming")).join("Claude")
    } else {
        folder("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("Claude")
    };
    let codex = folder("CODEX_HOME").unwrap_or_else(|| home.join(".codex"));
    let gemini = folder("GEMINI_CLI_HOME").unwrap_or_else(|| home.into()).join(".gemini");
    let (claude, claude_signs) = match folder("CLAUDE_CONFIG_DIR") {
        Some(dir) => (dir.join(".claude.json"), vec![dir]),
        None => (home.join(".claude.json"), vec![home.join(".claude"), home.join(".claude.json")]),
    };
    let tool = |name, label, config, signs, shell| App { name, label, config, signs, shell };
    vec![
        tool("claude-code", "Claude Code", claude, claude_signs, Shell::All),
        tool("claude-desktop", "Claude Desktop", app.join("claude_desktop_config.json"), vec![app], Shell::Unsure),
        tool("cursor", "Cursor", home.join(".cursor/mcp.json"), vec![home.join(".cursor")], Shell::Unsure),
        tool("windsurf", "Windsurf", home.join(".codeium/windsurf/mcp_config.json"), vec![home.join(".codeium/windsurf")], Shell::Unsure),
        tool("gemini", "Gemini CLI", gemini.join("settings.json"), vec![gemini], Shell::Named),
        tool("codex", "Codex", codex.join("config.toml"), vec![codex], Shell::Named),
    ]
}

/// The name to start this program by. One on the PATH stays right when the program behind it is
/// replaced by a newer one, so it is preferred to the program's own path.
fn start_name(exe: &Path, env: Env) -> String {
    let real = fs::canonicalize(exe).unwrap_or_else(|_| exe.into());
    let program = if cfg!(windows) { "newscrawler.exe" } else { "newscrawler" };
    let path = env("PATH").unwrap_or_default();
    let on_path = std::env::split_paths(&path).filter(|d| d.is_absolute()).map(|d| d.join(program));
    let at = on_path.into_iter().find(|at| fs::canonicalize(at).is_ok_and(|p| p == real)).unwrap_or(real);
    let at = at.display().to_string();
    // Windows writes paths that it resolved in a way that few programs start.
    at.strip_prefix(r"\\?\").map(Into::into).unwrap_or(at)
}

/// Adds the server to one tool. `in_shell` has the server's variables that are set in this shell.
/// Gives back what to say about it; an error when it could not.
fn add_to(t: &App, server: &Entry, in_shell: &[&str], dry_run: bool) -> Result<String, String> {
    let link_meta = fs::symlink_metadata(&t.config);
    let is_new = match &link_meta {
        Err(e) if e.kind() == ErrorKind::NotFound => true,
        Ok(m) if m.file_type().is_symlink() && !t.config.exists() => {
            return Err(format!("{} is a broken symbolic link, so it was left alone", t.config.display()));
        }
        _ => false,
    };
    let path = if is_new { t.config.clone() } else { fs::canonicalize(&t.config).unwrap_or_else(|_| t.config.clone()) };
    let at = path.display();
    let old = if is_new { vec![] } else { fs::read(&path).map_err(|e| format!("cannot read {at}: {}", why(&e)))? };
    let old = String::from_utf8(old).map_err(|_| format!("{at} is not UTF-8 text, so it was left alone"))?;
    let mut want = server.clone();
    if t.shell == Shell::Named {
        want.pass = VARIABLES.map(Into::into).to_vec();
    }
    let edit = if t.config.extension().is_some_and(|e| e == "toml") { edit_toml } else { edit_json };
    let edited = edit(&old, "firecrawl", &want).map_err(|why| format!("{at} was left alone: {why}"))?;
    let mut notes = String::new();
    if edited.off {
        notes += &format!("\n    The entry is switched off there. Switch it on in {}.", t.label);
    }
    if !edited.also.is_empty() {
        let names: Vec<String> = edited.also.iter().map(|n| format!("`{n}`")).collect();
        notes += &format!("\n    It also has {}, which runs Firecrawl too. Take one of them out, or the tools are there twice.", names.join(", "));
    }
    let unseen: Vec<&str> = in_shell.iter().copied().filter(|v| t.shell == Shell::Unsure && !edited.env.iter().any(|e| e == v)).collect();
    if !unseen.is_empty() {
        let them = if unseen.len() == 1 { "it" } else { "them" };
        notes += &format!("\n    {} may not pass {} on from your shell. To be sure, set {them} in the entry's \"env\".", t.label, unseen.join(" and "));
    }
    if edited.text == old {
        return Ok(format!("already set up ({at}){notes}"));
    }
    let verb = if edited.had { "updated" } else { "added" };
    if dry_run {
        return Ok(format!("would be {verb} in {at}{notes}"));
    }
    let kept = replace_file(&path, &old, &edited.text, is_new).map_err(|(place, e)| match e.kind() {
        ErrorKind::AlreadyExists if place == path => format!("{at} changed in the meantime, so it was left alone. Run newscrawler init again."),
        _ => format!("cannot write {}: {}", place.display(), why(&e)),
    })?;
    let kept = kept.map(|k| format!("\n    The file as it was: {}", k.display())).unwrap_or_default();
    Ok(format!("{verb} in {at}{notes}{kept}"))
}

/// `path` with more at its end.
fn beside(path: &Path, more: &str) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(more);
    p.into()
}

type At<T> = Result<T, (PathBuf, io::Error)>;

/// Puts `text` in the place of `old`, all at once, and keeps a copy of `old`, whose path it gives back.
/// Fails with `AlreadyExists` at `path` if the file is not `old` any more.
fn replace_file(path: &Path, old: &str, text: &str, is_new: bool) -> At<Option<PathBuf>> {
    let at = |p: &Path| {
        let p = p.to_owned();
        move |e| (p, e)
    };
    // A settings file can hold keys: a new one, a copy and a replacement are for its owner alone.
    let mut mode = 0o600;
    let mut kept = None;
    if is_new {
        let folder = path.parent().unwrap_or(Path::new("."));
        fs::create_dir_all(folder).map_err(at(folder))?;
    } else {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            mode = fs::metadata(path).map_err(at(path))?.permissions().mode() & 0o777;
        }
        let same = |p: &Path| fs::read(p).is_ok_and(|b| b == old.as_bytes());
        // The first copy is the file as it was before newscrawler, so no copy is ever written over.
        let mut copy = beside(path, BACKUP);
        let mut n = 1;
        while copy.exists() && !same(&copy) {
            n += 1;
            copy = beside(path, &format!("{BACKUP}{n}"));
        }
        if !copy.exists() {
            write_new(&copy, old, mode).map_err(at(&copy))?;
        }
        kept = Some(copy);
    }
    let staged = beside(path, &format!(".newscrawler-{:016x}.new", u64::from_ne_bytes(crate::login::random())));
    let put = write_new(&staged, text, mode).map_err(at(&staged)).and_then(|()| {
        let same = if is_new { fs::symlink_metadata(path).is_err() } else { fs::read(path).is_ok_and(|b| b == old.as_bytes()) };
        if !same {
            return Err((path.into(), ErrorKind::AlreadyExists.into()));
        }
        fs::rename(&staged, path).map_err(at(path))
    });
    if put.is_err() {
        let _ = fs::remove_file(&staged);
    }
    put.map(|()| kept)
}

fn write_new(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    let mut how = OpenOptions::new();
    how.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, mode);
    #[cfg(not(unix))]
    let _ = mode;
    let mut f = how.open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// What the command says, and its exit code.
#[derive(Debug, Default)]
pub struct Said {
    pub code: u8,
    pub out: String,
    pub err: String,
}

/// `newscrawler init ...`. `exe` is this program's own path.
pub fn init(exe: &Path, args: &[String], env: Env) -> Said {
    let fault = |code, why: &str| Said { code, err: format!("newscrawler init: {why}\n"), ..Said::default() };
    let says = |out: String| Said { out: out + "\n", ..Said::default() };
    let c = match choices(args) {
        Ok(c) => c,
        Err((why, code)) => return fault(code, &why),
    };
    if c.help {
        return says(INIT_HELP.into());
    }
    let Some(home) = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty()) else {
        return fault(1, "HOME is not set, so newscrawler cannot find the tools' settings");
    };
    let mut want = Entry { command: start_name(exe, env), args: vec!["mcp".into()], pass: vec![] };
    if c.public_only {
        want.args.push("--public-only".into());
    }
    let in_shell: Vec<&str> = VARIABLES.into_iter().filter(|v| env(v).is_some_and(|v| !v.is_empty())).collect();
    let (mut said, mut done, mut failed) = (vec![], 0, 0);
    for t in known_tools(Path::new(&home), env) {
        let asked = c.only.iter().any(|n| n == t.name);
        if !asked && (!c.only.is_empty() || !t.signs.iter().any(|s| s.exists())) {
            continue;
        }
        match add_to(&t, &want, &in_shell, c.dry_run) {
            Ok(line) => {
                done += 1;
                said.push(format!("{}: {line}\n", t.label));
            }
            Err(why) => {
                failed += 1;
                said.push(format!("{}: skipped, {why}\n", t.label));
            }
        }
    }
    let entry = format!("\"firecrawl\": {{ \"command\": {}, \"args\": {} }}", json!(want.command), json!(want.args));
    if said.is_empty() {
        return says(format!(
            "Found none of the tools that newscrawler knows: {NAMES}.\nName one with --agent, or add this to your tool's MCP servers:\n  {entry}"
        ));
    }
    // A tool that was only found may be skipped; one that was asked for may not.
    if failed > 0 && (done == 0 || !c.only.is_empty()) {
        return Said { code: 1, err: said.concat(), ..Said::default() };
    }
    let next = if c.dry_run { format!("\nThe entry:\n  {entry}\n") } else { "\nStart the tools again to use it.\n".into() };
    says(format!("{}{next}{CLOUD_NOTE}", said.concat()))
}
