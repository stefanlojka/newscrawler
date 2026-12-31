//! What a page says about itself: its title, meta tags, addresses, headings and JSON-LD, under
//! Firecrawl's names. The tree notes where the tags are; everything is read here afterwards.

use super::links::*;
use super::markdown::heading_level;
use super::tree::*;
use super::*;
use crate::api::reserved;
use serde_json::value::RawValue;

const METAS_MAX: usize = 2000;
const HEADINGS_MAX: usize = 500;
const HEADING_CHARS: usize = 1000;
const ALTERNATES_MAX: usize = 500;
const JSON_LD_ITEMS: usize = 50;
const JSON_LD_BYTES: usize = 262_144;

keys! {
    K_REL = "rel", K_LANG = "lang", K_TYPE = "type", K_CONTENT = "content", K_PROPERTY = "property", K_ITEMPROP = "itemprop", K_ICON = "icon",
    K_CANONICAL = "canonical", K_ALTERNATE = "alternate", K_HREFLANG = "hreflang", K_AUTHOR = "author", K_ARTICLE_AUTHOR = "article:author",
    K_OG_AUTHOR = "og:author", K_BOOK_AUTHOR = "book:author",
}

/// The names Firecrawl gives to well-known meta tags: first those that stand under property=, then
/// those under name=. Many pages use the other one, which counts where the right one is missing.
const KNOWN: [(u64, &str); 24] = [
    (k("og:title"), "ogTitle"),
    (k("og:description"), "ogDescription"),
    (k("og:url"), "ogUrl"),
    (k("og:image"), "ogImage"),
    (k("og:audio"), "ogAudio"),
    (k("og:determiner"), "ogDeterminer"),
    (k("og:locale"), "ogLocale"),
    (k("og:site_name"), "ogSiteName"),
    (k("og:video"), "ogVideo"),
    (k("article:published_time"), "publishedTime"),
    (k("article:modified_time"), "modifiedTime"),
    (k("og:locale:alternate"), LOCALES),
    (k("article:section"), "articleSection"),
    (k("article:tag"), "articleTag"),
    (k("dcterms.keywords"), "dcTermsKeywords"),
    (k("dc.description"), "dcDescription"),
    (k("dc.subject"), "dcSubject"),
    (k("dcterms.subject"), "dcTermsSubject"),
    (k("dcterms.audience"), "dcTermsAudience"),
    (k("dc.type"), "dcType"),
    (k("dcterms.type"), "dcTermsType"),
    (k("dc.date"), "dcDate"),
    (k("dc.date.created"), "dcDateCreated"),
    (k("dcterms.created"), "dcTermsCreated"),
];
const BY_PROPERTY: usize = 12;
/// The one that is a list: a page may have a version in each language.
const LOCALES: &str = "ogLocaleAlternate";

/// Written from other tags, so a meta tag of that name is not copied.
fn structured(name: &str) -> bool {
    matches!(name, "canonicalUrl" | "author" | "alternates" | "headings" | "jsonLd")
}

struct Fact {
    name: String,
    values: Vec<String>,
    /// Written as a list even when there is one value.
    list: bool,
    /// From the attribute where this name belongs.
    sure: bool,
}

#[derive(Default)]
struct Facts {
    all: Vec<Fact>,
    at: std::collections::HashMap<String, usize>,
}

impl Facts {
    fn has(&self, name: &str) -> bool {
        self.at.contains_key(name)
    }

    fn first(&self, name: &str) -> String {
        self.at.get(name).map(|&i| self.all[i].values[0].clone()).unwrap_or_default()
    }

    fn insert(&mut self, name: &str, value: String, sure: bool) {
        self.at.insert(name.to_owned(), self.all.len());
        self.all.push(Fact { name: name.to_owned(), values: vec![value], list: name == LOCALES, sure });
    }

    /// Adds a value to `name`. A page has one title, whatever its meta tags say.
    fn add(&mut self, name: &str, value: String) {
        match self.at.get(name) {
            Some(_) if name == "title" => {}
            Some(&i) => self.all[i].values.push(value),
            None => {
                self.insert(name, value, false);
                self.all.last_mut().expect("just added").list = false;
            }
        }
    }

    /// Adds what a well-known tag says, unless one before it did.
    fn add_known(&mut self, name: &str, sure: bool, value: String) {
        let Some(&i) = self.at.get(name) else { return self.insert(name, value, sure) };
        let f = &mut self.all[i];
        if f.name == LOCALES {
            f.values.push(value);
        } else if sure && !f.sure {
            f.values = vec![value];
            f.sure = true;
        }
    }
}

