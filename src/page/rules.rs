//! What a page holds besides its content: menus, footers, banners and hidden elements. The rules are
//! those of Firecrawl's cleaner.

use super::tree::*;
use super::*;

/// The attributes that say what an element is for.
#[derive(Clone, Copy, Default)]
pub(super) struct Attrs {
    pub href: Span,
    pub class: Span,
    pub id: Span,
    pub role: Span,
    pub label: Span,
    pub aria_hidden: Span,
    pub style: Span,
    pub hidden: bool,
}

/// One pass over a start tag's attribute text; the first of a repeated attribute wins.
pub(super) fn parse_attrs(h: &[u8], x: &Node) -> Attrs {
    let mut at = Attrs::default();
    if !x.has_attrs() {
        return at;
    }
    let (mut i, to) = (x.attrs(), x.after() - 1);
    while let Some((n, v)) = next_attr(h, &mut i, to) {
        let len = n.e - n.s;
        if !(2..=11).contains(&len) {
            continue;
        }
        let slot = match key(h, n.s, n.e) {
            K_HREF => &mut at.href,
            K_CLASS => &mut at.class,
            K_ID => &mut at.id,
            K_STYLE => &mut at.style,
            K_ROLE => &mut at.role,
            K_ARIA_LABEL => &mut at.label,
            K_ARIA_HIDDEN => &mut at.aria_hidden,
            K_HIDDEN => {
                at.hidden = true;
                continue;
            }
            _ => continue,
        };
        if !slot.on {
            *slot = v;
        }
    }
    at
}

pub(super) const K_ROLE: u64 = k("role");
keys! { K_ARIA_LABEL = "aria-label", K_ARIA_HIDDEN = "aria-hidden", K_HIDDEN = "hidden", K_COOKIE_CONSENT = "cookie consent" }

/// Classes and ids that mark page furniture, by Firecrawl's lists.
const N_FURNITURE: u32 = 1;
/// Furniture too, but not inside the main content.
const N_TOP: u32 = 2;
const N_SKIP_LINK: u32 = 4;
/// The numbers beside lines of code.
pub(super) const N_GUTTER: u32 = 8;
/// A line of code.
pub(super) const N_LINE: u32 = 16;

pub(super) static CLASSES: Tags = Tags::new()
    .with("navbar footer sidebar side aside modal modal-container popup overlay ad ads advert lang-selector language social social-media social-links menu navigation breadcrumbs share widget cookie fc-decoration grecaptcha-badge", N_FURNITURE)
    .with("cky-consent-container cky-modal cky-preference-center", N_FURNITURE)
    .with("header top bottom", N_TOP)
    .with("skip-link skip-to-content skip-to-content-link skip-main-content sl-skip-link md-skip vpskiplink mw-jump-link", N_SKIP_LINK)
    .with("gutter linenos lineno linenumber line-number line-numbers-rows blob-num hljs-ln-numbers hljs-ln-n react-syntax-highlighter-line-number", N_GUTTER)
    .with("line", N_LINE);
static IDS: Tags = Tags::new()
    .with("footer sidebar modal ad language-selector social nav breadcrumbs share widget cookie", N_FURNITURE)
    .with("onetrust-consent-sdk onetrust-banner-sdk cybotcookiebotdialog truste-consent-track consent_blackbar osano-cm-window", N_FURNITURE)
    .with("header", N_TOP);
/// The longest name on either list.
const NAME_MAX: usize = 37;

/// Whether "ookie" or "onsent" may be in `names`: not when no "oo" and no "ons" is.
fn may_ask_consent(names: &[u8]) -> bool {
    let (starts, seconds) = (&names[..names.len() - 1], &names[1..]);
    let near = |a: u8, b: u8| ((a | 32) == b'o') & (((b | 32) == b'o') | ((b | 32) == b'n'));
    let any = starts.chunks(LANES).zip(seconds.chunks(LANES)).any(|(a, b)| a.iter().zip(b).fold(false, |any, (&a, &b)| any | near(a, b)));
    any && (has_ci(names, b"ookie") || has_ci(names, b"onsent"))
}

