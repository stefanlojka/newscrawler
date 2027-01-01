//! The feeds that the news of a day comes from: a file that the user can edit.

use super::settings::own_file;
use crate::api;
use crate::text::why;
use toml_edit::DocumentMut;

/// A feed, and the section its news belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub section: String,
    pub name: String,
    pub url: String,
}

/// What the file has at first.
pub const DEFAULT: &str = r#"# The feeds that `newscrawler today` reads, by section. `newscrawler topic` looks through them too.
# Add, change or remove lines and sections as you like. An address has to be that of an RSS or Atom feed.
# Delete this file to start again with the first list.

[World]
"BBC News" = "https://feeds.bbci.co.uk/news/world/rss.xml"
"The Guardian" = "https://www.theguardian.com/world/rss"
"Al Jazeera" = "https://www.aljazeera.com/xml/rss/all.xml"
"PBS NewsHour" = "https://www.pbs.org/newshour/feeds/rss/headlines"
"Deutsche Welle" = "https://rss.dw.com/rdf/rss-en-world"
"France 24" = "https://www.france24.com/en/rss"

[Austria]
"ORF" = "https://rss.orf.at/news.xml"
"ORF Österreich" = "https://rss.orf.at/oesterreich.xml"
"Der Standard" = "https://www.derstandard.at/rss"
"Die Presse" = "https://www.diepresse.com/rss"

["Tech and business"]
"BBC Business" = "https://feeds.bbci.co.uk/news/business/rss.xml"
"BBC Technology" = "https://feeds.bbci.co.uk/news/technology/rss.xml"
"Guardian Business" = "https://www.theguardian.com/uk/business/rss"
"CNBC" = "https://www.cnbc.com/id/10001147/device/rss/rss.html"
"Ars Technica" = "https://feeds.arstechnica.com/arstechnica/index"
"The Verge" = "https://www.theverge.com/rss/index.xml"
"TechCrunch" = "https://techcrunch.com/feed/"
"#;

/// The feeds in a list, in its order.
pub fn read(text: &str) -> Result<Vec<Source>, String> {
    let doc: DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| e.message().to_owned())?;
    let mut all = vec![];
    for (section, feeds) in doc.iter() {
        let feeds = feeds.as_table_like().ok_or_else(|| format!("'{section}' stands before the first [section]"))?;
        for (name, url) in feeds.iter() {
            let url = url.as_str().ok_or_else(|| format!("'{name}' needs an address in quotes"))?;
            let url = api::page_url(url).map_err(|f| format!("'{name}': {}", f.error))?;
            all.push(Source { section: section.into(), name: name.into(), url });
        }
    }
    if all.is_empty() {
        return Err("it has no feeds".into());
    }
    Ok(all)
}

/// The user's feeds: from `given`, or else from the usual file, which is written when there is none.
pub fn load(given: &str) -> Result<Vec<Source>, String> {
    let (at, text) = if given.is_empty() {
        own_file("sources.toml", "The list of news sources is", DEFAULT)?
    } else {
        (given.to_owned(), std::fs::read_to_string(given).map_err(|e| format!("{given}: {}", why(&e)))?)
    };
    read(&text).map_err(|e| format!("{at}: {e}"))
}
