use crate::decode_entities;
use pulldown_cmark::{Options, Parser, html};

/// Markdown features we enable for every renderer.
fn options() -> Options {
    let mut o = Options::empty();
    o.insert(Options::ENABLE_STRIKETHROUGH);
    o.insert(Options::ENABLE_SMART_PUNCTUATION);
    o
}

/// Decode stored HTML entities, parse the Markdown, and render an HTML body
/// fragment (no `<html>`/`<body>` wrapper). Shared by the EPUB renderer.
pub fn markdown_to_html_fragment(markdown: &str) -> String {
    let decoded = decode_entities(markdown);
    let parser = Parser::new_ext(&decoded, options());
    let mut out = String::new();
    html::push_html(&mut out, parser);
    apply_align_markers(&out)
}

/// Consume custom `{align:X}` block markers in rendered HTML. A marker leads a
/// block (e.g. `<p>{align:center}<br />Text</p>`); we move the alignment onto
/// the enclosing block as a `style="text-align: X;"` attribute (matching the
/// frontend) and drop the marker text plus its trailing `<br />`. Any marker we
/// can't relocate onto an element is at least stripped so no `{align:` literal
/// leaks into output.
fn apply_align_markers(html: &str) -> String {
    let mut out = html.to_string();
    for (marker, css) in [
        ("{align:center}", "center"),
        ("{align:right}", "right"),
        ("{align:justify}", "justify"),
    ] {
        // Relocate a marker that leads a <p>/<hN> block onto that block.
        for tag in ["p", "h1", "h2", "h3", "h4", "h5", "h6"] {
            let open = format!("<{}>", tag);
            // `<p>{align:center}<br />` and `<p>{align:center}`
            let with_br = format!("{}{}<br />", open, marker);
            let styled = format!("<{} style=\"text-align: {};\">", tag, css);
            out = out.replace(&with_br, &styled);
            let bare = format!("{}{}", open, marker);
            out = out.replace(&bare, &styled);
        }
        // Strip any remaining literal markers (e.g. standalone occurrences).
        out = out.replace(marker, "");
    }
    out
}

/// The elements HTML never closes. The reader's sanitiser lets `br`, `hr` and `img`
/// through; the rest can only come from HTML typed into a legacy Markdown body.
const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Close HTML's void elements (`<br>`, `<img src="a.png">`) as XML needs, and write
/// their attributes as XML reads them (a value quoted and present, no bare `&` or `<`):
/// an EPUB chapter is XHTML, and one element left open loses the reader all of it.
/// Nothing else changes, nor does a tag that is closed already, except that `<br />` and
/// `<hr />` lose their space. Applied on top of [`markdown_to_html_fragment`] (legacy)
/// or `node_to_html` (DocNode) output by `content_to_xhtml_fragment`.
pub fn coerce_void_elements_xhtml(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = match void_tag(rest) {
            Some((tag, len)) => {
                out.push_str(&tag);
                len
            }
            None => {
                out.push('<');
                1
            }
        };
        rest = &rest[len..];
    }
    out + rest
}

/// The void element's tag `html` starts with, as XHTML, and its length in `html`.
fn void_tag(html: &str) -> Option<(String, usize)> {
    let name_len = html[1..].find(|c: char| !c.is_ascii_alphabetic())?;
    let name = html[1..1 + name_len].to_ascii_lowercase();
    if !VOID_ELEMENTS.contains(&name.as_str()) {
        return None;
    }
    let mut rest = &html[1 + name_len..];
    if !rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>') {
        return None; // another element whose name only starts like one
    }
    let mut attributes = String::new();
    loop {
        let next = rest.trim_ascii_start();
        let space = &rest[..rest.len() - next.len()];
        let closed = next.starts_with("/>");
        if closed || next.starts_with('>') {
            let space = if closed && !attributes.is_empty() { space } else { "" };
            let len = html.len() - next.len() + if closed { 2 } else { 1 };
            return Some((format!("<{name}{attributes}{space}/>"), len));
        }
        if let Some(after) = next.strip_prefix('/') {
            rest = after; // a stray slash between attributes means nothing
            continue;
        }
        let key_len = next.find(|c: char| c.is_ascii_whitespace() || matches!(c, '=' | '/' | '>'))?;
        let (key, after) = next.split_at(key_len.max(1));
        let (quote, value) = match after.trim_ascii_start().strip_prefix('=') {
            None => {
                rest = after;
                ('"', key)
            }
            Some(value) => {
                let value = value.trim_ascii_start();
                let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''));
                let (value, after) = match quote {
                    Some(q) => value[1..].split_once(q)?,
                    None => value.split_at(value.find(|c: char| c.is_ascii_whitespace() || c == '>')?),
                };
                rest = after;
                (quote.unwrap_or('"'), value)
            }
        };
        let space = if space.is_empty() { " " } else { space };
        attributes.push_str(&format!("{space}{key}={quote}{}{quote}", xml_value(value, quote)));
    }
}

