//! Writing a batch's results as a file.

use super::batch::{Batch, State};
use super::fit::grouped;
use super::json::{members, parsed, take};
use crate::cloud::text_at;
use serde_json::{Value, json};

/// One line of an export.
struct Row<'a> {
    op_id: &'a str,
    index: usize,
    tag: &'a str,
    state: State,
    deduped: bool,
    title: String,
    url: String,
    description: String,
    content: String,
    error: &'a str,
}

pub const COLUMNS: [&str; 12] = ["op_id", "op_index", "kind", "tag", "status", "deduped", "billed_credits", "title", "url", "description", "content", "error"];

/// A kind of file: its name in the call, the end of the file's name, its type and whether it is text.
pub struct Format {
    pub name: &'static str,
    pub ending: &'static str,
    pub mime: &'static str,
    pub is_text: bool,
}

const fn format(name: &'static str, ending: &'static str, mime: &'static str, is_text: bool) -> Format {
    Format { name, ending, mime, is_text }
}

pub const MARKDOWN: Format = format("markdown", "md", "text/markdown; charset=utf-8", true);
pub const FORMATS: [Format; 7] = [
    MARKDOWN,
    format("json", "json", "application/json; charset=utf-8", true),
    format("jsonl", "jsonl", "application/x-ndjson; charset=utf-8", true),
    format("csv", "csv", "text/csv; charset=utf-8", true),
    format("tsv", "tsv", "text/tab-separated-values; charset=utf-8", true),
    format("xlsx", "xlsx", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet", false),
    format("zip", "zip", "application/zip", false),
];

fn row_of(x: &Batch, at: usize) -> Row<'_> {
    let op = &x.ops[at];
    let page = parsed(x.data_of(at)).unwrap_or_default();
    let meta = &page["metadata"];
    let or = |a: &str, b: &str| if a.is_empty() { b.to_owned() } else { a.to_owned() };
    let content = match (text_at(&page, "markdown"), text_at(&page, "html")) {
        ("", "") if page.is_null() => String::new(),
        ("", "") => page.to_string(),
        (md, html) => or(md, html),
    };
    Row {
        op_id: &op.id,
        index: at,
        tag: &op.tag,
        state: op.state,
        deduped: op.source.is_some(),
        title: text_at(meta, "title").split_whitespace().collect::<Vec<_>>().join(" "),
        url: or(text_at(meta, "sourceURL"), &op.url),
        description: text_at(meta, "description").into(),
        content,
        error: &op.error,
    }
}

impl Row<'_> {
    fn cell(&self, column: &str) -> String {
        match column {
            "op_id" => self.op_id,
            "op_index" => return self.index.to_string(),
            "kind" => "scrape",
            "tag" => self.tag,
            "status" => self.state.name(),
            "deduped" => return self.deduped.to_string(),
            "billed_credits" => "0",
            "title" => &self.title,
            "url" => &self.url,
            "description" => &self.description,
            "content" => &self.content,
            _ => self.error,
        }
        .into()
    }

    fn json(&self) -> Value {
        json!({
            "op_id": self.op_id, "op_index": self.index, "kind": "scrape", "tag": self.tag, "status": self.state.name(), "deduped": self.deduped,
            "billed_credits": 0, "error": self.error, "title": self.title, "url": self.url, "description": self.description, "content": self.content,
        })
    }

    fn markdown(&self) -> String {
        let tag = if self.tag.is_empty() { String::new() } else { format!(" ({})", self.tag) };
        let head = format!("## [{}] scrape{tag} - {}\n\n", self.index, self.state.name());
        if !self.error.is_empty() {
            return format!("{head}URL: {}\nError: {}\n\n", self.url, self.error);
        }
        let title = if self.title.is_empty() { String::new() } else { format!("### {}\n", self.title) };
        let content = if self.content.is_empty() { String::new() } else { format!("{}\n\n", self.content) };
        format!("{head}{title}URL: {}\n\n{content}", self.url)
    }
}

