//! The original's tests, `test "..."` by `test "..."`.

use super::edges::strip_edges;
use super::select::select;
use super::tree::*;
use super::*;

/// HTML 4's names for U+00A0 to U+00FF, in order.
const LATIN_1: &str = "nbsp iexcl cent pound curren yen brvbar sect uml copy ordf laquo not shy reg macr deg plusmn sup2 sup3 acute micro para middot cedil sup1 ordm raquo frac14 frac12 frac34 iquest Agrave Aacute Acirc Atilde Auml Aring AElig Ccedil Egrave Eacute Ecirc Euml Igrave Iacute Icirc Iuml ETH Ntilde Ograve Oacute Ocirc Otilde Ouml times Oslash Ugrave Uacute Ucirc Uuml Yacute THORN szlig agrave aacute acirc atilde auml aring aelig ccedil egrave eacute ecirc euml igrave iacute icirc iuml eth ntilde ograve oacute ocirc otilde ouml divide oslash ugrave uacute ucirc uuml yacute thorn yuml";

/// The rest of HTML 4's names, each before its code point in hex.
const SYMBOLS: &str = "quot 22 amp 26 lt 3c gt 3e OElig 152 oelig 153 Scaron 160 scaron 161 Yuml 178 fnof 192 circ 2c6 tilde 2dc Alpha 391 Beta 392 Gamma 393 Delta 394 Epsilon 395 Zeta 396 Eta 397 Theta 398 Iota 399 Kappa 39a Lambda 39b Mu 39c Nu 39d Xi 39e Omicron 39f Pi 3a0 Rho 3a1 Sigma 3a3 Tau 3a4 Upsilon 3a5 Phi 3a6 Chi 3a7 Psi 3a8 Omega 3a9 alpha 3b1 beta 3b2 gamma 3b3 delta 3b4 epsilon 3b5 zeta 3b6 eta 3b7 theta 3b8 iota 3b9 kappa 3ba lambda 3bb mu 3bc nu 3bd xi 3be omicron 3bf pi 3c0 rho 3c1 sigmaf 3c2 sigma 3c3 tau 3c4 upsilon 3c5 phi 3c6 chi 3c7 psi 3c8 omega 3c9 thetasym 3d1 upsih 3d2 piv 3d6 ensp 2002 emsp 2003 thinsp 2009 zwnj 200c zwj 200d lrm 200e rlm 200f ndash 2013 mdash 2014 lsquo 2018 rsquo 2019 sbquo 201a ldquo 201c rdquo 201d bdquo 201e dagger 2020 Dagger 2021 bull 2022 hellip 2026 permil 2030 prime 2032 Prime 2033 lsaquo 2039 rsaquo 203a oline 203e frasl 2044 euro 20ac image 2111 weierp 2118 real 211c trade 2122 alefsym 2135 larr 2190 uarr 2191 rarr 2192 darr 2193 harr 2194 crarr 21b5 lArr 21d0 uArr 21d1 rArr 21d2 dArr 21d3 hArr 21d4 forall 2200 part 2202 exist 2203 empty 2205 nabla 2207 isin 2208 notin 2209 ni 220b prod 220f sum 2211 minus 2212 lowast 2217 radic 221a prop 221d infin 221e ang 2220 and 2227 or 2228 cap 2229 cup 222a int 222b there4 2234 sim 223c cong 2245 asymp 2248 ne 2260 equiv 2261 le 2264 ge 2265 sub 2282 sup 2283 nsub 2284 sube 2286 supe 2287 oplus 2295 otimes 2297 perp 22a5 sdot 22c5 lceil 2308 rceil 2309 lfloor 230a rfloor 230b lang 27e8 rang 27e9 loz 25ca spades 2660 clubs 2663 hearts 2665 diams 2666";

const SAMPLE: &str = "<html id=root><body id=body><ul id=list class='menu big'><li id=a>1<li id=b class='x sel'>2<li id=c>3</ul>
<div id=d data-kind='Card wide' lang=en-GB><p id=e></p><p id=f class=x>text <b id=g>bold</b></p><span id=h>s</span><p id=i>last</p></div>
<div id=k><div id=l><p id='m&amp;n' class='md:flex 2col'>deep</p></div></div></body></html>";

const SHOP: &str = "<head><title>T</title><style>p{}</style></head><body><nav><a href=/>Home</a></nav><main><h1>Shop</h1><p class=lead>Lead</p><ul><li>One<li class=no>Two</ul><table class=prices><tr><td>Hobby<td>16</table><p>End <b class=no>now</b></p></main><footer><p>Legal</p></footer></body>";

/// The Markdown of a page whose main content is `html`.
fn main_md(html: impl AsRef<str>) -> String {
    let html = html.as_ref();
    let page = if html.starts_with("<body") { html.to_owned() } else { format!("<main>{html}</main>") };
    to_markdown(&page, "https://e.com/d/", true).markdown
}

fn paragraph(html: impl AsRef<str>) -> String {
    to_markdown(&format!("<main><p>{}</p></main>", html.as_ref()), "https://e.com/", true).markdown
}

/// Spaces come out plain, and joiners and soft hyphens not at all.
fn as_written(cp: u32) -> String {
    match cp {
        0xa0 | 0x2000..=0x200a => " ".into(),
        0xad | 0x200c | 0x200d => String::new(),
        _ => char::from_u32(cp).unwrap().into(),
    }
}

fn sel(list: &[&str]) -> Vec<Selectors> {
    read_selectors(list).unwrap_or_default()
}

/// The ids of what `selector` matches, "-" for an element without one, or why it cannot be used.
fn ids(html: &str, selector: impl AsRef<str>) -> String {
    let sets = match read_selectors(&[selector.as_ref()]) {
        Ok(sets) => sets,
        Err(e) => return format!("bad: {}", e.why),
    };
    let h = html.as_bytes();
    let t = read_page(h, false);
    let name = |i: usize| {
        let id = node_attr(h, &t.nodes[i], K_ID);
        if id.on { value(h, id) } else { "-".into() }
    };
    select(h, &t, &sets).iter().enumerate().filter(|x| *x.1).map(|x| name(x.0)).collect::<Vec<_>>().join(" ")
}

fn picked(html: &str, include: &[&str], exclude: &[&str], main_only: bool) -> (String, String) {
    let how = Conversion { main_only, html: true, include: sel(include), exclude: sel(exclude), ..Conversion::default() };
    let p = convert(html, "https://e.com/d/", &how);
    (p.markdown, p.html)
}

fn clean(html: impl AsRef<str>, main_only: bool) -> String {
    picked(html.as_ref(), &[], &[], main_only).1
}

/// What a page says when it is read whole, menus and all.
fn read_md(html: &str) -> String {
    to_markdown(html, "https://e.com/", true).markdown
}

fn link_md(html: impl AsRef<str>) -> String {
    to_markdown(&format!("<main><p>{}</p></main>", html.as_ref()), "https://e.com/d/", true).markdown
}

/// The Markdown of a page with `html` in it, whose address is `at`.
fn page_md(html: impl AsRef<str>, at: &str, same_page_links: bool) -> String {
    convert(&format!("<main>{}</main>", html.as_ref()), at, &Conversion { same_page_links, ..Conversion::default() }).markdown
}

/// The metadata of a page as JSON.
fn meta(html: impl AsRef<str>) -> String {
    convert(html.as_ref(), "https://e.com/d/", &Conversion::default()).metadata.object()
}

fn ld(body: &str) -> String {
    meta(format!("<script type='application/ld+json'>{body}</script>"))
}

fn listed(html: &str) -> Vec<String> {
    each_once(convert(html, "https://e.com/d/", &Conversion { links: LinkUse::List, ..Conversion::default() }).links)
}

fn fenced(html: &str) -> String {
    to_markdown(&format!("<main>{html}</main>"), "https://e.com/", true).markdown
}

fn strip_edge_link_blocks(md: &str) -> String {
    text_of(strip_edges(md.as_bytes().to_vec(), b""))
}

#[test]
fn menus_before_the_first_paragraph_go_and_content_lists_stay() {
    let para = "This paragraph is long enough to count as real prose for the edge rule, well past sixty characters.\n\n".repeat(7);
    let menu = "- [A](https://e.com/a)\n- [B](https://e.com/b)\n- [C](https://e.com/c)\n\n";
    let out = strip_edge_link_blocks(&format!("{menu}{para}## See also\n\n- [D](https://e.com/d)\n- [E](https://e.com/e)\n- [F](https://e.com/f)"));
    assert!(!out.contains("[A]") && out.contains("[D]"), "{out}");
}

// ---- markdown ----
#[test]
fn a_link_around_a_card_names_it_by_its_title() {
    assert_eq!(
        main_md("<a href='/p'><div><img src='/i.png' alt='Pic'><h3>Title</h3><p>What it is about.</p></div></a>"),
        "![Pic](https://e.com/i.png)\n\n### [Title](https://e.com/p)\n\nWhat it is about."
    );
    assert_eq!(main_md("<a href='/p'><div><span>New</span><p>A longer title here</p></div></a>"), "New\n\n[A longer title here](https://e.com/p)");
    assert_eq!(main_md("<h2><a href='/p'>Title</a> <a href='#t'>#</a></h2>"), "## [Title](https://e.com/p)");
    assert_eq!(main_md("<a href='/p'><p>One</p></a><a href='/q'><p>Two</p></a>"), "[One](https://e.com/p)\n\n[Two](https://e.com/q)");
}

#[test]
fn headings_hold_one_line_of_plain_text() {
    assert_eq!(main_md("<h2><strong>Bold</strong> title</h2>"), "## Bold title");
    assert_eq!(main_md("<h3>a<br>b <code>c</code></h3>"), "### a b `c`");
    assert_eq!(main_md("<h2></h2><p>x</p>"), "x");
    assert_eq!(main_md("<h2>Usage<button>Copy</button></h2>"), "## Usage");
    assert_eq!(main_md("<h2><button>What is it?</button></h2><p>This.</p>"), "## What is it?\n\nThis.");
    assert_eq!(main_md("<section><header><h2>Part</h2><p>Lead.</p></header><p>Text.</p></section>"), "## Part\n\nLead.\n\nText.");
}

#[test]
fn tables_of_data_stay_tables_and_those_that_only_place_things_do_not() {
    assert_eq!(main_md("<table><tr><td>Name</td><td>Max</td></tr><tr><td>Age</td><td>30</td></tr></table>"), "| Name | Max |\n| --- | --- |\n| Age | 30 |");
    assert_eq!(main_md("<table><tr><td><p>One.</p><p>Two.</p><ul><li>a</li><li>b</li></ul></td></tr></table>"), "One.\n\nTwo.\n\n- a\n- b");
    assert_eq!(main_md("<table role='presentation'><tr><td>a</td><td>b</td></tr></table>"), "a\n\nb");
    assert_eq!(
        main_md("<table><tr><td><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table></td></tr></table>"),
        "| A | B |\n| --- | --- |\n| 1 | 2 |"
    );
}

