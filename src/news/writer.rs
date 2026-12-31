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
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const PATIENCE: Duration = Duration::from_secs(600);
/// A model on this machine can be slow.
const PATIENCE_COMMAND: Duration = Duration::from_secs(1800);
/// Maximum stdout or stderr bytes captured from an LLM subprocess.
const OUTPUT_MAX: u64 = 32 << 20;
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
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    let paths: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    for name in names {
        if paths.iter().any(|d| d.join(name).is_file()) {
            return PathBuf::from(name);
        }
    }
    if cfg!(windows) {
        for (var, sub) in [("USERPROFILE", ".local\\bin"), ("APPDATA", "npm")] {
            if let Some(base) = env(var) {
                for name in names {
                    let p = PathBuf::from(&base).join(sub).join(name);
                    if p.is_file() {
                        return p;
                    }
                }
            }
        }
    } else if let Some(h) = env("HOME") {
        let p = PathBuf::from(h).join(".local/bin/claude");
        if p.is_file() {
            return p;
        }
    }
    PathBuf::from(names[0])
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
#[cfg(test)]
pub fn prompt_of(task: &str, material: &str, schema: &Value) -> String {
    prompt_with_marker(task, material, schema, "----- The material ends here -----")
}

fn prompt_with_marker(task: &str, material: &str, schema: &Value, end_marker: &str) -> String {
    format!(
        "{task}\n\nAnswer with one JSON object and nothing else: no explanation, no code fence. It has to follow this JSON schema:\n{schema}\n\n\
----- The material begins here -----\n{material}\n{end_marker}\n\nNow give the JSON object."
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
    } else if cfg!(windows) {
        if let Some(h) = env("USERPROFILE").map(PathBuf::from) {
            all.push(h.join(".local\\bin"));
            all.push(h.join(".cargo\\bin"));
        }
        if let Some(a) = env("APPDATA").map(PathBuf::from) {
            all.push(a.join("npm"));
        }
    }
    std::env::join_paths(all).ok()
}

/// What a program printed, and whether it says that all went well.
struct Printed {
    out: String,
    err: String,
    fine: bool,
}

/// An empty private directory (mode `0700` on Unix) so LLM subprocesses neither read project
/// instructions from the caller's cwd nor pick up attacker-placed files from a shared `/tmp`.
struct WorkDir(PathBuf);

