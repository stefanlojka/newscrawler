//! Signing in to Firecrawl in the browser, as `firecrawl login` does, and the file both keep it in.

use crate::api::Fields;
use crate::cloud::{Cloud, text_at, without_slash};
use crate::fetch::{body_text, left_until};
use crate::net::Request;
use crate::text::{env, one_line, why};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::Method;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// A saved login. Empty when there is none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saved {
    pub key: String,
    pub base: String,
}

impl Saved {
    pub fn read(path: Option<&Path>) -> Saved {
        let read = |p: &Path| -> io::Result<Saved> {
            // Anything but a small plain file is no login, and a pipe would never end.
            if !fs::metadata(p)?.is_file() {
                return Ok(Saved::default());
            }
            let mut b = Vec::new();
            fs::File::open(p)?.take(65_536).read_to_end(&mut b)?;
            let v: Value = serde_json::from_slice(&b).unwrap_or(Value::Null);
            Ok(Saved { key: text_at(&v, "apiKey").trim().into(), base: text_at(&v, "apiUrl").trim().into() })
        };
        path.and_then(|p| read(p).ok()).unwrap_or_default()
    }

    /// Writes the login where only this user can read it: the file is made anew, never opened up.
    fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut o = Fields::default();
        o.text("apiKey", &self.key);
        if !self.base.is_empty() {
            o.text("apiUrl", &self.base);
        }
        let mut next = path.as_os_str().to_owned();
        next.push(format!(".{:016x}.new", u64::from_ne_bytes(random())));
        let mut how = fs::OpenOptions::new();
        how.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
        let wrote = how.open(&next).and_then(|mut f| writeln!(f, "{}", o.object())).and_then(|()| fs::rename(&next, path));
        if wrote.is_err() {
            let _ = fs::remove_file(&next);
        }
        wrote
    }
}

/// Bytes that nobody can guess.
pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0; N];
    getrandom::fill(&mut b).expect("the system has random numbers");
    b
}

/// Where the Firecrawl CLI keeps its login, if there is a home folder.
pub fn login_path() -> Option<PathBuf> {
    if let Some(given) = env("FIRECRAWL_CLI_CREDENTIALS") {
        return Some(given.into());
    }
    let home = env("HOME").or_else(|| env("USERPROFILE"))?;
    let folder = if cfg!(target_os = "macos") {
        "Library/Application Support"
    } else if cfg!(windows) {
        "AppData/Roaming"
    } else {
        ".config"
    };
    Some(Path::new(&home).join(folder).join("firecrawl-cli/credentials.json"))
}

/// One attempt to sign in. Only the request that redeems it holds `verifier`.
struct Session {
    session: String,
    verifier: String,
}

enum Poll {
    Done {
        login: Saved,
        team: String,
    },
    /// Not finished, or the server is busy.
    Waiting,
    Refused(u16),
}

impl Session {
    fn new() -> Session {
        Session { session: random::<32>().iter().map(|b| format!("{b:02x}")).collect(), verifier: URL_SAFE_NO_PAD.encode(random::<32>()) }
    }

    /// The page on which the person signs in. What follows the "#" stays in the browser.
    fn link(&self, web: &str) -> String {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(&self.verifier));
        format!("{web}/cli-auth?code_challenge={challenge}#session_id={}", self.session)
    }

    async fn poll(&self, cloud: &Cloud, web: &str) -> Poll {
        let mut o = Fields::default();
        o.text("session_id", &self.session);
        o.text("code_verifier", &self.verifier);
        let mut req = Request::new(Method::POST, format!("{web}/api/auth/cli/status"), Duration::from_secs(10), 1_048_576);
        req.body = o.object().into_bytes();
        let _ = req.set("Content-Type", "application/json");
        let Ok(mut r) = cloud.net().send(&req).await else { return Poll::Waiting };
        if r.status == 429 || r.status >= 500 {
            return Poll::Waiting;
        }
        if !r.is_ok() {
            return Poll::Refused(r.status);
        }
        let v: Value = serde_json::from_str(&body_text(&mut r).unwrap_or_default()).unwrap_or(Value::Null);
        let key = text_at(&v, "apiKey");
        if text_at(&v, "status") != "complete" || key.is_empty() {
            return Poll::Waiting;
        }
        Poll::Done { login: Saved { key: key.into(), base: text_at(&v, "apiUrl").into() }, team: text_at(&v, "teamName").into() }
    }
}

const POLL: Duration = Duration::from_secs(2);
const LOGIN_MINUTES: u64 = 10;

pub async fn open_browser(url: &str) -> bool {
    // Only launch http(s)/file URLs so malformed fallback paths starting with '-' cannot inject flags.
    if !url.starts_with("http://") && !url.starts_with("https://") && !url.starts_with("file://") {
        return false;
    }
    let (program, args): (_, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &["--", url])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler", url])
    } else {
        ("xdg-open", &[url])
    };
    let run = tokio::process::Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    matches!(tokio::time::timeout(Duration::from_secs(5), run).await, Ok(Ok(s)) if s.success())
}

/// `newscrawler login [--no-browser]`.
pub async fn cmd_login(cloud: &Cloud, no_browser: bool) -> u8 {
    let Some(path) = login_path() else {
        eprintln!("There is no home folder to save the login in. Set FIRECRAWL_CLI_CREDENTIALS to a file.");
        return 1;
    };
    let s = Session::new();
    let web = env("FIRECRAWL_WEB_URL").unwrap_or_else(|| "https://www.firecrawl.dev".into());
    let web = without_slash(&web);
    let link = s.link(web);
    println!("Sign in to Firecrawl:\n  {link}");
    let opened = !no_browser && open_browser(&link).await;
    println!("{} Waiting for you to finish...", if opened { "Your browser should open now." } else { "Open that link in your browser." });
    let until = Instant::now() + Duration::from_secs(LOGIN_MINUTES * 60);
    loop {
        match s.poll(cloud, web).await {
            Poll::Done { login, team } => {
                if let Err(e) = login.write(&path) {
                    eprintln!("Signed in, but could not save the login in {}: {}", path.display(), why(&e));
                    return 1;
                }
                let to = if team.is_empty() { String::new() } else { format!(" to {}", one_line(&team)) };
                println!("Signed in{to}. Login saved in {}.", path.display());
                return 0;
            }
            Poll::Refused(status) => {
                eprintln!("The sign-in was refused: the server answered {status}.");
                return 1;
            }
            Poll::Waiting => {}
        }
        if left_until(until).is_zero() {
            eprintln!("The sign-in was not finished within {LOGIN_MINUTES} minutes.");
            return 1;
        }
        tokio::time::sleep(POLL).await;
    }
}