#[test]
fn every_row_of_a_table_has_a_cell_for_every_column() {
    assert_eq!(
        main_md(
            "<table><tr><th>A</th><th>B</th><th>C</th></tr><tr><td colspan='2'>x</td><td>y</td></tr><tr><td rowspan='2'>1</td><td>2</td><td>3</td></tr><tr><td>4</td></tr></table>"
        ),
        "| A | B | C |\n| --- | --- | --- |\n| x | | y |\n| 1 | 2 | 3 |\n| | 4 | |"
    );
    assert_eq!(main_md("<table><tr><th>A</th><th>B</th></tr><tr><td>1</td></tr></table>"), "| A | B |\n| --- | --- |\n| 1 | |");
    assert_eq!(main_md("<table><tr><th>A</th><th>B</th></tr><tr><td colspan='4000000000'>1</td></tr></table>"), "| A | B |\n| --- | --- |\n| 1 | |");
    assert_eq!(
        main_md("<table><tr><td rowspan='2'>1</td><td>2</td></tr><tr><td>3</td><td>4</td></tr></table>"),
        "| 1 | 2 | |\n| --- | --- | --- |\n| | 3 | 4 |"
    );
    assert_eq!(
        main_md("<table><tr><th>A</th><th colspan='3'>B</th></tr><tr><td>1</td><td colspan='3'>2</td></tr></table>"),
        "| A | B |\n| --- | --- |\n| 1 | 2 |"
    );
}

#[test]
fn a_cell_keeps_to_its_line() {
    assert_eq!(
        main_md("<table><tr><th>A</th><th>B</th></tr><tr><td>x|y</td><td><code>a|b</code></td></tr></table>"),
        "| A | B |\n| --- | --- |\n| x\\|y | `a\\|b` |"
    );
    assert_eq!(
        main_md("<table><tr><th>A</th><th>B</th></tr><tr><td><ul><li>x</li><li>y</li></ul></td><td><p>1</p><p>2</p></td></tr></table>"),
        "| A | B |\n| --- | --- |\n| x; y | 1 2 |"
    );
    assert_eq!(
        main_md("<table><tr><th>A</th><th>B</th></tr><tr><td><pre>a = 1\nb = 2</pre></td><td><h3>c</h3>d</td></tr></table>"),
        "| A | B |\n| --- | --- |\n| `a = 1` `b = 2` | **c** d |"
    );
    assert_eq!(
        main_md("<table><tr><th><b>A</b></th><th><button>B</button></th></tr><tr><td class='side'>1</td><td>2</td></tr></table>"),
        "| A | B |\n| --- | --- |\n| 1 | 2 |"
    );
}

#[test]
fn code_blocks_in_quotes_and_lists_keep_their_lines() {
    assert_eq!(main_md("<blockquote><pre><code class='language-py'>a\n\nb</code></pre></blockquote>"), "> ```py\n> a\n>\n> b\n> ```");
    assert_eq!(main_md("<ol start='9'><li>a</li><li><p>b</p><pre>c\nd</pre></li></ol>"), "9. a\n10. b\n\n    ```\n    c\n    d\n    ```");
    assert_eq!(main_md("<pre>```\nx\n```</pre>"), "````\n```\nx\n```\n````");
}

#[test]
fn the_lines_of_a_code_block_are_the_pages_lines() {
    assert_eq!(main_md("<pre><span class='line'>a</span>\n<span class='line'>b</span></pre>"), "```\na\nb\n```");
    assert_eq!(main_md("<pre><div>a</div><div>b</div></pre>"), "```\na\nb\n```");
    assert_eq!(main_md("<pre><div>a\n</div><div>b\n</div></pre>"), "```\na\nb\n```");
    assert_eq!(main_md("<pre>a<br>  b</pre>"), "```\na\n  b\n```");
    assert_eq!(main_md("<pre><span class='lineno'>1</span>a</pre>"), "```\na\n```");
}

#[test]
fn what_stands_around_the_code_of_a_block_is_not_code() {
    assert_eq!(main_md("<pre><div>bash</div><code>ls -l</code><a href='/try'>Try</a></pre>"), "```\nls -l\n```");
    assert_eq!(main_md("<pre><span class='lang'>js</span><code>let a</code></pre>"), "```js\nlet a\n```");
}

#[test]
fn lists_are_nested_numbered_and_ticked_as_on_the_page() {
    assert_eq!(main_md("<ul><li>a<ul><li>b<ol><li>c</li></ol></li></ul></li><li>d</li></ul>"), "- a\n  - b\n    1. c\n- d");
    assert_eq!(main_md("<ol start='98'><li>a</li><li>b</li><li>c<p>d</p></li></ol>"), "98. a\n99. b\n100. c\n\n     d");
    assert_eq!(main_md("<ul><li><input type=checkbox checked disabled> done</li><li><input type=checkbox disabled> open</li></ul>"), "- [x] done\n- [ ] open");
}

#[test]
fn a_paragraph_with_a_number_is_not_taken_into_the_list_next_to_it() {
    // The page of issue 26.
    assert_eq!(
        main_md("<ol start='4'><li id='four'>Four</li><li id='five'>Five</li></ol><p id='note7'>7. A separate note.</p>"),
        "4. Four\n5. Five\n\n7\\. A separate note."
    );
    assert_eq!(main_md("<ol><li>a</li></ol><p>2. b</p>"), "1. a\n\n2\\. b");
    assert_eq!(main_md("<p>1. a</p><ol start='2'><li>b</li></ol>"), "1\\. a\n\n2. b");
    assert_eq!(main_md("<ul><li>a</li></ul><p>- b</p>"), "- a\n\n\\- b");
    assert_eq!(main_md("<p>- b</p><ul><li>a</li></ul>"), "\\- b\n\n- a");
    assert_eq!(main_md("<ol><li>a</li></ol><p><span>7</span><i></i>. b</p>"), "1. a\n\n7\\. b");
    assert_eq!(main_md("<ol><li>a</li></ol><p>7.</p>"), "1. a\n\n7\\.");
}

#[test]
fn nor_is_one_inside_an_item_or_a_quote() {
    assert_eq!(main_md("<ol><li>a<ol><li>b</li></ol><p>7. c</p></li></ol>"), "1. a\n   1. b\n\n   7\\. c");
    assert_eq!(main_md("<blockquote><ol><li>a</li></ol><p>7. b</p></blockquote>"), "> 1. a\n>\n> 7\\. b");
    assert_eq!(main_md("<blockquote><ol><li>a</li></ol></blockquote><p>7. b</p>"), "> 1. a\n\n7. b");
}

#[test]
fn a_number_that_a_renderer_would_change_is_written_so_that_it_stays() {
    assert_eq!(main_md("<p>7. a</p><p>9. b</p>"), "7. a\n\n9\\. b");
    assert_eq!(main_md("<p>1. a<br>2. b<br>4. c</p>"), "1. a\n2. b\n4\\. c");
    assert_eq!(main_md("<ol><li>a</li></ol><ol start='5'><li>b</li><li>c</li></ol><ol><li>d</li></ol>"), "1. a\n\n5) b\n6) c\n\n1. d");
    assert_eq!(main_md("<ul><li>a<ol start='3'><li>b</li></ol></li></ul>"), "- a\n\n  3. b");
}

#[test]
fn text_that_no_list_takes_in_is_left_as_it_is() {
    let kept = [
        ("<p>7. a</p><p>8. b</p>", "7. a\n\n8. b"),
        ("<p>2026. A year.</p>", "2026. A year."),
        ("<ol><li>a</li></ol><p>x</p><p>7. b</p>", "1. a\n\nx\n\n7. b"),
        ("<ol><li>a</li></ol><p>7.5 b</p>", "1. a\n\n7.5 b"),
        ("<ol><li>a</li></ol><p>7) b</p>", "1. a\n\n7) b"),
        ("<ul><li>a</li></ul><p>+ b</p><p>* c</p>", "- a\n\n+ b\n\n* c"),
        ("<ol><li>a</li></ol><h2>7. b</h2>", "1. a\n\n## 7. b"),
        ("<ol><li>a</li></ol><p><b>7. b</b></p>", "1. a\n\n**7. b**"),
        ("<ol><li>a</li></ol><pre>7. b</pre>", "1. a\n\n```\n7. b\n```"),
        ("<ol><li>a<br>7. b</li></ol>", "1. a\n   7. b"),
        ("<ol><li>a</li></ol><ol start='2'><li>b</li></ol>", "1. a\n\n2. b"),
    ];
    for (html, md) in kept {
        assert_eq!(main_md(html), md);
    }
}

#[test]
fn a_mark_for_bold_or_italics_opens_before_a_word_and_closes_behind_one() {
    assert_eq!(main_md("<b> spaced </b>word"), "**spaced** word");
    assert_eq!(main_md("x<b>.</b>y"), "x.y");
    assert_eq!(main_md("<b>Note:</b>text"), "**Note**:text");
    assert_eq!(main_md("<b></b><i>it</i><i>al</i>"), "*ital*");
    assert_eq!(main_md("<b>one</b><b>two</b>"), "**onetwo**");
    assert_eq!(main_md("<i>a<b>b</b></i>c"), "*a**b***c");
    assert_eq!(main_md("<b>　日本</b>"), "　**日本**");
    assert_eq!(main_md("<b>「東京」</b>は"), "**「東京**」は");
    assert_eq!(main_md("<b>a<br>b</b>"), "**a**\n**b**");
    assert_eq!(main_md("<del>old</del> <s>gone</s>"), "~~old~~ ~~gone~~");
    assert_eq!(main_md("<b><a href='/x'>l</a></b>"), "[**l**](https://e.com/x)");
    assert_eq!(main_md("<b><a href='/x'>l</a></b>y"), "[**l**](https://e.com/x)y");
    assert_eq!(main_md("<i>*args</i>"), "*args");
}

#[test]
fn marks_side_by_side_are_not_taken_for_others() {
    assert_eq!(main_md("<b>x</b><i>y</i>"), "**x**y");
    assert_eq!(main_md("<b><i>x</i></b><b>y</b>"), "***x***y");
    assert_eq!(main_md("<b>x.<i>y</i></b><i>z</i>"), "**x.*y***z");
    assert_eq!(main_md("<i><b>a</b> b<b>c</b></i>"), "***a** bc*");
}

