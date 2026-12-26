//! Texts the server holds and cannot read (its stored copy is damaged).
//!
//! The project's page asks for its lists with `?unreadable=mark`, so one such text is named
//! instead of failing the lot, and keeps the nodes here for as long as the page is open. What
//! follows from it:
//!
//! - **Never an empty text.** Such a node's text is not the blank the list carries. Opened, it
//!   is this device's stored copy, edited and synced as any other, or, with none, a line
//!   saying it cannot be read (`local_store::NotAttached::Unreadable`): nothing is seeded from
//!   the blank, so nothing made from it can be stored or sent.
//! - **This device puts it back if it holds it** ([`offer`]), open or not, unsent work or not.
//!   Open, its ordinary exchange does. Closed, its stored copy is sent if it is known to be a
//!   copy of the text that was lost (`local_store::may_put_back`). The server takes only a
//!   copy that stands by itself, and keeps the damaged bytes (`stored_body.rs` there).
//!
//! An older server fails the lists as it always did; a single text it cannot read says so in
//! the same words ([`says_so`]).

use std::cell::RefCell;
use std::collections::BTreeSet;

use rinch::prelude::Signal;

use crate::api::{ApiCallback, ApiError};
use plotweb_common::{Chapter, Listed, NotesResponse};

thread_local! {
    /// The open project's nodes whose text the server cannot read. App lifetime.
    static NODES: Signal<BTreeSet<String>> = rinch_core::reactive::unowned(|| Signal::new(BTreeSet::new()));
    /// What this page's device has put back, for the one notice that lists it.
    static PUT_BACK: RefCell<Vec<(String, How)>> = const { RefCell::new(Vec::new()) };
}

fn nodes() -> Signal<BTreeSet<String>> {
    NODES.with(|n| *n)
}

fn change(f: impl FnOnce(&mut BTreeSet<String>)) -> bool {
    let before = rinch_core::untracked(|| nodes().get());
    let mut after = before.clone();
    f(&mut after);
    let changed = after != before;
    if changed {
        nodes().set(after);
    }
    changed
}

/// Another project's page opens, or another account: nothing is known yet.
pub(crate) fn forget() {
    PUT_BACK.with(|p| p.borrow_mut().clear());
    change(BTreeSet::clear);
}

/// Whether the server cannot read node `id`'s text. Reactive.
pub(crate) fn is(id: &str) -> bool {
    nodes().with(|n| n.contains(id))
}

/// Whether a failed `GET` of one chapter or note says that its text cannot be read.
pub(crate) fn says_so(e: &ApiError) -> bool {
    e.message == plotweb_common::CHAPTER_UNREADABLE || e.message == plotweb_common::NOTE_UNREADABLE
}

/// The server could not read node `id`'s text just now.
pub(crate) fn mark(id: &str) {
    change(|n| {
        n.insert(id.to_string());
    });
}

/// The server gave node `id`'s text.
pub(crate) fn read(id: &str) {
    change(|n| {
        n.remove(id);
    });
}

/// `path` asking to be told of texts that cannot be read.
fn asking(path: &str) -> String {
    format!("{path}{}unreadable=mark", if path.contains('?') { '&' } else { '?' })
}

/// What a list says of the nodes in it: `(node, cannot be read)`.
fn listed(page: u64, said: Vec<(String, bool)>) {
    if !crate::open_page::is_current(page) {
        return;
    }
    change(|n| {
        for (id, unreadable) in said {
            if unreadable {
                n.insert(id);
            } else {
                n.remove(&id);
            }
        }
    });
    if let Some(book) = crate::local_book::open_book_id() {
        offer(&book);
    }
}

/// `GET path`, a list of chapters or sections, on behalf of the page now open.
pub(crate) fn get_chapters(path: &str, done: impl ApiCallback<Vec<Chapter>>) {
    let page = crate::open_page::current();
    crate::api::get::<Vec<Listed>>(&asking(path), move |r| {
        done(r.map(|list| {
            listed(page, list.iter().map(|l| (l.chapter.id.clone(), l.unreadable)).collect());
            list.into_iter().map(|l| l.chapter).collect()
        }))
    });
}

/// [`get_chapters`] for the notes.
pub(crate) fn get_notes(path: &str, done: impl ApiCallback<NotesResponse>) {
    let page = crate::open_page::current();
    crate::api::get::<NotesResponse>(&asking(path), move |r| {
        done(r.inspect(|list| {
            listed(page, list.notes.iter().map(|n| (n.id.clone(), list.unreadable.contains(&n.id))).collect());
        }))
    });
}

/// Send the server this device's copies of `book_id`'s texts it cannot read, where they may
/// take their place ([`crate::sync::offer_body`]). Asked again at every sweep, so a copy the
/// server had no use for yet is not forgotten.
pub(crate) fn offer(book_id: &str) {
    for node in rinch_core::untracked(|| nodes().get()) {
        if let Some(doc) = crate::local_book::named_body(book_id, &node) {
            crate::sync::offer_body(&doc, book_id);
        }
    }
}

/// How what was put back compares with what was lost, as the server says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    Whole,
    Older,
    Unknown,
}

