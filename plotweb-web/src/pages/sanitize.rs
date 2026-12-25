//! What of a stored body may be put into the app's DOM (`set_inner_html`), one rule for
//! the web and the desktop.
//!
//! `markdown_to_html` copies author prose through verbatim, and legacy bodies can hold
//! pasted HTML. On the web that is script injection (`<img onerror=…>`); natively it is
//! the app's look, since rinch-dom loads a `<style>` it is handed into the app-wide
//! stylesheet.
//!
//! The policy is [`ALLOWED_TAGS`] and [`kept_attr`]; the two builds differ only in who
//! parses. An element that is not listed goes with everything in it, text included.
//! - **Web**: the browser parses into a detached `div`, which is walked in place.
//! - **Native**: html5ever parses the same way (`div.innerHTML`), and only what the policy
//!   keeps is written out again, escaped, for rinch-dom to read. Nothing of the input's
//!   own markup is passed on.

use plotweb_common::text_preset::{class, id_of_class};

/// Element names permitted in rendered prose: everything the editor writes
/// (`node_to_html` over its schema; a test holds the two together) and what legacy bodies
/// hold.
const ALLOWED_TAGS: &[&str] = &[
    "p", "h1", "h2", "h3", "h4", "h5", "h6", "ul", "ol", "li", "blockquote", "pre",
    "hr", "br", "strong", "b", "em", "i", "code", "s", "del", "u", "mark",
    "ins", "sub", "sup", "a", "img", "span", "div",
    // A parser puts a `tbody` round rows written without one.
    "table", "thead", "tbody", "tfoot", "tr", "th", "td",
];

/// Attributes kept as they are. `href` and `src` are checked, `style` is rewritten and a
/// `class` is kept only where it is a text preset's ([`kept_attr`]); every other attribute is
/// dropped, any other `class` and `id` among them (they would take on the app's own styles and
/// be found by its own lookups).
const PLAIN_ATTRS: &[&str] = &[
    "alt", "title", "width", "height", "start", "align", "lang", "dir",
    "colspan", "rowspan",
    // A link that opens elsewhere stays one that does.
    "target", "rel",
    // A task list, and an embed, as the editor writes them.
    "data-type", "data-checked", "data-pm-type",
];

/// The value an allowed element keeps for this attribute (both names lowercase), if any.
fn kept_attr(name: &str, value: &str) -> Option<String> {
    match name {
        "href" | "src" => safe_url(value).then(|| value.to_string()),
        "style" => kept_style(value),
        "class" => id_of_class(value).and_then(class),
        _ => PLAIN_ATTRS.contains(&name).then(|| value.to_string()),
    }
}

fn safe_url(url: &str) -> bool {
    // A browser skips leading blanks and controls, and tabs and line ends anywhere.
    let read: String = url
        .chars()
        .filter(|c| *c > ' ')
        .collect::<String>()
        .to_ascii_lowercase();
    !["javascript:", "vbscript:", "data:text/html"]
        .iter()
        .any(|scheme| read.starts_with(scheme))
}

/// A `style` cut down to what prose is styled with, alignment and the two colours, each
/// with a checked value and written out afresh. Anything more could lay the element over
/// the app or fetch something.
fn kept_style(style: &str) -> Option<String> {
    let (mut align, mut color, mut background) = (None, None, None);
    for declaration in style.split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match property.trim().to_ascii_lowercase().as_str() {
            "text-align" => {
                align = ["left", "center", "right", "justify"]
                    .into_iter()
                    .find(|a| value.eq_ignore_ascii_case(a))
                    .or(align);
            }
            "color" if safe_color(value) => color = Some(value),
            "background-color" if safe_color(value) => background = Some(value),
            _ => {}
        }
    }
    let kept: Vec<String> = [("text-align", align), ("color", color), ("background-color", background)]
        .into_iter()
        .filter_map(|(property, value)| value.map(|v| format!("{property}: {v}")))
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