#[test]
fn inline_code_is_quoted_by_as_many_backticks_as_it_takes() {
    assert_eq!(main_md("<code>a`b</code> <code> x </code> <code>**</code> <kbd>Ctrl</kbd>+<kbd>C</kbd>"), "`` a`b `` `x` `**` `Ctrl`+`C`");
    assert_eq!(main_md("<code>a</code><code>b</code>"), "`ab`");
    assert_eq!(main_md("<code>`a</code><code>b</code>"), "`` `ab ``");
    assert_eq!(main_md("<code>a</code>`"), "`a`\\`");
}

#[test]
fn text_that_looks_like_markdown_stays_text_where_it_would_be_read_as_something_else() {
    assert_eq!(main_md("1 &lt; 2, a &lt;b&gt; c, *x* _y_ `z ] [a](b)"), "1 < 2, a \\<b> c, *x* _y_ \\`z ] [a]\\(b)");
    assert_eq!(main_md("<p># a</p><p>#a</p><p>- # a</p><p>1. b</p>"), "\\# a\n\n#a\n\n- \\# a\n\n1. b");
    assert_eq!(main_md("<p>a<br>---</p><p>---</p>"), "a\n\\---\n\n---");
    assert_eq!(main_md("<p>[x]: /a</p><p>see [x]: a</p><p>1. [x]: /a</p><p>[x<i></i>]: /a</p>"), "\\[x]: /a\n\nsee [x]: a\n\n1. \\[x]: /a\n\n[x\\]: /a");
    assert_eq!(main_md("<p>~~~</p><p>&gt;~~~</p>"), "\\~~~\n\n>\\~~~");
    assert_eq!(main_md("<p>&lt;div</p><p>a &lt;<span>b&gt;</span></p><p>a&lt;<a href='/x'>b</a></p>"), "\\<div\n\na \\<b>\n\na<[b](https://e.com/x)");
    assert_eq!(main_md("<p>use `a` or `b</p><p>use `a` or `b`</p>"), "use \\`a\\` or \\`b\n\nuse `a` or `b`");
    assert_eq!(main_md("<p>!<a href='/x'>a</a> !<b><a href='/x'>a</a>.</b>c</p>"), "\\![a](https://e.com/x) \\![a](https://e.com/x).c");
    assert_eq!(main_md("<p>[<b>x</b>]<i>(y)</i></p>"), "[**x**]*\\(y)*");
}

#[test]
fn images_take_the_address_that_a_script_or_the_browser_would_load() {
    assert_eq!(
        main_md("<img src='data:image/gif;base64,R0' data-src='/real.png' alt='A'><img src='/x.png'>"),
        "![A](https://e.com/real.png)![](https://e.com/x.png)"
    );
    assert_eq!(main_md("<img srcset='/a.png 1x, /b.png 2x' alt='B'>"), "![B](https://e.com/b.png)");
    assert_eq!(main_md("<img src='data:image/gif;base64,R0' alt='only data'>"), "");
}

#[test]
fn powers_and_indices_are_not_run_together_with_what_they_stand_behind() {
    assert_eq!(main_md("2<sup>30</sup> bytes, H<sub>2</sub>O, x<sup>n+1</sup>, x<sup>a+b</sup>, 10<sup>-3</sup>"), "2³⁰ bytes, H₂O, xⁿ⁺¹, xᵃ⁺ᵇ, 10⁻³");
    assert_eq!(main_md("the 4<sup>th</sup>, XIV<sup>e</sup>"), "the 4th, XIVe");
    assert_eq!(main_md("text<sup><a href='#n'>[1]</a></sup>"), "text[[1]](https://e.com/d/#n)");
}

#[test]
fn formulas_are_written_as_tex() {
    assert_eq!(main_md("<math alttext='x^2'><mi>x</mi></math>"), "$x^2$");
    assert_eq!(main_md("<math><semantics><mi>x</mi><annotation encoding='application/x-tex'>\\frac{a}{b}</annotation></semantics></math>"), "$\\frac{a}{b}$");
    assert_eq!(main_md("<math display='block'><mfrac><mi>a</mi><mi>b</mi></mfrac></math>"), "$\\frac{a}{b}$");
    assert_eq!(main_md("<math><msup><mi>x</mi><mn>2</mn></msup><mo>+</mo><msqrt><mi>y</mi></msqrt></math>"), "$x^{2}+\\sqrt{y}$");
    assert_eq!(main_md("<a href='/x'><math><mo>[</mo><mi>a</mi></math></a>"), "[$\\lbrack a$](https://e.com/x)");
}

#[test]
fn signs_a_browser_adds_are_added() {
    assert_eq!(main_md("He said <q>hi</q>. <ruby>漢<rp>(</rp><rt>kan</rt><rp>)</rp></ruby> <ruby>字<rt>ji</rt></ruby>"), "He said \"hi\". 漢(kan) 字(ji)");
    assert_eq!(main_md("a&nbsp;b soft&shy;ly"), "a b softly");
}

#[test]
fn forms_that_only_ask_for_something_go() {
    assert_eq!(main_md("<p>Text.</p><form><input name=q><button>Search</button></form>"), "Text.");
    assert_eq!(main_md("<p>Text.</p><form><label>Mail</label><input type=email><p>We write once a month.</p></form>"), "Text.");
    assert_eq!(main_md("<form><h2>Part</h2><p>One.</p><input name=q></form>"), "## Part\n\nOne.");
    assert_eq!(main_md("<form><p>One.</p><p>Two.</p><p>Three.</p><input name=q></form>"), "One.\n\nTwo.\n\nThree.");
}

#[test]
fn a_page_without_main_content_comes_with_its_furniture() {
    let bare = "<body><header><h1>Shop</h1><a href=/in>Sign in</a></header><main></main><footer>Open all day</footer></body>";
    let page = to_markdown(bare, "https://e.com/", true);
    assert_eq!(page.markdown, "# Shop\n\n[Sign in](https://e.com/in)\n\nOpen all day");
    assert!(page.whole);
    let full = to_markdown(&bare.replace("</main>", "<p>Bread</p></main>"), "https://e.com/", true);
    assert_eq!(full.markdown, "Bread");
    assert!(!full.whole);
}

#[test]
fn a_page_whose_text_is_all_in_its_noscript_elements_is_read_there() {
    assert_eq!(
        main_md(
            "<body><div id='root'></div><noscript><h1>Title</h1><p>This page has a whole text in its noscript element, long enough to be of use to a reader.</p></noscript></body>"
        ),
        "# Title\n\nThis page has a whole text in its noscript element, long enough to be of use to a reader."
    );
    assert_eq!(main_md("<body><div id='root'></div><noscript>You need to enable JavaScript to run this app.</noscript></body>"), "");
    assert_eq!(
        main_md(
            "<body><p>This page has a text of its own, which is long enough to be all that a reader came to it for.</p><noscript><p>And this is for those who do not run scripts, so it stays out.</p></noscript></body>"
        ),
        "This page has a text of its own, which is long enough to be all that a reader came to it for."
    );
}

#[test]
fn a_page_of_frames_links_to_them() {
    let page = "<html><head><title>T</title></head><frameset cols='18,82'><frame src='menu.htm' name='left'><frame src='top.htm' title='Main'><frame><noframes><body>No frames</body></noframes></frameset></html>";
    let p = to_markdown(page, "https://e.com/d/", true);
    assert_eq!(p.markdown, "[left](https://e.com/d/menu.htm)\n\n[Main](https://e.com/d/top.htm)");
    assert_eq!(p.links.len(), 2);
}

#[test]
fn an_element_with_the_role_of_the_main_content_is_that() {
    assert_eq!(main_md("<body><div class='header'>Site</div><div role='main'><div class='header'><h2>Part</h2></div>Text.</div></body>"), "## Part\n\nText.");
}

#[test]
fn a_table_that_holds_nothing_but_a_form_is_no_table() {
    assert_eq!(main_md("<table><tr><td><form><input name=q><button>Go</button></form></td><td></td></tr></table><p>Text.</p>"), "Text.");
}

#[test]
fn a_page_says_whether_its_text_is_the_one_for_visitors_without_javascript() {
    let long = "This is a topic with all of its posts, for readers whose browser runs no scripts. ".repeat(8);
    let shell = format!("<body><div id='root'></div><noscript><p>{}</p></noscript></body>", long);
    assert!(to_markdown(&shell, "https://e.com/", true).plain);
    assert!(!to_markdown(&format!("<body><p>{}</p><noscript><p>{}</p></noscript></body>", long, long), "https://e.com/", true).plain);
}

#[test]
fn an_id_that_names_a_heading_for_links_does_not_make_it_furniture() {
    assert_eq!(
        main_md("<h2 id='cookie-consent'>Cookie consent</h2><p>One.</p><h3 id='modal'>Modal</h3><h3><span id='share'>Share</span></h3>"),
        "## Cookie consent\n\nOne.\n\n### Modal\n\n### Share"
    );
    assert_eq!(main_md("<section id='footer'><h2>Footer<a href='#footer'>¶</a></h2><p>How to add one.</p></section>"), "## Footer\n\nHow to add one.");
    assert!(main_md("<dl><dt id='cookie'>Cookie</dt><dd>A small file.</dd></dl>").contains("Cookie"));
    assert_eq!(main_md("<p>Text.</p><div id='share'><h3>Tell your friends</h3><a href='/s'>Post</a></div>"), "Text.");
    assert_eq!(main_md("<body><p>Text.</p><div id='footer'><h2>Footer</h2><p>About us</p></div></body>"), "Text.");
}

#[test]
fn a_cookie_banner_is_known_by_its_name() {
    for name in
        ["cookiebanner", "site-cookie-notice", "MetaCookieBanner", "cookies_popup", "popup-cookies", "notice--cookie", "consentBanner", "consent-banner"]
    {
        assert_eq!(main_md(format!("<p>Text.</p><div class='x {}'>We use cookies.</div>", name)), "Text.");
        assert_eq!(main_md(format!("<p>Text.</p><div id='{}'>We use cookies.</div>", name)), "Text.");
    }
    for name in ["tag-cookie-banner", "cookie-bars", "cookies-recipe", "consent-form", "fortune-cookie", "ookie", "notice"] {
        assert_eq!(main_md(format!("<div class='x {}'>Text.</div>", name)), "Text.");
    }
}

#[test]
fn a_heading_that_is_a_button_or_shown_letter_by_letter_keeps_its_text() {
    assert_eq!(main_md("<h3><button>\n        Is it easy?</button></h3><p>Yes.</p>"), "### Is it easy?\n\nYes.");
    assert_eq!(main_md("<h2 aria-label='New here'><span aria-hidden='true'>N</span><span aria-hidden='true'>ew here</span></h2>"), "## New here");
    assert_eq!(main_md("<h2 aria-label='Other'>New <span aria-hidden='true'>#</span></h2>"), "## New");
}

