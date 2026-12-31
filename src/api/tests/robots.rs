use super::*;

#[test]
fn longest_match_wins_and_allow_wins_a_tie() {
    let r = parse_robots("User-agent: *\nDisallow: /private\nAllow: /private/ok\nDisallow: /*.json$\nSitemap: https://e.com/s.xml\n");
    assert!(!robots_allowed(&r, "/private/x"));
    assert!(robots_allowed(&r, "/private/ok/1"));
    assert!(!robots_allowed(&r, "/a/b.json"));
    assert!(robots_allowed(&r, "/a/b.jsonp"));
    assert_eq!(r.sitemaps.len(), 1);
}

fn barred(rule: &str, path: &str) -> bool {
    !robots_allowed(&parse_robots(&format!("User-agent: *\nDisallow: {rule}\n")), path)
}

#[test]
fn wildcards_anchors_queries_and_one_spelling_for_each_path() {
    for (rule, path, want) in [
        ("/*.pdf$", "/x.pdf.y.pdf", true),
        ("/*.pdf$", "/x.pdf.html", false),
        ("/*/print$", "/a/print/b/print", true),
        ("/*/print$", "/a/print/b", false),
        ("/a*b*c", "/a--b--c--d", true),
        ("/a*b*c", "/a--c--b", false),
        ("/a$", "/a", true),
        ("/a$", "/ab", false),
        ("*", "/", true),
        ("/search?q=", "/search?q=1", true),
        ("/*?session=", "/a?session=9", true),
        ("/café", "/caf%c3%a9", true),
        ("/~u", "/%7Eu/a", true),
        ("/a-%2A.html", "/a-*.html", true),
        ("/a-%2A.html", "/a-b.html", false),
        ("/a%24b", "/a$b", true),
        ("/a$b", "/a$b", true),
        ("/*$b$", "/a/$b", true),
        ("/*$b$", "/a/$bc", false),
        ("/a b", "/a%20b", true),
        ("/a{b}?q='", "/a%7Bb%7D?q=%27", true),
    ] {
        assert_eq!(barred(rule, path), want, "{rule} {path}");
    }
    assert_eq!(robots_form("/%7Ea%2fb%zz%", true), "/~a%2Fb%zz%");
    let both = parse_robots("\u{feff}User-agent: *\rDisallow: /a\rAllow: /a/b\r");
    assert!(!robots_allowed(&both, "/a/c"));
    assert!(robots_allowed(&both, "/a/b/c"));
}

#[test]
fn only_our_own_names_let_us_in_and_another_firecrawl_crawlers_rules_can_only_keep_us_out() {
    let agent_only = parse_robots("User-agent: *\nDisallow: /p\nUser-agent: FirecrawlAgent\nAllow: /\nDisallow: /q\n");
    assert!(!robots_allowed(&agent_only, "/p"));
    assert!(!robots_allowed(&agent_only, "/q"));
    assert!(robots_allowed(&agent_only, "/r"));
    for name in ["Newscrawler", "newscrawler", "NEWSCRAWLER/0.1"] {
        let named = parse_robots(&format!("User-agent: *\nDisallow: /\nUser-agent: FirecrawlAgent\nDisallow: /\nUser-agent: {name}\nDisallow: /p\n"));
        assert!(robots_allowed(&named, "/r"));
        assert!(!robots_allowed(&named, "/p"));
    }
    assert!(!robots_allowed(&parse_robots("User-agent: *\nDisallow: /\nUser-agent: NotFirecrawlBot\nAllow: /\n"), "/"));
    assert!(robots_allowed(&parse_robots("User-agent: *\nDisallow: /\nUser-agent: Newscrawler\n"), "/"));
    for name in ["FirecrawlBlood", "FirecrawlLocal"] {
        assert!(!robots_allowed(&parse_robots(&format!("User-agent: *\nDisallow: /\nUser-agent: {name}\nAllow: /\n")), "/"));
        assert!(!robots_allowed(&parse_robots(&format!("User-agent: {name}\nDisallow: /\n")), "/"));
    }
}

#[test]
fn lines_that_local_reads_too() {
    for rules in [
        "User-agent *\nDisallow /p\n",
        "User-agent:\u{a0}*\nDisallow:\u{3000}/p\u{2002}\n",
        " User-agent :\t*\n\tDisallow : /p # x:y\n",
        "User-agent\u{a0}: *\nDisallow\u{3000}\u{a0}:/p\n",
        "User-agent\u{202f}*\nDisallow\u{a0}/p\n",
        "Disallow: /p\n",
    ] {
        let r = parse_robots(rules);
        assert!(!robots_allowed(&r, "/p"), "{rules:?}");
        assert!(robots_allowed(&r, "/"), "{rules:?}");
    }
    assert!(robots_allowed(&parse_robots("Disallow: /\nUser-agent: other\nDisallow: /p\n"), "/"));
    assert_eq!(parse_robots("Sitemap: https://e.com/s.xml?a=b:c\n").sitemaps, ["https://e.com/s.xml?a=b:c"]);
}

