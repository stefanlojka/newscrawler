use super::super::init::{Env, Shell, init, known_tools};
use super::super::settings::{Edited, Entry, edit_json, edit_toml};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn want(pass: &[&str]) -> Entry {
    Entry { command: "/usr/bin/newscrawler".into(), args: vec!["mcp".into()], pass: pass.iter().map(|p| (*p).into()).collect() }
}

/// The text after the edit, or why there is none.
fn told(e: Result<Edited, String>) -> String {
    e.map_or_else(|why| format!("refused: {why}"), |e| e.text)
}

fn json_after(s: &str) -> String {
    told(edit_json(s, "firecrawl", &want(&[])))
}

fn toml_after(s: &str) -> String {
    told(edit_toml(s, "firecrawl", &want(&[])))
}

#[test]
fn a_settings_file_gets_the_entry_and_keeps_every_other_byte() {
    let entry = "\"firecrawl\": {\n      \"command\": \"/usr/bin/newscrawler\",\n      \"args\": [\n        \"mcp\"\n      ]\n    }";
    assert_eq!(json_after(""), format!("{{\n  \"mcpServers\": {{\n    {entry}\n  }}\n}}\n"));
    assert_eq!(json_after("{}"), format!("{{\n  \"mcpServers\": {{\n    {entry}\n  }}\n}}"));
    assert_eq!(
        json_after("{\n  \"a\": 1.50,\n  \"mcpServers\": {\n    \"x\": {\"command\":\"y\"}\n  }\n}\n"),
        format!("{{\n  \"a\": 1.50,\n  \"mcpServers\": {{\n    \"x\": {{\"command\":\"y\"}},\n    {entry}\n  }}\n}}\n")
    );
    let flat = r#"{"command":"/usr/bin/newscrawler","args":["mcp"]}"#;
    assert_eq!(json_after("{\"a\":1}"), format!("{{\"a\":1, \"mcpServers\": {{\"firecrawl\": {flat}}}}}"));
    assert_eq!(json_after("{\n \"mcpServers\": {\"x\": {}}\n}"), format!("{{\n \"mcpServers\": {{\"x\": {{}}, \"firecrawl\": {flat}}}\n}}"));
    assert_eq!(
        json_after("{\r\n\t\"a\": 1\r\n}\r\n"),
        "{\r\n\t\"a\": 1,\r\n\t\"mcpServers\": {\r\n\t\t\"firecrawl\": {\r\n\t\t\t\"command\": \"/usr/bin/newscrawler\",\r\n\t\t\t\"args\": [\r\n\t\t\t\t\"mcp\"\r\n\t\t\t]\r\n\t\t}\r\n\t}\r\n}\r\n"
    );
}

#[test]
fn comments_and_commas_in_a_settings_file_stay() {
    let start = "\u{feff}{\n  // servers, { not this\n  \"mcpServers\": {\n    \"x\": { \"command\": \"a//b\", }, // the first\n    ";
    let end = "/* \"firecrawl\": {} */\n  }, // end\n}\n";
    let out = json_after(&format!("{start}{end}"));
    assert!(out.starts_with(&format!("{start}\"firecrawl\": {{\n")) && out.ends_with(&format!("    }}\n    {end}")), "{out}");
    assert_eq!(json_after(&out), out);
    assert!(json_after("{ // none yet\n}").starts_with("{\n  \"mcpServers\": {"));
}