#[test]
fn lines_of_code_that_only_the_pages_style_puts_below_each_other_are_lines() {
    assert_eq!(main_md("<pre><code><span class='line'>a</span><span class='line'></span><span class='line'>  b</span></code></pre>"), "```\na\n\n  b\n```");
    assert_eq!(main_md("<pre><code><span class='line'>a</span>\n<span class='line'></span>\n<span class='line'>b</span></code></pre>"), "```\na\n\nb\n```");
    assert_eq!(main_md("<pre><code><span class='line'>a\n</span><span class='line'>b\n</span></code></pre>"), "```\na\nb\n```");
    assert_eq!(main_md("<pre><code>a<span style='display:none'>b</span><span hidden>c</span></code></pre>"), "```\na\n```");
}

#[test]
fn code_in_several_languages_is_a_block_for_each() {
    let page = "<pre><input type=checkbox><code class='language-mjs'>import a</code><code class='language-cjs'>require(a)</code><div><span>javascript</span><button>copy</button></div></pre><p>Text.</p>";
    assert_eq!(main_md(page), "```mjs\nimport a\n```\n\n```cjs\nrequire(a)\n```\n\nText.");
    assert_eq!(main_md("<pre><input type=checkbox><code class='language-mjs'>import a</code></pre>"), "```mjs\nimport a\n```");
    assert_eq!(main_md("<pre><code class='language-js'>a</code><code class='language-js'>b</code></pre>"), "```js\nab\n```");
    assert_eq!(main_md("<div class='mw-highlight mw-highlight-lang-html'><pre>a</pre></div>"), "```html\na\n```");
}

#[test]
fn stars_in_bold_and_italics_do_not_end_them() {
    assert_eq!(main_md("<p><b>func (f *Foo)Add(g *Foo) *Foo;</b></p>"), "**func (f \\*Foo)Add(g \\*Foo) \\*Foo;**");
    assert_eq!(main_md("<p><i>M*A*S*H</i> <b>2 * 3</b> <em>**kwargs</em></p>"), "*M\\*A\\*S\\*H* **2 * 3** **kwargs");
    assert_eq!(main_md("<p><b>Prices*</b> and *this*</p>"), "**Prices**\\* and *this*");
}

#[test]
fn the_class_bottom_is_furniture_only_outside_the_main_content() {
    assert_eq!(main_md("<div class='bottom'><h2>Causes</h2></div>"), "## Causes");
    assert_eq!(main_md("<body><p>Text.</p><div class='bottom'>About us</div></body>"), "Text.");
}

#[test]
fn rows_with_a_paragraph_in_each_cell_are_a_table() {
    let long = "A sentence about it that goes on for a while. ".repeat(7);
    let rows = format!("<tr><td><p>Name</p></td><td><p>{}</p></td></tr>", long).repeat(5);
    assert!(main_md(format!("<table>{}</table>", rows)).starts_with("| Name | A sentence"));
    assert!(main_md(format!("<table><tr><td><p>(1)</p></td><td><p>{}</p></td></tr></table>", long)).starts_with("(1)\n\nA sentence"));
}

// ---- html ----
#[test]
fn headings_paragraphs_and_links_resolve_against_the_page() {
    let p = to_markdown("<h1>Title</h1><p>Hello <a href=\"/docs\">docs</a>.</p>", "https://example.com/a/", true);
    assert_eq!(p.markdown, "# Title\n\nHello [docs](https://example.com/docs).");
}

#[test]
fn scripts_styles_and_navigation_are_dropped_in_main_content_mode() {
    let html = "<nav><a href=\"/x\">menu</a></nav><script>if (a < b) { x() }</script><style>p{}</style><main><p>Body</p></main><footer>foot</footer>";
    assert_eq!(to_markdown(html, "https://example.com/", true).markdown, "Body");
    assert!(to_markdown(html, "https://example.com/", false).markdown.contains("menu"));
}

#[test]
fn lists_code_and_entities() {
    let html = "<ul><li>one &amp; two</li><li><code>x &lt; y</code></li></ul><pre><code>fn main() {\n    1\n}</code></pre>";
    let md = to_markdown(html, "https://example.com/", true).markdown;
    assert_eq!(md, "- one & two\n- `x < y`\n\n```\nfn main() {\n    1\n}\n```");
}

#[test]
fn title_and_description_come_from_the_head() {
    let p = to_markdown("<head><title>A &amp; B</title><meta name=\"description\" content=\"About\"></head><p>x</p>", "https://example.com/", true);
    assert_eq!(p.title, "A & B");
    assert_eq!(p.description, "About");
}

#[test]
fn a_table_becomes_a_markdown_table() {
    let md = to_markdown("<table><tr><th>a</th><th>b</th></tr><tr><td>1</td><td>2</td></tr></table>", "https://e.com/", true).markdown;
    assert_eq!(md, "| a | b |\n| --- | --- |\n| 1 | 2 |");
}

#[test]
fn links_are_collected_for_map_including_ones_in_navigation() {
    let p = to_markdown("<nav><a href=\"/a\">a</a></nav><p><a href=\"b#x\">b</a></p>", "https://e.com/d/", true);
    assert_eq!(p.links.len(), 2);
    assert_eq!(p.links[0], "https://e.com/a");
    assert_eq!(p.links[1], "https://e.com/d/b#x");
}

#[test]
fn hidden_tab_panels_hidden_code_and_streamed_content_stay_other_hidden_elements_go() {
    let md = to_markdown("<main><p>Intro</p><div role=\"tabpanel\" hidden>Python tab</div><div hidden><pre>npm install</pre></div><div hidden id=\"S:0\"><p>Streamed late</p></div><div hidden>Dropped one</div><p style=\"color: red; display: none !important\">Dropped two</p><p aria-hidden=\"true\">Dropped three</p></main>", "https://e.com/", true).markdown;
    assert!(md.contains("Python tab"));
    assert!(md.contains("npm install"));
    assert!(md.contains("Streamed late"));
    assert!(!md.contains("Dropped"));
}

#[test]
fn a_stray_quote_in_a_tag_does_not_swallow_the_page() {
    let md = to_markdown("<main><a href=\"/x\"\">First</a><p>Second paragraph</p></main>", "https://e.com/", true).markdown;
    assert!(md.contains("Second paragraph"));
}

#[test]
fn all_252_of_html_4s_named_references_are_decoded() {
    let latin = LATIN_1.split(" ").collect::<Vec<_>>();
    assert_eq!(latin.len(), 96);
    for (i, name) in latin.iter().enumerate().take(96) {
        assert_eq!(paragraph(format!("x&{name};y")), format!("x{}y", as_written(160 + i as u32)));
    }
    let symbols = SYMBOLS.split(" ").collect::<Vec<_>>();
    assert_eq!(symbols.len(), 312);
    for i in 0..156 {
        let cp = u32::from_str_radix(symbols[i * 2 + 1], 16).unwrap();
        assert_eq!(paragraph(format!("x&{};y", symbols[i * 2])), format!("x{}y", as_written(cp)));
    }
}

#[test]
fn newer_names_are_decoded_too_and_what_is_no_name_stays_as_written() {
    assert_eq!(paragraph("&AMP;&hearts;&CounterClockwiseContourIntegral;&nGt;"), "&\u{2665}\u{2233}\u{226b}\u{20d2}");
    assert_eq!(paragraph("&bogus; &Eacutes; AT&T; R&D &; &"), "&bogus; &Eacutes; AT&T; R&D &; &");
    assert_eq!(paragraph("&amp;eacute;"), "&eacute;");
}

#[test]
fn named_references_are_decoded_in_titles_descriptions_alt_texts_and_code() {
    let p = to_markdown(
        "<head><title>Caf&eacute; &Uuml;ber</title><meta name=description content='d&eacute;j&agrave; vu'></head><img src=/i alt='ni&ntilde;o'><pre>&alpha; &le; &beta;</pre>",
        "https://e.com/",
        true,
    );
    assert_eq!(p.title, "Café Über");
    assert_eq!(p.description, "déjà vu");
    assert_eq!(p.markdown, "![niño](https://e.com/i)\n\n```\nα ≤ β\n```");
}

#[test]
fn a_page_that_leaves_out_its_head_is_read_from_where_the_content_starts() {
    let head = "<!doctype html><html><head><title>T</title><meta name=description content=D><link rel=x href=y><style>p{}</style><script>a='</head>'</script><!-- </head> -->";
    for rest in ["<body><p>Hello</p>", "<p>Hello</p>", "Hello", "\n<main>Hello</main></body></html>", "<noscript>x</noscript><header>top</header><p>Hello</p>"]
    {
        let p = to_markdown(&format!("{}{}", head, rest), "https://e.com/", true);
        assert_eq!(p.markdown, "Hello");
        assert_eq!(p.title, "T");
        assert_eq!(p.description, "D");
    }
    // The tag that ends the head keeps its attributes.
    assert_eq!(to_markdown(&format!("{}<a href='/x'>Hello</a>", head), "https://e.com/", true).markdown, "[Hello](https://e.com/x)");
    assert_eq!(to_markdown(&format!("{}<p hidden>Gone</p><p>Hello</p>", head), "https://e.com/", true).markdown, "Hello");
    assert_eq!(to_markdown(head, "https://e.com/", true).markdown, "");
}

#[test]
fn a_head_that_is_closed_ends_there_whatever_strays_into_it() {
    assert_eq!(to_markdown("<head><title>T</title>--><div>stray</div></head><body><p>Hello</p></body>", "https://e.com/", true).markdown, "Hello");
}

#[test]
fn references_count_as_browsers_read_them_with_and_without_a_semicolon() {
    for (text, want) in [
        ("it&#146;s &#x80;5 &#133;", "it’s €5 …"),
        ("&#169 2026 &#8211; &#x2014x", "© 2026 – —x"),
        ("&copy 2026&nbsp&AMP; caf&eacute&lt;", "© 2026 & café<"),
        ("&copyright &Not x &Gt y &div z &unknown; &#; &#x; &#xfffffffff; &;&", "&copyright &Not x &Gt y &div z &unknown; &#; &#x; &#xfffffffff; &;&"),
        ("&notin; &frac12 &#55296;", "∉ ½ \u{fffd}"),
    ] {
        assert_eq!(decode_entities(text), want);
    }
    assert_eq!(decode_entities("?a=1&copy=2&amp;b=3&reg_id=4"), "?a=1&copy=2&b=3&reg_id=4");
}

#[test]
fn a_head_inside_another_element_is_a_stray_tag() {
    for page in [
        "<div><head></div>x",
        "<div><head>x</div>",
        "<table><head>x</table>",
        "<html><div><head>x</div>",
        "<div><html></div><div><head>x</div>",
        "<html><ul><li><head>x<li></ul>",
    ] {
        assert!(to_markdown(page, "https://e.com/", true).markdown.contains("x"));
    }
    assert_eq!(to_markdown("<html><head><title>T</title></head><p>x</p>", "https://e.com/", true).title, "T");
}