/// The reply to a body's update: whether it took the place of a copy that could not be read.
fn how(reply: &[u8]) -> Option<How> {
    let reply: serde_json::Value = serde_json::from_slice(reply).ok()?;
    Some(match reply.get("restored")?.as_str()? {
        "whole" => How::Whole,
        "older" => How::Older,
        _ => How::Unknown,
    })
}

/// The server holds `doc_id` whole again: it took this device's update (`reply` is what it
/// answered), or gave us its copy (an empty one).
pub(crate) fn readable(doc_id: &str, reply: &[u8]) {
    let how = how(reply);
    let marked = !rinch_core::untracked(|| nodes().with(BTreeSet::is_empty));
    if how.is_none() && !marked {
        return;
    }
    let Some(book) = crate::local_book::open_book_id() else { return };
    let Some(node) = crate::local_book::node_of_body(doc_id) else { return };
    let title = crate::local_book::title_of_body(doc_id).unwrap_or_default();
    let changed = change(|n| {
        n.remove(&node);
    });
    if let Some(how) = how {
        let said = PUT_BACK.with(|p| {
            let mut p = p.borrow_mut();
            p.push((title, how));
            notice(&p)
        });
        crate::local_book::notice(said);
    }
    if changed || how.is_some() {
        crate::local_book::read_texts_again(&book);
    }
}

fn notice(put_back: &[(String, How)]) -> String {
    let named = |t: &String| if t.trim().is_empty() { "Untitled".to_string() } else { format!("\u{201c}{t}\u{201d}") };
    let names: Vec<String> = put_back.iter().map(|(t, _)| named(t)).collect();
    let mut said = format!(
        "The server\u{2019}s copy of {} could not be read, and has been put back from this device.",
        names.join(", ")
    );
    let behind: Vec<String> = put_back.iter().filter(|(_, h)| *h != How::Whole).map(|(t, _)| named(t)).collect();
    if !behind.is_empty() {
        said.push_str(&format!(
            " This device\u{2019}s copy of {} may be older than the one lost: if you wrote in it on \
             another device, open the project there too.",
            behind.join(", ")
        ));
    }
    said
}

/// Said where the text would be.
const TITLE: &str = "This text can\u{2019}t be read";
const EXPLAINED: &str = "The server\u{2019}s copy is damaged, and this device doesn\u{2019}t have one. \
     Open the project on a device where you wrote or read this text, and it will be put back from there.";
/// The save line's half.
const STATUS: &str = "Can\u{2019}t be read";

/// What stands where a node's text would be when there is none to show.
pub(crate) struct Missing {
    pub title: &'static str,
    pub explained: &'static str,
    /// The save line's.
    pub status: &'static str,
}

/// Why node `id` has no text here: the server cannot read it, or it could not be asked and
/// this device never opened it. Reactive.
pub(crate) fn missing(id: Option<&str>) -> Missing {
    if id.is_some_and(is) {
        return Missing { title: TITLE, explained: EXPLAINED, status: STATUS };
    }
    Missing {
        title: "This text isn\u{2019}t on this device",
        explained: "PlotWeb could not be reached, and this text has not been opened here before. \
                    It opens as soon as PlotWeb can be reached.",
        status: "Not on this device",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_asked_to_mark_whatever_else_it_is_asked() {
        assert_eq!(asking("/api/books/b/chapters"), "/api/books/b/chapters?unreadable=mark");
        assert_eq!(asking("/api/books/b/sections?manuscript=all"), "/api/books/b/sections?manuscript=all&unreadable=mark");
    }

    #[test]
    fn only_the_servers_own_words_say_a_text_cannot_be_read() {
        let e = |status, m: &str| ApiError { status, message: m.into() };
        assert!(says_so(&e(500, "this chapter could not be read")));
        assert!(says_so(&e(500, "this note could not be read")));
        assert!(!says_so(&e(500, "failed to list chapters")));
        assert!(!says_so(&e(0, "offline")));
        assert!(!says_so(&e(404, "chapter not found")));
    }

    #[test]
    fn an_older_servers_empty_reply_says_nothing_of_a_restore() {
        assert_eq!(how(b""), None);
        assert_eq!(how(b"{}"), None);
        assert_eq!(how(br#"{"restored":"whole"}"#), Some(How::Whole));
        assert_eq!(how(br#"{"restored":"older"}"#), Some(How::Older));
        assert_eq!(how(br#"{"restored":"something later"}"#), Some(How::Unknown));
    }

    #[test]
    fn the_notice_names_what_may_be_older() {
        let one = notice(&[("Harbour".into(), How::Whole)]);
        assert!(one.contains("\u{201c}Harbour\u{201d}") && !one.contains("older"), "{one}");
        let two = notice(&[("Harbour".into(), How::Whole), ("Tides".into(), How::Unknown)]);
        assert!(two.contains("copy of \u{201c}Harbour\u{201d}, \u{201c}Tides\u{201d}"), "{two}");
        assert!(two.contains("copy of \u{201c}Tides\u{201d} may be older"), "{two}");
    }

    #[test]
    fn marks_follow_the_latest_answer() {
        forget();
        mark("a");
        mark("b");
        read("a");
        assert!(!is("a") && is("b"));
        forget();
        assert!(!is("b"));
    }
}