#[test]
fn a_robots_txt_that_is_cut_short_is_cut_at_a_line() {
    let pad = "#".repeat(524_288 - "User-agent: *\n".len() - "\nDisallow: /".len());
    let r = parse_robots(&format!("User-agent: *\n{pad}\nDisallow: /private\nAllow: /x\n"));
    assert!(robots_allowed(&r, "/"));
}

#[test]
fn crawl_delay_ours_before_everybodys_capped_and_nonsense_is_none() {
    assert_eq!(parse_robots("User-agent: *\nCrawl-delay: 5\n").delay_ms, 5000);
    assert_eq!(parse_robots("User-agent: *\nCrawl-delay: 5\nUser-agent: Newscrawler\nCrawl-delay: 0.5\n").delay_ms, 500);
    assert_eq!(parse_robots("User-agent: *\nCrawl-delay: 86400\n").delay_ms, 30_000);
    for d in ["-1", "nan", "soon", ""] {
        assert_eq!(parse_robots(&format!("User-agent: *\nCrawl-delay: {d}\n")).delay_ms, 0);
    }
    assert!(parse_robots("User-agent: *\nCrawl-delay: 1e999\n").delay_ms <= 30_000);
    assert_eq!(parse_robots("User-agent: other\nCrawl-delay: 5\n").delay_ms, 0);
    // An invalid later Crawl-delay does not wipe out an earlier valid one.
    assert_eq!(parse_robots("User-agent: *\nCrawl-delay: 5\nCrawl-delay: nonsense\n").delay_ms, 5000);
}

#[test]
fn crawl_delay_groups_separated_by_blank_line_do_not_merge() {
    // Common real-world pattern: * has only Crawl-delay, followed by a blank line and another bot's Disallow: /
    let r = parse_robots("User-agent: *\nCrawl-delay: 5\n\nUser-agent: BadBot\nDisallow: /\n");
    assert_eq!(r.delay_ms, 5000);
    assert!(robots_allowed(&r, "/"));

    // Same with CRLF line endings.
    let r_crlf = parse_robots("User-agent: *\r\nCrawl-delay: 5\r\n\r\nUser-agent: BadBot\r\nDisallow: /\r\n");
    assert_eq!(r_crlf.delay_ms, 5000);
    assert!(robots_allowed(&r_crlf, "/"));

    // Bypass check: Crawl-delay-only Newscrawler block separated by a blank line must not inherit Googlebot's Allow.
    let r_bypass =
        parse_robots("User-agent: Newscrawler\nDisallow: /private\n\nUser-agent: Newscrawler\nCrawl-delay: 2\n\nUser-agent: Googlebot\nAllow: /private\n");
    assert!(!robots_allowed(&r_bypass, "/private"));
    assert_eq!(r_bypass.delay_ms, 2000);

    // Without a blank line, Crawl-delay directly between User-agent lines still shares the group (crawl_hostile compat).
    let r_inline = parse_robots("User-agent: *\nCrawl-delay: 0.1\nUser-agent: other\nDisallow: /p\n");
    assert!(!robots_allowed(&r_inline, "/p"));
}

#[test]
fn sites_that_share_a_public_suffix_are_different_sites() {
    for h in ["facebook.github.io", "a.pages.dev", "b.web.id", "c.sch.id", "d.vercel.app", "e.co.uk", "f.s3.amazonaws.com"] {
        assert_eq!(site_domain(h), h);
        assert_eq!(site_domain(&format!("docs.{h}")), h);
    }
    for (host, want) in [
        ("docs.example.com", "example.com"),
        ("github.io", "github.io"),
        ("localhost", "localhost"),
        ("10.0.0.1", "10.0.0.1"),
        ("a.b.co.uk", "b.co.uk"),
        ("www.gov.uk", "gov.uk"),
        ("b.example.uk.com", "example.uk.com"),
        ("c.mm", "c.mm"),
        ("a.b.c.mm", "b.c.mm"),
        ("www.city.kobe.jp", "city.kobe.jp"),
        ("a.b.ide.kyoto.jp", "b.ide.kyoto.jp"),
        ("www.www.ck", "ck"),
        ("a.xn--85x722f.xn--55qx5d.cn", "xn--85x722f.xn--55qx5d.cn"),
        ("a.xn--85x722f.xn--fiqs8s", "xn--85x722f.xn--fiqs8s"),
    ] {
        assert_eq!(site_domain(host), want, "{host}");
    }
}