#[test]
fn a_select_inside_another_only_ends_it() {
    assert_eq!(to_markdown("<p>a<select><option>b<select>c</p>", "https://e.com/", true).markdown, "ac");
}

// ---- clean ----
#[test]
fn selectors_match_what_a_browser_would_match() {
    for (selector, want) in [
        ("li", "a b c"),
        ("LI", "a b c"),
        ("*#d", "d"),
        (".x", "b f"),
        ("p.x", "f"),
        (".x.sel", "b"),
        (".X", ""),
        ("ul li, #g", "a b c g"),
        ("div p", "e f i m&n"),
        ("body > p", ""),
        ("div > p", "e f i m&n"),
        ("#k > p", ""),
        ("#k p", "m&n"),
        ("li + li", "b c"),
        ("li#a ~ li", "b c"),
        ("p + p", "f"),
        ("span + p", "i"),
        ("p ~ span", "h"),
        ("#e ~ p", "f i"),
        ("[class]", "list b f m&n"),
        ("[data-kind='Card wide']", "d"),
        ("[data-kind~=wide]", "d"),
        ("[data-kind^=\"Card\"]", "d"),
        ("[data-kind$=wide]", "d"),
        ("[data-kind*='rd w']", "d"),
        ("[data-kind=card]", ""),
        ("[data-kind^=card i]", "d"),
        ("[data-kind*=CARD i]", "d"),
        ("[lang|=en]", "d"),
        ("[lang|=e]", ""),
        ("[class*='']", ""),
        ("[ id = 'a' ]", "a"),
        ("li:first-child", "a"),
        ("li:last-child", "c"),
        ("li:nth-child(2)", "b"),
        ("li:nth-child(odd)", "a c"),
        ("li:nth-child(2n)", "b"),
        ("li:nth-child(n+2)", "b c"),
        ("li:nth-child(-n + 2)", "a b"),
        ("li:nth-last-child(1)", "c"),
        ("#d > p:nth-of-type(3)", "i"),
        ("#d > :last-of-type", "h i"),
        ("#d > p:first-of-type", "e"),
        ("#d p:nth-last-of-type(2)", "f"),
        ("li:not(.x)", "a c"),
        ("li:not(.x, #a)", "c"),
        ("#d :is(b, span)", "g h"),
        ("p:not(:first-child):not(:last-child)", "f"),
        ("p:empty", "e"),
        (":root", "root"),
        (".md\\:flex", "m&n"),
        (".\\32 col", "m&n"),
        (" , ", "bad: ',' is not expected there"),
        ("ul>li+li.x~li", "c"),
        ("html body div div p", "m&n"),
    ] {
        let got = ids(SAMPLE, selector);
        assert_eq!(got, want);
    }
}

#[test]
fn a_selector_that_cannot_be_used_says_why() {
    for (selector, why) in [
        ("p >", "it ends too early"),
        ("> p", "'>' is not expected there"),
        ("p,", "it ends too early"),
        ("p[", "a name is missing"),
        ("p[a='b]", "a quote is not closed"),
        ("p[a=b", "a ']' is missing"),
        ("p[a!b]", "an attribute test needs '='"),
        ("p:hover", "':hover' is not supported"),
        ("p::before", "a name is missing"),
        ("p:has(b)", "':has()' is not supported"),
        (":nth-child(x)", "'x' is not a number"),
        (":nth-child(2", "'2' is not a number"),
        (":not(a", "a ')' is missing"),
        ("a b!", "'!' is not expected there"),
        (":not(:not(:not(:not(:not(:not(a))))))", "its brackets are nested too deep"),
        ("#", "a name is missing"),
    ] {
        let got = ids(SAMPLE, selector);
        if why.starts_with("'2'") {
            assert!(got.starts_with("bad: "));
        } else {
            assert_eq!(got, format!("bad: {}", why));
        }
    }
    let long = "a ".repeat(65);
    assert_eq!(ids(SAMPLE, long), "bad: it has more than 64 parts");
    assert!(ids(SAMPLE, "a,".repeat(1001)).starts_with("bad: there are more than 1000"));
}

#[test]
fn many_selectors_at_once_find_what_each_finds_alone() {
    let many = format!("{}li.x,#nothing b,#k p", "#nothing,".repeat(200));
    assert_eq!(ids(SAMPLE, many), "b m&n");
}

#[test]
fn includetags_takes_the_chosen_elements_and_excludetags_drops_the_others() {
    let (md, html) = picked(SHOP, &[".prices", ".lead"], &[], true);
    assert_eq!(md, "Lead\n\n| Hobby | 16 |\n| --- | --- |");
    assert_eq!(html, "<p class=lead>Lead</p>\n<table class=prices><tr><td>Hobby</td><td>16</td></tr></table>");
    // In the order of the page, and each part once however often it is chosen.
    let (md, _) = picked(SHOP, &["p", "main > p", "b", "h1"], &[], true);
    assert_eq!(md, "# Shop\n\nLead\n\nEnd **now**\n\nLegal");
    let (md, html) = picked(SHOP, &[], &[".no", "h1", "table"], true);
    assert_eq!(md, "Lead\n\n- One\n\nEnd");
    assert_eq!(html, "<body><main><p class=lead>Lead</p><ul><li>One</li></ul><p>End </p></main></body>");
    // What is excluded stays out, also when it holds or is what is included.
    let (md, _) = picked(SHOP, &["li", "b"], &["ul", ".no"], true);
    assert_eq!(md, "");
    // Page furniture counts as content only when it is what was asked for.
    let (md, _) = picked(SHOP, &["footer"], &[], true);
    assert_eq!(md, "Legal");
    let (md, _) = picked(SHOP, &["body"], &[], true);
    assert!(!md.contains("Legal") && !md.contains("Home") && md.contains("Lead"));
    let (md, html) = picked(SHOP, &[], &["footer"], false);
    assert!(md.contains("Home") && !md.contains("Legal") && html.contains("<nav>") && !html.contains("footer"));
}

#[test]
fn html_keeps_the_pages_markup_and_makes_its_addresses_whole() {
    assert_eq!(
        clean("<main><p CLASS='a \"b\"' id=x>1 &amp; 2 &lt; 3<br>next<!-- gone --></main>", true),
        "<main><p CLASS='a \"b\"' id=x>1 &amp; 2 &lt; 3<br>next</p></main>"
    );
    assert_eq!(
        clean("<A class=c href=\"x?a=1&amp;b=2\" title='say \"hi\"' data-n>go</A>", true),
        "<a class=\"c\" href=\"https://e.com/d/x?a=1&amp;b=2\" title=\"say &quot;hi&quot;\" data-n=\"\">go</a>"
    );
    assert_eq!(
        clean("<a href='mailto:a@b.c'>m</a><a href='javascript:go()'>j</a><a name=n>n</a>", true),
        "<a href=\"mailto:a@b.c\">m</a><a href=\"javascript:go()\">j</a><a name=\"n\">n</a>"
    );
    assert_eq!(
        clean("<img src=tiny.gif data-src=/big.png alt=A><img srcset='s.png 100w, l.png 900w'>", true),
        "<img src=\"https://e.com/big.png\" data-src=\"/big.png\" alt=\"A\"><img srcset=\"s.png 100w, l.png 900w\" src=\"https://e.com/d/l.png\">"
    );
    assert_eq!(clean("<base href=/up/><a href=x>x</a>", true), "<a href=\"https://e.com/up/x\">x</a>");
}

#[test]
fn html_ends_elements_where_a_browser_would() {
    assert_eq!(
        clean("<main><p>a<p>b<table><td>c</table><b>d<div>e</b>f</div></main>", true),
        "<main><p>a</p><p>b</p><table><tr><td>c</td></tr></table><b>d<div>e</b>f</div></main>"
    );
    assert_eq!(clean("<p>a</div></p><p>b", true), "<p>a</p><p>b</p>");
}

#[test]
fn html_leaves_out_what_is_not_content() {
    let page = "<head><title>T</title><script>1</script></head><body><header>Top</header><main><header>Kept</header><svg><path d=''/></svg><p hidden>h</p><form><input name=q><select><option>o</select><button>Go</button></form><pre><button>in code</button></pre><script>2</script><style>s</style><noscript>n</noscript><template><p>t</p></template><iframe src=/v></iframe></main><div class=cookie>c</div><aside>s</aside></body>";
    assert_eq!(clean(page, true), "<body><main><header>Kept</header><pre><button>in code</button></pre><iframe src=/v></iframe></main></body>");
    let whole = clean(page, false);
    for kept in [
        "<header>Top</header>",
        "<path d=''/></svg>",
        "<p hidden>h</p>",
        "<input name=q>",
        "<option>o</option></select><button>Go</button>",
        "<div class=cookie>",
        "<aside>s</aside>",
    ] {
        assert!(whole.contains(kept));
    }
    for gone in ["<title", "<script", "<style", "<noscript", "<template"] {
        assert!(!whole.contains(gone));
    }
    assert_eq!(
        clean("<main><svg role=img><text>Sales</text></svg><a href=/><svg><text>i</text></svg>Home</a></main>", true),
        "<main><svg role=img><text>Sales</text></svg><a href=\"https://e.com/\">Home</a></main>"
    );
}

#[test]
fn html_of_a_page_that_is_all_markup_stays_within_bounds() {
    let deep = clean(format!("{}x", "<div>".repeat(50_000)), true);
    assert!(deep.len() < 1_000_000 && deep.contains("x"));
    let page = format!("<base href='https://e.com/{}/'>{}", "a".repeat(50_000), "<a href=x>y</a>".repeat(20_000));
    let c = convert(&page, "https://e.com/", &Conversion { html: true, links: LinkUse::List, ..Conversion::default() });
    assert!(c.cut && c.html.len() < 4_000_000 && c.markdown.len() < 4_000_000);
    let mut bytes: usize = 0;
    for l in c.links {
        bytes += l.len()
    }
    assert!(bytes < 4_000_000);
}

