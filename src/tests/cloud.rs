//! What may leave for Firecrawl's cloud, and what comes back from it.

use super::*;
use crate::cloud::{no_passage, visible_only, with_sign_in};
use crate::private::kept_here;

const JSON: &str = "application/json";
const FORM: &str = "multipart/form-data; boundary=XyZ";

async fn kept(target: &str, kind: &str, body: impl AsRef<[u8]>) -> Option<String> {
    kept_here(&Names { fixed: Some(names), ..Names::default() }, target, kind, body.as_ref()).await
}

#[tokio::test]
async fn a_request_that_names_a_private_address_stays_here_wherever_the_address_stands() {
    for body in [
        r#"{"url":"http://10.0.0.8/x"}"#,
        r#"{"url":"10.0.0.8"}"#,
        r#"{"url":"10.0.0.8/x?y"}"#,
        r#"{"url":"wiki"}"#,
        r#"{"urls":["https://example.com","http://localhost:3000/"]}"#,
        r#"{"url":"HTTP:\\\\LOCALHOST\\x"}"#,
        r#"{"url":"http:\/\/192.168.1.1\/"}"#,
        r#"{"url":"\u0068ttp://127.0.0.1"}"#,
        r#"{"url":"https://wiki.example.com/"}"#,
        r#"{"url":"//wiki.example.com/"}"#,
        r#"{"query":"what is on http://printer.local/ today"}"#,
        r#"{"query":"site:10.1.2.3"}"#,
        r#"{"query":"10.1.2.3:8080/admin"}"#,
        r#"{"query":"localhost:3000 refused"}"#,
        r#"{"query":"db.internal/health"}"#,
        r#"{"query":"see fd00::1 for more"}"#,
        r#"{"a":{"b":[{"c":"see <a href='http://nas.home.arpa/'>"}]}}"#,
        r#"{"http://box.lan/":1}"#,
        r#"{"webhook":{"url":"http://169.254.169.254/latest"}}"#,
        r#"{"url":"https://example.com/?next=http%3A%2F%2F10.0.0.8%2F"}"#,
        r#"{"url":"https://example.com/?next=http%253A%252F%252F10.0.0.8%252F"}"#,
        r#"{"url":"http://u:p@10.0.0.8/"}"#,
        r#"{"url":"http://2130706433/"}"#,
        r#"{"url":"http://0x7f.1/"}"#,
        "not json http://10.0.0.8/",
        r#"{"url":"http://10.0.0.8/""#,
        r#"{"actions":[{"type":"executeJavascript","script":"fetch('http://127.0.0.1:9222/json')"}]}"#,
        r#"{"url":"https://example.com/","origin":"ws://localhost:9222"}"#,
        r#"{"url":"file:///etc/passwd"}"#,
        r#"{"html":"<a href=http://10&#46;0.0.8/x>"}"#,
        r#"{"html":"http%3A//10%26%2346;0.0.8/"}"#,
        r#"{"url":"http%252525253A%252525252F%252525252F10.0.0.8"}"#,
        r#"{"target":"nas.local"}"#,
        r#"{"options":{"to":[" DB1.Internal. "]}}"#,
        r#"{"x":"nas.home.arpa"}"#,
    ] {
        assert!(kept("/v2/x", JSON, body).await.is_some(), "went out: {body}");
    }
    for target in [
        "/v2/x?url=http://10.0.0.8/",
        "/v2/x?url=http%3A%2F%2Flocalhost%3A3000%2F",
        "/v2/x?u=http%3a%2f%2fwiki.example.com",
        "/v2/x/http%3A%2F%2F192.168.0.1",
        "/v2/x?u=192.168.0.1",
    ] {
        assert!(kept(target, JSON, "").await.is_some(), "went out: {target}");
    }
}

#[tokio::test]
async fn everything_else_may_go() {
    for body in [
        "",
        "{}",
        r#"{"url":"https://example.com/a?b=c#d"}"#,
        r#"{"url":"example.com"}"#,
        r#"{"urls":["https://example.com/*","https://e.com"]}"#,
        r#"{"query":"how do I read .env.local in next.js"}"#,
        r#"{"query":"localhost refused to connect"}"#,
        r#"{"query":"python 3.12.1.2 or 8.8.8.8"}"#,
        r#"{"query":"time 10:30:45, ratio 16:9, C::method, a::b"}"#,
        r#"{"query":"what is http: and https://"}"#,
        r#"{"query":"100% sure %zz %"}"#,
        r#"{"prompt":"fetch(`https://${host}/x`)"}"#,
        r#"{"url":"https://proxied.example.com/"}"#,
        r#"{"schema":{"type":"object","properties":{"site_url":{"type":"string"},"hostname":{"type":"string"}}}}"#,
        r#"{"limit":10,"ok":true,"none":null}"#,
        r#"{"query":"profile://x and file: a.txt, R&D at AT&amp;T &#64; home"}"#,
        r#"{"query":"Zürich 東京 %C3%A9 50%25"}"#,
        r#"{"query":"jdk.internal"}"#,
        r#"{"file":".env.local"}"#,
        r#"{"text":"set in app.local and std.private"}"#,
        r#"{"name":"std.private"}"#,
    ] {
        assert_eq!(kept("/v2/x?limit=5", JSON, body).await, None, "{body}");
    }
}

