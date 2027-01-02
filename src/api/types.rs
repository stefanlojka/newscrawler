use super::Fields;

/// One call, as the web server or a tool received it.
#[derive(Clone, Debug)]
pub struct Request {
    /// In capitals: "GET".
    pub method: String,
    /// Without its query: "/v2/crawl/1234".
    pub path: String,
    /// Without its "?": "skip=10".
    pub query: String,
    pub body: String,
    /// The Host header, for the links in a reply.
    pub host: String,
}

impl Default for Request {
    fn default() -> Self {
        Request { method: "GET".into(), path: String::new(), query: String::new(), body: String::new(), host: "localhost".into() }
    }
}

/// Always application/json.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Reply {
    pub status: u16,
    pub body: String,
    /// How long the site of a scraped page asks to be left alone, in ms, for the host alone; 0 when it does not.
    pub pause_ms: u64,
}

/// Why something was not done: a code programs can test, and one sentence for people.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Fault {
    pub code: String,
    pub error: String,
}

impl Fault {
    pub fn new(code: impl Into<String>, error: impl Into<String>) -> Fault {
        Fault { code: code.into(), error: error.into() }
    }
}

/// What the host can do beyond fetching a page. Anything asked for that is not here is left out,
/// and the reply says so.
#[derive(Clone, Debug)]
pub struct Support {
    /// By the API's names: "markdown", "html", "rawHtml", "links", "screenshot"...
    pub formats: Vec<String>,
    /// Scrape options that work: "headers", "includeTags", "excludeTags", "samePageLinks", "waitFor",
    /// "actions", "mobile"...
    pub options: Vec<String>,
}

impl Default for Support {
    fn default() -> Self {
        let of = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect();
        Support { formats: of(&["markdown", "html", "rawHtml", "links"]), options: of(&["headers", "includeTags", "excludeTags"]) }
    }
}

/// One entry of `formats`. `options` is the entry as it was sent, for formats that take settings:
/// {"type":"screenshot","fullPage":true}. It is empty when only the name was sent.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Format {
    pub name: String,
    pub options: String,
}

impl Format {
    pub fn named(name: &str) -> Format {
        Format { name: name.to_owned(), options: String::new() }
    }
}

/// How to scrape a page. Options the host does not support keep their defaults here.
#[derive(Clone, Debug)]
pub struct ScrapeSpec {
    /// Supported ones only, each once, in the order asked for.
    pub formats: Vec<Format>,
    pub only_main_content: bool,
    pub include_tags: Vec<String>,
    pub exclude_tags: Vec<String>,
    /// Whether links to a place on the same page are kept. This one is not in Firecrawl's API.
    pub same_page_links: bool,
    /// Sent to the site with the request.
    pub headers: Vec<(String, String)>,
    pub timeout_ms: u64,
    pub wait_for_ms: u64,
    /// Every other supported option, as the JSON that was sent: ("actions", "[{...}]").
    pub other: Vec<(String, String)>,
    /// The whole options object as it was sent, for passing on.
    pub raw: String,
    /// About what was left out. The reply carries them; the host need not look.
    pub warnings: Vec<String>,
}

impl Default for ScrapeSpec {
    fn default() -> Self {
        ScrapeSpec {
            formats: vec![Format::named("markdown")],
            only_main_content: true,
            include_tags: vec![],
            exclude_tags: vec![],
            same_page_links: true,
            headers: vec![],
            timeout_ms: 30_000,
            wait_for_ms: 0,
            other: vec![],
            raw: "{}".into(),
            warnings: vec![],
        }
    }
}

impl ScrapeSpec {
    pub fn wants(&self, format: &str) -> bool {
        self.formats.iter().any(|f| f.name == format)
    }
}

/// A page the host scraped.
#[derive(Clone, Debug)]
pub struct Page {
    /// Where it was in the end, after redirects.
    pub url: String,
    pub status: u16,
    pub content_type: String,
    /// Which part of the host made it: "local-fetch", "local-pdf", "local-document"...
    pub engine: String,
    /// Written with the document unless it is empty: "local" for a scrape that could also have gone
    /// to Firecrawl's cloud.
    pub source: String,
    pub markdown: Option<String>,
    pub html: Option<String>,
    pub raw_html: Option<String>,
    pub links: Option<Vec<String>>,
    /// Other formats and members of the document, such as `screenshot`.
    pub extra: Fields,
    /// title, description, ogTitle... Leave out any name that `reserved` knows: those are written
    /// from the members above.
    pub metadata: Fields,
    /// Whether the site refused, so that the content is missing or a bot check.
    pub blocked: bool,
    /// Whether no page of this document has text that the host can read, as in a scan. Another engine
    /// may do better. It is not written with the document.
    pub unread: bool,
    /// Whether it is a web page that builds its content with JavaScript, which did not run. It is not
    /// written with the document either.
    pub scripted: bool,
    /// How long the site asks to be left alone, in ms; 0 when it does not. It is not written either.
    pub pause_ms: u64,
    pub warnings: Vec<String>,
}

impl Default for Page {
    fn default() -> Self {
        Page {
            url: String::new(),
            status: 200,
            content_type: String::new(),
            engine: "local-fetch".into(),
            source: String::new(),
            markdown: None,
            html: None,
            raw_html: None,
            links: None,
            extra: Fields::default(),
            metadata: Fields::default(),
            blocked: false,
            unread: false,
            scripted: false,
            pause_ms: 0,
            warnings: vec![],
        }
    }
}

/// What came of one page.
#[derive(Clone, Debug)]
pub enum Scraped {
    Page(Box<Page>),
    /// A finished document, as JSON: what Firecrawl's cloud answered.
    Document(String),
    Failed(Fault),
}