/// A named, hex, `rgb()` or `hsl()` colour: the rule rinch's editor writes a colour by
/// (`is_safe_css_color`, which it does not export). No `url()`, no `var()`.
fn safe_color(value: &str) -> bool {
    if value.is_empty() || value.len() > 64 {
        return false;
    }
    if let Some(hex) = value.strip_prefix('#') {
        return matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|b| b.is_ascii_hexdigit());
    }
    match value.split_once('(') {
        Some((function, rest)) => {
            ["rgb", "rgba", "hsl", "hsla"]
                .iter()
                .any(|f| function.trim().eq_ignore_ascii_case(f))
                && rest.strip_suffix(')').is_some_and(|args| {
                    args.bytes()
                        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b',' | b'%' | b' ' | b'/'))
                })
        }
        None => value.bytes().all(|b| b.is_ascii_alphabetic()),
    }
}

/// Sanitize untrusted HTML produced from stored content before it is injected via
/// `set_inner_html`.
#[cfg(target_arch = "wasm32")]
pub fn sanitize_html(raw: &str) -> String {
    let doc = match crate::platform::window().and_then(|w| w.document()) {
        Some(d) => d,
        None => return String::new(),
    };
    let container = match doc.create_element("div") {
        Ok(el) => el,
        Err(_) => return String::new(),
    };
    // Setting innerHTML on a detached element parses but does NOT execute scripts; the
    // handlers are gone before anything an element loads can answer.
    container.set_inner_html(raw);
    sanitize_node(&container);
    container.inner_html()
}

/// Recursively sanitize the element children of `el` in place.
#[cfg(target_arch = "wasm32")]
fn sanitize_node(el: &web_sys::Element) {
    use wasm_bindgen::JsCast;

    // Collect element children first; we mutate the tree as we go. Use child_nodes()
    // (NodeList) + an ELEMENT_NODE filter to avoid needing the HtmlCollection
    // web-sys feature. Non-element nodes (text, comments) are left untouched.
    let child_nodes = el.child_nodes();
    let mut nodes: Vec<web_sys::Element> = Vec::new();
    for i in 0..child_nodes.length() {
        if let Some(node) = child_nodes.item(i) {
            if node.node_type() == web_sys::Node::ELEMENT_NODE {
                if let Ok(child_el) = node.dyn_into::<web_sys::Element>() {
                    nodes.push(child_el);
                }
            }
        }
    }

    for child in nodes {
        let tag = child.tag_name().to_lowercase();
        if !ALLOWED_TAGS.contains(&tag.as_str()) {
            child.remove();
            continue;
        }

        let attrs = child.get_attribute_names();
        for i in 0..attrs.length() {
            let Some(name) = attrs.get(i).as_string() else {
                continue;
            };
            let value = child.get_attribute(&name).unwrap_or_default();
            match kept_attr(&name, &value) {
                None => {
                    child.remove_attribute(&name).ok();
                }
                Some(kept) if kept != value => {
                    child.set_attribute(&name, &kept).ok();
                }
                Some(_) => {}
            }
        }

        sanitize_node(&child);
    }
}

/// Sanitize untrusted HTML produced from stored content before it is injected via
/// `set_inner_html`.
#[cfg(not(target_arch = "wasm32"))]
pub fn sanitize_html(raw: &str) -> String {
    native::sanitize(raw, |src| src.to_string())
}

