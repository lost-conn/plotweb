use super::*;

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// `"id:heading"` or `"id:heading<parent<grandparent"`.
fn flow(list: &[&str]) -> Vec<FlowSection> {
    list.iter()
        .map(|spec| {
            let mut parts = spec.split('<');
            let (id, heading) = parts.next().unwrap().split_once(':').unwrap();
            FlowSection {
                id: id.into(),
                ancestors: parts.map(NodeId::from).collect(),
                heading: heading.parse().unwrap(),
            }
        })
        .collect()
}

/// The pages as `"T0 p1"` / `"1 c1 s1 s2"`: a title page's `T`, the depth, the sections.
fn composed(list: &[&str], page_level: usize) -> Vec<String> {
    let sections = flow(list);
    compose(&sections, page_level)
        .into_iter()
        .map(|p| {
            let kind = if p.kind == PageKind::Title { "T" } else { "" };
            let ids: Vec<&str> =
                sections[p.sections.clone()].iter().map(|s| s.id.as_str()).collect();
            format!("{kind}{} {}", p.depth, ids.join(" "))
        })
        .collect()
}

#[test]
fn the_default_page_level_is_the_chapter() {
    let level = |l: &[&str]| default_page_level(&names(l));
    assert_eq!(level(&["Part", "Chapter", "Scene"]), 2);
    assert_eq!(level(&["Part", " chapter ", "Scene", "Beat"]), 2, "any case, stray spaces");
    assert_eq!(level(&["Chapter"]), 1);
    assert_eq!(level(&["Scene"]), 1, "the only level");
    assert_eq!(level(&["Act", "Scene"]), 1);
    assert_eq!(level(&["Act", "Sequence", "beat"]), 2);
    assert_eq!(level(&["Part", "Section"]), 2, "else the deepest");
    assert_eq!(level(&[]), 1);
}

#[test]
fn a_chosen_page_level_holds_while_the_stack_names_it() {
    let stack = names(&["Part", "Chapter", "Scene"]);
    assert_eq!(page_level(&stack, Some("Scene")), 3);
    assert_eq!(page_level(&stack, Some("Part")), 1);
    assert_eq!(page_level(&stack, Some("Act")), 2, "no longer in the stack");
    assert_eq!(page_level(&stack, None), 2);
}

#[test]
fn a_flat_manuscript_is_a_page_a_chapter() {
    let flat = ["c1:1", "c2:1", "c3:1"];
    assert_eq!(composed(&flat, 1), ["0 c1", "0 c2", "0 c3"]);
    assert!(is_plain(&compose(&flow(&flat), 1)));
    assert!(compose(&[], 1).is_empty());
}

#[test]
fn scenes_flow_into_their_chapter_and_parts_get_title_pages() {
    let list = [
        "p1:1", "c1:2<p1", "s1:3<c1<p1", "b1:4<s1<c1<p1", "s2:3<c1<p1", "c2:2<p1", "p2:1",
        "c3:2<p2",
    ];
    let pages = composed(&list, 2);
    assert_eq!(pages, ["T0 p1", "1 c1 s1 b1 s2", "1 c2", "T0 p2", "1 c3"]);
    assert!(!is_plain(&compose(&flow(&list), 2)));
    // The same tree, a page a part.
    assert_eq!(composed(&list, 1), ["0 p1 c1 s1 b1 s2 c2", "0 p2 c3"]);
}

#[test]
fn the_manuscripts_own_body_is_a_page_before_everything() {
    assert_eq!(composed(&["m:0", "p1:1", "c1:2<p1"], 2), ["0 m", "T0 p1", "1 c1"]);
}

#[test]
fn a_scene_directly_under_a_part_follows_the_parts_own_text() {
    assert_eq!(composed(&["p1:1", "s1:3<p1", "s2:3<p1", "c1:2<p1"], 2), ["T0 p1 s1 s2", "1 c1"]);
}

#[test]
fn a_scene_at_the_top_of_the_manuscript_is_its_own_page() {
    assert_eq!(composed(&["c1:2", "s1:3", "s2:3", "c2:2"], 2), ["0 c1", "0 s1", "0 s2", "0 c2"]);
    // An ancestor the reader is not given (excluded, past the limit) is no ancestor.
    assert_eq!(composed(&["s1:3<gone", "s2:3<gone"], 2), ["0 s1", "0 s2"]);
    assert_eq!(composed(&["c1:2", "b1:4<gone<c1"], 2), ["0 c1 b1"], "the nearest one present");
}

#[test]
fn a_chapter_in_a_chapter_starts_its_own_page() {
    assert_eq!(composed(&["c1:2", "s1:3<c1", "c2:2<c1", "s2:3<c2<c1"], 2), ["0 c1 s1", "0 c2 s2"]);
}

