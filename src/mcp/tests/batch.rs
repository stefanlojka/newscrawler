use super::super::batch::iso;
use super::super::session::{Caller, Outcome, Session};
use super::{Fake, Site, session_of};
use crate::cloud::text_at;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;

struct Asker {
    s: Arc<Session<Site>>,
    gone: bool,
    temp: PathBuf,
}

impl Drop for Asker {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.temp);
    }
}

fn asker(name: &str, gone: bool) -> Asker {
    let temp = std::env::temp_dir().join(format!("newscrawler-batch-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&temp).unwrap();
    let mut s = session_of(Fake::Api, 8000, "and that is why");
    Arc::get_mut(&mut s).unwrap().temp = temp.clone();
    Asker { s, gone, temp }
}

impl Asker {
    /// The text of a batch tool's answer, and whether it failed.
    async fn told(&self, name: &str, args: Value) -> (String, bool) {
        match self.s.run(name, args, &Caller::of(self.gone)).await {
            Outcome::Fault { message, .. } => (message, true),
            Outcome::Result(v) => (text_at(&v["content"][0], "text").into(), v["isError"] == true),
        }
    }

    async fn ask(&self, tool: &str, args: Value) -> Value {
        let (text, failed) = self.told(&format!("firecrawl_batch_{tool}"), args).await;
        assert!(!failed && text.len() <= 8000, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    async fn fault(&self, tool: &str, args: Value) -> String {
        let (text, failed) = self.told(&format!("firecrawl_batch_{tool}"), args).await;
        assert!(failed, "{text}");
        text
    }
}

fn scrape(url: &str) -> Value {
    json!({ "op": "scrape", "url": url })
}

#[test]
fn times_are_written_as_javascript_writes_them() {
    assert_eq!(iso(1_798_485_818_740), "2026-12-28T19:23:38.740Z");
    assert_eq!(iso(1_798_485_818_000), "2026-12-28T19:23:38.000Z");
    assert_eq!(iso(0), Value::Null);
}

#[tokio::test(start_paused = true)]
async fn a_batch_runs_says_how_each_scrape_ended_and_does_the_same_page_once() {
    let a = asker("runs", false);
    let tagged = |url: &str, tag: &str| json!({ "op": "scrape", "url": url, "tag": tag });
    let r =
        a.ask("create", json!({ "label": "L", "ops": [tagged("https://a.com", "x"), tagged("https://a.com/", "x"), tagged("https://down.com/", "y")] })).await;
    let job = &r["job"];
    assert_eq!((text_at(job, "status"), text_at(job, "label")), ("partial", "L"));
    assert_eq!(job["counts"].to_string(), r#"{"total":3,"queued":0,"running":0,"completed":2,"failed":1,"cancelled":0,"deduped":1}"#);
    assert_eq!(job["byTag"]["x"]["completed"], 2);
    assert_eq!(job["errorCodes"], json!({ "FETCH_FAILED": 1 }));
    let ops = &r["ops"];
    assert!(ops[1]["deduped"] == true && ops[1]["dedupSourceOpId"] == ops[0]["id"]);
    assert!(ops[0]["data"]["markdown"] == "Hello" && ops[1]["data"]["markdown"] == "Hello");
    assert_eq!((&ops[2]["data"], text_at(&ops[2], "error"), text_at(&ops[2], "errorCode")), (&Value::Null, "could not connect", "FETCH_FAILED"));
    assert_eq!(a.s.host.count("POST /v2/scrape"), 2);
    let id = &job["id"];
    let s = a.ask("status", json!({ "jobId": id, "tag": "x", "limit": 1 })).await;
    assert_eq!(s["pagination"].to_string(), r#"{"offset":0,"limit":1,"total":2,"hasMore":true,"nextOffset":1}"#);
    assert!(s["ops"][0].get("data").is_none());
    assert_eq!(&a.ask("status", json!({})).await["jobs"][0]["id"], id);
    assert_eq!(a.ask("cancel", json!({ "jobId": id })).await["cancelledOps"], 0);
    let Outcome::Result(old) = a.s.run("firecrawl_job_status", json!({ "jobId": id }), &Caller::of(false)).await else { panic!() };
    assert!(old.to_string().contains("Hello") && old.to_string().contains("Deprecated. Use firecrawl_batch_status when available."));
    let more = a.ask("run", json!({ "jobId": id, "ops": [scrape("https://b.com")] })).await;
    assert_eq!((&more["ops"][0]["index"], more["ops"].as_array().unwrap().len(), &more["job"]["counts"]["total"]), (&json!(3), 1, &json!(4)));
}

#[tokio::test(start_paused = true)]
async fn a_batchs_results_are_read_on_in_where_they_were_cut() {
    let a = asker("cut", false);
    let ops: Vec<Value> = (0..60).map(|i| scrape(&format!("https://a.com/{i}"))).collect();
    let r = a.ask("create", json!({ "async": false, "ops": ops })).await;
    let id = text_at(&r["job"], "id");
    assert!(text_at(&r, "notice").contains(&format!("Read on with firecrawl_batch_status {{\"jobId\":\"{id}\",\"includeData\":true,\"offset\":")));
    let (mut seen, mut looks) = (json!(0), 0);
    while !seen.is_null() {
        let s = a.ask("status", json!({ "jobId": id, "includeData": true, "offset": seen })).await;
        assert_eq!(s["ops"][0]["index"], seen);
        seen = s["pagination"]["nextOffset"].clone();
        looks += 1;
        assert!(looks < 60);
    }
    let big = a.ask("create", json!({ "ops": [scrape("https://long.com/")] })).await;
    assert_eq!(big["ops"][0]["dataTruncated"], true);
    assert!(text_at(&big, "notice").contains("firecrawl_batch_export {\"jobId\":"));
}

#[tokio::test(start_paused = true)]
async fn what_a_batch_cannot_do_is_refused() {
    let a = asker("refused", false);
    for (tool, args, says) in [
        (
            "create",
            json!({ "ops": [{ "op": "search", "query": "q" }] }),
            "ops.0.op: \"search\" runs on Firecrawl Cloud, and that is why. This machine runs \"scrape\".",
        ),
        ("create", json!({ "ops": [{ "op": "scrape" }] }), "ops.0.url: a \"scrape\" needs a url"),
        ("create", json!({ "ops": [scrape("ftp://a.com")] }), "ops.0.url: "),
        ("create", json!({ "export": {} }), "export requires initial ops on firecrawl_batch_create."),
        ("create", json!({ "async": true, "export": {}, "ops": [scrape("https://a.com")] }), "export cannot be combined with async: true;"),
        ("run", json!({ "jobId": "mine", "ops": [scrape("https://a.com")] }), "jobId: jobId must be an opaque job_... handle"),
        ("status", json!({ "jobId": "job_1" }), "Job not found."),
        ("status", json!({ "limit": 101 }), "limit must be at most 100 when listing recent jobs without a jobId."),
    ] {
        let told = a.fault(tool, args).await;
        assert!(told.contains(says), "{told}");
    }
    assert_eq!(a.s.host.count(""), 0);
    let r = a.ask("create", json!({})).await;
    let id = &r["job"]["id"];
    assert_eq!(a.ask("status", json!({ "jobId": id })).await["job"]["status"], "idle");
    assert!(a.fault("run", json!({ "jobId": id, "ops": [{ "op": "pipe", "query": "q" }] })).await.contains("this batch runs on this machine"));
    assert!(
        a.fault("export", json!({ "jobId": id, "format": "csv", "columns": ["nope"] }))
            .await
            .contains("there is no column \"nope\". The columns are op_id, op_index,")
    );
}

#[tokio::test(start_paused = true)]
async fn a_batch_nobody_waits_for_is_cancelled() {
    let mut a = asker("gone", true);
    let ops: Vec<Value> = (0..12).map(|i| scrape(&format!("https://a.com/{i}"))).collect();
    assert_eq!(a.fault("create", json!({ "ops": ops })).await, "The batch was cancelled.");
    a.gone = false;
    let id = a.ask("status", json!({})).await["jobs"][0]["id"].clone();
    let s = a.ask("status", json!({ "jobId": id, "wait": true })).await;
    // Eight had started.
    assert_eq!((&s["job"]["counts"]["cancelled"], &s["job"]["counts"]["completed"]), (&json!(4), &json!(8)));
}

#[tokio::test(start_paused = true)]
async fn exports_are_written_to_a_file_and_shown_when_they_fit() {
    let a = asker("exports", false);
    let columns = json!({ "format": "csv", "columns": ["op_index", "url", "content"] });
    let r = a.ask("create", json!({ "export": columns, "ops": [scrape("https://a.com/x,y"), scrape("https://down.com")] })).await;
    assert_eq!(r["export"]["content"], "\u{feff}op_index,url,content\n0,\"https://a.com/x,y\",Hello\n");
    assert_eq!(r["export"]["rowCount"], 1);
    let id = &r["job"]["id"];
    let md = a.ask("export", json!({ "jobId": id, "status": "all" })).await["export"].clone();
    let content = text_at(&md, "content");
    assert!(content.contains("- Ops exported: 2\n") && content.contains("## [1] scrape - failed\n\nURL: https://down.com\nError: could not connect\n"));
    assert_eq!(std::fs::read_to_string(text_at(&md, "downloadPath")).unwrap(), content);
    assert_eq!(a.ask("status", json!({ "jobId": id })).await["exports"][1]["id"], md["id"]);
    for f in ["json", "jsonl", "tsv", "xlsx", "zip"] {
        let e = a.ask("export", json!({ "jobId": id, "format": f })).await["export"].clone();
        assert_eq!(e["format"], f);
        let bytes = std::fs::read(text_at(&e, "downloadPath")).unwrap();
        assert!(bytes.len() > 20);
        if f == "xlsx" {
            // The workbook is read back by the package that reads other people's.
            let kind = crate::documents::kind_of(&bytes, "", "xlsx");
            let d = crate::documents::convert(kind, &bytes, "", "xlsx").unwrap().unwrap();
            assert!(d.markdown.contains("https://a.com/x,y") && d.markdown.contains("Hello"), "{}", d.markdown);
        }
    }
}

#[test]
fn subrange_batch_cancel_promotes_deduped_dependents_and_running_dedup_tracks_state() {
    use super::super::batch::{Batches, Op, State};
    let mut b = Batches::default();
    let op = |id: &str, url: &str| Op::new(id.into(), url.into(), String::new(), json!({}), String::new(), url.into(), 1);
    b.create_with_ops("j1", json!(null), vec![op("o0", "https://a.com/1"), op("o1", "https://a.com/2")], 4, 1).unwrap();
    // Append a second slice containing a duplicate of o0.
    b.add("j1", vec![op("o2", "https://a.com/1")], 0, 2).unwrap();
    assert_eq!(b.left("j1", 0, Some(2)), 2);
    assert_eq!(b.left("j1", 2, Some(3)), 1);
    // Cancel only slice 0..2: o0 is cancelled, and o2 (outside 0..2) must be promoted to source=None so it can run.
    assert_eq!(b.cancel("j1", 0, Some(2), 3), 2);
    assert_eq!(b.left("j1", 0, Some(2)), 0);
    assert_eq!(b.left("j1", 2, Some(3)), 1);
    let job = b.take(4).expect("promoted duplicate must be schedulable");
    assert_eq!(b.find("j1").unwrap().ops[2].state, State::Running);
    // Deduping against a Running op must mark the new op Running (not Queued).
    b.add("j1", vec![op("o3", "https://a.com/1")], 0, 5).unwrap();
    assert_eq!(b.find("j1").unwrap().ops[3].state, State::Running);
    b.land(&job, Ok("{}".into()), 6);
    assert_eq!(b.find("j1").unwrap().ops[2].state, State::Completed);
    assert_eq!(b.find("j1").unwrap().ops[3].state, State::Completed);
}

#[test]
fn a_scrape_that_its_site_refuses_waits_and_is_done_again() {
    use super::super::batch::{Batches, Op, State};
    let op = |url: &str| Op::new(url.into(), url.into(), String::new(), json!({}), String::new(), url.into(), 1);
    let states = |b: &Batches| b.find("j").unwrap().ops.iter().map(|o| o.state).collect::<Vec<_>>();
    let mut b = Batches::default();
    b.create_with_ops("j", json!(null), vec![op("https://a.com/1"), op("https://a.com/1"), op("https://b.com/")], 1, 0).unwrap();
    let job = b.take(0).unwrap();
    assert!(b.take(0).is_none() && b.wakes(0).is_none(), "one at once, and it is on its way");
    assert!(b.refused(&job, 2000, 10));
    assert_eq!(states(&b), [State::Queued; 3]);
    // The other site does not wait.
    let other = b.take(10).unwrap();
    b.land(&other, Ok("{}".into()), 20);
    assert!(b.take(20).is_none());
    assert_eq!((b.wakes(20), b.wakes(20)), (Some(2010), None));
    let job = b.take(2010).unwrap();
    b.land(&job, Ok("{}".into()), 2020);
    assert_eq!(states(&b), [State::Completed; 3]);
    // One that waits can be cancelled, and then nobody has to come back.
    b.add("j", vec![op("https://a.com/2")], 0, 2020).unwrap();
    let job = b.take(3000).unwrap();
    assert!(b.refused(&job, 2000, 3000));
    assert_eq!(b.cancel("j", 0, None, 3001), 1);
    assert!(b.wakes(3001).is_none() && b.take(9000).is_none() && b.left("j", 0, None) == 0);
}
