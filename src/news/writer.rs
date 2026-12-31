//! The LLM that chooses the news and writes the summaries: Claude Code, or a command of the user's choice.

use super::article::{clean_url, cut};
use super::settings::Llm;
use crate::text::{env, one_line, why};
use serde_json::Value;
use std::collections::HashSet;
use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const PATIENCE: Duration = Duration::from_secs(600);
/// A model on this machine can be slow.
const PATIENCE_COMMAND: Duration = Duration::from_secs(1800);
/// How often a command is asked for an answer of the right form.
const TRIES: usize = 2;

pub enum Writer {
    Claude {
        program: PathBuf,
        /// Empty for the one that Claude Code uses anyway.
        model: String,
    },
    /// A command of the user's choice, for the shell.
    Command(String),
}

/// Where Claude Code is. A scheduler may start this program without the user's PATH.
fn program() -> PathBuf {
    if let Some(p) = env("NEWSCRAWLER_CLAUDE") {
        return p.into();
    }
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    let on_path = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).any(|d| d.join(name).is_file());
    let usual = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(|h| PathBuf::from(h).join(".local/bin").join(name));
    usual.filter(|p| !on_path && p.is_file()).unwrap_or_else(|| name.into())
}

/// The answer in what Claude Code prints, or what went wrong.
pub fn read_answer(out: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(out.trim()).map_err(|_| "its answer could not be read".to_owned())?;
    // With some settings it prints all messages, and the result is the last one.
    let result = v.as_array().and_then(|a| a.last()).unwrap_or(&v);
    let answer = &result["structured_output"];
    if result["is_error"].as_bool().unwrap_or(false) || !answer.is_object() {
        let said = one_line(result["result"].as_str().unwrap_or_default());
        return Err(if said.is_empty() { "it gave no answer".into() } else { cut(&said, 300) });
    }
    Ok(answer.clone())
}

/// Whether `v` has all that `schema` asks for at its top, each of the right kind.
fn fits(v: &Value, schema: &Value) -> bool {
    schema["properties"].as_object().into_iter().flatten().all(|(name, of)| match of["type"].as_str() {
        Some("array") => v[name].is_array(),
        Some("string") => v[name].is_string(),
        _ => !v[name].is_null(),
    })
}

/// The answer in what some command prints: the last JSON object of the form `schema`. Around it may be
/// a greeting, a code fence, the model's thoughts or the prompt itself.
pub fn find_answer(out: &str, schema: &Value) -> Option<Value> {
    let (mut at, mut answer) = (0, None);
    while let Some(k) = out[at..].find('{') {
        at += k;
        let mut values = serde_json::Deserializer::from_str(&out[at..]).into_iter::<Value>();
        match values.next() {
            Some(Ok(v)) if fits(&v, schema) => {
                answer = Some(v);
                at += values.byte_offset();
            }
            _ => at += 1,
        }
    }
    answer
}

/// The prompt for a command that knows nothing of system prompts and schemas.
pub fn prompt_of(task: &str, material: &str, schema: &Value) -> String {
    format!(
        "{task}\n\nAnswer with one JSON object and nothing else: no explanation, no code fence. It has to follow this JSON schema:\n{schema}\n\n\
----- The material begins here -----\n{material}\n----- The material ends here -----\n\nNow give the JSON object."
    )
}

