//! PDFs and Office files: telling what a file is, and turning it into Markdown. At most as many are
//! converted at once as the machine has cores; the rest wait their turn until their deadline.

use crate::api::{self, Fault, Page, ScrapeSpec, Scraped};
use crate::fetch::left_until;
use crate::scrape::mime_of;
use anydoc::{ConvertError, Format};
use pdf_inspector::{MarkdownOptions, PdfError, types::ItemType};
use regex::bytes::{Match, Regex};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::{Arc, LazyLock};
use std::time::Instant;
use tokio::sync::Semaphore;
use url::Url;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Web,
    Pdf,
    Office,
}

/// Bytes of Markdown that a document may become. Past it, it is cut at a line.
const MARKDOWN_MAX: usize = 33_554_432;

/// The extension of a URL path in lower case, or nothing when it does not look like one.
pub fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((_, ext)) if (1..=5).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()) => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn url_extension(url: &str) -> String {
    Url::parse(url).map(|u| extension(u.path())).unwrap_or_default()
}

const OFFICE: [&str; 12] = ["docx", "doc", "xlsx", "xlsb", "xls", "pptx", "ppt", "odt", "ods", "odp", "rtf", "epub"];
const OFFICE_TYPES: [&str; 6] = ["officedocument", "msword", "ms-excel", "ms-powerpoint", "opendocument", "epub+zip"];

/// Whether a file is a document, from its first bytes, then its type and its extension. The bytes win,
/// because servers send PDFs as text/html. An Office file that neither its type nor its name gives
/// away says so inside. `mime` is in lower case, without its parameters.
pub fn kind_of(body: &[u8], mime: &str, ext: &str) -> Kind {
    let blank = |b: &u8| b.is_ascii_whitespace() || *b == 0x0b || matches!(b, 0xef | 0xbb | 0xbf);
    let at = body.iter().take(32).take_while(|b| blank(b)).count();
    if body[at..].starts_with(b"%PDF-") {
        return Kind::Pdf;
    }
    if body.starts_with(b"{\\rtf") || mime == "application/rtf" || mime == "text/rtf" || OFFICE_TYPES.iter().any(|t| mime.contains(t)) {
        return Kind::Office;
    }
    let packed = body.starts_with(b"PK\x03\x04") || body.starts_with(b"\xd0\xcf\x11\xe0");
    if packed && (OFFICE.contains(&ext) || Format::from_bytes(body).is_some()) {
        return Kind::Office;
    }
    if mime == "application/pdf" { Kind::Pdf } else { Kind::Web }
}

