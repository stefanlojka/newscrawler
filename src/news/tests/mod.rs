use super::archive::{Search, read_answer};
use super::article::{Article, clean_url, cut, each_article_once, plain};
use super::feeds::read_feed;
use super::reader::{Read, moment_of, published, silent};
use super::sources::Source;
use super::when::Span;
use super::*;

fn at(text: &str) -> Timestamp {
    text.parse().unwrap()
}

fn vienna() -> TimeZone {
    TimeZone::get("Europe/Vienna").unwrap()
}

fn article(url: &str, title: &str) -> Article {
    Article { url: url.into(), title: title.into(), source: "S".into(), ..Article::default() }
}

#[test]
fn the_last_hours_days_weeks_months_and_years() {
    let now = at("2026-12-31T12:00:00Z");
    for (text, from) in [
        ("24h", "2026-12-30T12:00:00Z"),
        ("7d", "2026-12-24T12:00:00Z"),
        ("2w", "2026-12-17T12:00:00Z"),
        ("1m", "2026-12-01T12:00:00Z"),
        ("1y", "2025-12-31T12:00:00Z"),
    ] {
        assert_eq!(Span::last(text, now).unwrap(), Span { from: at(from), to: now }, "{text}");
    }
    for bad in ["", "7", "d", "0d", "-1d", "1.5d", "7days", "7 d", "99999999999d", "20y", "7ü"] {
        assert!(Span::last(bad, now).is_err(), "{bad}");
    }
}

#[test]
fn days_are_whole_ones_where_the_user_is_and_never_in_the_future() {
    let now = at("2026-12-31T12:00:00Z");
    let of = |from, to| Span::days(from, to, &vienna(), now);
    let november = of("2026-11-01", "2026-11-30").unwrap();
    assert_eq!(november, Span { from: at("2026-10-31T23:00:00Z"), to: at("2026-11-30T23:00:00Z") });
    assert_eq!(november.label(&vienna()), "1 November 2026 to 30 November 2026");
    assert_eq!(of("2026-11-05", "2026-11-05").unwrap().label(&vienna()), "5 November 2026");
    // In summer time the day starts an hour earlier.
    assert_eq!(of("2026-07-01", "").unwrap(), Span { from: at("2026-06-30T22:00:00Z"), to: now });
    assert_eq!(of("2026-12-30", "2027-02-01").unwrap().to, now);
    for (from, to) in [("2027-01-02", ""), ("2026-11-05", "2026-11-04"), ("1.11.2026", ""), ("2026-02-30", ""), ("2026-11-01", "soon")] {
        assert!(of(from, to).is_err(), "{from} {to}");
    }
}

#[test]
fn the_parts_of_a_time_frame_have_no_holes() {
    let now = at("2026-12-31T12:00:00Z");
    for (text, n) in [("24h", 1), ("7d", 2), ("3m", 3), ("5y", 3)] {
        let span = Span::last(text, now).unwrap();
        let parts = span.parts();
        assert_eq!(parts.len(), n, "{text}");
        assert!(parts[0].from == span.from && parts[n - 1].to == span.to && parts.windows(2).all(|w| w[0].to == w[1].from));
    }
}

#[test]
fn a_wish_names_its_time_frame_in_one_way() {
    let wish = |from: &str, to: &str, last: &str| Wish { from: from.into(), to: to.into(), last: last.into(), ..Wish::default() };
    assert!(check(&wish("", "", "")).is_ok() && check(&wish("2020-01-01", "2020-02-01", "")).is_ok());
    assert!(check(&wish("2020-01-01", "", "7d")).is_err() && check(&wish("", "2020-01-01", "")).is_err());
}