struct Meta {
    /// name, property or itemprop, whichever comes first in that order.
    id: Span,
    /// The names under property= and under name=, or 0.
    property: u64,
    name: u64,
    content: Span,
    /// How good a source of the author's name it is, from 1; 0 is none.
    author: u8,
}

/// The API's order for the author: name=author, article:author, og:author, book:author, itemprop.
/// property=author is no known tag, but comes before article:author, which is often an address.
fn author_rank(name: u64, property: u64, itemprop: u64) -> u8 {
    match (name, property, itemprop) {
        (K_AUTHOR, ..) => 1,
        (_, K_AUTHOR, _) => 2,
        (_, K_ARTICLE_AUTHOR, _) => 3,
        (K_ARTICLE_AUTHOR, ..) => 4,
        (_, K_OG_AUTHOR, _) => 5,
        (K_OG_AUTHOR, ..) => 6,
        (_, K_BOOK_AUTHOR, _) => 7,
        (_, _, K_AUTHOR) => 8,
        _ => 0,
    }
}

fn read_meta(h: &[u8], m: &Node) -> Meta {
    let none = Span::default();
    let (mut name, mut property, mut itemprop, mut content) = (none, none, none, none);
    let mut i = m.attrs();
    while let Some((n, v)) = next_attr(h, &mut i, m.after() - 1) {
        let slot = match key(h, n.s, n.e) {
            K_NAME => &mut name,
            K_CONTENT => &mut content,
            K_PROPERTY => &mut property,
            K_ITEMPROP => &mut itemprop,
            _ => continue,
        };
        if !slot.on {
            *slot = v;
        }
    }
    let of = |v: Span| if v.on { key(h, v.s, v.e) } else { 0 };
    let id = [name, property, itemprop].into_iter().find(|v| v.on).unwrap_or_default();
    Meta { id, property: of(property), name: of(name), content, author: author_rank(of(name), of(property), of(itemprop)) }
}

fn trimmed(h: &[u8], v: Span) -> String {
    value(h, v).trim().to_owned()
}

/// What the link tags say.
#[derive(Default)]
struct Links {
    icon: String,
    any_icon: String,
    canonical: String,
    alternates: Vec<String>,
}

const ABOUT: [(u64, &str); 3] = [(K_HREFLANG, "hreflang"), (K_TYPE, "type"), (K_TITLE, "title")];

fn read_link(l: &mut Links, h: &[u8], m: &Node, page: &Site) {
    let (mut rel, mut href) = (Span::default(), Span::default());
    let mut about = [Span::default(); 3];
    let mut i = m.attrs();
    while let Some((n, v)) = next_attr(h, &mut i, m.after() - 1) {
        let slot = match key(h, n.s, n.e) {
            K_REL => &mut rel,
            K_HREF => &mut href,
            x => match ABOUT.iter().position(|a| a.0 == x) {
                Some(j) => &mut about[j],
                None => continue,
            },
        };
        if !slot.on {
            *slot = v;
        }
    }
    if !rel.on || !href.on {
        return;
    }
    // What the words of the `rel` say.
    let words = || rel.of(h).split(|&b| is_ws(b)).map(key_of);
    let is_icon = key(h, rel.s, rel.e) == K_ICON && l.icon.is_empty();
    let has_icon = rel.of(h).windows(4).any(|w| w.eq_ignore_ascii_case(b"icon")) && l.any_icon.is_empty();
    let canonical = words().any(|x| x == K_CANONICAL) && l.canonical.is_empty();
    let alternate = words().any(|x| x == K_ALTERNATE) && l.alternates.len() < ALTERNATES_MAX;
    if !(is_icon || has_icon || canonical || alternate) {
        return;
    }
    let to = trimmed(h, href);
    if to.is_empty() {
        return;
    }
    if is_icon {
        l.icon.clone_from(&to);
    }
    if has_icon {
        l.any_icon.clone_from(&to);
    }
    if canonical {
        l.canonical = whole(page, &to);
    }
    if !alternate {
        return;
    }
    let at = whole(page, &to);
    if at.is_empty() {
        return;
    }
    let mut o = Fields::default();
    o.text("href", &at);
    for ((_, name), v) in ABOUT.iter().zip(about) {
        let v = trimmed(h, v);
        if !v.is_empty() {
            o.text(name, &v);
        }
    }
    l.alternates.push(o.object());
}

/// The text of a heading, whitespace collapsed.
fn heading_text(h: &[u8], t: &Tree, i: usize) -> String {
    let mut raw = Vec::new();
    let mut at = i + 1;
    while at < t.nodes[i].end() && raw.len() < HEADING_CHARS * 8 {
        let x = &t.nodes[at];
        if x.tag == 0 {
            push_decoded(&mut raw, h, x.at(), x.after().min(x.at() + HEADING_CHARS * 8));
        }
        at = if x.is(W_SKIP) { x.end() } else { at + 1 };
    }
    one_spaced(&raw, HEADING_CHARS)
}