/// A web page's text may start like a formula. An apostrophe keeps a spreadsheet from running it.
fn inert(s: &str) -> String {
    if s.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{s}") } else { s.into() }
}

fn csv_cell(s: &str) -> String {
    let t = inert(s);
    if t.contains([',', '"', '\n', '\r']) { format!("\"{}\"", t.replace('"', "\"\"")) } else { t }
}

fn tsv_cell(s: &str) -> String {
    inert(&s.replace("\r\n", " ").replace(['\t', '\n', '\r'], " "))
}

/// The operations `places` as a table, with the names of the columns first.
fn table(x: &Batch, places: &[usize], columns: &[String], between: &str, write: fn(&str) -> String) -> String {
    let mut out = columns.join(between) + "\n";
    for &p in places {
        let r = row_of(x, p);
        out += &columns.iter().map(|c| write(&r.cell(c))).collect::<Vec<_>>().join(between);
        out.push('\n');
    }
    out
}

/// The file. `places` are the operations it holds.
pub fn export_bytes(x: &Batch, places: &[usize], format: &Format, columns: &[String], now: u64) -> Vec<u8> {
    let rows = || places.iter().map(|&p| row_of(x, p));
    match format.name {
        "xlsx" => return workbook(x, places, columns),
        "zip" => return archive(x, places),
        "json" => {
            let ops = places.iter().map(|&p| {
                let mut o = members(x.op_json(p, false));
                take(&mut o, "op");
                take(&mut o, "target");
                o.insert("kind".into(), "scrape".into());
                o.insert("input".into(), x.ops[p].input.clone());
                o.insert("result".into(), parsed(x.data_of(p)).unwrap_or_default());
                o
            });
            json!({ "job": x.json(now), "ops": ops.collect::<Vec<_>>(), "rows": rows().map(|r| r.json()).collect::<Vec<_>>() }).to_string()
        }
        "jsonl" => rows().map(|r| r.json().to_string() + "\n").collect(),
        // The mark tells Excel that this is UTF-8.
        "csv" => format!("\u{feff}{}", table(x, places, columns, ",", csv_cell)),
        "tsv" => table(x, places, columns, "\t", tsv_cell),
        _ => {
            let label = x.label.as_str().unwrap_or("none");
            let head = format!("# Firecrawl Job {}\n\n- Label: {label}\n- Ops exported: {}\n- Credits: 0 (scraped on this machine)\n\n", x.id, places.len());
            head + &rows().map(|r| r.markdown()).collect::<String>()
        }
    }
    .into_bytes()
}

/// A file for each result, and an index.
fn archive(x: &Batch, places: &[usize]) -> Vec<u8> {
    let (mut files, mut index) = (vec![], vec![]);
    for &p in places {
        let r = row_of(x, p);
        let name = format!("{}-{}.md", r.index, file_name(&r.url));
        let mut o = members(r.json());
        take(&mut o, "content");
        o.insert("file".into(), name.clone().into());
        index.push(Value::from(o));
        files.push((name, r.markdown()));
    }
    files.push(("index.json".into(), Value::from(index).to_string()));
    zipped(&files)
}