/// What came of a document.
#[derive(Debug, Default)]
pub struct Document {
    pub markdown: String,
    pub metadata: Vec<(&'static str, String)>,
    /// Pages, or 0 when the format has none.
    pub pages: usize,
    /// Pages, from 1, whose text is only a picture.
    pub needs_ocr: Vec<usize>,
    pub warnings: Vec<String>,
}

fn refused(why: impl Into<String>) -> Fault {
    Fault::new("DOCUMENT_PARSE_FAILED", why)
}

fn finished(markdown: &str) -> String {
    let text = markdown.trim_end();
    if text.is_empty() { String::new() } else { format!("{text}\n") }
}

fn convert_pdf(body: &[u8]) -> Result<Document, Fault> {
    // What comes before the file is not part of it.
    let from = memchr::memmem::find(&body[..body.len().min(1024)], b"%PDF-").unwrap_or(0);
    let mut body = Cow::Borrowed(&body[from..]);
    let mut read = pdf_inspector::process_pdf_mem(&body);
    if let Err(PdfError::Io(_) | PdfError::Parse(_) | PdfError::InvalidStructure) = read
        && let Some(whole) = mended(&body)
    {
        read = pdf_inspector::process_pdf_mem(&whole);
        body = Cow::Owned(whole);
    }
    let r = read.map_err(|e| match e {
        PdfError::NotAPdf(_) => refused("This is not a PDF file."),
        PdfError::Encrypted => refused("This PDF is locked with a password."),
        PdfError::Io(_) | PdfError::Parse(_) | PdfError::InvalidStructure => refused("This PDF is damaged, and no page could be found in it."),
    })?;
    let facts = [
        ("title", r.title),
        ("author", r.author),
        ("subject", r.subject),
        ("keywords", r.keywords),
        ("creator", r.creator),
        ("producer", r.producer),
        ("creationDate", r.creation_date),
        ("modDate", r.mod_date),
    ];
    let mut markdown = r.markdown.unwrap_or_default();
    let mut scans: Vec<usize> = r.pages_needing_ocr.iter().map(|&p| p as usize).collect();
    // The package takes a page with a picture and little text for a scan, and a short file for one too.
    // A page that has text is none.
    if !scans.is_empty()
        && !r.has_encoding_issues
        && let Ok(mut items) = pdf_inspector::extract_text_with_positions_mem(&body)
    {
        items.retain(|i| matches!(i.item_type, ItemType::Text) && !i.text.trim().is_empty());
        scans.retain(|&p| !items.iter().any(|i| i.page as usize == p));
        if markdown.trim().is_empty() {
            markdown = pdf_inspector::to_markdown_from_items(items, MarkdownOptions::default());
        }
    }
    let mut d = Document {
        markdown: finished(&markdown),
        metadata: facts.into_iter().filter_map(|(n, v)| Some((n, v?.trim().to_owned()))).filter(|(_, v)| !v.is_empty()).collect(),
        pages: r.page_count as usize,
        needs_ocr: scans,
        warnings: vec![],
    };
    d.warnings.extend(missing_text(d.pages, &d.needs_ocr));
    if r.has_encoding_issues {
        d.warnings.push("A font of this PDF does not say which letters it draws, so some of its text may be wrong or missing.".into());
    }
    Ok(d)
}

/// A PDF whose table of objects is missing or wrong, with a new one at its end, made by looking for the
/// objects themselves. `None` when no catalog is among them.
fn mended(body: &[u8]) -> Option<Vec<u8>> {
    static OBJECT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?-u)(\d{1,8})[ \t\r\n]+(\d{1,5})[ \t\r\n]+obj\b").expect("a pattern of our own"));
    let number = |m: Option<Match>| std::str::from_utf8(m?.as_bytes()).ok()?.parse::<u32>().ok();
    // Of an object that is there twice, the last one counts.
    let mut objects = BTreeMap::new();
    let mut root = None;
    let starts: Vec<_> = OBJECT.captures_iter(body).take(500_000).filter_map(|c| Some((number(c.get(1))?, number(c.get(2))?, c.get(0)?.range()))).collect();
    for (i, (n, generation, at)) in starts.iter().enumerate() {
        let end = starts.get(i + 1).map_or(body.len(), |(_, _, next)| next.start);
        let head = &body[at.end..end.min(at.end + 4096)];
        let head = &head[..memchr::memmem::find(head, b"stream").unwrap_or(head.len())];
        if memchr::memmem::find_iter(head, b"/Catalog").any(|c| !head.get(c + 8).is_some_and(u8::is_ascii_alphanumeric)) {
            root = Some((*n, *generation));
        }
        objects.insert(*n, (at.start, *generation));
    }
    let (root, generation) = root?;
    let mut out = body.to_vec();
    out.push(b'\n');
    let table = out.len();
    out.extend_from_slice(b"xref\n0 1\n0000000000 65535 f \n");
    for (n, (at, generation)) in &objects {
        out.extend_from_slice(format!("{n} 1\n{at:010} {generation:05} n \n").as_bytes());
    }
    let size = objects.keys().last()?.checked_add(1)?;
    out.extend_from_slice(format!("trailer\n<</Size {size}/Root {root} {generation} R>>\nstartxref\n{table}\n%%EOF\n").as_bytes());
    Some(out)
}

/// Which text a PDF lacks because it is only in pictures.
fn missing_text(pages: usize, scans: &[usize]) -> Option<String> {
    match scans {
        [] => None,
        _ if pages > 1 && scans.len() >= pages => Some(format!("All {pages} pages are pictures without text, so their text is missing.")),
        [n] => Some(format!("Page {n} is a picture without text, so its text is missing.")),
        _ => Some(format!("{} of {pages} pages are pictures without text, so their text is missing.", scans.len())),
    }
}