// ---- tree ----
#[test]
fn an_element_that_is_left_out_ends_where_a_browser_ends_it() {
    assert_eq!(read_md("<ul><li hidden>a<li>b</ul><p>rest"), "- b\n\nrest");
    assert_eq!(read_md("<ul><li class=\"ad\">a<li>b</ul><p>rest"), "- b\n\nrest");
    assert_eq!(read_md("<p style=\"display:none\">a<p>b</p><p>rest"), "b\n\nrest");
    assert_eq!(read_md("<table><tr><td class=\"side\">a<td>b</table><p>rest"), "b\n\nrest");
    assert_eq!(read_md("<p><a aria-hidden=\"true\"><a aria-hidden=\"true\">x</a></p><p>rest"), "rest");
    assert_eq!(read_md("<svg><title/></svg><p>rest"), "rest");
    assert_eq!(read_md("<dl><dt hidden>a<dt>b<dd hidden>c<dd>d</dl><p>rest"), "b\n\nd\n\nrest");
    assert_eq!(read_md("<div><p hidden>a<div>b</div></div><p>rest"), "b\n\nrest");
    assert_eq!(read_md("<div><span hidden>a</div><p>rest"), "rest");
    assert_eq!(read_md("<select><option>a<option>b</select><p>rest"), "rest");
}

#[test]
fn a_picture_that_is_never_closed_ends_at_the_first_element_that_belongs_in_no_picture() {
    assert_eq!(read_md("<svg><g><path d='M0'><symbol id=a><p>one</p><svg><circle></svg><p>two</p>"), "one\n\ntwo");
    assert_eq!(read_md("<div><svg><g></div><p>rest"), "rest");
    assert_eq!(read_md("<math><mi>x<div>one</div>"), "$x$\n\none");
    // What a picture says about itself is not the page's text, nor its title.
    let p = to_markdown("<title>T</title><svg><title>icon</title><desc>an icon</desc><text>drawn</text></svg><p>rest", "https://e.com/", true);
    assert_eq!(p.title, "T");
    assert_eq!(p.markdown, "rest");
}

#[test]
fn a_link_inside_a_link_ends_the_outer_one_and_nothing_after_it_is_lost() {
    let md = read_md("<p>one <a href='/a'>two <a href='/b'>three</a> four</a> five</p><p>rest</p>");
    assert_eq!(md, "one [two](https://e.com/a) [three](https://e.com/b) four five\n\nrest");
}

#[test]
fn a_stray_end_tag_ends_nothing_around_it() {
    assert!(read_md("<ul><li>a</div></p></span></li><li>b</li></ul><p>rest").contains("- b\n\nrest"));
    assert_eq!(read_md("<div hidden>a</section></b></td>b</div><p>rest"), "rest");
    assert_eq!(read_md("<p>a</li></td></table>b</p>"), "ab");
}

#[test]
fn bold_and_links_go_on_where_a_block_inside_them_ends() {
    assert_eq!(read_md("<div><b>one<p>two</b> three</p></div>"), "**one**\n\n**two** three");
    assert!(read_md("<b hidden><p>one</b>two</p><p>rest") == "rest" || read_md("<b hidden><p>one</b>two</p><p>rest") == "two\n\nrest");
}

// ---- links ----
#[test]
fn a_link_leads_to_http_https_mailto_or_tel_however_its_scheme_is_spelled() {
    for href in [
        "JavaScript:alert(1)",
        "java&#9;script:alert(1)",
        "java&#10;script:alert(1)",
        "&#1;javascript:alert(1)",
        "vbscript:x",
        "DATA:text/html,x",
        "blob:https://e.com/1",
        "file:///etc/passwd",
        "ftp://e.com/x",
    ] {
        let p = to_markdown(&format!("<main><p>a <a href='{}'>b</a> c</p></main>", href), "https://e.com/d/", true);
        assert_eq!(p.markdown, "a b c");
        assert_eq!(p.links.len(), 0);
    }
    assert_eq!(link_md("<a href='HTTPS://E.com/x'>b</a>"), "[b](https://e.com/x)");
    assert_eq!(link_md("<a href='mailto:a@b.com'>b</a>"), "[b](mailto:a@b.com)");
    assert_eq!(link_md("<a href='MAILTO:a@b.com'>b</a>"), "[b](mailto:a@b.com)");
    assert_eq!(link_md("<a href='tel:+1555'>b</a>"), "[b](tel:+1555)");
}

#[test]
fn links_to_follow_and_images_are_http_or_https_only() {
    let p = to_markdown("<main><p><a href='MAILTO:a@b.com'>a</a> <a href='tel:1'>b</a> <a href='/c'>c</a></p></main>", "https://e.com/", true);
    assert_eq!(p.links.len(), 1);
    assert_eq!(p.links[0], "https://e.com/c");
    for src in ["DATA:image/png;base64,AAA", "JavaScript:alert(1)", "vbscript:x", "blob:https://e.com/1", "tel:1"] {
        assert_eq!(link_md(format!("a <img src='{}' alt='b'> c", src)), "a c");
    }
}

#[test]
fn the_first_base_counts_and_one_that_is_not_http_or_https_changes_nothing() {
    let rest = "<main><a href='x'>a</a> <a href='#f'>b</a> <img src='i.png' alt='c'></main>";
    for href in ["JavaScript:alert(1)//", "DATA:text/html,x", "ftp://f.com/d/"] {
        assert_eq!(
            to_markdown(&format!("<base href='{}'>{}", href, rest), "https://e.com/d/", true).markdown,
            "[a](https://e.com/d/x) [b](https://e.com/d/#f) ![c](https://e.com/d/i.png)"
        );
    }
    let two = format!("<base target='_top'><base href='https://one.org/'><base href='https://two.org/'>{}", rest);
    assert_eq!(to_markdown(&two, "https://e.com/d/", true).markdown, "[a](https://one.org/x) [b](https://one.org/#f) ![c](https://one.org/i.png)");
}

#[test]
fn a_links_address_cannot_end_the_link_early() {
    assert_eq!(link_md("<a href='/x)[b](javascript:alert(1)'>a</a>"), "[a](https://e.com/x%29[b]%28javascript:alert%281%29)");
    assert_eq!(link_md("<img src='/x)[b](javascript:alert(1)' alt='a'>"), "![a](https://e.com/x%29[b]%28javascript:alert%281%29)");
    assert_eq!(link_md("<a href='/?q=`|\\'>a</a>"), "[a](https://e.com/?q=%60%7C%5C)");
    assert_eq!(link_md("<a href='mailto:a b<c>@d.com?subject=x)'>a</a>"), "[a](mailto:a%20b%3Cc%3E@d.com?subject=x%29)");
    let p = to_markdown("<main><a href='/wiki/A_(b)'>a</a></main>", "https://e.com/", true);
    assert_eq!(p.markdown, "[a](https://e.com/wiki/A_%28b%29)");
    assert_eq!(p.links[0], "https://e.com/wiki/A_(b)");
}

#[test]
fn a_links_text_cannot_end_the_link_early_or_make_it_an_image() {
    assert_eq!(link_md("<a href='/x'>a](javascript:alert(1)) [b</a>"), "[a\\]\\(javascript:alert(1)) \\[b](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>[a]<span>(javascript:1)</span></a>"), "[[a]\\(javascript:1)](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>[a&#93;&shy;(javascript:1)</a>"), "[[a]\\(javascript:1)](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>a\\<span>](b)</span></a>"), "[a\\\\\\]\\(b)](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>C:\\</a> b"), "[C:\\\\](https://e.com/x) b");
    let run = "\\".repeat(99);
    assert_eq!(link_md(format!("<a href='/x'>{}</a>", run)), format!("[{} ](https://e.com/x)", run));
    assert_eq!(link_md("<a href='/x'>a![</a>"), "[a!\\[](https://e.com/x)");
    assert_eq!(link_md("Wow!<a href='/x'>a</a>"), "Wow\\![a](https://e.com/x)");
    // Harmless brackets are left alone, and so is text whose link is dropped.
    assert_eq!(link_md("<a href='/x'>Talk [video]</a>"), "[Talk [video]](https://e.com/x)");
    for href in ["#", "javascript:x"] {
        assert_eq!(link_md(format!("x!<a href='{}'><i>[</i>2<i>]</i></a>", href)), "x![2]");
    }
}

#[test]
fn a_link_to_a_place_on_the_page_is_kept_with_the_whole_address() {
    // The page of issue 27.
    let notes = "<p>See <a href='#note7'>note seven</a> below.</p><p id='note7'>A separate note.</p>";
    assert_eq!(page_md(notes, "https://e.com/a", true), "See [note seven](https://e.com/a#note7) below.\n\nA separate note.");
    assert_eq!(page_md(notes, "https://e.com/a?b=c#old", true), "See [note seven](https://e.com/a?b=c#note7) below.\n\nA separate note.");
    assert_eq!(page_md(notes, "https://e.com/a_(b)", true), "See [note seven](https://e.com/a_%28b%29#note7) below.\n\nA separate note.");
    assert_eq!(
        link_md("text<sup><a href='#fn1' id='r1'>1</a></sup> <a href='#gone'>gone</a> <a href='/d/#x'>x</a>"),
        "text[1](https://e.com/d/#fn1) [gone](https://e.com/d/#gone) [x](https://e.com/d/#x)"
    );
    assert_eq!(link_md("<a href='#r1'>\u{21a9}</a>"), "[\u{21a9}](https://e.com/d/#r1)");
    assert_eq!(link_md("<a href='#/about'>a route</a>"), "[a route](https://e.com/d/#/about)");
}

#[test]
fn links_to_places_on_the_page_can_be_left_out() {
    for at in ["https://e.com/a", "https://e.com/a#old"] {
        assert_eq!(
            page_md("<p><a href='#n'>a</a> <a href='/a#n'>b</a> <a href='/a?x#n'>c</a> <a href='/b#n'>d</a></p>", at, false),
            "a b [c](https://e.com/a?x#n) [d](https://e.com/b#n)"
        );
    }
}

#[test]
fn a_link_to_a_place_on_the_page_that_leads_nowhere_keeps_only_its_text() {
    for href in ["#", "#!", "/d/#", " # "] {
        assert_eq!(link_md(format!("a <a href='{}'>b</a> c", href)), "a b c");
    }
    for sign in ["#", "\u{b6}", "\u{1f517}", ""] {
        assert_eq!(link_md(format!("a <a href='#n'>{}</a> c", sign)), "a c");
    }
    assert_eq!(link_md("a <a href='#main'>Skip to content</a> c"), "a c");
}

#[test]
fn a_heading_does_not_link_to_itself() {
    let own = [
        "<h2 id='a'><a href='#a'>T</a></h2>",
        "<h2><a href='#a' id='a'>T</a></h2>",
        "<h2><a name='a'></a><a href='#a'>T</a></h2>",
        "<h2><a href='#a'>T</a><span id='a'></span></h2>",
        "<section id='a'><h2><a href='#a'>T</a></h2></section>",
        "<div id='a'><div><h2><a href='#a'>T</a></h2></div></div>",
        "<a name='a'></a> <h2><a href='#a'>T</a></h2>",
        "<h2 id='&auml; b'><a href='#%C3%A4%20b'>T</a></h2>",
        "<h2 id='\u{e4}'><a href='#\u{e4}'>T</a></h2>",
    ];
    for html in own {
        assert_eq!(page_md(html, "https://e.com/d/", true), "## T");
    }
    let other = ["<h2 id='b'><a href='#a'>T</a></h2>", "<h2><a href='#a'>T</a></h2><p id='a'></p>", "<h2><a href='#a'>T</a><img id='A' alt=''></h2>"];
    for html in other {
        assert_eq!(page_md(html, "https://e.com/d/", true), "## [T](https://e.com/d/#a)");
    }
    assert_eq!(page_md("<section id='a'><p>x</p><h2>T <a href='#a'>up</a></h2></section>", "https://e.com/d/", true), "x\n\n## T [up](https://e.com/d/#a)");
}