/// A file name made of an address: letters, digits, dots and dashes.
fn file_name(url: &str) -> String {
    let mut out = String::new();
    for b in url.split_once("://").map_or(url, |(_, rest)| rest).bytes() {
        if out.len() >= 80 {
            break;
        }
        if b.is_ascii_alphanumeric() || b == b'.' {
            out.push(b as char);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_matches(['-', '.']).into()
}

/// Excel opens no file that has a cell with more characters.
const CELL_MOST: usize = 32_767;

/// `s` as the text of a cell.
fn cell_text(s: &str) -> String {
    let t = inert(s);
    let mut out = String::with_capacity(t.len() + 16);
    let mut units = 0;
    for (i, c) in t.char_indices() {
        units += c.len_utf16();
        if units > CELL_MOST - 100 && t.len() - i > 100 {
            out += &format!(" [cut at Excel's limit for a cell: {} characters in all]", grouped(t.chars().count()));
            break;
        }
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            // What XML has no place for.
            '\u{fffe}' | '\u{ffff}' => {}
            c if c < ' ' && !matches!(c, '\n' | '\t' | '\r') => {}
            c => out.push(c),
        }
    }
    out
}

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";

/// The operations `places` as an Excel workbook with one sheet.
fn workbook(x: &Batch, places: &[usize], columns: &[String]) -> Vec<u8> {
    let mut sheet = format!("{XML}<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData><row>");
    for c in columns {
        sheet += &format!("<c t=\"inlineStr\"><is><t>{c}</t></is></c>");
    }
    sheet += "</row>";
    for &p in places {
        let r = row_of(x, p);
        sheet += "<row>";
        for c in columns {
            sheet += &match c.as_str() {
                "op_index" | "billed_credits" => format!("<c><v>{}</v></c>", r.cell(c)),
                "deduped" => format!("<c t=\"b\"><v>{}</v></c>", u8::from(r.deduped)),
                _ => format!("<c t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>", cell_text(&r.cell(c))),
            };
        }
        sheet += "</row>";
    }
    sheet += "</sheetData></worksheet>";
    let package = "http://schemas.openxmlformats.org/package/2006";
    let rels = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let types = "application/vnd.openxmlformats-officedocument.spreadsheetml";
    let file = |name: &str, body: String| (name.to_owned(), format!("{XML}{body}"));
    zipped(&[
        file(
            "[Content_Types].xml",
            format!(
                "<Types xmlns=\"{package}/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"{types}.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"{types}.worksheet+xml\"/></Types>"
            ),
        ),
        file(
            "_rels/.rels",
            format!(
                "<Relationships xmlns=\"{package}/relationships\"><Relationship Id=\"rId1\" Type=\"{rels}/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"
            ),
        ),
        file(
            "xl/workbook.xml",
            format!(
                "<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"{rels}\"><sheets><sheet name=\"Results\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
            ),
        ),
        file(
            "xl/_rels/workbook.xml.rels",
            format!(
                "<Relationships xmlns=\"{package}/relationships\"><Relationship Id=\"rId1\" Type=\"{rels}/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>"
            ),
        ),
        ("xl/worksheets/sheet1.xml".into(), sheet),
    ])
}

/// A zip file. Its files are stored as they are, without compression.
fn zipped(files: &[(String, String)]) -> Vec<u8> {
    let (mut out, mut index) = (vec![], vec![]);
    let little = |to: &mut Vec<u8>, n: usize, size: usize| to.extend_from_slice(&(n as u64).to_le_bytes()[..size]);
    for (name, body) in files {
        let at = out.len();
        let mut sum = flate2::Crc::new();
        sum.update(body.as_bytes());
        // Version 2.0, names in UTF-8, stored, January 1, 1980.
        let mut head = vec![];
        for (n, size) in [(20, 2), (0x0800, 2), (0, 4), (0x21, 2), (sum.sum() as usize, 4), (body.len(), 4), (body.len(), 4), (name.len(), 2), (0, 2)] {
            little(&mut head, n, size);
        }
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&head);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body.as_bytes());
        index.extend_from_slice(b"PK\x01\x02\x14\x00");
        index.extend_from_slice(&head);
        index.extend_from_slice(&[0; 10]);
        little(&mut index, at, 4);
        index.extend_from_slice(name.as_bytes());
    }
    let start = out.len();
    out.extend_from_slice(&index);
    out.extend_from_slice(b"PK\x05\x06");
    for (n, size) in [(0, 4), (files.len(), 2), (files.len(), 2), (index.len(), 4), (start, 4), (0, 2)] {
        little(&mut out, n, size);
    }
    out
}