#[test]
fn an_entry_that_is_there_keeps_what_is_its_users() {
    let of = |entry: &str| format!("{{\"mcpServers\":{{\"firecrawl\":{entry}}}}}");
    let s = of(r#"{"command":"npx","args":["-y","firecrawl-mcp"],"env":{"FIRECRAWL_API_KEY":"k"},"disabled":true}"#);
    assert_eq!(json_after(&s), of(r#"{"command":"/usr/bin/newscrawler","args":["mcp"],"env":{"FIRECRAWL_API_KEY":"k"},"disabled":true}"#));
    let e = edit_json(&s, "firecrawl", &want(&[])).unwrap();
    assert!(e.off && e.had);
    assert_eq!(
        json_after(
            "{\n  \"mcpServers\": {\n    \"firecrawl\": {\n      \"type\": \"http\",\n      \"url\": \"https://mcp.firecrawl.dev/v2/mcp\",\n      \"note\": 1\n    }\n  }\n}"
        ),
        "{\n  \"mcpServers\": {\n    \"firecrawl\": {\n      \"note\": 1,\n      \"command\": \"/usr/bin/newscrawler\",\n      \"args\": [\n        \"mcp\"\n      ]\n    }\n  }\n}"
    );
    // A stricter server stays strict, also one of the program that this one was rewritten from.
    assert_eq!(
        json_after(&of(r#"{"command":"/old/fcb","args":["mcp","--public-only"]}"#)),
        of(r#"{"command":"/usr/bin/newscrawler","args":["mcp","--public-only"]}"#)
    );
    // Of two entries with one name the last counts.
    let two = |last: &str| format!("{{\"mcpServers\":{{\"firecrawl\":{{\"command\":\"a\"}},\"firecrawl\":{last}}}}}");
    assert_eq!(json_after(&two(r#"{"command":"b","args":[]}"#)), two(r#"{"command":"/usr/bin/newscrawler","args":["mcp"]}"#));
}

#[test]
fn a_settings_file_that_is_not_right_is_left_alone() {
    assert_eq!(json_after("{\"a\":1"), "refused: it is not valid JSON (line 1, column 7)");
    assert!(json_after("{\n  \"a\" 1\n}").starts_with("refused: it is not valid JSON (line 2, column "));
    assert_eq!(json_after("[]"), "refused: it does not hold a JSON object");
    assert_eq!(json_after("{\"mcpServers\":[]}"), "refused: its mcpServers is not an object");
    assert_eq!(json_after("{\"mcpServers\":{\"firecrawl\":5}}"), "refused: its entry \"firecrawl\" is not an object");
    assert_eq!(json_after("{ /* }"), "refused: a comment in it does not end");
    assert!(json_after("{,}").starts_with("refused: it is not valid JSON"));
    assert!(toml_after("a = \n").starts_with("refused: it is not valid TOML (line 1"));
}

#[test]
fn other_entries_that_run_firecrawl_are_named() {
    let s = r#"{"mcpServers":{"firecrawl-mcp":{"command":"npx","args":["-y","firecrawl-mcp"]},"web":{"url":"https://mcp.firecrawl.dev/k/v2/mcp"},"x":{"command":"y"}}}"#;
    assert_eq!(edit_json(s, "firecrawl", &want(&[])).unwrap().also, ["firecrawl-mcp", "web"]);
}

#[test]
fn codexs_settings_get_a_table_and_keep_the_rest() {
    let block = "[mcp_servers.firecrawl]\ncommand = \"/usr/bin/newscrawler\"\nargs = [\"mcp\"]\ntool_timeout_sec = 600\n";
    assert_eq!(toml_after(""), block);
    let s = "# mine\nmodel = \"gpt\" # best\n\n[mcp_servers.other]\ncommand = \"x\"\n";
    assert_eq!(toml_after(s), format!("{s}\n{block}"));
    assert_eq!(toml_after(&toml_after(s)), toml_after(s));
    assert_eq!(toml_after(&s.replace('\n', "\r\n")), format!("{s}\n{block}").replace('\n', "\r\n"));
    // The header in a text or a comment is not the table.
    let odd = "note = \"\"\"\n[mcp_servers.firecrawl]\n\"\"\"\n# [mcp_servers.firecrawl]\n";
    assert_eq!(toml_after(odd), format!("{odd}\n{block}"));
    let had = "[mcp_servers.firecrawl]\nurl = \"https://mcp.firecrawl.dev/v2/mcp\"\n# keep\nenabled = false\n\n[mcp_servers.firecrawl.env]\nK = \"v\"\n\n[z]\na = 1\n";
    let out = toml_after(had);
    assert!(!out.contains("url =") && out.contains("command = \"/usr/bin/newscrawler\"") && out.contains("# keep\nenabled = false\n"), "{out}");
    assert!(out.contains("[mcp_servers.firecrawl.env]\nK = \"v\"\n\n[z]\na = 1\n"), "{out}");
    assert!(edit_toml(had, "firecrawl", &want(&[])).unwrap().off);
    let flat = toml_after("mcp_servers = { other = { command = \"x\" } }\n");
    assert!(flat.contains("other = { command = \"x\" }") && flat.contains("/usr/bin/newscrawler"), "{flat}");
}

#[test]
fn a_tool_that_keeps_variables_to_itself_is_asked_for_them_by_name() {
    let naming = want(&["KEY", "CLOUD"]);
    let json = |s: &str| told(edit_json(s, "firecrawl", &naming));
    let toml = |s: &str| told(edit_toml(s, "firecrawl", &naming));
    let start = r#""command":"/usr/bin/newscrawler","args":["mcp"],"env":"#;
    assert_eq!(
        json(r#"{"mcpServers":{"x":{}}}"#),
        format!(r#"{{"mcpServers":{{"x":{{}}, "firecrawl": {{{start}{{"KEY":"${{KEY:-}}","CLOUD":"${{CLOUD:-}}"}}}}}}}}"#)
    );
    // What the user set stays, and only the rest is added.
    let of = |env: &str| format!(r#"{{"mcpServers":{{"firecrawl":{{{start}{env}}}}}}}"#);
    let after = json(&of(r#"{"KEY":"k"}"#));
    assert_eq!(after, of(r#"{"KEY":"k", "CLOUD": "${CLOUD:-}"}"#));
    assert_eq!(json(&after), after);
    assert_eq!(json(&of("3")), of("3"));
    let block = "[mcp_servers.firecrawl]\ncommand = \"/usr/bin/newscrawler\"\nargs = [\"mcp\"]\n";
    assert_eq!(toml(""), format!("{block}env_vars = [\"KEY\", \"CLOUD\"]\ntool_timeout_sec = 600\n"));
    assert_eq!(toml(&toml("")), toml(""));
    let mine = toml(&format!("{block}env_vars = [\n  \"HOME2\", # why\n]\n\n[mcp_servers.firecrawl.env]\nKEY = \"k\"\n"));
    assert!(mine.contains("env_vars = [\"HOME2\", \"CLOUD\"]") && mine.contains("[mcp_servers.firecrawl.env]\nKEY = \"k\"\n"), "{mine}");
    let tables = format!("{block}env_vars = [{{ name = \"KEY\", source = \"remote\" }}]\n");
    assert_eq!(toml(&tables), tables);
}

// ---- init ----

/// A home of its own, and the variables of a shell in it.
struct World {
    at: PathBuf,
    env: HashMap<&'static str, String>,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.at);
    }
}

impl World {
    fn new(name: &str) -> World {
        let at = std::env::temp_dir().join(format!("newscrawler-init-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(at.join("bin")).unwrap();
        fs::create_dir_all(at.join("h")).unwrap();
        let at = fs::canonicalize(at).unwrap();
        fs::write(at.join("bin/newscrawler"), "x").unwrap();
        let home = at.join("h").display().to_string();
        let env = HashMap::from([("HOME", home.clone()), ("USERPROFILE", home), ("PATH", at.join("bin").display().to_string())]);
        World { at, env }
    }

    fn put(&self, path: &str, s: &str) {
        let p = self.at.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.at.join(path)).unwrap_or_default()
    }

    /// The exit code, and all that was said.
    fn init(&self, args: &[&str]) -> (u8, String) {
        let env: Env = &|name| self.env.get(name).cloned();
        let said = init(&self.at.join("bin/newscrawler"), &args.iter().map(|a| (*a).into()).collect::<Vec<_>>(), env);
        (said.code, said.out + &said.err)
    }
}

#[test]
fn init_adds_the_server_to_the_tools_that_are_there_once() {
    let w = World::new("adds");
    let (old, cursor) = (r#"{"mcpServers":{"a":{"command":"b"}}}"#, "h/.cursor/mcp.json");
    w.put(cursor, old);
    w.put("h/.codex/config.toml", "model = \"m\"\n");
    assert_eq!(w.init(&["--dry-run"]).0, 0);
    assert_eq!(w.text(cursor), old);
    assert_eq!(w.init(&[]).0, 0);
    let first = w.text(cursor);
    // Windows has a longer form of a path, which other programs don't take.
    let program = w.at.join("bin").join("newscrawler").display().to_string().replace(r"\\?\", "");
    assert!(first.contains(&format!("\"firecrawl\": {{\"command\":{},\"args\":[\"mcp\"]}}", crate::api::quoted(&program))), "{first}");
    assert_eq!(w.text("h/.cursor/mcp.json.firecrawl-bak"), old);
    assert!(w.text("h/.codex/config.toml").starts_with("model = \"m\"\n\n[mcp_servers.firecrawl]\n"));
    assert!(!w.at.join("h/.claude.json").exists() && !w.at.join("h/.gemini/settings.json").exists());
    assert_eq!(w.init(&[]).0, 0);
    assert_eq!(w.text(cursor), first);
    // A second change keeps the first copy.
    assert_eq!(w.init(&["--public-only", "--agent", "cursor"]).0, 0);
    assert!(w.text(cursor).contains("\"--public-only\""));
    assert_eq!((w.text("h/.cursor/mcp.json.firecrawl-bak"), w.text("h/.cursor/mcp.json.firecrawl-bak2")), (old.into(), first));
    assert!(!w.at.join("h/.cursor/mcp.json.newscrawler-new").exists());
}

#[test]
fn init_says_what_it_cannot_do() {
    let mut w = World::new("says");
    w.env.insert("CLAUDE_CONFIG_DIR", w.at.join("c").display().to_string());
    let (code, said) = w.init(&[]);
    assert!(code == 0 && said.starts_with("Found none"));
    for (args, code) in [(&["--agent", "emacs"][..], 1), (&["--agent"], 2), (&["--force"], 2), (&["--help"], 0)] {
        assert_eq!(w.init(args).0, code, "{args:?}");
    }
    w.put("c/.claude.json", "{broken");
    assert_eq!(w.init(&[]).0, 1);
    w.put("h/.gemini/settings.json", "{}");
    let (code, said) = w.init(&[]);
    assert!(code == 0 && said.contains(&format!("Claude Code: skipped, {} was left alone", w.at.join("c/.claude.json").display())), "{said}");
    assert_eq!(w.init(&["--agent", "claude-code,gemini"]).0, 1);
    assert!(w.text("c/.claude.json") == "{broken" && !w.at.join("c/.claude.json.firecrawl-bak").exists());
    assert!(w.text("h/.gemini/settings.json").contains("firecrawl"));
    assert_eq!(w.init(&["--agent=windsurf"]).0, 0);
    assert!(w.at.join("h/.codeium/windsurf/mcp_config.json").exists());
}

#[test]
fn init_never_writes_a_key_and_says_which_tools_may_not_get_it() {
    let mut w = World::new("key");
    w.env.extend([("FIRECRAWL_API_KEY", "fc-secret".into()), ("FIRECRAWL_CLOUD", "off".into())]);
    let mut said = String::new();
    for n in ["claude-code", "claude-desktop", "cursor", "windsurf", "gemini", "codex"] {
        let (code, more) = w.init(&["--agent", n]);
        assert_eq!(code, 0, "{more}");
        said += &more;
    }
    for t in known_tools(Path::new(&w.env["HOME"]), &|name| w.env.get(name).cloned()) {
        let s = fs::read_to_string(&t.config).unwrap();
        assert!(!s.contains("fc-secret") && s.contains("firecrawl"));
        assert_eq!(s.contains("FIRECRAWL_CLOUD"), t.shell == Shell::Named);
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&t.config).unwrap().permissions()) & 0o777, 0o600);
    }
    assert!(said.matches("may not pass FIRECRAWL_API_KEY and FIRECRAWL_CLOUD on from your shell").count() == 3 && !said.contains("fc-secret"));
}

#[test]
fn settings_jsonc_edge_cases_windows_exe_and_broken_or_extensionless_symlinks() {
    let entry = Entry { command: "/usr/local/bin/newscrawler".into(), args: vec!["mcp".into()], pass: vec![] };
    // Block comment before comma on same line.
    let block_comma = "{\n  \"mcpServers\": {\n    \"x\": {} /* note */ ,\n  }\n}\n";
    let edited = edit_json(block_comma, "firecrawl", &entry).unwrap();
    assert!(edited.text.contains("\"firecrawl\""));
    // Dropping last member with trailing comma leaves valid JSON.
    let trailing = "{\n  \"mcpServers\": {\n    \"x\": {},\n    \"firecrawl\": {\"command\":\"newscrawler\",\"args\":[\"mcp\"]},\n  }\n}\n";
    let edited2 = edit_json(trailing, "firecrawl", &entry).unwrap();
    assert!(edited2.text.contains("\"firecrawl\""));
    // Windows .exe binary preserves flags and is detected as existing Firecrawl server.
    let win = "{\n  \"mcpServers\": {\n    \"firecrawl\": {\"command\": \"C:\\\\bin\\\\newscrawler.exe\", \"args\": [\"mcp\", \"--public-only\"]},\n    \"other\": {\"command\": \"C:\\\\bin\\\\fcb.exe\", \"args\": [\"mcp\"]}\n  }\n}\n";
    let edited3 = edit_json(win, "firecrawl", &entry).unwrap();
    assert!(edited3.text.contains("--public-only") && edited3.also == ["other"], "{edited3:?}");
    // Symlinked .codex/config.toml pointing to extensionless dotfile is still edited as TOML; broken symlink is refused.
    #[cfg(unix)]
    {
        let w = World::new("symlink-toml");
        w.put("dotfiles/codex_cfg", "model = \"m\"\n");
        fs::create_dir_all(w.at.join("h/.codex")).unwrap();
        std::os::unix::fs::symlink(w.at.join("dotfiles/codex_cfg"), w.at.join("h/.codex/config.toml")).unwrap();
        assert_eq!(w.init(&["--agent", "codex"]).0, 0);
        assert!(w.text("dotfiles/codex_cfg").contains("[mcp_servers.firecrawl]"));
        fs::create_dir_all(w.at.join("h/.cursor")).unwrap();
        std::os::unix::fs::symlink(w.at.join("does-not-exist"), w.at.join("h/.cursor/mcp.json")).unwrap();
        let (code, said) = w.init(&["--agent", "cursor"]);
        assert_eq!(code, 1, "{said}");
        assert!(fs::symlink_metadata(w.at.join("h/.cursor/mcp.json")).unwrap().file_type().is_symlink());
    }
}