/// [`sanitize_html`], its pictures under the address this platform fetches them from
/// (`crate::pictures`): for `set_inner_html` alone, never for a document.
pub fn html_to_show(raw: &str) -> String {
    #[cfg(target_arch = "wasm32")]
    return sanitize_html(raw);
    #[cfg(not(target_arch = "wasm32"))]
    native::sanitize(raw, crate::pictures::shown)
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use std::borrow::Cow;
    use std::cell::{Ref, RefCell};

    use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
    use html5ever::tendril::{StrTendril, TendrilSink};
    use html5ever::{Attribute, ParseOpts, QualName, local_name, ns, parse_fragment};

    use super::{ALLOWED_TAGS, kept_attr};

    /// Elements deeper than this lose their tags and keep their text: rinch walks a tree
    /// by recursion (a browser stops nesting at 512).
    const MAX_DEPTH: usize = 256;

    struct Node {
        /// An element's name; empty for every other node.
        name: QualName,
        attrs: Vec<Attribute>,
        text: Option<String>,
        parent: Option<usize>,
        children: Vec<usize>,
    }

    fn nameless() -> QualName {
        QualName::new(None, ns!(), local_name!(""))
    }

    /// The tree html5ever builds, as a list: a node is its place in it.
    struct Tree {
        nodes: RefCell<Vec<Node>>,
    }

    impl Tree {
        fn add(&self, name: QualName, attrs: Vec<Attribute>, text: Option<String>) -> usize {
            let mut nodes = self.nodes.borrow_mut();
            nodes.push(Node { name, attrs, text, parent: None, children: Vec::new() });
            nodes.len() - 1
        }

        fn detach(&self, child: usize) {
            let mut nodes = self.nodes.borrow_mut();
            if let Some(parent) = nodes[child].parent.take() {
                nodes[parent].children.retain(|&c| c != child);
            }
        }

        /// Puts `child` among `parent`'s children at `at` (the end with `None`), joining
        /// text to the text before it as the HTML standard does.
        fn insert(&self, parent: usize, at: Option<usize>, child: NodeOrText<usize>) {
            let child = match child {
                NodeOrText::AppendNode(node) => {
                    self.detach(node);
                    node
                }
                NodeOrText::AppendText(text) => {
                    let mut nodes = self.nodes.borrow_mut();
                    let at_end = at.unwrap_or(nodes[parent].children.len());
                    let before = at_end.checked_sub(1).map(|i| nodes[parent].children[i]);
                    if let Some(held) = before.and_then(|b| nodes[b].text.as_mut()) {
                        held.push_str(&text);
                        return;
                    }
                    drop(nodes);
                    self.add(nameless(), Vec::new(), Some(text.to_string()))
                }
            };
            let mut nodes = self.nodes.borrow_mut();
            let at = at.unwrap_or(nodes[parent].children.len());
            nodes[parent].children.insert(at, child);
            nodes[child].parent = Some(parent);
        }

        fn place_of(&self, node: usize) -> Option<(usize, usize)> {
            let nodes = self.nodes.borrow();
            let parent = nodes[node].parent?;
            let at = nodes[parent].children.iter().position(|&c| c == node)?;
            Some((parent, at))
        }
    }

    /// The document is node 0.
    impl TreeSink for Tree {
        type Handle = usize;
        type Output = Tree;
        type ElemName<'a> = Ref<'a, QualName>;

        fn finish(self) -> Tree {
            self
        }

        fn parse_error(&self, _: Cow<'static, str>) {}

        fn get_document(&self) -> usize {
            0
        }

        fn elem_name<'a>(&'a self, target: &'a usize) -> Ref<'a, QualName> {
            Ref::map(self.nodes.borrow(), |nodes| &nodes[*target].name)
        }

        fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> usize {
            let template = flags.template;
            let element = self.add(name, attrs, None);
            if template {
                // Its contents, at the next place (`get_template_contents`).
                self.add(nameless(), Vec::new(), None);
            }
            element
        }

        fn create_comment(&self, _: StrTendril) -> usize {
            self.add(nameless(), Vec::new(), None)
        }

        fn create_pi(&self, _: StrTendril, _: StrTendril) -> usize {
            self.add(nameless(), Vec::new(), None)
        }

        fn append(&self, parent: &usize, child: NodeOrText<usize>) {
            self.insert(*parent, None, child);
        }

        fn append_before_sibling(&self, sibling: &usize, child: NodeOrText<usize>) {
            if let NodeOrText::AppendNode(node) = child {
                self.detach(node);
            }
            if let Some((parent, at)) = self.place_of(*sibling) {
                self.insert(parent, Some(at), child);
            }
        }

        fn append_based_on_parent_node(&self, element: &usize, prev: &usize, child: NodeOrText<usize>) {
            if self.place_of(*element).is_some() {
                self.append_before_sibling(element, child);
            } else {
                self.append(prev, child);
            }
        }

        fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

        fn get_template_contents(&self, target: &usize) -> usize {
            target + 1
        }

        fn same_node(&self, x: &usize, y: &usize) -> bool {
            x == y
        }

        fn set_quirks_mode(&self, _: QuirksMode) {}

        fn add_attrs_if_missing(&self, target: &usize, attrs: Vec<Attribute>) {
            let mut nodes = self.nodes.borrow_mut();
            for attr in attrs {
                if !nodes[*target].attrs.iter().any(|a| a.name == attr.name) {
                    nodes[*target].attrs.push(attr);
                }
            }
        }

        fn remove_from_parent(&self, target: &usize) {
            self.detach(*target);
        }

        fn reparent_children(&self, node: &usize, new_parent: &usize) {
            let mut nodes = self.nodes.borrow_mut();
            let children = std::mem::take(&mut nodes[*node].children);
            for &child in &children {
                nodes[child].parent = Some(*new_parent);
            }
            nodes[*new_parent].children.extend(children);
        }
    }

    /// `picture` says the address an `<img>` gets for the one it has.
    pub fn sanitize(raw: &str, picture: impl Fn(&str) -> String) -> String {
        let tree = Tree { nodes: RefCell::new(Vec::new()) };
        tree.add(nameless(), Vec::new(), None);
        let context = QualName::new(None, ns!(html), local_name!("div"));
        let tree = parse_fragment(tree, ParseOpts::default(), context, Vec::new(), true).one(raw);
        write(&tree.nodes.into_inner(), picture)
    }

    /// What the policy keeps of the parsed fragment, as HTML.
    fn write(nodes: &[Node], picture: impl Fn(&str) -> String) -> String {
        enum Step<'a> {
            Node(usize, usize),
            Close(&'a str),
        }
        let mut out = String::new();
        // The fragment is the children of the root element the parser put in the document.
        let mut steps: Vec<Step> = nodes[0]
            .children
            .iter()
            .flat_map(|&root| &nodes[root].children)
            .rev()
            .map(|&c| Step::Node(c, 0))
            .collect();
        while let Some(step) = steps.pop() {
            let (node, depth) = match step {
                Step::Close(tag) => {
                    out.push_str("</");
                    out.push_str(tag);
                    out.push('>');
                    continue;
                }
                Step::Node(node, depth) => (&nodes[node], depth),
            };
            if let Some(text) = &node.text {
                escape(&mut out, text, false);
                continue;
            }
            let tag: &str = &node.name.local;
            if node.name.ns != ns!(html) || !ALLOWED_TAGS.contains(&tag) {
                continue;
            }
            if depth < MAX_DEPTH {
                out.push('<');
                out.push_str(tag);
                for attr in &node.attrs {
                    let name: &str = &attr.name.local;
                    if attr.name.ns != ns!() {
                        continue;
                    }
                    if let Some(mut value) = kept_attr(name, &attr.value) {
                        if tag == "img" && name == "src" {
                            value = picture(&value);
                        }
                        out.push(' ');
                        out.push_str(name);
                        out.push_str("=\"");
                        escape(&mut out, &value, true);
                        out.push('"');
                    }
                }
                out.push('>');
                if matches!(tag, "br" | "hr" | "img") {
                    continue;
                }
                steps.push(Step::Close(tag));
            }
            steps.extend(node.children.iter().rev().map(|&c| Step::Node(c, depth + 1)));
        }
        out
    }

    fn escape(out: &mut String, text: &str, in_attribute: bool) {
        for c in text.chars() {
            match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' if in_attribute => out.push_str("&quot;"),
                '\u{a0}' => out.push_str("&nbsp;"),
                c => out.push(c),
            }
        }
    }
}