#[test]
fn what_follows_an_interruption_continues_on_one_new_page() {
    // c1 is cut short by the chapter nested in it: the rest of it goes on together.
    assert_eq!(
        composed(&["c1:2", "c2:2<c1", "s1:3<c1", "s2:3<c1", "c3:2"], 2),
        ["0 c1", "0 c2", "0 s1 s2", "0 c3"]
    );
    // A part's scenes after its chapters never join the last chapter.
    assert_eq!(
        composed(&["p1:1", "c1:2<p1", "s1:3<p1", "s2:3<p1", "c2:2<p1", "s3:3<p1"], 2),
        ["T0 p1", "1 c1", "1 s1 s2", "1 c2", "1 s3"]
    );
    // The scene whose beat was interrupted goes on with its beats; so does its chapter.
    assert_eq!(
        composed(&["c1:2", "s1:3<c1", "c2:2<s1<c1", "b1:4<s1<c1", "s2:3<c1"], 2),
        ["0 c1 s1", "0 c2", "0 b1 s2"]
    );
}

#[test]
fn a_part_inside_a_part_is_a_title_page_under_it() {
    assert_eq!(composed(&["v:1", "p:2<v", "c:3<p<v"], 3), ["T0 v", "T1 p", "2 c"]);
}

// ── Openings ─────────────────────────────────────────────────────────────────

fn edges(text: &str) -> TextEdges {
    TextEdges::of(text)
}

fn opened(flow: &[(&str, &str)], titles: bool) -> Vec<Opening> {
    openings(flow.iter().map(|(title, text)| (*title, edges(text))), titles)
}

use Opening::{Break, Plain, Title};

#[test]
fn a_break_stands_between_texts_only() {
    assert_eq!(opened(&[("C", "a"), ("A", "b"), ("B", "c")], false), [Plain, Break, Break]);
    // The chapter has no text of its own: its first scene opens the page.
    assert_eq!(opened(&[("C", ""), ("A", "b"), ("B", "c")], false), [Plain, Plain, Break]);
    // A scene without text leaves no mark, and the next one is still set off.
    assert_eq!(opened(&[("C", "a"), ("A", ""), ("B", "c")], false), [Plain, Plain, Break]);
    assert_eq!(opened(&[("C", "a"), ("A", "")], false), [Plain, Plain]);
    assert!(opened(&[], false).is_empty());
}

#[test]
fn a_rule_in_the_text_is_not_doubled() {
    assert_eq!(opened(&[("C", "a\n\n---"), ("A", "b")], false), [Plain, Plain]);
    assert_eq!(opened(&[("C", "a"), ("A", "***\n\nb")], false), [Plain, Plain]);
    assert_eq!(opened(&[("C", "a"), ("A", "b\n\n---\n\nc"), ("B", "d")], false), [Plain, Break, Break]);
    // A rule on its own is both ends of its text.
    assert_eq!(opened(&[("C", "a"), ("A", "---"), ("B", "c")], false), [Plain, Plain, Plain]);
}

#[test]
fn a_shown_title_takes_the_breaks_place() {
    assert_eq!(opened(&[("C", "a"), ("A", "b"), ("B", "")], true), [Plain, Title, Title]);
    // Nothing to show: a break, unless the text would stand right under a title.
    assert_eq!(opened(&[("C", "a"), ("  ", "b")], true), [Plain, Break]);
    assert_eq!(opened(&[("C", "a"), ("A", ""), ("", "b")], true), [Plain, Title, Plain]);
}

#[test]
fn edges_of_stored_documents() {
    let doc = |blocks: &str| edges(&format!(r#"{{"type":"doc","content":[{blocks}]}}"#));
    let para = |t: &str| {
        format!(r#"{{"type":"paragraph","content":[{{"type":"text","text":"{t}"}}]}}"#)
    };
    let rule = r#"{"type":"horizontal_rule"}"#;
    let blank = r#"{"type":"paragraph"}"#;
    let empty = TextEdges { empty: true, ..TextEdges::default() };

    assert_eq!(doc(""), empty);
    assert_eq!(doc(blank), empty);
    assert_eq!(doc(&para("  &nbsp; ")), empty);
    assert_eq!(doc(&para("text")), TextEdges::default());
    let both = TextEdges { empty: false, starts_with_rule: true, ends_with_rule: true };
    assert_eq!(doc(rule), both);
    // Blank paragraphs around a rule do not hide it.
    assert_eq!(doc(&format!("{blank},{rule},{},{rule},{blank}", para("x"))), both);
    assert!(!doc(r#"{"type":"paragraph","content":[{"type":"image","attrs":{"src":"x"}}]}"#).empty);
    assert!(!doc(r#"{"type":"embed"}"#).empty);
    assert_eq!(
        doc(r#"{"type":"blockquote","content":[{"type":"paragraph","content":[{"type":"hard_break"}]}]}"#),
        empty
    );
}

#[test]
fn edges_of_legacy_markdown() {
    let empty = TextEdges { empty: true, ..TextEdges::default() };
    for text in ["", " \n\n ", "&nbsp;", "{align:center}\n\n", "\u{200b}"] {
        assert_eq!(edges(text), empty, "{text:?}");
    }
    for text in ["---", "* * *", "___", "<hr>", "{align:center}\n***\n\n"] {
        assert!(edges(text).starts_with_rule && edges(text).ends_with_rule, "{text:?}");
        assert!(!edges(text).empty, "{text:?}");
    }
    for text in ["--", "-", "**bold**", "* item", "-*-", "{a brace", "— —"] {
        assert_eq!(edges(text), TextEdges::default(), "{text:?}");
    }
    let end = edges("a\n\n---\n");
    assert!(!end.starts_with_rule && end.ends_with_rule);
}