/// The user's PATH may be missing, as when a scheduler starts this program. So the usual places are
/// searched too, after it.
fn wide_path() -> Option<OsString> {
    let own = std::env::var_os("PATH").unwrap_or_default();
    let mut all: Vec<PathBuf> = std::env::split_paths(&own).collect();
    if cfg!(unix) {
        let home = env("HOME").map(PathBuf::from);
        all.extend([".local/bin", ".cargo/bin"].iter().filter_map(|d| Some(home.as_ref()?.join(d))));
        all.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    std::env::join_paths(all).ok()
}

/// What a program printed, and whether it says that all went well.
struct Printed {
    out: String,
    err: String,
    fine: bool,
}

/// Runs a program that gets `given` on its standard input.
async fn run(mut c: Command, given: &str, patience: Duration) -> Result<Printed, String> {
    // Not in a project, whose instructions are about something else.
    c.current_dir(std::env::temp_dir()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    if let Some(path) = wide_path() {
        c.env("PATH", path);
    }
    let mut child = c.spawn().map_err(|e| if e.kind() == ErrorKind::NotFound { "it is not installed here".into() } else { why(&e) })?;
    let mut stdin = child.stdin.take();
    let send = async {
        if let Some(i) = &mut stdin {
            // It may end before it has read everything; its answer says why.
            let _ = i.write_all(given.as_bytes()).await;
        }
        drop(stdin.take());
    };
    let both = async { tokio::join!(send, child.wait_with_output()).1 };
    let done = match tokio::time::timeout(patience, both).await {
        Err(_) => return Err(format!("it took longer than {} minutes", patience.as_secs() / 60)),
        Ok(Err(e)) => return Err(why(&e)),
        Ok(Ok(done)) => done,
    };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Ok(Printed { out: text(&done.stdout), err: text(&done.stderr), fine: done.status.success() })
}

/// The end of what a program complained about: the reason tends to come last.
fn complaint(err: &str) -> String {
    let said = one_line(err);
    let mut from = said.len().saturating_sub(300);
    while !said.is_char_boundary(from) {
        from += 1;
    }
    if said.is_empty() { "it gave no answer".into() } else { said[from..].to_owned() }
}

impl Writer {
    /// `None` when no LLM is wanted.
    pub fn new(llm: &Llm, model: &str) -> Option<Writer> {
        match llm {
            Llm::Off => None,
            Llm::Claude => Some(Writer::Claude { program: program(), model: model.into() }),
            Llm::Command(line) => {
                if !model.is_empty() {
                    eprintln!("warning: --model is for Claude Code. Name the model in the LLM command instead.");
                }
                Some(Writer::Command(line.clone()))
            }
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Writer::Claude { .. } => "Claude Code",
            Writer::Command(_) => "The LLM command",
        }
    }

    fn failed(&self, why: &str) -> String {
        format!("{} failed: {why}", self.name())
    }

    /// Asks for an answer of the form `schema`. What sites wrote is in `material`, so Claude gets no
    /// tools: whatever a page tells it to do, it can only write text.
    pub async fn ask(&self, task: &str, material: &str, schema: &Value) -> Result<Value, String> {
        let line = match self {
            Writer::Claude { program, model } => {
                let out = self.claude(program, model, &["--output-format", "json", "--tools", ""], task, material, schema).await?;
                return read_answer(&out).map_err(|why| self.failed(&why));
            }
            Writer::Command(line) => line,
        };
        let prompt = prompt_of(task, material, schema);
        for left in (0..TRIES).rev() {
            let done = run(shell(line), &prompt, PATIENCE_COMMAND).await.map_err(|why| self.failed(&why))?;
            if !done.fine {
                return Err(self.failed(&complaint(&done.err)));
            }
            if let Some(answer) = find_answer(&done.out, schema) {
                return Ok(answer);
            }
            if left > 0 {
                eprintln!("The answer did not have the form that was asked for. Asking once more...");
            }
        }
        Err(self.failed("its answers did not have the form that was asked for. The model may be too small, or its context too short"))
    }

    /// Whether it can search the web. Only of Claude Code is it known how.
    pub fn searches(&self) -> bool {
        matches!(self, Writer::Claude { .. })
    }

    /// Like `ask`, with a web search as the only tool. Also gives back the addresses that the searches
    /// brought, which tells them from any that Claude made up.
    pub async fn search(&self, task: &str, topic: &str, schema: &Value) -> Result<(Value, HashSet<String>), String> {
        let Writer::Claude { program, model } = self else { return Err(self.failed("it can't search the web")) };
        let how = ["--output-format", "stream-json", "--verbose", "--tools", "WebSearch", "--allowedTools", "WebSearch"];
        let out = self.claude(program, model, &how, task, topic, schema).await?;
        let last = out.lines().rfind(|l| !l.trim().is_empty()).unwrap_or_default();
        Ok((read_answer(last).map_err(|why| self.failed(&why))?, searched(&out)))
    }

    /// What Claude Code prints.
    async fn claude(&self, program: &Path, model: &str, how: &[&str], task: &str, material: &str, schema: &Value) -> Result<String, String> {
        let mut c = Command::new(program);
        c.args(["-p", "--safe-mode", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--effort", "medium"]);
        c.args(how).args(["--system-prompt", task, "--json-schema", &schema.to_string()]);
        if !model.is_empty() {
            c.args(["--model", model]);
        }
        let done = run(c, material, PATIENCE).await.map_err(|why| self.failed(&why))?;
        // It says what went wrong in its answer, if it gets that far.
        if done.out.is_empty() { Err(self.failed(&complaint(&done.err))) } else { Ok(done.out) }
    }
}

/// The user's own command, as they would type it.
fn shell(line: &str) -> Command {
    let (shell, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("/bin/sh", "-c") };
    let mut c = Command::new(shell);
    c.args([flag, line]);
    c
}

fn addresses_in(v: &Value, all: &mut HashSet<String>) {
    match v {
        Value::Object(o) => {
            all.extend(o.get("url").and_then(Value::as_str).and_then(clean_url));
            o.values().for_each(|v| addresses_in(v, all));
        }
        Value::Array(a) => a.iter().for_each(|v| addresses_in(v, all)),
        _ => {}
    }
}

/// The addresses in the results of the searches, among all that Claude Code printed.
pub fn searched(out: &str) -> HashSet<String> {
    let mut all = HashSet::new();
    let messages = out.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok());
    messages.filter(|m| m["type"] == "user").for_each(|m| addresses_in(&m["tool_use_result"], &mut all));
    all
}
