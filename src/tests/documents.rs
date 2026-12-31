use super::*;
use crate::api::Scraped;
use crate::documents::{Kind, Origin, kind_of, scrape_document};
use std::time::{Duration, Instant};

async fn read(file: &[u8], content_type: &str) -> Box<api::Page> {
    let mime = crate::scrape::mime_of(content_type);
    let from = Origin { url: "http://a.example/x", status: 200, content_type };
    let until = Instant::now() + Duration::from_secs(20);
    match scrape_document(&Converter::default(), kind_of(file, &mime, ""), file.to_vec(), from, &api::ScrapeSpec::default(), until).await {
        Scraped::Page(p) => p,
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn an_office_file_is_read_whatever_its_type_says() {
    for kind in ["application/rtf", "text/html", "application/octet-stream", ""] {
        let p = read(b"{\\rtf1 One \\b two\\b0 .}", kind).await;
        assert_eq!((p.markdown.as_deref().map(str::trim_end), p.engine.as_str()), (Some("One **two**."), "local-document"), "{kind}");
    }
    assert_eq!(kind_of(b"PK\x03\x04 not an Office file", "", "zip"), Kind::Web);
}

/// A PDF with a page for each of `pages`: its text, or a picture where that is empty. It has no table
/// of its objects, as damaged files do.
fn pdf_of(pages: &[&str]) -> Vec<u8> {
    let (mut kids, mut rest) = (String::new(), String::new());
    for (i, text) in pages.iter().enumerate() {
        let (page, content) = (10 + i * 2, 11 + i * 2);
        let drawn = if text.is_empty() { "q 200 0 0 200 0 0 cm /I Do Q".into() } else { format!("BT /F 12 Tf 20 100 Td ({text}) Tj ET") };
        kids += &format!("{page} 0 R ");
        rest += &format!(
            "{page} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Contents {content} 0 R/Resources<</Font<</F 5 0 R>>/XObject<</I 6 0 R>>>>>>endobj\n{content} 0 obj<</Length {}>>stream\n{drawn}\nendstream endobj\n",
            drawn.len()
        );
    }
    format!(
        "%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Count {}/Kids[{kids}]>>endobj\n5 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceGray/BitsPerComponent 8/Length 1>>stream\nA\nendstream endobj\n{rest}",
        pages.len()
    )
    .into_bytes()
}

#[tokio::test]
async fn a_pdf_is_read_on_this_machine_and_says_which_text_it_lacks() {
    let p = read(&pdf_of(&["One two."]), "text/html").await;
    // The PDF package takes a line that is alone in its file for a title.
    assert_eq!((p.markdown.as_deref().map(|m| m.trim_start_matches('#').trim()), p.engine.as_str(), p.warnings.len()), (Some("One two."), "local-pdf", 0));
    let p = read(&pdf_of(&[""]), "text/html").await;
    assert_eq!((p.markdown.as_deref(), p.warnings.len(), p.unread), (Some(""), 1, true));
}

/// Scrapes a PDF from `url` with a cloud that answers `status` and `answer`.
async fn scrape_pdf(pages: &[&str], url: &str, cloud: bool, status: u16, answer: &'static str) -> ScrapedPage {
    let file = pdf_of(pages);
    let site = Site::new(move |a| if a.path == "/v2/scrape" { reply(status, answer) } else { reply(200, file.clone()) }).await;
    site.scrape(url, api::ScrapeSpec::default(), cloud).await
}

const READ_THERE: &str = "{\"data\":{\"markdown\":\"from the cloud\",\"metadata\":{\"statusCode\":200}}}";
const SCANNED: &str = "All 2 pages are pictures without text, so their text is missing.";

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_goes_to_the_cloud_when_no_page_has_text() {
    let s = scrape_pdf(&["", ""], "https://example.com/scan.pdf", true, 200, READ_THERE).await;
    assert!(s.markdown == "from the cloud" && s.json.contains("\"source\":\"firecrawl-cloud\"") && s.warning.is_empty(), "{s:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_that_the_cloud_cannot_read_either_comes_back_empty_with_both_reasons() {
    for (status, answer, why) in [
        (500, "{\"error\":\"Out of order\"}", "Firecrawl cloud did not read it either: Firecrawl cloud returned 500: Out of order"),
        (200, "{\"data\":{\"markdown\":\" \"}}", "Firecrawl cloud found no text in it either."),
        (
            200,
            "{\"data\":{\"markdown\":\"Sign in\",\"metadata\":{\"statusCode\":403}}}",
            "Firecrawl cloud did not get this file: the site answered it with status 403.",
        ),
    ] {
        let s = scrape_pdf(&["", ""], "https://example.com/scan.pdf", true, status, answer).await;
        assert!(s.error.is_empty() && s.markdown.is_empty() && s.json.contains("\"markdown\":\"\"") && s.json.contains("\"source\":\"local\""), "{s:?}");
        assert_eq!(s.warning, format!("{SCANNED} {why}"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_stays_here_when_the_cloud_is_off_and_when_its_address_is_private() {
    for (url, cloud) in [("https://example.com/scan.pdf", false), ("https://wiki.example.com/scan.pdf", true)] {
        let s = scrape_pdf(&["", ""], url, cloud, 200, READ_THERE).await;
        assert!(s.error.is_empty() && s.markdown.is_empty() && s.json.contains("\"statusCode\":200"), "{s:?}");
        assert_eq!(s.warning, SCANNED);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pdf_with_some_scanned_pages_keeps_what_was_read_here() {
    for (pages, warning) in [
        (["One two three four.", "", ""], "2 of 3 pages are pictures without text, so their text is missing."),
        (["", "One two three four.", "Five six seven eight."], "Page 1 is a picture without text, so its text is missing."),
        (["One", "two", "three"], ""),
    ] {
        let s = scrape_pdf(&pages, "https://example.com/half.pdf", true, 200, READ_THERE).await;
        assert!(!s.json.contains("from the cloud") && !s.markdown.is_empty(), "{s:?}");
        assert_eq!(s.warning, warning);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn documents_over_the_limit_wait_their_turn_until_their_deadline() {
    let file = || b"{\\rtf1 One}".to_vec();
    let c = Converter::of(2);
    let until = Instant::now() + Duration::from_secs(20);
    let all = (0..40).map(|_| c.convert(Kind::Office, file(), String::new(), "rtf".into(), until));
    assert!(futures_util::future::join_all(all).await.iter().all(|r| matches!(r, Some(Ok(_)))));
    let full = Converter::of(0);
    let soon = Instant::now() + Duration::from_millis(50);
    let late = full.convert(Kind::Office, file(), String::new(), "rtf".into(), soon).await;
    assert_eq!(late.unwrap().unwrap_err().code, "SCRAPE_TIMEOUT");
    assert!(full.convert(Kind::Web, file(), String::new(), "html".into(), soon).await.is_none());
}