/// The table of what comes in and what is shown. The native build runs it here; the web
/// build is the browser's parser under the same two rules.
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{html_to_show, sanitize_html};

    const CASES: &[(&str, &str)] = &[
        // Ordinary content comes through as it is.
        ("<p>One.</p><p>Two <em>three</em> <strong>four</strong>.</p>",
         "<p>One.</p><p>Two <em>three</em> <strong>four</strong>.</p>"),
        ("<h1>T</h1><ul><li>a</li></ul><ol start=\"3\"><li>b</li></ol><blockquote><p>q</p></blockquote><hr>",
         "<h1>T</h1><ul><li>a</li></ul><ol start=\"3\"><li>b</li></ol><blockquote><p>q</p></blockquote><hr>"),
        ("plain words, no markup", "plain words, no markup"),
        ("<p></p>", "<p></p>"),
        ("", ""),
        // Alignment, as both writers put it, and the older attribute.
        ("<p style=\"text-align: center;\">c</p>", "<p style=\"text-align: center\">c</p>"),
        ("<h2 style=\"text-align:right\">r</h2>", "<h2 style=\"text-align: right\">r</h2>"),
        ("<div align=\"center\">c</div>", "<div align=\"center\">c</div>"),
        ("<p style=\"position: fixed; top: 0; text-align: justify\">x</p>",
         "<p style=\"text-align: justify\">x</p>"),
        ("<p style=\"background: url(javascript:x)\">x</p>", "<p>x</p>"),
        // The editor's colours, and nothing that only looks like one.
        ("<span style=\"color:#c00\">r</span><mark style=\"background-color:rgb(1, 2, 3)\">m</mark>",
         "<span style=\"color: #c00\">r</span><mark style=\"background-color: rgb(1, 2, 3)\">m</mark>"),
        ("<p style=\"COLOR: Red; position: absolute; background-color: hsl(0 50% 50% / 0.5)\">x</p>",
         "<p style=\"color: Red; background-color: hsl(0 50% 50% / 0.5)\">x</p>"),
        ("<span style=\"color: var(--x); background-color: url(//x/a.png)\">x</span>", "<span>x</span>"),
        ("<span style=\"color: red !important; background: red; color: expression(1)\">x</span>", "<span>x</span>"),
        // A passage in a text preset, and no other class.
        ("<span class=\"pw-preset-ships-log\">a</span>", "<span class=\"pw-preset-ships-log\">a</span>"),
        ("<span class=\"pw-preset-a modal-overlay\">a</span><span class=\"pw-preset-\">b</span><span class=\"pw-preset-A.b\">c</span>",
         "<span>a</span><span>b</span><span>c</span>"),
        // Code, tables, task lists.
        ("<pre>let a = &lt;b&gt;;\n  two</pre>", "<pre>let a = &lt;b&gt;;\n  two</pre>"),
        ("<table><tr><th colspan=\"2\">h</th></tr><tr><td rowspan=\"2\" style=\"width: 9999px\">c</td></tr></table>",
         "<table><tbody><tr><th colspan=\"2\">h</th></tr><tr><td rowspan=\"2\">c</td></tr></tbody></table>"),
        ("<ul data-type=\"taskList\"><li data-type=\"taskItem\" data-checked=\"true\">done</li></ul>",
         "<ul data-type=\"taskList\"><li data-type=\"taskItem\" data-checked=\"true\">done</li></ul>"),
        // Images and links.
        ("<img src=\"/api/books/b/images/a.png\" alt=\"A &amp; B\" width=\"200\">",
         "<img src=\"/api/books/b/images/a.png\" alt=\"A &amp; B\" width=\"200\">"),
        ("<a href=\"https://example.com/?a=1&amp;b=2\" title='say \"hi\"'>l</a>",
         "<a href=\"https://example.com/?a=1&amp;b=2\" title=\"say &quot;hi&quot;\">l</a>"),
        ("<a href=\"javascript:alert(1)\">j</a>", "<a>j</a>"),
        ("<a href=\"  JaVaScRiPt:alert(1)\">j</a>", "<a>j</a>"),
        ("<a href=\"java&#9;script:alert(1)\">j</a>", "<a>j</a>"),
        ("<a href=\"&#106;avascript:alert(1)\">j</a>", "<a>j</a>"),
        ("<a href=\"vbscript:x\">v</a><img src=\"data:text/html,x\">", "<a>v</a><img>"),
        // Handlers and the app's own hooks.
        ("<img src=x onerror=alert(1)>", "<img src=\"x\">"),
        ("<p onclick=\"a()\" ONMOUSEOVER=b() class=\"modal-overlay\" id=\"reader-content\" data-nofocus>x</p>",
         "<p>x</p>"),
        // Style sheets, scripts and their like go with what they hold.
        ("<style>body{display:none}</style><p>x</p>", "<p>x</p>"),
        ("<p>a<STYLE TYPE=\"text/css\">*{color:red}</StYlE>b</p>", "<p>ab</p>"),
        ("<div><div><span><style>p{}</style>in</span></div></div>", "<div><div><span>in</span></div></div>"),
        ("<style>a<b {} </p> </style><p>after</p>", "<p>after</p>"),
        ("<p>before</p><style>never closed {}", "<p>before</p>"),
        ("<link rel=\"stylesheet\" href=\"x.css\"><p>x</p>", "<p>x</p>"),
        ("<meta charset=utf-8><base href=\"//x/\"><p>x</p>", "<p>x</p>"),
        ("<p>a<script>alert('</p>')</script>b</p>", "<p>ab</p>"),
        ("<svg><style>*{}</style><script>x</script></svg><p>x</p>", "<p>x</p>"),
        ("<math><style>*{}</style></math><p>x</p>", "<p>x</p>"),
        ("<template><style>*{}</style></template><p>x</p>", "<p>x</p>"),
        ("<noscript><style>*{}</style></noscript><p>x</p>", "<p>x</p>"),
        ("<iframe srcdoc=\"<style>\">t</iframe><p>x</p>", "<p>x</p>"),
        // Unknown elements go with their contents, as on the web.
        ("<p>a<custom-thing>gone</custom-thing>b</p>", "<p>ab</p>"),
        // Comments are nothing.
        ("<p>a<!-- <style>*{}</style> -->b</p>", "<p>ab</p>"),
        // Entities and text that only looks like markup.
        ("<p>Fish &amp; chips &lt;style&gt; &hellip; &rsquo;</p>",
         "<p>Fish &amp; chips &lt;style&gt; … ’</p>"),
        ("<p>I <3 this, a < b > c & d</p>", "<p>I &lt;3 this, a &lt; b &gt; c &amp; d</p>"),
        ("<p>a&nbsp;b</p>", "<p>a&nbsp;b</p>"),
        // Malformed markup loses no prose.
        ("</p>after a stray end tag", "<p></p>after a stray end tag"),
        ("<p>a</span> b</div> c</p><p>d</p>", "<p>a b c</p><p>d</p>"),
        ("<p><b><i>x</b> y</i></p>", "<p><b><i>x</i></b><i> y</i></p>"),
        ("<p>one<p>two", "<p>one</p><p>two</p>"),
        ("<P>Upper</P><BR/>", "<p>Upper</p><br>"),
        ("<p>cut <em", "<p>cut </p>"),
    ];

    #[test]
    fn only_what_is_shown_has_its_pictures_addressed_anew() {
        let stored = "<p><img src=\"/api/books/b/images/a.png\" alt=\"A\"><a href=\"/api/x\">x</a></p>";
        assert_eq!(sanitize_html(stored), stored);
        assert_eq!(html_to_show(stored), stored.replace("src=\"/api", "src=\"plotweb-server:/api"));
    }

    #[test]
    fn the_table() {
        for (input, shown) in CASES {
            assert_eq!(&sanitize_html(input), shown, "input: {input}");
        }
    }

    #[test]
    fn stored_markdown_and_editor_documents_are_not_blanked() {
        use crate::pages::editor_utils::content_to_display_html;
        let md = "# Title\n\n{align:center}\n*A* line with `code` and ~~struck~~ words.\n\n- one\n\n![a map](/api/books/b/images/m.png)";
        let shown = sanitize_html(&content_to_display_html(md));
        for part in ["<h1>Title</h1>", "text-align: center", "<em>A</em>", "<code>code</code>",
                     "<s>struck</s>", "<li>one</li>", "src=\"/api/books/b/images/m.png\""] {
            assert!(shown.contains(part), "{part} missing from {shown}");
        }
        let doc = r#"{"type":"doc","content":[{"type":"paragraph","attrs":{"text_align":"right"},"content":[{"type":"text","text":"Kept <style>"}]}]}"#;
        assert_eq!(
            sanitize_html(&content_to_display_html(doc)),
            "<p style=\"text-align: right\">Kept &lt;style&gt;</p>"
        );
    }

    /// Every node and mark of the editor's schema, written as readers are shown it, keeps
    /// every element, attribute, style and word through the sanitizer. A type added to
    /// the schema later fails here until it is in the document below.
    #[test]
    fn nothing_the_editor_writes_is_lost() {
        use std::collections::{BTreeMap, BTreeSet};

        use rinch_dom::html_parser::{ParsedNode, parse_html_string};
        use rinch_editor_core::serialize::{DocNode, node_to_html};
        use serde_json::{Value, json};

        let text = |s: &str| json!({"type": "text", "text": s});
        let marked = |s: &str, marks: Value| json!({"type": "text", "text": s, "marks": marks});
        let para = |s: &str| json!({"type": "paragraph", "content": [text(s)]});
        let cell = |kind: &str, attrs: Value, s: &str| {
            json!({"type": kind, "attrs": attrs, "content": [para(s)]})
        };
        let item = |s: &str| json!({"type": "list_item", "content": [para(s)]});
        let task = |checked: bool, s: &str| {
            json!({"type": "task_item", "attrs": {"checked": checked}, "content": [para(s)]})
        };
        let mark = |name: &str| json!([{"type": name}]);
        let doc = json!({"type": "doc", "content": [
            {"type": "heading", "attrs": {"level": 2, "text_align": "center"}, "content": [text("Head")]},
            {"type": "paragraph", "attrs": {"text_align": "justify", "indent": 2}, "content": [
                marked("bold", mark("bold")),
                marked("italic", mark("italic")),
                marked("under", mark("underline")),
                marked("struck", mark("strike")),
                marked("coded", mark("code")),
                marked("linked", json!([{"type": "link", "attrs": {
                    "href": "https://example.com/", "title": "T", "target": "_blank"}}])),
                marked("lit", json!([{"type": "highlight", "attrs": {"color": "#ffee00"}}])),
                marked("plain lit", mark("highlight")),
                marked("red", json!([{"type": "text_color", "attrs": {"color": "rgb(200, 0, 0)"}}])),
                marked("lettered", json!([{"type": "pw_preset", "attrs": {"id": "letter"}}])),
                marked("low", mark("subscript")),
                marked("high", mark("superscript")),
                {"type": "hard_break"},
                {"type": "image", "attrs": {
                    "src": "/api/books/b/images/a.png", "alt": "A", "title": "B", "width": 120}},
            ]},
            {"type": "blockquote", "content": [para("quoted")]},
            {"type": "code_block", "attrs": {"language": "rust"}, "content": [text("fn a() {}\n  <b>")]},
            {"type": "bullet_list", "content": [item("dot")]},
            {"type": "ordered_list", "attrs": {"start": 4}, "content": [item("fourth")]},
            {"type": "task_list", "content": [task(true, "done"), task(false, "open")]},
            {"type": "horizontal_rule"},
            {"type": "embed"},
            {"type": "table", "content": [
                {"type": "table_row", "content": [
                    cell("table_header_cell", json!({"colspan": 2}), "header")]},
                {"type": "table_row", "content": [
                    cell("table_cell", json!({"rowspan": 2}), "tall"),
                    cell("table_cell", json!({}), "beside")]},
                {"type": "table_row", "content": [cell("table_cell", json!({}), "under")]},
            ]},
        ]});

        fn used(node: &Value, nodes: &mut BTreeSet<String>, marks: &mut BTreeSet<String>) {
            nodes.insert(node["type"].as_str().unwrap().to_string());
            for mark in node["marks"].as_array().into_iter().flatten() {
                marks.insert(mark["type"].as_str().unwrap().to_string());
            }
            for child in node["content"].as_array().into_iter().flatten() {
                used(child, nodes, marks);
            }
        }
        let schema = plotweb_text::schema();
        let (mut nodes, mut marks) = (BTreeSet::new(), BTreeSet::new());
        used(&doc, &mut nodes, &mut marks);
        assert_eq!(nodes, schema.nodes.keys().cloned().collect(), "a node type not tried here");
        assert_eq!(marks, schema.marks.keys().cloned().collect(), "a mark type not tried here");

        // How many there are of each element, attribute, style declaration and text.
        fn count(nodes: &[ParsedNode], out: &mut BTreeMap<String, usize>) {
            for node in nodes {
                match node {
                    ParsedNode::Text(t) => *out.entry(format!("text {t}")).or_default() += 1,
                    ParsedNode::Element { tag, attrs, children } => {
                        // The one element a parser adds.
                        if tag != "tbody" {
                            *out.entry(format!("<{tag}>")).or_default() += 1;
                        }
                        for (name, value) in attrs {
                            let values: Vec<String> = match name.as_str() {
                                "style" => value.split(';').map(|d| d.replace(' ', "")).collect(),
                                _ => vec![value.clone()],
                            };
                            for v in values {
                                *out.entry(format!("<{tag} {name}={v}>")).or_default() += 1;
                            }
                        }
                        count(children, out);
                    }
                }
            }
        }
        let held = |html: &str| {
            let mut out = BTreeMap::new();
            count(&parse_html_string(html).unwrap_or_default(), &mut out);
            out
        };
        let doc: DocNode = serde_json::from_value(doc).unwrap();
        let written = node_to_html(&schema.node_from_doc(&doc).unwrap());
        for part in ["<pre>", "color:rgb(200, 0, 0)", "background-color:#ffee00", "colspan=\"2\"",
                     "rowspan=\"2\"", "class=\"pw-preset-letter\"", "data-checked=\"true\"", "start=\"4\"", "data-pm-type=\"embed\""] {
            assert!(written.contains(part), "the editor no longer writes {part}: {written}");
        }
        assert_eq!(held(&sanitize_html(&written)), held(&written), "from {written}");
    }

    #[test]
    fn what_it_writes_it_would_write_again() {
        for (input, _) in CASES {
            let once = sanitize_html(input);
            assert_eq!(sanitize_html(&once), once, "input: {input}");
        }
    }

    #[test]
    fn deep_nesting_keeps_the_text() {
        let deep = format!("{}deep{}", "<div>".repeat(20_000), "</div>".repeat(20_000));
        let shown = sanitize_html(&deep);
        assert!(shown.contains("deep"));
        assert!(shown.matches("<div>").count() <= 256);
    }

    /// The point of it, on the real native DOM's parser: what it reads holds no element
    /// that carries a style sheet.
    #[test]
    fn the_desktop_parser_finds_no_style_in_what_is_written() {
        use rinch_dom::html_parser::{ParsedNode, parse_html_string};
        fn tags(nodes: &[ParsedNode], out: &mut Vec<String>) {
            for node in nodes {
                if let ParsedNode::Element { tag, children, .. } = node {
                    out.push(tag.to_ascii_lowercase());
                    tags(children, out);
                }
            }
        }
        for (input, _) in CASES {
            let mut found = Vec::new();
            tags(&parse_html_string(&sanitize_html(input)).unwrap_or_default(), &mut found);
            assert!(!found.iter().any(|t| t == "style" || t == "link"), "input: {input}");
        }
    }
}