fn form(field: &str, file: &str) -> String {
    format!(
        "--XyZ\r\nContent-Disposition: form-data; name=\"options\"\r\n\r\n{field}\r\n--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.html\"\r\nContent-Type: text/html\r\n\r\n{file}\r\n--XyZ--\r\n"
    )
}

#[tokio::test]
async fn the_fields_of_a_form_are_read_and_the_files_in_it_are_the_callers_to_send() {
    let private = "http://10.0.0.8/";
    for (kind, body, stays) in [
        (FORM, form("{\"formats\":[\"markdown\"]}", "<a href=\"http://10.0.0.8/\">x</a>"), false),
        (FORM, form("{\"url\":\"http://10.0.0.8/\"}", "x"), true),
        ("Multipart/Form-Data; Boundary=\"XyZ\"", form(private, "x"), true),
        ("multipart/form-data", form("", private), true),
        (FORM, form(private, "x").replace("\"options\"", "\"filename\""), true),
        (FORM, form(private, "x").replace("\"options\"", "\"a; filename=b\""), true),
        (FORM, form("{}", private).replace("filename=\"a.html\"", "FileName*=UTF-8''a.html"), false),
        ("multipart/form-data; x=\"a;b\"; boundary=XyZ; charset=utf-8", form("{}", private), false),
    ] {
        assert_eq!(kept("/v2/parse", kind, &body).await.is_some(), stays, "{kind}\n{body}");
    }
}

#[tokio::test]
async fn what_cannot_be_read_is_not_sent_and_says_why() {
    let wide: Vec<u8> = "{\"url\":\"http://10.0.0.8/\"}".bytes().flat_map(|b| [b, 0]).collect();
    let coded = form("aHR0cDovLzEwLjAuMC44Lw==", "x").replacen("options\"\r\n", "options\"\r\nContent-Transfer-Encoding: BASE64\r\n", 1);
    let odd = form("x", "x").replacen("options\"\r\n", "options\"\r\nContent-Type: text/plain; charset=cp037\r\n", 1);
    for (kind, body) in [
        (JSON, wide.clone()),
        ("application/json; charset=utf-16le", wide),
        ("application/json; charset=\"UTF-7\"", b"{}".to_vec()),
        ("text/plain", vec![104, 105, 255]),
        (FORM, coded.into_bytes()),
        (FORM, odd.into_bytes()),
    ] {
        let why = kept("/v2/x", kind, body).await.unwrap_or_default();
        assert!(why.contains("cannot check"), "{kind}: {why}");
    }
    let nested = (0..12).fold("http://10.0.0.8/%".to_owned(), |s, _| s.replace('%', "%25"));
    assert!(kept(&format!("/v2/x?a={nested}"), "", "").await.is_some());
    assert_eq!(kept("/v2/x", "application/json; charset=UTF-8", "{\"q\":\"é\"}").await, None);
    assert!(kept("/v2/x", JSON, "[".repeat(5000) + &"]".repeat(5000)).await.unwrap().contains("nested too deeply"));
    let urls: Vec<String> = (0..300).map(|i| format!("\"https://s{i}.example.com/\"")).collect();
    assert!(kept("/v2/x", JSON, format!("{{\"urls\":[{}]}}", urls.join(","))).await.unwrap().contains("more than 200 sites"));
}

/// A cloud that answers what it was asked.
async fn echo() -> Site {
    Site::new(|a| reply(200, format!("{{\"success\":true,\"to\":\"{}{}\",\"auth\":\"{}\"}}", a.host, a.path, a.header("authorization")))).await
}

/// A login file with this key and address, for as long as it is held.
struct Login(std::path::PathBuf);

impl Login {
    fn with(json: &str) -> Login {
        let path = std::env::temp_dir().join(format!("newscrawler-login-{:016x}.json", u64::from_ne_bytes(crate::login::random())));
        std::fs::write(&path, json).unwrap();
        Login(path)
    }
}