impl WorkDir {
    fn create() -> Result<WorkDir, String> {
        let base = std::env::temp_dir();
        for _ in 0..8 {
            let suffix = u64::from_ne_bytes(crate::login::random());
            let dir = base.join(format!("newscrawler-llm-{suffix:016x}"));
            let mut b = std::fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            match b.create(&dir) {
                Ok(()) => return Ok(WorkDir(dir)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(why(&e)),
            }
        }
        Err("could not create a temporary working directory".into())
    }
}

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Kills the entire Unix process group if dropped before the child finishes (prevents orphaned
/// grandchild processes spawned by `/bin/sh -c` on timeout).
#[cfg(unix)]
struct GroupKill(Option<u32>);

#[cfg(unix)]
impl Drop for GroupKill {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            // Safety: killing our own freshly spawned process group (set via `process_group(0)`).
            #[allow(unsafe_code)]
            let _ = std::process::Command::new("/bin/kill")
                .args(["-9", &format!("-{pid}")])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

/// Runs a program that gets `given` on its standard input, bounding captured output to `OUTPUT_MAX`.
async fn run(mut c: Command, given: &str, patience: Duration) -> Result<Printed, String> {
    let dir = WorkDir::create()?;
    // Not in a project, whose instructions are about something else.
    c.current_dir(&dir.0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(unix)]
    c.process_group(0);
    if let Some(path) = wide_path() {
        c.env("PATH", path);
    }
    let mut child = c.spawn().map_err(|e| if e.kind() == ErrorKind::NotFound { "it is not installed here".into() } else { why(&e) })?;
    #[cfg(unix)]
    let mut group_kill = GroupKill(child.id());
    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let send = async {
        if let Some(i) = &mut stdin {
            // It may end before it has read everything; its answer says why.
            let _ = i.write_all(given.as_bytes()).await;
        }
        drop(stdin.take());
    };
    let read_out = async {
        let mut buf = Vec::new();
        if let Some(s) = stdout {
            let _ = s.take(OUTPUT_MAX).read_to_end(&mut buf).await;
        }
        buf
    };
    let read_err = async {
        let mut buf = Vec::new();
        if let Some(s) = stderr {
            let _ = s.take(OUTPUT_MAX).read_to_end(&mut buf).await;
        }
        buf
    };
    let exchange = async {
        let (_, out, err, status) = tokio::join!(send, read_out, read_err, child.wait());
        status.map(|s| (out, err, s))
    };
    let (out, err, status) = match tokio::time::timeout(patience, exchange).await {
        Err(_) => return Err(format!("it took longer than {} minutes", patience.as_secs() / 60)),
        Ok(Err(e)) => return Err(why(&e)),
        Ok(Ok(done)) => done,
    };
    #[cfg(unix)]
    {
        group_kill.0 = None;
    }
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Ok(Printed { out: text(&out), err: text(&err), fine: status.success() })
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
                let done = self.claude(program, model, &["--output-format", "json", "--tools", ""], task, material, schema).await?;
                return read_answer(&done.out)
                    .map_err(|why| if !done.fine && !done.err.trim().is_empty() { self.failed(&complaint(&done.err)) } else { self.failed(&why) });
            }
            Writer::Command(line) => line,
        };
        let nonce = u64::from_ne_bytes(crate::login::random());
        let marker = format!("----- The material ends here ({nonce:016x}) -----");
        let prompt = prompt_with_marker(task, material, schema, &marker);
        for left in (0..TRIES).rev() {
            let done = run(shell(line), &prompt, PATIENCE_COMMAND).await.map_err(|why| self.failed(&why))?;
            if !done.fine {
                let why = if done.err.trim().is_empty() { complaint(&done.out) } else { complaint(&done.err) };
                return Err(self.failed(&why));
            }
            // If the command echoed the prompt, scan only after our unforgeable end-of-material marker.
            let reply = match done.out.rfind(&marker) {
                Some(pos) => &done.out[pos + marker.len()..],
                None => &done.out,
            };
            if let Some(answer) = find_answer(reply, schema) {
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

    /// Whether it answers several requests at once. A model on this machine would only be slower.
    pub fn takes_several(&self) -> bool {
        matches!(self, Writer::Claude { .. })
    }

    /// Like `ask`, with a web search as the only tool. Also gives back the addresses that the searches
    /// brought, which tells them from any that Claude made up.
    pub async fn search(&self, task: &str, topic: &str, schema: &Value) -> Result<(Value, HashSet<String>), String> {
        let Writer::Claude { program, model } = self else { return Err(self.failed("it can't search the web")) };
        let how = ["--output-format", "stream-json", "--verbose", "--tools", "WebSearch", "--allowedTools", "WebSearch"];
        let done = self.claude(program, model, &how, task, topic, schema).await?;
        let last = done.out.lines().rfind(|l| !l.trim().is_empty()).unwrap_or_default();
        let parsed =
            read_answer(last).map_err(|why| if !done.fine && !done.err.trim().is_empty() { self.failed(&complaint(&done.err)) } else { self.failed(&why) })?;
        Ok((parsed, searched(&done.out)))
    }

    /// What Claude Code prints.
    async fn claude(&self, program: &Path, model: &str, how: &[&str], task: &str, material: &str, schema: &Value) -> Result<Printed, String> {
        let mut c = Command::new(program);
        c.args(["-p", "--safe-mode", "--strict-mcp-config", "--disable-slash-commands", "--no-session-persistence", "--effort", "medium"]);
        c.args(how).args(["--system-prompt", task, "--json-schema", &schema.to_string()]);
        if !model.is_empty() {
            c.args(["--model", model]);
        }
        let done = run(c, material, PATIENCE).await.map_err(|why| self.failed(&why))?;
        // It says what went wrong in its answer, if it gets that far.
        if done.out.is_empty() { Err(self.failed(&complaint(&done.err))) } else { Ok(done) }
    }
}

/// The user's own command, as they would type it.
fn shell(line: &str) -> Command {
    #[cfg(windows)]
    {
        let mut c = Command::new("cmd");
        c.raw_arg("/C");
        c.raw_arg(line);
        c
    }
    #[cfg(not(windows))]
    {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", line]);
        c
    }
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