/// An attribute's value with what XML does not allow in one escaped.
fn xml_value(value: &str, quote: char) -> String {
    let mut out = String::with_capacity(value.len());
    for (at, c) in value.char_indices() {
        match c {
            '&' if !starts_with_xml_reference(&value[at..]) => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '"' if quote == '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Whether `text` starts with a reference XML knows: one of its five names, or a number.
fn starts_with_xml_reference(text: &str) -> bool {
    let Some((name, _)) = text[1..].split_once(';') else { return false };
    match name.strip_prefix('#') {
        Some(n) => match n.strip_prefix('x') {
            Some(hex) => !hex.is_empty() && hex.chars().all(|c| c.is_ascii_hexdigit()),
            None => !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()),
        },
        None => matches!(name, "amp" | "lt" | "gt" | "quot" | "apos"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_break_renders_as_hr_in_html_fragment() {
        let html = markdown_to_html_fragment("Para one.\n\n---\n\nPara two.");
        assert!(html.contains("<hr"), "html was: {html}");
    }

    #[test]
    fn scene_break_hr_is_self_closing_in_xhtml_fragment() {
        let html = coerce_void_elements_xhtml(&markdown_to_html_fragment(
            "Para one.\n\n---\n\nPara two.",
        ));
        assert!(html.contains("<hr/>"), "xhtml was: {html}");
        assert!(!html.contains("<hr>"), "xhtml was: {html}");
        assert!(!html.contains("<hr />"), "xhtml was: {html}");
    }

    #[test]
    fn every_void_element_is_closed_and_nothing_else_changes() {
        for (html, xhtml) in [
            // As it always was.
            ("a<br>b<br />c<br/><hr><hr />", "a<br/>b<br/>c<br/><hr/><hr/>"),
            ("<p>a &amp; b</p><img src=\"a.png\" alt=\"a\" />", "<p>a &amp; b</p><img src=\"a.png\" alt=\"a\" />"),
            ("<img src=\"a.png\"/>", "<img src=\"a.png\"/>"),
            // What the editor's images and raw HTML in old chapters come out as.
            ("<img src=\"a.png\">", "<img src=\"a.png\"/>"),
            ("<p><em><img src=\"a.png\" alt=\"1 > 0 \u{2014} <br>\"></em>x</p>", "<p><em><img src=\"a.png\" alt=\"1 > 0 \u{2014} &lt;br>\"/></em>x</p>"),
            ("<img alt='say \"a>b\"' src='/a.png'>", "<img alt='say \"a>b\"' src='/a.png'/>"),
            ("<IMG SRC=a.png hidden>", "<img SRC=\"a.png\" hidden=\"hidden\"/>"),
            ("<img src=\"/i?a=1&b=2&amp;c=&#51;&nbsp;\">", "<img src=\"/i?a=1&amp;b=2&amp;c=&#51;&amp;nbsp;\"/>"),
            ("<br class=\"x\"><wbr><input type=checkbox checked>", "<br class=\"x\"/><wbr/><input type=\"checkbox\" checked=\"checked\"/>"),
            // Not void elements, not tags, not finished.
            ("<image><brx><b>x</b> <", "<image><brx><b>x</b> <"),
            ("<img src=\"a", "<img src=\"a"),
            ("<img", "<img"),
        ] {
            assert_eq!(coerce_void_elements_xhtml(html), xhtml, "{html}");
            assert_eq!(coerce_void_elements_xhtml(xhtml), xhtml, "again: {html}");
        }
    }
}