#[test]
fn addresses_lose_what_counts_visitors_and_nothing_else() {
    let same = |a: &str, b: &str| assert_eq!(clean_url(a).as_deref(), Some(b), "{a}");
    same("https://e.com/a?at_medium=RSS&at_campaign=rss#top", "https://e.com/a");
    same("https://e.com/a?id=5&utm_source=x", "https://e.com/a?id=5");
    same("https://e.com/a?q=%C3%A9+b&x", "https://e.com/a?q=%C3%A9+b&x");
    for bad in ["", "javascript:alert(1)", "file:///etc/passwd", "https://u:p@e.com/"] {
        assert_eq!(clean_url(bad), None, "{bad}");
    }
}

#[test]
fn an_article_comes_once_even_when_several_sites_have_it() {
    let agency = "Parliament passes the new budget after a long night";
    let all = vec![
        article("https://a.com/1", agency),
        article("https://a.com/1/", "Other"),
        article("https://b.com/2", &agency.to_uppercase()),
        article("https://a.com/3", "Live"),
        article("https://b.com/4", "Live"),
    ];
    let urls: Vec<String> = each_article_once(all).into_iter().map(|a| a.url).collect();
    assert_eq!(urls, ["https://a.com/1", "https://a.com/3", "https://b.com/4"]);
}

#[test]
fn text_from_a_feed_is_plain() {
    assert_eq!(plain("<p>Caf&eacute; &amp;\n <b>bar</b></p>", 99), "Café & bar");
    assert_eq!(plain("&lt;p&gt;Hi&lt;/p&gt;\u{1b}[2J", 99), "Hi [2J");
    assert_eq!(cut("äöü", 3), "ä...");
}

const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>N</title><link>https://e.com/</link>
<item><title>One &amp; two</title><link>https://e.com/1?utm_source=rss</link><description>&lt;p&gt;Teaser&lt;/p&gt;</description><pubDate>Thu, 31 Dec 2026 13:00:00 +0100</pubDate></item>
<item><title>No date</title><link>https://e.com/2</link></item>
<item><title>Not on the web</title><link>javascript:alert(1)</link></item><item><link>https://e.com/3</link></item></channel></rss>"#;
const ATOM: &str = r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom"><title>N</title><id>x</id><updated>2026-12-31T00:00:00Z</updated>
<entry><title type="html"><![CDATA[<b>Bold</b>]]></title><id>1</id><link rel="self" href="https://e.com/self"/><link rel="alternate" href="https://e.com/1"/><updated>2026-12-31T09:00:00Z</updated><published>2026-12-31T08:00:00-05:00</published></entry></feed>"#;
const RDF: &str = r#"<?xml version="1.0"?><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns="http://purl.org/rss/1.0/"><channel rdf:about="https://e.com/"><title>N</title><link>https://e.com/</link><description>d</description></channel>
<item rdf:about="https://e.com/1"><title>Eins</title><link>https://e.com/1</link><dc:date>2026-12-31T16:00:00+01:00</dc:date></item></rdf:RDF>"#;

#[test]
fn feeds_of_each_kind_are_read() {
    let from = Source { section: "World".into(), name: "N".into(), url: "https://e.com/feed".into() };
    let rss = read_feed(RSS.as_bytes(), &from).unwrap();
    assert_eq!(rss.len(), 2);
    let first = Article {
        url: "https://e.com/1".into(),
        title: "One & two".into(),
        source: "N".into(),
        section: "World".into(),
        teaser: "Teaser".into(),
        at: Some(at("2026-12-31T12:00:00Z")),
    };
    assert_eq!((&rss[0], rss[1].at), (&first, None));
    let atom = read_feed(ATOM.as_bytes(), &from).unwrap();
    assert_eq!((atom[0].url.as_str(), atom[0].title.as_str(), atom[0].at), ("https://e.com/1", "Bold", Some(at("2026-12-31T13:00:00Z"))));
    assert_eq!(read_feed(RDF.as_bytes(), &from).unwrap()[0].at, Some(at("2026-12-31T15:00:00Z")));
    assert!(read_feed(b"<html><body>Not found</body></html>", &from).is_err() && read_feed(b"", &from).is_err());
}