/// The JSON objects in a block of JSON-LD.
fn json_ld(text: &[u8]) -> Vec<String> {
    let t = text.trim_ascii();
    if t.is_empty() || t.len() > JSON_LD_BYTES {
        return vec![];
    }
    let object = |x: &&RawValue| x.get().starts_with('{');
    if t[0] == b'[' {
        let items: Vec<&RawValue> = serde_json::from_slice(t).unwrap_or_default();
        return items.into_iter().filter(object).map(|x| x.get().to_owned()).collect();
    }
    serde_json::from_slice::<&RawValue>(t).ok().filter(object).map(|x| x.get().to_owned()).into_iter().collect()
}

/// The metadata of the page at `page` as the API writes it, and its description. The API joins the
/// canonical address and the other languages' to the page's own, and leaves the icon as it stands.
pub(super) fn read_head(h: &[u8], t: &Tree, title: &str, page: &Site) -> (Fields, String) {
    let mut metas = Vec::new();
    let mut links = Links::default();
    let mut language = Span::default();
    let mut headings = Vec::new();
    let mut ld: Vec<String> = Vec::new();
    let mut ld_bytes = 0;
    for &i in &t.notes {
        let m = &t.nodes[i];
        match m.tag {
            K_META => {
                if metas.len() < METAS_MAX {
                    let x = read_meta(h, m);
                    if x.content.on && x.id.on {
                        metas.push(x);
                    }
                }
            }
            K_LINK => read_link(&mut links, h, m, page),
            K_HTML => {
                if !language.on {
                    language = node_attr(h, m, K_LANG);
                }
            }
            K_SCRIPT => {
                let kind = trimmed(h, node_attr(h, m, K_TYPE));
                let kind = kind.split(';').next().unwrap_or_default().trim();
                if !kind.eq_ignore_ascii_case("application/ld+json") || m.end() == i + 1 {
                    continue;
                }
                for item in json_ld(t.nodes[i + 1].text(h)) {
                    if ld.len() < JSON_LD_ITEMS && ld_bytes + item.len() <= JSON_LD_BYTES {
                        ld_bytes += item.len();
                        ld.push(item);
                    }
                }
            }
            _ if headings.len() < HEADINGS_MAX => {
                let text = heading_text(h, t, i);
                if !text.is_empty() {
                    let mut o = Fields::default();
                    o.number("level", heading_level(m.tag) as u64);
                    o.text("text", &text);
                    headings.push(o.object());
                }
            }
            _ => {}
        }
    }
    let mut f = Facts::default();
    if !title.is_empty() {
        f.add("title", title.to_owned());
    }
    let icon = if links.icon.is_empty() { links.any_icon } else { links.icon };
    if !icon.is_empty() {
        f.add("favicon", icon);
    }
    if language.on {
        f.add("language", value(h, language));
    }
    let mut author = (9, String::new());
    for m in &metas {
        for (i, &(x, name)) in KNOWN.iter().enumerate() {
            if x == m.property || x == m.name {
                f.add_known(name, x == if i < BY_PROPERTY { m.property } else { m.name }, value(h, m.content));
            }
        }
        if m.author > 0 && m.author < author.0 {
            let who = trimmed(h, m.content);
            if !who.is_empty() {
                author = (m.author, who);
            }
        }
    }
    for m in &metas {
        let name = value(h, m.id);
        if !reserved(&name) && !structured(&name) {
            f.add(&name, value(h, m.content));
        }
    }
    if !f.has("title")
        && let Some(t) = ["ogTitle", "twitter:title"].iter().map(|n| f.first(n)).find(|t| !t.is_empty())
    {
        f.add("title", t);
    }
    if !f.has("description") {
        let d = f.first("ogDescription");
        if !d.is_empty() {
            f.add("description", d);
        }
    }
    let mut o = Fields::default();
    let mut description = String::new();
    for x in &f.all {
        if x.name == "description" {
            description = x.values.join(", ");
            o.text("description", &description);
        } else if x.list || x.values.len() > 1 {
            o.texts(&x.name, &x.values);
        } else {
            o.text(&x.name, &x.values[0]);
        }
    }
    if !links.canonical.is_empty() {
        o.text("canonicalUrl", &links.canonical);
    }
    if !author.1.is_empty() {
        o.text("author", &author.1);
    }
    for (name, items) in [("alternates", &links.alternates), ("headings", &headings), ("jsonLd", &ld)] {
        if !items.is_empty() {
            o.raw(name, &format!("[{}]", items.join(",")));
        }
    }
    (o, description)
}