#[test]
fn a_table_of_contents_at_the_top_of_a_page_is_no_menu() {
    let text = format!("<p>{}</p>", "Many words of text. ".repeat(40));
    let toc = "<ul><li><a href='#a'>One</a></li><li><a href='#b'>Two</a></li><li><a href='#c'>Three</a></li></ul>";
    assert!(page_md(format!("{}{}{}", toc, text, text), "https://e.com/d_(e)/", true).starts_with("- [One](https://e.com/d_%28e%29/#a)\n- [Two]"));
    assert!(page_md(format!("{}{}{}", toc, text, text), "https://e.com/d/", false).starts_with("- One\n- Two\n- Three\n\nMany words"));
    assert!(page_md(format!("{}{}{}", toc.replace("#", "/"), text, text), "https://e.com/d/", true).starts_with("Many words"));
}

#[test]
fn an_images_alt_text_cannot_end_the_image_early() {
    assert_eq!(link_md("<img src='/x' alt='a](javascript:1) [b'>"), "![a (javascript:1)  b](https://e.com/x)");
    assert_eq!(link_md("<img src='/x' alt='[a]&#13;&#13;b\\'>"), "![a   b\\\\](https://e.com/x)");
}

#[test]
fn named_references_cannot_spell_a_scheme_or_end_an_address_a_text_or_an_alt_early() {
    for href in [
        "javascript&colon;alert(1)",
        "java&Tab;script:alert(1)",
        "java&NewLine;script&colon;alert&lpar;1&rpar;",
        "&Tab;JavaScript&colon;alert(1)",
        "&nbsp;&NewLine;vbscript&colon;x",
        "data&colon;text/html,x",
        "&#106;avascript&colon;x",
    ] {
        let p = to_markdown(&format!("<main><p>a <a href='{}'>b</a> <img src='{}' alt='i'> c</p></main>", href, href), "https://e.com/d/", true);
        assert_eq!(p.markdown, "a b c");
        assert_eq!(p.links.len(), 0);
    }
    assert_eq!(link_md("<a href='/x&rpar;&lsqb;b&rsqb;&lpar;javascript&colon;alert(1)'>a</a>"), "[a](https://e.com/x%29[b]%28javascript:alert%281%29)");
    assert_eq!(link_md("<a href='/?q=&grave;&vert;&bsol;&lt;&gt;'>a</a>"), "[a](https://e.com/?q=%60%7C%5C%3C%3E)");
    assert_eq!(link_md("<a href='/x'>a&rsqb;&lpar;javascript&colon;alert(1)&rpar; &lsqb;b</a>"), "[a\\]\\(javascript:alert(1)) \\[b](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>[a&rbrack;&shy;&lpar;javascript:1)</a>"), "[[a]\\(javascript:1)](https://e.com/x)");
    assert_eq!(link_md("<a href='/x'>C:&bsol;</a> b"), "[C:\\\\](https://e.com/x) b");
    assert_eq!(link_md("Wow&excl;<a href='/x'>a</a>"), "Wow\\![a](https://e.com/x)");
    assert_eq!(link_md("<img src='/x' alt='a&rsqb;&lpar;javascript&colon;1&rpar;&NewLine;&lbrack;b&bsol;'>"), "![a (javascript:1)  b\\\\](https://e.com/x)");
}

// ---- head ----
#[test]
fn metadata_keeps_the_names_firecrawl_gives_and_every_other_meta_tag_under_its_own() {
    let m = meta(
        "<html lang=en-GB><head><title> A  &amp; B </title><meta name=description content='About it'><meta property='og:title' content='Open &quot;A&quot;'><meta property=og:image content=/i.png><meta name=robots content=all><meta itemprop=color content=red><meta property=article:published_time content=2026-01-02></head><p>x</p>",
    );
    assert_eq!(
        m,
        "{\"title\":\"A & B\",\"language\":\"en-GB\",\"ogTitle\":\"Open \\\"A\\\"\",\"ogImage\":\"/i.png\",\"publishedTime\":\"2026-01-02\",\"description\":\"About it\",\"og:title\":\"Open \\\"A\\\"\",\"og:image\":\"/i.png\",\"robots\":\"all\",\"color\":\"red\",\"article:published_time\":\"2026-01-02\"}"
    );
}

#[test]
fn a_meta_tag_that_comes_twice_becomes_a_list_and_a_title_stays_one() {
    let m = meta(
        "<title>T</title><meta name=title content=other><meta name=tag content=a><meta name=tag content=b><meta property=og:locale:alternate content=fr><meta name=description content=one><meta name=description content=two>",
    );
    assert!(m.contains("\"title\":\"T\""));
    assert!(m.contains("\"tag\":[\"a\",\"b\"]"));
    assert!(m.contains("\"ogLocaleAlternate\":[\"fr\"]"));
    assert!(m.contains("\"description\":\"one, two\""));
}

#[test]
fn a_page_without_a_title_or_description_takes_them_from_its_social_tags() {
    assert!(
        meta("<meta property=og:title content=O><meta name=twitter:title content=W><meta property=og:description content=D>").starts_with("{\"ogTitle\":\"O\"")
    );
    let m = meta("<meta name=twitter:title content=W><meta property=og:description content=D>");
    assert!(m.contains("\"title\":\"W\""));
    assert!(m.contains("\"description\":\"D\""));
    assert_eq!(meta("<p>x</p>"), "{}");
}

#[test]
fn a_meta_tag_cannot_pose_as_what_the_api_writes_itself() {
    let m = meta(
        "<meta name=statusCode content=1><meta name=url content=x><meta name=sourceURL content=x><meta name=headings content=x><meta name=jsonLd content=x>",
    );
    assert_eq!(m, "{}");
}

#[test]
fn links_in_the_head_give_the_icon_the_canonical_address_and_the_other_languages() {
    let m = meta(
        "<link rel='shortcut icon' href=/a.ico><link rel=icon href=/b.ico><link rel='CANONICAL' href=' https://e.com/x '><link rel=alternate hreflang=fr href=/fr><link rel=alternate type='application/rss+xml' title=Feed href=/feed>",
    );
    assert_eq!(
        m,
        "{\"favicon\":\"/b.ico\",\"canonicalUrl\":\"https://e.com/x\",\"alternates\":[{\"href\":\"https://e.com/fr\",\"hreflang\":\"fr\"},{\"href\":\"https://e.com/feed\",\"type\":\"application/rss+xml\",\"title\":\"Feed\"}]}"
    );
}

#[test]
fn the_canonical_address_is_a_whole_one_joined_to_the_pages_own() {
    for (href, want) in [
        ("../x?a=1&amp;b=2", "https://e.com/x?a=1&b=2"),
        ("//o.org/ü", "https://o.org/%C3%BC"),
        ("android-app://com.e/https/e.com/", "android-app://com.e/https/e.com/"),
    ] {
        assert_eq!(meta(format!("<base href='https://base.org/'><link rel=canonical href='{}'>", href)), format!("{{\"canonicalUrl\":\"{}\"}}", want));
    }
    assert_eq!(meta("<link rel=canonical href='JavaScript:x'><link rel=alternate href='https://['>"), "{}");
}

#[test]
fn a_tag_with_a_name_and_a_property_counts_as_both() {
    let m = meta(
        "<meta name=image property='og:image' content=a><meta property='og:image' content=b><meta name property='og:title' content=T><meta name='twitter:description' property='og:description' content=D>",
    );
    for part in [
        "\"ogImage\":\"a\"",
        "\"image\":\"a\"",
        "\"og:image\":\"b\"",
        "\"ogTitle\":\"T\"",
        "\"\":\"T\"",
        "\"ogDescription\":\"D\"",
        "\"twitter:description\":\"D\"",
    ] {
        assert!(m.contains(part));
    }
}

#[test]
fn the_attribute_where_a_name_belongs_wins_over_the_other() {
    let m = meta(
        "<meta name='og:url' content=n><meta property='og:url' content=p><meta property='dc.date' content=p><meta name='dc.date' content=n><meta name='og:video' content=v>",
    );
    for part in ["\"ogUrl\":\"p\"", "\"dcDate\":\"n\"", "\"ogVideo\":\"v\""] {
        assert!(m.contains(part));
    }
}

#[test]
fn the_author_is_the_best_of_the_tags_that_name_one() {
    assert!(meta("<meta property=article:author content='https://social.example/a'><meta property=author content=P>").contains("\"author\":\"P\""));
    assert!(meta("<meta property=og:author content=O><meta property=article:author content=A>").contains("\"author\":\"A\""));
    assert!(meta("<meta property=article:author content=A><meta name=author content=' N '>").contains("\"author\":\"N\""));
}

#[test]
fn headings_come_with_their_level_and_text_menus_and_hidden_ones_included() {
    let m = meta("<nav><h2>Menu</h2></nav><h1>One <b>two</b>\n three</h1><h3><a href=x title='a>b'>Four</a> &amp; five</h3><h2></h2>");
    assert_eq!(m, "{\"headings\":[{\"level\":2,\"text\":\"Menu\"},{\"level\":1,\"text\":\"One two three\"},{\"level\":3,\"text\":\"Four & five\"}]}");
}

#[test]
fn json_ld_is_passed_on_when_it_is_an_object_or_a_list_of_them_and_dropped_when_it_is_damaged() {
    assert_eq!(ld(" {\"@type\": \"Article\"} "), "{\"jsonLd\":[{\"@type\": \"Article\"}]}");
    assert_eq!(ld("[{\"a\":1},2,{\"b\":[]}]"), "{\"jsonLd\":[{\"a\":1},{\"b\":[]}]}");
    for bad in ["", "{", "{\"a\":1} x", "[1,2]", "3", "{'a':1}"] {
        assert_eq!(ld(bad), "{}");
    }
    assert_eq!(meta("<script type='application/json'>{\"a\":1}</script>"), "{}");
}