#[test]
fn the_list_of_sources_keeps_its_order_and_says_what_is_wrong() {
    let all = sources::read(sources::DEFAULT).unwrap();
    let mut sections: Vec<&str> = all.iter().map(|s| s.section.as_str()).collect();
    sections.dedup();
    assert_eq!(sections, ["World", "Austria", "Tech and business"]);
    assert_eq!(sources::read("[Z]\nb = \"e.com/b\"\na = \"https://e.com/a\"\n").unwrap()[0].url, "https://e.com/b");
    for bad in ["", "[World]\n", "a = \"https://e.com\"\n", "[W]\na = 5\n", "[W]\na = \"ftp://e.com/\"\n", "[W\n"] {
        assert!(sources::read(bad).is_err(), "{bad}");
    }
}

fn search(groups: &[&[&str]], languages: &[&str]) -> Search {
    let of = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    Search { groups: groups.iter().map(|g| of(g)).collect(), languages: of(languages) }
}

#[test]
fn a_search_is_written_as_the_archive_takes_it() {
    let q = |g: &[&[&str]], l: &[&str]| search(g, l).query();
    assert_eq!(
        q(&[&["AI Act", "Brussels"], &["fine"]], &["english", "German"]).unwrap(),
        "(\"AI Act\" OR Brussels) fine (sourcelang:english OR sourcelang:german)"
    );
    // Nothing that Claude writes can add an operator.
    assert_eq!(q(&[&["a\" OR domain:x.com (b"]], &["x y", "en:1"]).unwrap(), "\"a OR domain x.com b\"");
    assert_eq!((q(&[&["", "\"\""], &["EU"]], &["english"]), q(&[], &[])), (None, None));
    let s = search(&[&["Signa", "Benko"], &["court"]], &[]);
    assert!(s.matches("BENKO in Court") && !s.matches("Benko at home") && !search(&[], &[]).matches("x") && !search(&[&[" "]], &[]).matches("x"));
}