fn convert_office(body: &[u8], mime: &str, ext: &str) -> Result<Document, Fault> {
    let by_type = [
        ("wordprocessingml", Format::Docx),
        ("spreadsheetml", Format::Excel),
        ("presentationml", Format::Pptx),
        ("msword", Format::Doc),
        ("ms-excel", Format::Excel),
        ("ms-powerpoint", Format::Ppt),
        ("opendocument.text", Format::Odt),
        ("opendocument.spreadsheet", Format::Ods),
        ("opendocument.presentation", Format::Odp),
        ("epub", Format::Epub),
        ("rtf", Format::Rtf),
    ];
    let format = Format::from_bytes(body)
        .or_else(|| by_type.iter().find(|(t, _)| mime.contains(t)).map(|(_, f)| *f))
        .or_else(|| Format::from_extension(ext).filter(|_| OFFICE.contains(&ext)));
    let markdown = anydoc::to_markdown_bytes(body, format).map_err(|e| match e {
        ConvertError::Encrypted => refused("The document is protected with a password."),
        ConvertError::ResourceLimit { .. } => Fault::new("RESPONSE_TOO_LARGE", format!("The document is too large: {e}.")),
        ConvertError::Unsupported { .. } => refused("The file is no Office document that can be read."),
        _ => refused(format!("The document is damaged: {e}.")),
    })?;
    Ok(Document { markdown: finished(&markdown), ..Document::default() })
}

/// Bytes in, Markdown out. `None` for a kind that no package converts.
pub fn convert(kind: Kind, body: &[u8], mime: &str, ext: &str) -> Option<Result<Document, Fault>> {
    let done = match kind {
        Kind::Web => return None,
        Kind::Pdf => convert_pdf(body),
        Kind::Office => convert_office(body, mime, ext),
    };
    Some(done.map(|mut d| {
        if d.markdown.len() > MARKDOWN_MAX {
            let cut = d.markdown.floor_char_boundary(MARKDOWN_MAX);
            d.markdown.truncate(d.markdown[..cut].rfind('\n').map_or(cut, |n| n + 1));
            d.warnings.push("This document is too large to be converted whole, so its end is missing.".into());
        }
        d
    }))
}

/// Turns documents into Markdown, a few at a time.
#[derive(Clone)]
pub struct Converter {
    places: Arc<Semaphore>,
}

impl Default for Converter {
    fn default() -> Self {
        Converter::of(std::thread::available_parallelism().map_or(4, usize::from))
    }
}

impl Converter {
    pub fn of(most: usize) -> Converter {
        Converter { places: Arc::new(Semaphore::new(most)) }
    }

    /// Waits for a place, first come first served, and converts. A conversion that is still at work when
    /// its time is over keeps its place until it ends, so that slow files cannot take every core.
    pub async fn convert(&self, kind: Kind, body: Vec<u8>, mime: String, ext: String, deadline: Instant) -> Option<Result<Document, Fault>> {
        if kind == Kind::Web {
            return None;
        }
        let late = || Some(Err(Fault::new("SCRAPE_TIMEOUT", "The scrape timed out.")));
        let Ok(Ok(place)) = tokio::time::timeout(left_until(deadline), self.places.clone().acquire_owned()).await else { return late() };
        let work = tokio::task::spawn_blocking(move || {
            let _place = place;
            convert(kind, &body, &mime, &ext)
        });
        match tokio::time::timeout(left_until(deadline), work).await {
            Err(_) => late(),
            // A converter that panics does so because of what is in the file.
            Ok(Err(_)) => Some(Err(refused("The document is damaged."))),
            Ok(Ok(done)) => done,
        }
    }
}

/// Where a document came from.
pub struct Origin<'a> {
    pub url: &'a str,
    pub status: u16,
    pub content_type: &'a str,
}

pub async fn scrape_document(c: &Converter, kind: Kind, body: Vec<u8>, from: Origin<'_>, spec: &ScrapeSpec, deadline: Instant) -> Scraped {
    let mime = mime_of(from.content_type);
    let d = match c.convert(kind, body, mime.clone(), url_extension(from.url), deadline).await {
        None => return Scraped::Failed(Fault::new("UNSUPPORTED_CONTENT_TYPE", format!("newscrawler does not parse '{mime}' on this machine."))),
        Some(Err(f)) => return Scraped::Failed(f),
        Some(Ok(d)) => d,
    };
    let mut p = Page {
        url: from.url.to_owned(),
        status: from.status,
        content_type: from.content_type.to_owned(),
        engine: if kind == Kind::Pdf { "local-pdf" } else { "local-document" }.into(),
        ..Page::default()
    };
    for (name, value) in &d.metadata {
        if !api::reserved(name) {
            p.metadata.text(name, value);
        }
    }
    if d.pages > 0 {
        p.metadata.number("numPages", d.pages as u64);
    }
    p.warnings = d.warnings;
    p.unread = !d.needs_ocr.is_empty() && (d.needs_ocr.len() >= d.pages || d.markdown.trim().is_empty());
    if spec.wants("markdown") {
        p.markdown = Some(d.markdown);
    }
    Scraped::Page(Box::new(p))
}