/// The marks of all names in `v`, which has blanks between them.
pub(super) fn name_marks(names: &Tags, h: &[u8], v: Span) -> u32 {
    let mut all = 0;
    let consent = v.e - v.s >= 12 && may_ask_consent(v.of(h));
    for name in v.of(h).split(|&b| is_ws(b)) {
        if name.len() > 1 && name.len() <= NAME_MAX {
            all |= names.of(key_of(name));
        }
        if consent && name.len() >= 12 && asks_consent(name) {
            all |= N_FURNITURE;
        }
    }
    all
}

/// Whether a name belongs to a cookie banner: "site-cookie-notice", "consentBanner", "popup-cookies".
/// A blog names a post by its tags, "tag-cookie-banner", which says what it is about.
fn asks_consent(n: &[u8]) -> bool {
    if (n.len() >= 4 && n[..4].eq_ignore_ascii_case(b"tag-")) || (n.len() >= 9 && n[..9].eq_ignore_ascii_case(b"category-")) {
        return false;
    }
    let low: Vec<u8> = n.iter().map(u8::to_ascii_lowercase).collect();
    let e = low.len();
    let i = find(&low, 0, e, "ookie");
    let mut after = i + 5;
    if i >= e {
        let j = find(&low, 0, e, "onsent");
        return j < e && begins(&low, past_dash(&low, j + 6), "banner");
    }
    if after < e && low[after] == b's' {
        after += 1;
    }
    let rest = past_dash(&low, after);
    if ["consent", "banner", "notice", "modal", "popup"].iter().any(|w| begins(&low, rest, w)) {
        return true;
    }
    if after < e || i < 7 {
        return false;
    }
    // The letter before "ookie" is its first one.
    let mut before = i - 1;
    while before > 0 && (low[before - 1] == b'-' || low[before - 1] == b'_') {
        before -= 1;
    }
    ["notice", "popup", "banner"].iter().any(|w| before >= w.len() && begins(&low[..before], before - w.len(), w))
}

fn past_dash(n: &[u8], i: usize) -> usize {
    if i < n.len() && (n[i] == b'-' || n[i] == b'_') { i + 1 } else { i }
}

/// Whether `n[s..]` begins with `word`, in letters of any case.
fn begins(n: &[u8], s: usize, word: &str) -> bool {
    n.len() >= s + word.len() && n[s..s + word.len()].eq_ignore_ascii_case(word.as_bytes())
}

/// What decides how the rules apply to an element.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub main_only: bool,
    pub class_rules: bool,
    /// How many main and article elements it is in.
    pub in_main: usize,
    /// Bytes and nodes the rules may still look through, so that no page can make them slow.
    pub peek: usize,
}

fn is_root(t: u64) -> bool {
    t == K_HTML || t == K_BODY || t == K_MAIN || t == K_ARTICLE
}

fn is_chrome_role(h: &[u8], v: Span) -> bool {
    let r = v.of(h).trim_ascii();
    ["navigation", "banner", "contentinfo", "search", "menu", "menubar", "toolbar", "tooltip", "alertdialog"].iter().any(|x| r == x.as_bytes())
}

