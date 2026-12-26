use super::*;
use serde_json::{json, Value};
use yrs::updates::decoder::Decode;
use yrs::{ReadTxn, StateVector, Transact, Update};

const MAX: usize = 1_000;

fn p(text: &str) -> Value {
    json!({ "type": "paragraph", "content": [{ "type": "text", "text": text }] })
}

fn marked(text: &str, mark: &str) -> Value {
    json!({ "type": "text", "text": text, "marks": [{ "type": mark }] })
}

fn plain(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn doc(blocks: Vec<Value>) -> String {
    json!({ "type": "doc", "content": blocks }).to_string()
}

fn note(blocks: Vec<Value>) -> Vec<u8> {
    crate::project_body(&doc(blocks), crate::BodyKind::Note).unwrap()
}

fn read(bytes: &[u8]) -> Value {
    serde_json::from_str(&crate::materialize_body(bytes).unwrap()).unwrap()
}

/// Every text-block's plain text.
fn lines(bytes: &[u8]) -> Vec<String> {
    let schema = plotweb_text::schema();
    let node = CollabSession::from_bytes(bytes).unwrap().projected_doc(&schema).unwrap();
    text_blocks(&node).iter().map(TextBlock::text).collect()
}

fn append_to(bytes: Option<&[u8]>, blocks: Vec<Value>) -> Result<NoteTextEdited, NoteTextRefusal> {
    edit_note_text(bytes, &NoteTextEdit::Append { blocks: doc(blocks) }, MAX)
}

fn swap(bytes: &[u8], quote: &str, with: &str) -> Result<NoteTextEdited, NoteTextRefusal> {
    edit_note_text(Some(bytes), &NoteTextEdit::Replace { quote: quote.into(), with: with.into() }, MAX)
}

/// Both sides' edits of one document, merged in either order.
fn merged(a: &[u8], b: &[u8]) -> Vec<u8> {
    let join = |first: &[u8], second: &[u8]| {
        let d = yrs::Doc::new();
        for bytes in [first, second] {
            d.transact_mut().apply_update(Update::decode_v1(bytes).unwrap()).unwrap();
        }
        let bytes = d.transact().encode_state_as_update_v1(&StateVector::default());
        bytes
    };
    let (ab, ba) = (join(a, b), join(b, a));
    assert_eq!(read(&ab), read(&ba), "the two orders converge");
    ab
}

#[test]
fn text_is_added_after_the_last_block_and_nothing_else_moves() {
    let list = json!({ "type": "bullet_list", "content": [
        { "type": "list_item", "content": [p("salt")] },
    ]});
    let before = note(vec![p("Twice a day."), list.clone()]);
    let after = append_to(Some(&before), vec![p("The spring tide is higher."), p("Ask Ada.")]).unwrap();
    let read = read(&after.bytes);
    assert_eq!(read["content"][0], self::read(&before)["content"][0]);
    assert_eq!(read["content"][1], self::read(&before)["content"][1]);
    assert_eq!(lines(&after.bytes), ["Twice a day.", "salt", "The spring tide is higher.", "Ask Ada."]);
}

/// The words beside what an agent writes stay in their presets.
#[test]
fn a_marked_note_keeps_its_presets() {
    let styled = json!({ "type": "paragraph", "content": [
        { "type": "text", "text": "Low", "marks": [{ "type": "pw_preset", "attrs": { "id": "letter" } }] },
        plain(" water at "),
        { "type": "text", "text": "noon", "marks": [{ "type": "pw_preset", "attrs": { "id": "log" } }] },
    ]});
    let before = note(vec![styled.clone(), p("Ask Ada.")]);
    let after = append_to(Some(&before), vec![p("Twice a day.")]).unwrap();
    assert_eq!(read(&after.bytes)["content"][0], styled);
    let after = swap(&after.bytes, "water at", "tide by").unwrap();
    let block = &read(&after.bytes)["content"][0]["content"];
    assert_eq!(block[0], styled["content"][0]);
    assert_eq!(block[2], styled["content"][2]);
    assert_eq!(lines(&after.bytes), ["Low tide by noon", "Ask Ada.", "Twice a day."]);
}

#[test]
fn an_empty_or_missing_note_takes_the_text_without_a_blank_line_above() {
    for stored in [None, Some(note(vec![json!({ "type": "paragraph" })]))] {
        let after = append_to(stored.as_deref(), vec![p("First words.")]).unwrap();
        assert_eq!(lines(&after.bytes), ["First words."]);
    }
}

#[test]
fn words_typed_into_an_empty_note_meanwhile_are_kept() {
    let base = note(vec![json!({ "type": "paragraph" })]);
    let agent = append_to(Some(&base), vec![p("From the agent.")]).unwrap().bytes;
    let author = crate::apply_content(&base, &doc(vec![p("Mine.")]), crate::BodyKind::Note).unwrap();
    let all = lines(&merged(&agent, &author)).join("\n");
    assert!(all.contains("Mine.") && all.contains("From the agent."), "{all}");
}

#[test]
fn a_second_identical_append_is_refused_also_after_more_was_written() {
    let base = note(vec![p("Twice a day.")]);
    let once = append_to(Some(&base), vec![p("Ask Ada."), p("And Bo.")]).unwrap().bytes;
    let more = append_to(Some(&once), vec![p("Something else.")]).unwrap().bytes;
    for held in [once, more] {
        assert_eq!(append_to(Some(&held), vec![p("Ask  Ada."), p("And Bo.")]), Err(NoteTextRefusal::AlreadyThere));
    }
}

#[test]
fn an_append_with_no_text_or_too_much_is_refused() {
    let base = note(vec![p("Twice a day.")]);
    assert_eq!(append_to(Some(&base), vec![p("  ")]), Err(NoteTextRefusal::Nothing));
    assert_eq!(append_to(Some(&base), vec![p(&"a".repeat(MAX))]), Err(NoteTextRefusal::TooLong(MAX)));
}

#[test]
fn a_passage_is_replaced_and_the_formatting_around_it_stays() {
    let base = note(vec![
        json!({ "type": "heading", "attrs": { "level": 2 }, "content": [plain("Harbour")] }),
        json!({ "type": "paragraph", "content": [
            plain("The tide turns "), marked("twice a day", "bold"), plain(" at the "), marked("old", "italic"), plain(" mole."),
        ]}),
        json!({ "type": "bullet_list", "content": [
            { "type": "list_item", "content": [p("salt")] },
            { "type": "list_item", "content": [p("rope and tar")] },
        ]}),
    ]);
    // Inside a mark: the new words take it.
    let one = swap(&base, "twice a day", "twice each day").unwrap();
    assert_eq!(one.paragraph.as_deref(), Some("The tide turns twice each day at the old mole."));
    let mut wanted = read(&base);
    wanted["content"][1]["content"][1]["text"] = json!("twice each day");
    assert_eq!(read(&one.bytes), wanted);
    // Across marks: only what differs is touched, so the italic word keeps its own.
    let two = swap(&base, "day at the old mole", "day by the old mole").unwrap();
    let mut wanted = read(&base);
    wanted["content"][1]["content"][2]["text"] = json!(" by the ");
    assert_eq!(read(&two.bytes), wanted);
    // In a list item.
    let three = swap(&base, "rope", "rope, twine").unwrap();
    let mut wanted = read(&base);
    wanted["content"][2]["content"][1]["content"][0]["content"][0]["text"] = json!("rope, twine and tar");
    assert_eq!(read(&three.bytes), wanted);
}

#[test]
fn a_passage_is_matched_over_whitespace_line_breaks_and_entities() {
    let base = note(vec![
        json!({ "type": "paragraph", "content": [plain("Ada  said"), { "type": "hard_break" }, plain("&ldquo;no&rdquo; &amp; left.")] }),
        p("Rest."),
    ]);
    let after = swap(&base, "said\n \u{201c}no\u{201d} & left", "said \u{201c}yes\u{201d} & left").unwrap();
    assert_eq!(after.paragraph.as_deref(), Some("Ada said \u{201c}yes\u{201d} & left."));
    // The line break and the entities either side were not rewritten.
    let content = &read(&after.bytes)["content"][0]["content"];
    assert_eq!(content[1]["type"], "hard_break");
    assert_eq!(content[2]["text"], "&ldquo;yes&rdquo; &amp; left.");
}

#[test]
fn a_passage_taken_out_leaves_one_space() {
    let base = note(vec![p("The old grey mole."), p("It is old.")]);
    assert_eq!(lines(&swap(&base, "grey", "").unwrap().bytes)[0], "The old mole.");
    assert_eq!(lines(&swap(&base, "The old", "").unwrap().bytes)[0], "grey mole.");
    assert_eq!(lines(&swap(&base, "is old.", "").unwrap().bytes)[1], "It");
}

#[test]
fn refusals_say_which_kind() {
    let image = json!({ "type": "image", "attrs": { "src": "/x.png" } });
    let base = note(vec![
        p("The tide turns. The tide waits."),
        json!({ "type": "paragraph", "content": [plain("Before"), image, plain("after.")] }),
    ]);
    assert_eq!(swap(&base, "the tide", "x"), Err(NoteTextRefusal::NotFound));
    assert_eq!(swap(&base, "The tide", "x"), Err(NoteTextRefusal::Ambiguous(2)));
    assert_eq!(swap(&base, "waits. Before", "x"), Err(NoteTextRefusal::AcrossParagraphs));
    assert_eq!(swap(&base, "Beforeafter", "x"), Err(NoteTextRefusal::NotFound));
    assert_eq!(swap(&base, "  ", "x"), Err(NoteTextRefusal::Nothing));
    assert_eq!(swap(&base, "turns", "turns"), Err(NoteTextRefusal::Nothing));
    assert_eq!(swap(&base, "turns", &"x".repeat(MAX)), Err(NoteTextRefusal::TooLong(MAX)));
    let one = note(vec![p("Twice a day.")]);
    assert_eq!(swap(&one, "Twice a day.", ""), Err(NoteTextRefusal::WholeText));
    assert_eq!(swap(&one, "Twice a day.", "Never."), Err(NoteTextRefusal::WholeText));
    assert!(matches!(
        edit_note_text(Some(b"junk"), &NoteTextEdit::Replace { quote: "a".into(), with: "b".into() }, MAX),
        Err(NoteTextRefusal::Failed(_))
    ));
}

#[test]
fn a_repeated_replacement_is_noticed() {
    let base = note(vec![p("Ada waits."), p("Rest.")]);
    let once = swap(&base, "waits", "sails").unwrap().bytes;
    assert_eq!(swap(&once, "waits", "sails"), Err(NoteTextRefusal::AlreadyThere));
    // The replacement holds the passage: it would double.
    let once = swap(&base, "Ada", "Captain Ada Reed").unwrap().bytes;
    assert_eq!(lines(&once)[0], "Captain Ada Reed waits.");
    assert_eq!(swap(&once, "Ada", "Captain Ada Reed"), Err(NoteTextRefusal::AlreadyThere));
}

#[test]
fn edits_made_at_once_all_stay() {
    let base = note(vec![p("The tide turns twice a day."), p("Rest.")]);
    // Typed one thing after another, as an editor records it.
    let mut author = base.clone();
    for blocks in [
        vec![p("At the mole: The tide turns twice a day."), p("Rest.")],
        vec![p("At the mole: The tide turns twice a day, Ada says."), p("Rest.")],
        vec![p("At the mole: The tide turns twice a day, Ada says."), p("Rest."), p("A new line.")],
    ] {
        author = crate::apply_content(&author, &doc(blocks), crate::BodyKind::Note).unwrap();
    }
    let agent = swap(&base, "twice a day", "twice each day").unwrap().bytes;
    let agent = append_to(Some(&agent), vec![p("Ask Bo.")]).unwrap().bytes;
    let mut all = lines(&merged(&author, &agent));
    assert_eq!(all[0], "At the mole: The tide turns twice each day, Ada says.");
    all[2..].sort();
    assert_eq!(all[1..], ["Rest.", "A new line.", "Ask Bo."]);
}

/// Every place a passage can begin and end, over marks, a line break and an image: the
/// text around it is never changed.
#[test]
fn whatever_the_passage_the_rest_stays() {
    let image = json!({ "type": "image", "attrs": { "src": "/x.png" } });
    let base = note(vec![
        json!({ "type": "paragraph", "content": [
            plain("ab "), marked("cd", "bold"), { "type": "hard_break" }, marked("ef  gh", "italic"), image, plain("ij&amp;k"),
        ]}),
        p("Q."),
    ]);
    let whole: Vec<char> = lines(&base)[0].chars().collect();
    let said: String = whole.iter().collect();
    assert_eq!(said, "ab cd ef ghij&k");
    for from in 0..whole.len() {
        for to in from + 1..=whole.len() {
            let quote: String = whole[from..to].iter().collect();
            if quote.trim() != quote || quote.contains("hi") {
                continue;
            }
            let put = "XYZ";
            let after = swap(&base, &quote, put).unwrap_or_else(|e| panic!("{quote:?}: {e:?}"));
            let wanted = format!("{}{put}{}", whole[..from].iter().collect::<String>(), whole[to..].iter().collect::<String>());
            assert_eq!(lines(&after.bytes), [wanted.as_str(), "Q."], "{quote:?}");
        }
    }
}

/// What the sync engine cannot carry is refused before anything is written, never dropped.
#[test]
fn a_task_list_is_refused_not_half_written() {
    let base = note(vec![p("Twice a day.")]);
    let schema = plotweb_text::schema();
    let tasks = rinch_editor_core::serialize::doc_from_markdown(&schema, "- [ ] ask Ada\n- [x] ask Bo").unwrap();
    let blocks = serde_json::to_string(&tasks.to_doc().unwrap()).unwrap();
    let got = edit_note_text(Some(&base), &NoteTextEdit::Append { blocks }, MAX);
    match got {
        Ok(done) => panic!("taken: {:?}", lines(&done.bytes)),
        Err(e) => assert!(matches!(e, NoteTextRefusal::Failed(_)), "{e:?}"),
    }
}
