use super::Args;

fn parse(argv: &[&str]) -> Args {
    Args::parse(&argv.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>())
}

#[test]
fn flags_are_read_before_the_command_as_well_as_after_it() {
    for argv in [["--browser", "never", "scrape", "https://e.com/"], ["scrape", "https://e.com/", "--browser", "never"]] {
        let a = parse(&argv);
        assert_eq!((a.bad.as_deref(), a.cmd.as_str(), a.targets[0].as_str(), a.idle_flags().len()), (None, "scrape", "https://e.com/", 0));
    }
    assert_eq!(parse(&["scrape", "--browser=never", "https://e.com/"]).browser, Some(crate::browser::When::Never));
}

#[test]
fn browser_takes_what_locals_does_and_nothing_else() {
    for (value, fine) in [("auto", true), ("Never", true), ("off", true), ("always", true), ("chrome", false), ("", false)] {
        assert_eq!(parse(&["--browser", value, "scrape", "https://e.com/"]).bad.is_none(), fine, "{value}");
    }
}

#[test]
fn flags_that_make_no_sense_are_refused() {
    for (argv, says) in [
        (&["scrape", "x", "--nope"][..], "unknown flag --nope"),
        (&["scrape", "x", "--nope=1"], "unknown flag --nope"),
        (&["scrape", "x", "--timeout"], "--timeout needs a value"),
        (&["scrape", "x", "--timeout", "soon"], "--timeout soon: not a number"),
        (&["scrape", "x", "-H", "nothing"], "-H nothing: write it as 'Name: value'"),
        (&["serve", "--port", "99127"], "--port 99127: ports end at 65535"),
        (&["crawl", "x", "--delay", "61"], "--delay 61: seconds, from 0 to 60"),
        (&["crawl", "x", "--delay", "nan"], "--delay nan: seconds, from 0 to 60"),
    ] {
        assert_eq!(parse(argv).bad.as_deref(), Some(says));
    }
    assert_eq!(parse(&["scrape", "x", "--timeout", "18446744073709551616"]).bad, None);
}

#[test]
fn tls12_is_taken_for_the_commands_that_read_sites() {
    for (cmd, fits) in [("scrape", true), ("crawl", true), ("map", true), ("serve", true), ("mcp", true), ("search", false), ("login", false), ("data", false)]
    {
        assert_eq!(parse(&[cmd, "--tls12"]).idle_flags().is_empty(), fits, "{cmd}");
    }
}

#[test]
fn include_exclude_and_no_sitemap_are_for_crawl_and_map() {
    for cmd in ["crawl", "map"] {
        let a = parse(&[cmd, "https://e.com/", "--include", "^/docs/", "--exclude", "/old/", "--no-sitemap"]);
        assert!(a.bad.is_none() && a.idle_flags().is_empty());
        assert_eq!(a.site_options().object(), r#"{"includePaths":["^/docs/"],"excludePaths":["/old/"],"sitemap":"skip"}"#);
    }
    assert_eq!(parse(&["map", "https://e.com/", "-o", "x"]).idle_flags(), ["--out"]);
    assert_eq!(parse(&["scrape", "https://e.com/", "--no-sitemap"]).idle_flags(), ["--no-sitemap"]);
}

#[test]
fn no_same_page_links_is_for_pages() {
    for cmd in ["scrape", "crawl"] {
        let a = parse(&[cmd, "https://e.com/", "--no-same-page-links"]);
        assert!(a.bad.is_none() && a.idle_flags().is_empty() && a.page_options().object().contains("\"samePageLinks\":false"));
        assert!(!parse(&[cmd, "https://e.com/"]).page_options().object().contains("samePageLinks"));
    }
    assert_eq!(parse(&["map", "https://e.com/", "--no-same-page-links"]).idle_flags(), ["--no-same-page-links"]);
}

#[test]
fn resume_goes_with_crawl_out() {
    let a = parse(&["crawl", "https://e.com/", "--out", "x", "--resume"]);
    assert!(a.resume && a.bad.is_none() && a.idle_flags().is_empty());
    assert!(parse(&["crawl", "https://e.com/", "--resume"]).bad.unwrap().contains("--out"));
    assert_eq!(parse(&["map", "https://e.com/", "--resume"]).idle_flags(), ["--resume"]);
    let a = parse(&["crawl", "https://e.com/", "--out", "x", "--update"]);
    assert!(a.update && a.bad.is_none() && a.idle_flags().is_empty());
    assert!(parse(&["crawl", "https://e.com/", "--update"]).bad.unwrap().contains("--out"));
    assert!(parse(&["crawl", "https://e.com/", "--out", "x", "--update", "--resume"]).bad.unwrap().contains("don't go together"));
}

#[test]
fn what_makes_a_crawl_another_one_is_which_pages_it_takes_and_what_of_them_in_any_order() {
    let a = parse(&[
        "crawl",
        "https://e.com/",
        "--include",
        "/a",
        "--exclude",
        "/b",
        "--include",
        "/c",
        "--max-depth",
        "2",
        "--include-tags",
        "main, h1",
        "--no-sitemap",
    ]);
    assert_eq!(a.crawl_terms(), ["--exclude /b", "--include /a", "--include /c", "--include-tags main, h1", "--max-depth 2", "--no-sitemap"]);
    let b = parse(&[
        "crawl",
        "--no-sitemap",
        "--include-tags",
        "main, h1",
        "--include",
        "/c",
        "--include",
        "/a",
        "--include",
        "/c",
        "https://e.com/",
        "--max-depth",
        "2",
        "--exclude",
        "/b",
    ]);
    assert_eq!(a.crawl_terms(), b.crawl_terms());
    let same = [
        "crawl",
        "https://e.com/",
        "--limit",
        "9",
        "--concurrency",
        "2",
        "--delay",
        "1",
        "--timeout",
        "5000",
        "--header",
        "X-Key: secret",
        "--user-agent",
        "me",
        "--tls12",
    ];
    assert!(parse(&same).crawl_terms().is_empty());
    // `--` terminates flag parsing so targets starting with `-` work.
    let dash = parse(&["topic", "--", "-foo", "--bar"]);
    assert!(dash.bad.is_none() && dash.targets == ["-foo", "--bar"]);
}

#[test]
fn concurrency_can_be_found_out_by_a_crawl_only() {
    let auto = parse(&["crawl", "https://e.com/", "--concurrency", "auto"]);
    assert!(auto.bad.is_none() && auto.auto && auto.concurrency.is_none());
    let last = parse(&["crawl", "https://e.com/", "-c", "auto", "-c", "4"]);
    assert!(last.bad.is_none() && !last.auto && last.concurrency == Some(4));
    assert!(parse(&["scrape", "https://e.com/", "--concurrency", "auto"]).bad.is_some());
    assert!(parse(&["crawl", "https://e.com/", "--concurrency", "fast"]).bad.is_some());
}