/// Page furniture by tag, role or label.
pub(super) fn is_chrome(c: &Place, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> bool {
    if !c.main_only {
        return false;
    }
    let tag = t.nodes[i].tag;
    if tag == K_NAV || tag == K_FOOTER || tag == K_ASIDE {
        return true;
    }
    if tag == K_HEADER && c.in_main == 0 && !heads_section(t, i) {
        return true;
    }
    if is_root(tag) {
        return false;
    }
    if at.role.on && is_chrome_role(h, at.role) {
        return true;
    }
    at.label.on && at.label.e - at.label.s == 14 && key(h, at.label.s, at.label.e) == K_COOKIE_CONSENT
}

/// Whether a header belongs to the section it stands in: it is short, has a heading and no menu.
fn heads_section(t: &Tree, i: usize) -> bool {
    let x = &t.nodes[i];
    if t.nodes[x.parent()].tag != K_SECTION || x.end() > i + 64 {
        return false;
    }
    let inside = &t.nodes[i + 1..x.end()];
    !inside.iter().any(|y| y.tag == K_NAV) && inside.iter().any(|y| y.is(W_HEADING))
}

/// Whether a form only asks for something, such as a search or an address to write to (Local's
/// rule). A page can also be one large form.
pub(super) fn only_asks(h: &[u8], t: &Tree, i: usize) -> bool {
    let end = t.nodes[i].end();
    let mut fields = false;
    let (mut text, mut paragraphs) = (0, 0);
    let mut at = i + 1;
    while at < end {
        // More than a form that only asks would have.
        if at > i + 400 {
            return false;
        }
        let x = &t.nodes[at];
        match x.tag {
            0 => {
                text += x.trimmed(h).len();
                if text > 500 {
                    return false;
                }
            }
            K_INPUT | K_SELECT | K_TEXTAREA | K_BUTTON => fields = true,
            K_P => paragraphs += 1,
            K_H1 | K_H2 | K_ARTICLE | K_MAIN | K_TABLE | K_PRE => return false,
            _ => {}
        }
        at = if x.is(W_SKIP) { x.end().max(at + 1) } else { at + 1 };
    }
    fields && paragraphs < 3
}

/// Whether an id is there to link to and says what the text is about: `<h2 id="modal">Modal</h2>`, or
/// a section of the main content that begins with that heading.
fn is_anchor(c: &Place, h: &[u8], t: &Tree, i: usize, id: Span) -> bool {
    let x = &t.nodes[i];
    if x.is(W_HEADING) || x.tag == K_DT || t.nodes[x.parent()].is(W_HEADING) {
        return true;
    }
    if c.in_main == 0 {
        return false;
    }
    let end = x.end().min(i + 8);
    let mut j = i + 1;
    while j < end && !t.nodes[j].is(W_HEADING) {
        let y = &t.nodes[j];
        if y.tag == 0 && !y.trimmed(h).is_empty() {
            return false;
        }
        j += 1;
    }
    j < end && names(h, t, j, id)
}

/// Whether the text of heading `i` is what `id` says: "Cookie notice" for "cookie-notice".
fn names(h: &[u8], t: &Tree, i: usize, id: Span) -> bool {
    let mut at = id.s;
    for y in &t.nodes[i + 1..t.nodes[i].end().min(i + 16)] {
        if y.tag != 0 {
            continue;
        }
        for b in &h[y.at()..y.after().min(y.at() + 200)] {
            if !b.is_ascii_alphanumeric() {
                continue;
            }
            while at < id.e && !h[at].is_ascii_alphanumeric() {
                at += 1;
            }
            if at == id.e || !h[at].eq_ignore_ascii_case(b) {
                return false;
            }
            at += 1;
        }
    }
    at == id.e
}

/// Page furniture by id or class, and forms that only ask for something.
pub(super) fn is_furniture(c: &Place, h: &[u8], t: &Tree, i: usize, at: &Attrs) -> bool {
    let tag = t.nodes[i].tag;
    if tag == K_FORM && c.main_only && only_asks(h, t, i) {
        return true;
    }
    if !c.main_only || !c.class_rules || is_root(tag) || !(at.id.on || at.class.on) {
        return false;
    }
    if at.id.on && key(h, at.id.s, at.id.e) == K_MAIN {
        return false;
    }
    let mut marks = if at.id.on { name_marks(&IDS, h, at.id) } else { 0 };
    if marks != 0 && is_anchor(c, h, t, i, at.id) {
        marks = 0;
    }
    if at.class.on {
        marks |= name_marks(&CLASSES, h, at.class);
    }
    if marks & N_FURNITURE == 0 && (marks & N_TOP == 0 || c.in_main > 0) {
        return false;
    }
    // What holds the main content is not furniture, whatever it is called.
    !t.holds(&t.mains, i)
}

/// Whether an inline style hides the element: `display: none` or `visibility: hidden`.
pub(super) fn style_hides(h: &[u8], v: Span) -> bool {
    v.of(h).split(|&b| b == b';').any(|rule| {
        let colon = find_byte(rule, 0, rule.len(), b':');
        let name = rule[..colon].trim_ascii();
        let to = rule[(colon + 1).min(rule.len())..].trim_ascii();
        let value = to.split(|&b| is_ws(b) || b == b'!').next().unwrap_or_default();
        (name.eq_ignore_ascii_case(b"display") && value.eq_ignore_ascii_case(b"none"))
            || (name.eq_ignore_ascii_case(b"visibility") && value.eq_ignore_ascii_case(b"hidden"))
    })
}

/// A tab panel or collapsible section: hidden until clicked, but still content.
fn is_panel(h: &[u8], t: u64, at: &Attrs) -> bool {
    if t == K_DETAILS || (at.role.on && at.role.of(h) == b"tabpanel") {
        return true;
    }
    at.class.on && ["-tabs", "tabs-", "tab-content", "tabpanel", "collapsible"].iter().any(|w| has(h, at.class, w))
}

/// Hidden by attribute or inline style, and not something Firecrawl's cleaner keeps anyway.
pub(super) fn is_hidden(h: &[u8], t: &Tree, i: usize, at: &Attrs) -> bool {
    let off = at.hidden || (at.aria_hidden.on && at.aria_hidden.of(h) == b"true") || (at.style.on && style_hides(h, at.style));
    if !off {
        return false;
    }
    let x = &t.nodes[i];
    // A script shows these later.
    if x.tag == K_BODY || x.tag == K_HTML || t.holds(&t.mains, i) {
        return false;
    }
    if x.tag == K_PRE || x.tag == K_CODE || is_panel(h, x.tag, at) {
        return false;
    }
    // React streams late content into hidden divs with ids like S:0 and moves it into place.
    if at.id.on && at.id.e > at.id.s + 2 && at.id.of(h).starts_with(b"S:") {
        return false;
    }
    x.is(W_VOID | W_SKIP) || !t.holds(&t.codes, i)
}

/// Whether a heading shows its text only to those who see it, letter by letter perhaps, and has it
/// as a label for the others.
pub(super) fn reads_as_label(h: &[u8], t: &Tree, i: usize) -> bool {
    let mut j = i + 1;
    let mut hidden = false;
    while j < t.nodes[i].end().min(i + 32) {
        let x = &t.nodes[j];
        if x.tag == 0 {
            if !h[x.at()..x.after().min(x.at() + 200)].trim_ascii().is_empty() {
                return false;
            }
            j += 1;
            continue;
        }
        let own = parse_attrs(h, x);
        if own.aria_hidden.on && is_hidden(h, t, j, &own) {
            hidden = true;
            j = x.end().max(j + 1);
        } else {
            j += 1;
        }
    }
    hidden && j >= t.nodes[i].end()
}

/// Letters in the texts inside node `i`, blanks aside, counted up to about `max`.
pub(super) fn letters(c: &mut Place, h: &[u8], t: &Tree, i: usize, max: usize) -> usize {
    let mut n = 0;
    let mut at = i + 1;
    let end = t.nodes[i].end();
    while at < end && n < max && c.peek > 0 {
        let x = &t.nodes[at];
        c.peek -= 1;
        if x.tag == 0 {
            // The blanks that a text starts with say nothing about its length.
            let text = x.text(h);
            let j = text.iter().position(|&b| !is_ws(b)).unwrap_or(text.len());
            let to = text.len().min(j + 4 * max);
            n += text[j..to].iter().filter(|&&b| b > 32 && b & 0xc0 != 0x80).count();
            c.peek -= c.peek.min(to);
        }
        at = if x.is(W_SKIP) { x.end().max(at + 1) } else { at + 1 };
    }
    n
}

/// Whether a button is content (Local's rule): one that is a whole heading, holds a heading or a
/// described image, or says more than a button would.
pub(super) fn button_reads(c: &mut Place, h: &[u8], t: &Tree, i: usize, heading: usize) -> bool {
    if heading > 0 {
        // The letters of a heading are those outside its buttons.
        if letters(c, h, t, i, 1) == 0 || letters(c, h, t, heading, 1) > 0 {
            return false;
        }
        for y in &t.nodes[heading + 1..i] {
            if y.tag == K_BUTTON || c.peek == 0 {
                return false;
            }
            c.peek -= 1;
        }
        return true;
    }
    for x in &t.nodes[i + 1..t.nodes[i].end()] {
        if c.peek == 0 {
            break;
        }
        c.peek -= 1;
        if x.is(W_HEADING) {
            return true;
        }
        if x.tag == K_IMG && !node_attr(h, x, K_ALT).of(h).trim_ascii().is_empty() {
            return true;
        }
    }
    letters(c, h, t, i, 151) > 150
}