#[test]
fn the_links_format_lists_every_link_on_the_page_once() {
    assert_eq!(
        listed(
            "<nav><a href=/a>a</a></nav><a href='b?x=1&amp;y=2'>b</a><a href=/a>again</a><a href=mailto:a@b.c>m</a><a href=tel:1>t</a><a href=javascript:x>j</a><a href='#top'>top</a><a name=n>n</a><a href='/d/#part'>p</a>"
        ),
        ["https://e.com/a", "https://e.com/d/b?x=1&y=2", "mailto:a@b.c", "tel:1", "https://e.com/d/#part",]
    );
    assert_eq!(listed("<base href=https://o.org/x/><a href=y>y</a>"), ["https://o.org/x/y"]);
}

#[test]
fn a_code_block_says_its_language_when_the_page_does() {
    for html in [
        "<pre><code class='hljs language-rust'>x</code></pre>",
        "<pre class='lang-rust'>x</pre>",
        "<pre data-lang=Rust>x</pre>",
        "<div class='highlight-rust notranslate'><div class=highlight><pre>x</pre></div></div>",
        "<div class='highlight highlight-source-rust'><pre>x</pre></div>",
        "<pre class='brush:rust;'>x</pre>",
        "<pre>\n<code data-language=rust>x</code></pre>",
    ] {
        assert_eq!(fenced(html), "```rust\nx\n```");
    }
    for html in [
        "<pre>x</pre>",
        "<pre lang=en>x</pre>",
        "<pre class='language-none'>x</pre>",
        "<pre class='language-a`b'>x</pre>",
        "<p class=lang-rust>y</p><pre>x</pre>",
    ] {
        assert!(fenced(html).ends_with("```\nx\n```"));
    }
}

#[test]
fn lines_of_code_stay_as_they_are_and_a_fence_is_longer_than_any_inside() {
    assert_eq!(fenced("<pre>\n\n  a\n-\n|\n\n\n- b  \n\n</pre>"), "```\n  a\n-\n|\n\n\n- b\n```");
    assert_eq!(fenced("<pre>```js\nx\n```</pre>"), "````\n```js\nx\n```\n````");
    assert_eq!(fenced("<p>a</p><pre> \n </pre><p>b</p>"), "a\n\nb");
}

#[test]
fn script_string_splitting_does_not_close_script_tag() {
    let html = r#"<script>var s = "</script" + ">"; var h = "<p>Injected</p>";</script><main><p>Real</p></main>"#;
    assert_eq!(to_markdown(html, "https://e.com/", true).markdown, "Real");
}

#[test]
fn page_engine_edge_cases_emphasis_code_math_clean_jsonld_comments_and_selectors() {
    // 1. Angle-bracket escape does not corrupt emphasis markers inserted after `<`.
    assert_eq!(paragraph("x<b>:&lt;a</b>&gt;"), "x:\\<**a**>");
    // 2. Trailing backslash settled by `put_before` does not split nested closing emphasis.
    assert_eq!(paragraph("<del><b>a\\&#x3000;</b></del>"), "~~**a\\\\**~~\u{3000}");
    // 3. Code language label ignores element children and decodes entities.
    let code_elem = "<main><pre><span class='lang'><br></span><div>copy</div><code>let a = 1;</code></pre></main>";
    assert_eq!(to_markdown(code_elem, "https://e.com/", true).markdown, "```\nlet a = 1;\n```");
    // 4. MathML text nodes decode HTML entities and handle even backslash runs before $ and |.
    assert_eq!(main_md("<math><mi>&alpha;</mi><mo>&lt;</mo><mn>1</mn></math>"), "$α\\lt 1$");
    assert_eq!(main_md("<math alttext='a\\\\$b'></math>"), "$a\\\\\\$b$");
    // 5. clean.rs matches markdown.rs for role="main" and includeTags inside <main>.
    let role_main = "<body><div role='main'><div class='header'><h2>Part</h2></div><p>Text.</p></div></body>";
    let p_role = convert(role_main, "https://e.com/", &Conversion { main_only: true, html: true, ..Conversion::default() });
    assert!(p_role.markdown.contains("## Part") && p_role.html.contains("<h2>Part</h2>"), "html={}", p_role.html);
    let inc_main = "<main><div class='post'><header><h2>Title</h2></header><p>Body</p></div></main>";
    let p_inc =
        convert(inc_main, "https://e.com/", &Conversion { main_only: true, html: true, include: read_selectors(&[".post"]).unwrap(), ..Conversion::default() });
    assert!(p_inc.markdown.contains("## Title") && p_inc.html.contains("<h2>Title</h2>"), "html={}", p_inc.html);
    // 6. Uppercase JSON-LD script type is recognized.
    let ld = "<head><script type='application/LD+JSON'>{\"@type\":\"Article\",\"headline\":\"Hi\"}</script></head><main><p>x</p></main>";
    let p_ld = to_markdown(ld, "https://e.com/", true);
    assert!(p_ld.metadata.object().contains("jsonLd"), "{}", p_ld.metadata.object());
    // 7. Abrupt empty HTML5 comment `<!--->` closes immediately.
    assert_eq!(main_md("<!---><p>Hello</p>"), "Hello");
    // 8. Numeric refs &#160; / &#173; normalize like &nbsp; / &shy;.
    assert_eq!(main_md("a&#160;b soft&#173;ly"), "a b softly");
    // 9. includeTags skips <template> containers.
    let tmpl = "<main><template><p class='item'>Hidden</p></template><p class='item'>Real</p></main>";
    let p_tmpl = convert(tmpl, "https://e.com/", &Conversion { main_only: true, include: read_selectors(&[".item"]).unwrap(), ..Conversion::default() });
    assert_eq!(p_tmpl.markdown, "Real");
    // 10. Selector edge cases: escaped \0 is not wildcard, escaped quotes and uppercase S work, `2n 1` rejected.
    let t = read_page(b"<div title='a\"b'>x</div>", false);
    assert!(select(b"<div title='a\"b'>x</div>", &t, &sel(&["\\0"])).iter().all(|&m| !m));
    assert!(select(b"<div title='a\"b'>x</div>", &t, &sel(&["[title=\"a\\\"b\" S]"])).iter().any(|&m| m));
    assert!(read_selectors(&[":nth-child(2n 1)"]).is_err());
    // 11. Leading-whitespace hash links excluded in LinkUse::List; uppercase COOKIE-BANNER dropped.
    assert!(listed("<a href=' #top'>top</a>").is_empty());
    assert_eq!(main_md("<div class='COOKIE-BANNER'>Accept</div><p>Article</p>"), "Article");
}

/// Numbers that look random and are the same each time.
struct Dice(u64);

impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// Up to `max` of `parts`, one after another.
    fn some(&mut self, parts: &[&[u8]], max: usize) -> Vec<u8> {
        (0..self.below(max + 1)).flat_map(|_| parts[self.below(parts.len())].to_vec()).collect()
    }
}

#[test]
fn names_read_eight_bytes_at_once_are_those_read_one_by_one() {
    let mut dice = Dice(1);
    for _ in 0..200_000 {
        let h: Vec<u8> = (0..dice.below(24)).map(|_| if dice.below(4) == 0 { dice.below(256) as u8 } else { b"aZz-A_:9@[`{/ >"[dice.below(15)] }).collect();
        let s = dice.below(h.len() + 1);
        let e = s + h[s..].iter().take_while(|&&b| is_name_byte(b)).count();
        assert_eq!(tag_name(&h, s), (e, key_slowly(&h, s, e)), "{h:?} from {s}");
        let e = s + dice.below(h.len() - s + 1);
        assert_eq!(key(&h, s, e), key_slowly(&h, s, e), "{h:?} {s}..{e}");
    }
}

#[test]
fn a_word_is_found_in_any_case_and_at_any_place() {
    let mut dice = Dice(2);
    for _ in 0..50_000 {
        let h = dice.some(&[b"ookie", b"OokiE", b"onsent", b"none", b"NONE", b"o", b"n", b"N", b"e", b"ld+json", b"-", b"\x4f\xcf", b"O"], 12);
        for word in ["ookie", "onsent", "none", "hidden", "ld+json", "e"] {
            let there = h.to_ascii_lowercase().windows(word.len()).any(|w| w == word.as_bytes());
            assert_eq!(has_ci(&h, word.as_bytes()), there, "{word} in {:?}", String::from_utf8_lossy(&h));
        }
    }
}

#[test]
fn addresses_joined_by_copying_are_those_that_the_url_parser_gives() {
    let parts: [&[u8]; 30] = [
        b"../",
        b"../",
        b"../",
        b"..",
        b"./",
        b".",
        b"/",
        b"//",
        b"a",
        b"b-c",
        b"D",
        b"1",
        b"?q=1",
        b"#x",
        b"&",
        b"%2e",
        b"%2E",
        b"%20",
        b"%zz",
        b":",
        b"@",
        b"'",
        b"(",
        b"~",
        b"_",
        b"!",
        b"=",
        b"+",
        b"https://e.com",
        b"http://x.org/",
    ];
    let mut dice = Dice(3);
    for base in ["https://e.com/", "https://e.com/a/b/c", "https://e.com/a//b/", "https://e.com//", "http://e.com:81/a/b/?x=/y/#/z/", "https://u:p@e.com/a/b"] {
        let site = links::site_of(base);
        let at = url::Url::parse(base).unwrap();
        for _ in 0..30_000 {
            let raw = dice.some(&parts, 7);
            // Links to the root leave a login in the address behind.
            if raw.is_empty() || (base.contains('@') && !raw.starts_with(b"../")) {
                continue;
            }
            let mut out = vec![];
            let ok = links::push_abs(&mut out, &site, &raw, false);
            let raw = String::from_utf8(raw).unwrap();
            let want = at.join(&raw).ok().filter(|u| matches!(u.scheme(), "http" | "https")).map(String::from);
            assert_eq!(ok.then(|| String::from_utf8(out).unwrap()), want, "{raw} on {base}");
        }
    }
}

#[test]
fn a_large_page_is_read_like_a_small_one() {
    let page = |filler: usize| {
        let links: String = (0..50).map(|i| format!("<p>Text number {i} with a <a href='../p{i}?a=1&amp;b=2'>link to {i}</a>.</p>")).collect();
        format!(
            "<html lang=en><head><title>T</title><meta name=description content=D></head><body><main><h1>H</h1>{links}</main><!--{}--></body>",
            "x".repeat(filler)
        )
    };
    let (small, large) = (page(0), page(WORTH_A_THREAD));
    assert!(small.len() < WORTH_A_THREAD);
    let of = |html: &str| {
        let p = to_markdown(html, "https://e.com/a/b/c", true);
        (p.title, p.description, p.markdown, p.links, p.metadata.object())
    };
    assert_eq!(of(&small), of(&large));
    assert!(of(&large).3.len() == 50 && of(&large).3[7] == "https://e.com/a/p7?a=1&b=2");
}