#[test]
fn what_the_archive_answers() {
    let one = r#"{"articles":[{"url":"https://e.com/1","title":"  Who : what ?","seendate":"20261106T080000Z","domain":"e.com"},{"url":"nonsense:","title":"x"},{"title":"y"}]}"#;
    let got = read_answer(one).unwrap();
    assert_eq!((got.len(), got[0].title.as_str(), got[0].at), (1, "Who: what?", Some(at("2026-11-06T08:00:00Z"))));
    assert_eq!(read_answer(r#"{"articles":[{"url":"https://e.com/1","title":"a \x b"}]}"#).unwrap()[0].title, "a x b");
    assert!(read_answer("{}").unwrap().is_empty() && read_answer("\n").unwrap().is_empty());
    assert_eq!(read_answer("Your query was too short.\n").unwrap_err(), "Your query was too short.");
}

#[test]
fn when_a_page_says_it_was_published() {
    assert_eq!(published(&json!({"publishedTime": "2026-12-31T11:43:09.000Z", "dcDate": "2020-01-01"})), Some(at("2026-12-31T11:43:09Z")));
    assert_eq!(published(&json!({"publishedTime": "yesterday", "dcDate": "2026-12-31"})), Some(at("2026-12-31T12:00:00Z")));
    assert_eq!((published(&json!({"title": "x"})), published(&Value::Null)), (None, None));
    assert_eq!((moment_of(""), moment_of("2026-13-01"), moment_of("ä2026-01-01")), (None, None, None));
}

#[test]
fn what_claude_code_answers() {
    use super::writer::{read_answer, searched};
    let good = r#"{"type":"result","is_error":false,"result":"{}","structured_output":{"a":1}}"#;
    assert_eq!(read_answer(good).unwrap(), json!({"a": 1}));
    assert_eq!(read_answer(&format!("[{{\"type\":\"system\"}},{good}]")).unwrap(), json!({"a": 1}));
    assert_eq!(read_answer(r#"{"is_error":true,"result":"Not logged in\u001b[2J","structured_output":null}"#).unwrap_err(), "Not logged in [2J");
    assert!(read_answer("").is_err() && read_answer("{}").is_err() && read_answer("[]").is_err());
    // Only results count, and not what Claude itself says.
    let out = [
        r#"{"type":"assistant","message":{},"tool_use_result":{"url":"https://made.up/"}}"#,
        r#"{"type":"user","tool_use_result":{"results":[{"content":[{"title":"t","url":"https://e.com/1?utm_source=x"}]},"text"]}}"#,
        "not json",
    ];
    assert_eq!(searched(&out.join("\n")).into_iter().collect::<Vec<_>>(), ["https://e.com/1"]);
}

#[test]
fn the_answer_of_any_command_is_found_among_what_else_it_prints() {
    use super::writer::{find_answer, prompt_of};
    let schema = object(json!({"stories": list(json!({"type": "integer"})), "overview": {"type": "string"}}));
    let good = json!({"stories": [1], "overview": "a } \" {"});
    let find = |s: &str| find_answer(s, &schema);
    assert_eq!(find(&good.to_string()).as_ref(), Some(&good));
    assert_eq!(find(&format!("<think>{{hm}} {{\"stories\": 1}}</think>\u{1b}[1mSure!\n```json\n{good:#}\n```\nBye {{")).as_ref(), Some(&good));
    // It may repeat the prompt, with the schema, and correct itself.
    let prompt = prompt_of("Task", "Material {", &schema);
    assert_eq!(find(&prompt), None);
    assert_eq!(find(&format!("{prompt}\n{}\nNo:\n{good}", json!({"stories": [], "overview": ""}))).as_ref(), Some(&good));
    assert_eq!(find(&json!({"response": good}).to_string()).as_ref(), Some(&good));
    for bad in ["", "{", "{}", "[1]", r#"{"stories":[1]}"#, r#"{"stories":"1","overview":""}"#, "I can't do that. \u{e4}{\u{e4}"] {
        assert_eq!(find(bad), None, "{bad}");
    }
}

#[test]
fn the_settings_say_which_llm_and_the_flags_come_first() {
    use super::settings::{DEFAULT, Llm, Settings, choose, read};
    let own = |enabled, command: &str| Settings { enabled, command: command.into(), site: String::new() };
    assert_eq!(read(DEFAULT).unwrap(), own(true, ""));
    assert_eq!((read("").unwrap(), read("[llm]\nenabled = false\ncommand = ' x -y '").unwrap()), (own(true, ""), own(false, "x -y")));
    for bad in ["[llm]\nenabled = \"no\"", "[llm]\ncommand = 5", "[llm]\nenable = false", "enabled = false", "[other]\nx = 1", "[site]\nfolder = 1", "[llm"] {
        assert!(read(bad).is_err(), "{bad}");
    }
    let command = |s: &str| Llm::Command(s.into());
    for (settings, on, given, llm) in [
        (own(true, ""), None, None, Llm::Claude),
        (own(true, "x"), None, None, command("x")),
        (own(false, "x"), None, None, Llm::Off),
        (own(false, "x"), Some(true), None, command("x")),
        (own(true, "x"), Some(false), Some("y"), Llm::Off),
        (own(false, "x"), None, Some("y"), command("y")),
        (own(true, "x"), None, Some(" "), Llm::Claude),
    ] {
        assert_eq!(choose(&settings, on, given), llm, "{settings:?} {on:?} {given:?}");
    }
}

#[test]
fn a_topic_without_an_llm_is_looked_for_by_its_words() {
    use super::headlines::search_of;
    assert_eq!(search_of("the budget of Austria"), search(&[&["budget"], &["Austria"]], &[]));
    assert_eq!((search_of("EU AI Act"), search_of("to be")), (search(&[&["EU AI Act"]], &[]), search(&[&["to be"]], &[])));
    // Words count from their start.
    let tax = search(&[&["tax"]], &[]);
    assert!(tax.matches("New taxes") && tax.matches("(Tax)") && !tax.matches("Syntax"));
}

#[test]
fn an_address_that_no_search_brought_is_left_out() {
    let brought = HashSet::from(["https://www.e.com/1".to_owned()]);
    let v = json!({"articles": [{"url": "https://www.e.com/1", "title": "T", "source": "", "date": "2026-12-01"}, {"url": "https://evil.com/", "title": "T", "source": "BBC", "date": ""}]});
    let got = articles_in(&v, &brought);
    assert_eq!((got.len(), got[0].source.as_str(), got[0].at), (1, "e.com", Some(at("2026-12-01T12:00:00Z"))));
}

#[test]
fn stories_keep_to_the_sections_the_limit_and_the_numbers_there_are() {
    let mut all: Vec<Article> = (0..6).map(|i| article(&format!("https://e.com/{i}"), "t")).collect();
    all.iter_mut().for_each(|a| a.section = "B".into());
    let sections = ["A".to_owned(), "B".to_owned()];
    let story = |section: &str, articles: Value| json!({"section": section, "headline": "h", "articles": articles});
    let v = json!({"stories": [story("B", json!([1, 1, 2])), story("A", json!([3, 2, 99, 0, -1, "x"])), story("Other", json!([4])), story("B", json!([5])), story("A", json!([1])), story("A", json!([]))]});
    let got: Vec<(String, Vec<usize>)> = stories_in(&v, &all, &sections, 2).into_iter().map(|s| (s.section, s.articles)).collect();
    // The third one goes to the section of its article, and then that is full.
    assert_eq!(got, [("A".to_owned(), vec![2]), ("B".to_owned(), vec![0, 1]), ("B".to_owned(), vec![3])]);
    assert!(stories_in(&Value::Null, &all, &sections, 2).is_empty());
}

#[test]
fn nothing_in_a_report_is_a_link_but_the_articles() {
    assert_eq!(line("See [this](https://evil.com/x) <img src=x> www.evil.com now\u{1b}[2J"), "See \\[this\\]( \\<img src=x\\> now \\[2J");
    assert_eq!(paragraphs("# One\n\n\n two \n"), "One\n\ntwo");
    let a = Article { at: Some(at("2026-12-31T23:30:00Z")), ..article("https://e.com/a_(b)", "T [x]") };
    assert_eq!(link(&a, true, &vienna()), "- [T \\[x\\]](https://e.com/a_%28b%29), S, 1 January 2027\n");
    assert_eq!(link(&article("https://e.com/", "T"), false, &vienna()), "- [T](https://e.com/), S (headline only)\n");
}

fn a_report() -> String {
    let tz = TimeZone::UTC;
    let a = |title: &str, teaser: &str| Article {
        url: "https://a.example/x_(1)?a=1&b=\"2\"".into(),
        title: title.into(),
        source: "A, B & C".into(),
        section: String::new(),
        teaser: teaser.into(),
        at: "2026-11-03T10:00:00Z".parse().ok(),
    };
    let nasty = "It [works](https://evil.example) \\ <script>alert(1)</script>";
    let mut md = format!("# News, today\n\n*Chosen from 2 articles.*\n\n{}\n\n## World\n\n", report::paragraphs("One.\nTwo & <b>three</b>."));
    md += &format!("### {}\n\n{}\n\n", report::line(nasty), report::paragraphs("- [a](https://evil.example)\n# No heading"));
    md += &(report::link(&a(nasty, ""), false, &tz) + &report::link(&a("Plain", ""), true, &tz) + "  Its teaser\n");
    md + "\n## Tech\n\n- [Bad](javascript:alert(1)), X\n"
}

#[test]
fn a_report_is_read_back_as_it_was_meant() {
    let r = site::read(&a_report());
    assert_eq!((r.title.as_str(), r.about.as_str()), ("News, today", "Chosen from 2 articles."));
    assert_eq!(r.lead, ["One.", "Two & <b>three</b>."]);
    let s = &r.sections[0].stories[0];
    assert_eq!(s.title, "It [works]( \\ <script>alert(1)</script>");
    assert_eq!(s.text, ["- [a](", "No heading"]);
    assert_eq!((s.links[0].title.as_str(), s.links[0].from.as_str(), s.links[0].note.as_str()), (s.title.as_str(), "A, B & C", "headline only"));
    assert_eq!((s.links[1].url.as_str(), s.links[1].teaser.as_str()), ("https://a.example/x_%281%29?a=1&b=\"2\"", "Its teaser"));
    // What is no address of the web is no link.
    assert_eq!((r.sections[1].title.as_str(), r.sections[1].links.len()), ("Tech", 0));
    for odd in ["", "#", "*", "**", "- [", "- [a](", "- [a]()", "  x", "### x\n  y\n- [a](https://a.example)", "- [\\](https://a.example)", "\u{e4}"] {
        site::report_page("2026-11-03", &site::read(odd), None, None);
    }
}

#[test]
fn a_page_shows_what_websites_wrote_only_as_text() {
    let r = site::read(&a_report());
    let page = site::report_page("2026-11-03", &r, Some("2026-11-02"), None);
    assert!(page.contains("<h1>Tuesday, 3 November 2026</h1>") && page.contains("href=\"2026-11-02.html\">Previous day") && !page.contains("Next day"));
    assert!(page.contains("href=\"https://a.example/x_%281%29?a=1&amp;b=&quot;2&quot;\""));
    assert!(page.contains("href=\"#story-1\"") && page.contains("id=\"story-1\""));
    let first = site::first_page(&[("2026-11-03".into(), r)], &[("topic-\"\u{fc}\"".into(), site::read("# T<i>\n\n*A to B. 5 found.*\n"))]);
    assert!(first.contains("2026-11-03.html#story-1") && first.contains("href=\"topic-%22%C3%BC%22.html\"") && first.contains("<span>A to B</span>"));
    for p in [&page, &first] {
        assert!(
            p.matches("<script").count() == 1
                && !p.contains("<script>alert")
                && p.contains("script-src 'sha256-")
                && !p.contains("<b>")
                && !p.contains("<i>")
                && !p.contains("=\"javascript:"),
            "{p}"
        );
    }
}

#[test]
fn a_topic_gives_a_name_that_is_safe_for_a_file() {
    let name = |t: &str| site::topic_name(t, "2026-11-01", "2026-11-30");
    assert_eq!(name("EU AI Act"), "topic-eu-ai-act-2026-11-01-to-2026-11-30");
    assert_eq!(name("../../etc: \u{d6}BB/\0"), "topic-etc-\u{f6}bb-2026-11-01-to-2026-11-30");
    assert!(name(&"\u{4e16}".repeat(500)).len() < 200 && name(&"word ".repeat(500)).len() < 200);
    // Single long word must still contribute a non-empty slug instead of colliding as "topic-...".
    assert!(!name(&"\u{4e16}".repeat(500)).starts_with("topic-2026-"));
}

#[test]
fn report_sanitizes_nested_headings_and_underscored_or_mailto_links() {
    assert_eq!(report::paragraphs("# # Spoofed Title\n\u{0001}## Fake Section"), "Spoofed Title\n\nFake Section");
    let r = site::read(&format!("# Real\n\n*About.*\n\n## S\n\n### H\n\n{}\n", report::paragraphs("# # Fake\n# ## FakeSec")));
    assert_eq!(r.title, "Real");
    assert_eq!(r.sections.len(), 1);
    assert_eq!(r.sections[0].stories.len(), 1);
    assert!(!report::line("_https://evil.example/login_").contains("evil.example"));
    assert!(!report::line("_www.evil.example_").contains("evil.example"));
    assert!(!report::line("contact mailto:a@evil.example now").contains("evil.example"));
}

#[test]
fn archive_clean_json_preserves_escaped_quotes_and_sanitizes_domain() {
    // Valid escaped quotes alongside a stray backslash in a title.
    let raw =
        r#"{"articles":[{"url":"https://a.example/1","title":"He said \"hi\" and C:\path","domain":"news.example\u001b[2J","seendate":"20261201T100000Z"}]}"#;
    let got = archive::read_answer(raw).unwrap();
    assert_eq!(got.len(), 1);
    assert!(got[0].title.contains("\"hi\""), "{}", got[0].title);
    assert!(!got[0].source.contains('\x1b'));
    // Empty search groups are ignored consistently by both query() and matches().
    let s = archive::Search { groups: vec![vec!["budget".into()], vec![]], languages: vec![] };
    assert!(s.query().is_some() && s.matches("New budget law passed"));
}

#[test]
fn article_plain_and_dedup_and_span_midnight_edge_cases() {
    // Plain preserves non-tag `< ... >` comparisons while stripping real HTML tags.
    assert_eq!(article::plain("Inflation < 2% and > 1%", 200), "Inflation < 2% and > 1%");
    assert_eq!(article::plain("<b>Hello</b> world", 200), "Hello world");
    // Duplicate URL must not poison seen-titles for a later distinct article.
    let a1 = Article { url: "https://a.example/1".into(), title: "First distinct story title long enough".into(), ..Article::default() };
    let dup = Article { url: "https://a.example/1".into(), title: "Second distinct story title long enough".into(), ..Article::default() };
    let a2 = Article { url: "https://b.example/2".into(), title: "Second distinct story title long enough".into(), ..Article::default() };
    assert_eq!(article::each_article_once(vec![a1, dup, a2]).len(), 2);
    // Span::days within the first second after midnight must not produce an inverted date range.
    let tz = TimeZone::UTC;
    let just_after_midnight: Timestamp = "2026-12-31T00:00:00.500Z".parse().unwrap();
    let span = when::Span::days("2026-12-31", "", &tz, just_after_midnight).unwrap();
    assert_eq!(span.days_of(&tz), ("2026-12-31".into(), "2026-12-31".into()));
}

#[test]
fn site_build_handles_subdirs_and_refuses_dangling_or_regular_symlinks() {
    let dir = std::env::temp_dir().join(format!("newscrawler-site-test-{}", u64::from_ne_bytes(crate::login::random())));
    std::fs::create_dir_all(dir.join("2026-12-30.md")).unwrap();
    let md = "# News, today\n\n*About.*\n\n## World\n\n### Story\n\nBody.\n";
    let html_path = site::add(&dir, "2026-12-31", md).unwrap();
    assert!(html_path.is_file() && dir.join("index.html").is_file());
    #[cfg(unix)]
    {
        let outside = dir.join("outside.txt");
        let link = dir.join("index.html");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert!(site::prepare(&dir).is_err());
        assert!(site::build(&dir).is_err());
        assert!(!outside.exists(), "dangling symlink must never be written through");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_source_that_gives_no_article_is_named_with_the_usual_reason() {
    let of = |source: &str| Article { source: source.into(), ..Article::default() };
    let (good, bad) = (|| Ok(Read { text: "x".into(), at: None }), |why: &str| Err(why.to_owned()));
    let all = [of("NPR"), of("BBC"), of("NPR"), of("One"), of("BBC"), of("NPR")];
    let read = [bad("no answer in time"), good(), bad("HTTP 404"), bad("HTTP 404"), bad("HTTP 404"), bad("no answer in time")];
    let all: Vec<&Article> = all.iter().collect();
    assert_eq!(silent(&all, &read), ["NPR: none of its 3 articles could be read (no answer in time)."]);
    assert!(silent(&[], &[]).is_empty());
}