impl Drop for Login {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_saved_key_goes_to_the_api_that_gave_it_and_to_no_other() {
    let site = echo().await;
    let login = Login::with(r#"{"apiKey":"fc-saved","apiUrl":"https://api.example.com/"}"#);
    let search = async |cfg: CloudCfg| match Cloud::new(cfg, site.net(), Some(login.0.clone())).search("x", 5).await {
        Ok(json) => json,
        Err(f) => f.error,
    };
    let cfg = |base: &str, key: &str| CloudCfg { base: base.into(), key: key.into(), ..CloudCfg::default() };
    let off = |search| CloudCfg { on: false, search, ..CloudCfg::default() };
    for (cfg, says) in [
        (cfg("", ""), "\"to\":\"api.example.com/v2/search\",\"auth\":\"Bearer fc-saved\""),
        (cfg("https://api.example.com", ""), "Bearer fc-saved"),
        (cfg("https://other.example.com", ""), "\"auth\":\"\""),
        (cfg("", "fc-mine"), "Bearer fc-mine"),
        (off(true), "Bearer fc-saved"),
        (off(false), "FIRECRAWL_CLOUD"),
        (cfg("", "fc\nX-Evil: 1"), "character that a header cannot hold"),
    ] {
        let got = search(cfg.clone()).await;
        assert!(got.contains(says), "{cfg:?}: {got}");
    }
    let login = Login::with(r#"{"apiKey":"fc-saved"}"#);
    for (base, key) in [("", "fc-saved"), ("https://api.firecrawl.dev/", "fc-saved"), ("http://127.0.0.1:9", "")] {
        assert_eq!(Cloud::new(cfg(base, ""), site.net(), Some(login.0.clone())).signed_in().key, key, "{base}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_data_provider_needs_an_account_and_a_private_address_stays_here() {
    let site = echo().await;
    let of = |key: &str| Cloud::new(CloudCfg { key: key.into(), ..CloudCfg::default() }, site.net(), None);
    assert!(of("").provider("p", "c", "{}").await.unwrap_err().error.contains("newscrawler login"));
    assert_eq!(of("k").provider("p", "c", "{\"url\":\"http://10.0.0.1/\"}").await.unwrap_err().code, "BLOCKED_TARGET");
    assert!(site.log.lock().unwrap().is_empty());
}

#[test]
fn only_paths_the_setting_allows_are_passed_on_and_none_with_dot_segments() {
    let of = |on, search| CloudCfg { on, search, ..CloudCfg::default() };
    let (all, some, none) = (of(true, true), of(false, true), of(false, false));
    let passage = |path: &str, cfg| no_passage(path, cfg).map_or("goes".into(), |f| f.code);
    for p in ["/v2/search", "/v2/search/x", "/v2/agent", "/v2/a..b/c", "/v2/.well-known"] {
        assert_eq!(passage(p, &all), "goes", "{p}");
    }
    for p in ["/v2/../admin", "/v2/%2e%2E/admin", "/v2/.%2e/x", "/v2/x\\..\\y", "/v2/.", "/v2/x/%2e", "/v2/x/..%5Cy", "/v2/x%2F..%2fy"] {
        assert_eq!((passage(p, &all), passage(p, &none)), ("BAD_REQUEST".into(), "BAD_REQUEST".into()), "{p}");
    }
    for (p, cfg, says) in [
        ("/v2/search", &some, "goes"),
        ("/v2/search/x", &some, "goes"),
        ("/v2/searching", &some, "CLOUD_ONLY"),
        ("/v2/agent", &some, "CLOUD_ONLY"),
        ("/v2/search", &none, "CLOUD_ONLY"),
    ] {
        assert_eq!(passage(p, cfg), says, "{p}");
    }
}

#[test]
fn a_refusal_for_want_of_an_account_says_how_to_sign_in_and_others_stay_as_they_are() {
    let said = |status, body: &str| String::from_utf8(with_sign_in(status, body.into())).unwrap();
    assert_eq!(
        said(
            429,
            r#"{"success":false,"error":"Keyless limit reached. Sign up at https://f.dev/s then authenticate with: Authorization: Bearer KEY","signup_url":"https://f.dev/s"}"#
        ),
        r#"{"success":false,"error":"Keyless limit reached. Sign up at https://f.dev/s\n\nOr run `newscrawler login`, which signs you in with your browser and saves the key.","signup_url":"https://f.dev/s"}"#
    );
    assert!(said(401, r#"{"error":"No"}"#).contains("No Run `newscrawler login`"));
    assert!(said(403, r#"{"error":"Alexandria needs an API key"}"#).contains("Data providers need a free Firecrawl account."));
    assert!(said(401, r#"{"error":"\u0130\u0130\u0130 then authenticate with é"}"#).contains("\u{130}\u{130}\u{130} Run"));
    for same in [r#"{"error":"Slow down"}"#, r#"{"other":1}"#, "<p>no</p>", "", "[1]"] {
        assert_eq!(said(429, same), same);
    }
}

#[test]
fn a_callers_origin_is_passed_on_in_visible_characters() {
    assert_eq!(visible_only(" my-app@1 \u{e9}\t"), "my-app@1");
    assert_eq!(visible_only(&"x".repeat(500)).len(), 100);
}
