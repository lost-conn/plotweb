//! What a beta reader has left on a manuscript, shown back to them: the sidebar with the
//! open page's comments, and the page with all of them (`/read/{token}/feedback`).
//!
//! The states, all in memory for as long as the reader is open:
//! - **The sidebar** ([`Side`]) is closed, or open with at most one comment current: the one
//!   whose underline was pressed, or whose place was asked for. It lists what was left on the
//!   sections of the page being read, so turning to another chapter changes the list and
//!   nothing else.
//! - **The page with everything** is where the route is, never a flag of ours. The text stays
//!   laid out under it, so coming back is coming back to the same screen.
//! - **A reply** ([`Replies`]) is typed, being sent, or not sent and saying why. It belongs to
//!   its comment, not to a field: it is there again wherever the comment is shown next, and
//!   only an answer from the server takes it away.
//! - **The list** ([`Fetched`]) is being fetched, here, or could not be had, which is said and
//!   never looks like having left nothing.
//!
//! `pages/reader.rs` owns the text, the marks in it and where the reader is.

use std::collections::{BTreeMap, BTreeSet};

use plotweb_common::feedback_place::{CHANGED, VisibleText};
use plotweb_common::{
    BetaFeedback, BetaFeedbackReply, CreateBetaReplyRequest, FeedbackPlaces, ReaderPage, markdown::decode_entities,
};
use rinch::prelude::*;
use rinch_core::reactive::unowned;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::api;
use crate::pages::quote_match::find_passage;
use crate::pages::reader::beta_error_text;
use crate::pages::reply_field::reply_field;

/// Up to this wide a window the sidebar is a sheet from the bottom (the same number is in
/// [`CSS`]): beside the text it would leave less than one page's width, so the text would be
/// cut into other screens and the reader would lose their place.
const SHEET_MAX: f32 = 960.0;

/// Whether the sidebar covers the text in a window this wide.
pub fn is_sheet(window: f32) -> bool {
    window <= SHEET_MAX
}

/// The sidebar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Side {
    pub open: bool,
    /// The comment the reader is looking at.
    pub current: Option<String>,
}

impl Side {
    pub fn toggle(&mut self) {
        *self = Side { open: !self.open, current: None };
    }

    /// An underline was pressed.
    pub fn show(&mut self, id: &str) {
        *self = Side { open: true, current: Some(id.to_string()) };
    }

    /// Another page of the book is being read: its comments are listed in the same sidebar.
    pub fn turned(&mut self) {
        self.current = None;
    }

    pub fn close(&mut self) {
        *self = Side::default();
    }
}

/// Replies being written, by the comment they answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Replies {
    typed: BTreeMap<String, String>,
    sending: BTreeSet<String>,
    refused: BTreeMap<String, String>,
}

impl Replies {
    pub fn text(&self, id: &str) -> String {
        self.typed.get(id).cloned().unwrap_or_default()
    }

    /// Whether any is being written.
    pub fn any(&self) -> bool {
        self.typed.values().any(|text| !text.trim().is_empty())
    }

    pub fn is_sending(&self, id: &str) -> bool {
        self.sending.contains(id)
    }

    /// Why the last one was not sent.
    pub fn why(&self, id: &str) -> Option<String> {
        self.refused.get(id).cloned()
    }

    /// Typed on while one is on its way, it is not that one any more: the field does not take
    /// it (`readonly`), and neither does this.
    pub fn type_in(&mut self, id: &str, text: String) {
        if !self.is_sending(id) {
            self.typed.insert(id.to_string(), text);
        }
    }

    /// What to send, once: nothing for an empty reply, or while one is on its way.
    pub fn send(&mut self, id: &str) -> Option<String> {
        let text = self.text(id).trim().to_string();
        if text.is_empty() || !self.sending.insert(id.to_string()) {
            return None;
        }
        self.refused.remove(id);
        Some(text)
    }

    pub fn sent(&mut self, id: &str) {
        self.sending.remove(id);
        self.typed.remove(id);
    }

    /// Not sent: what was written is still in the field.
    pub fn not_sent(&mut self, id: &str, why: String) {
        self.sending.remove(id);
        self.refused.insert(id.to_string(), why);
    }
}

/// Whether the reader's feedback is here.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Fetched {
    #[default]
    Asking,
    Here,
    Failed,
}

/// The words of a section as the reader sees them, from its HTML: a break where a block
/// starts or ends, nothing at a change of formatting.
pub fn words(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('>') else {
            rest = "";
            break;
        };
        let tag = rest[at + 1..at + end].trim_start_matches('/');
        let name = tag.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or_default();
        let inline = ["a", "b", "code", "del", "em", "i", "mark", "s", "span", "strong", "sub", "sup", "u"];
        if !inline.contains(&name.to_ascii_lowercase().as_str()) {
            out.push(' ');
        }
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    decode_entities(&out)
}

/// The comments left on the open page: section by section, in the order of the words they are
/// about, and what became of those. `all` is newest first; `sections` are the page's, with
/// their [`words`], and `places` what the server says of it.
pub fn on_page(all: &[BetaFeedback], sections: &[(String, VisibleText)], places: &FeedbackPlaces) -> Vec<(String, Place)> {
    let mut out = Vec::new();
    for (section, text) in sections {
        let mut here: Vec<_> = all
            .iter()
            .rev()
            .filter(|f| f.chapter_id == *section)
            .map(|f| (find_passage(text, &f.selected_text, &f.context_block, places.get(&f.id)), f))
            .collect();
        here.sort_by_key(|(found, _)| found.map_or(usize::MAX, |f| f.start));
        out.extend(here.into_iter().map(|(found, f)| {
            let place = match found {
                Some(found) if !found.changed => Place::InText,
                Some(_) => Place::Changed,
                None => Place::WordsGone,
            };
            (f.id.clone(), place)
        }));
    }
    out
}

/// A chapter's comments on the page with all of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// The page of the book, `None` for what was left on a chapter this link no longer shows.
    pub page: Option<String>,
    pub title: String,
    pub comments: Vec<String>,
}

/// Everything the reader left, by the pages of the book in reading order, each oldest first;
/// what is on no page comes last. `all` is newest first.
pub fn by_chapter(all: &[BetaFeedback], pages: &[ReaderPage]) -> Vec<Group> {
    fn left_on<'a>(all: &'a [BetaFeedback], section: &'a str) -> impl Iterator<Item = String> + 'a {
        all.iter().rev().filter(move |f| f.chapter_id == section).map(|f| f.id.clone())
    }
    let mut groups: Vec<Group> = pages
        .iter()
        .map(|p| Group {
            page: Some(p.id.clone()),
            title: p.title.clone(),
            comments: p.sections.iter().flat_map(|s| left_on(all, s)).collect(),
        })
        .collect();
    let shown = |section: &String| pages.iter().any(|p| p.sections.contains(section));
    groups.push(Group {
        page: None,
        title: "No longer in what you can read".to_string(),
        comments: all.iter().rev().filter(|f| !shown(&f.chapter_id)).map(|f| f.id.clone()).collect(),
    });
    groups.retain(|g| !g.comments.is_empty());
    groups
}

/// The reader's feedback and the replies being written to it. All `Copy` handles.
#[derive(Clone, Copy)]
pub struct Notes {
    pub token: Signal<String>,
    /// Newest first, as the server lists it. Never another reader's, nor the agent's.
    pub all: Signal<Vec<BetaFeedback>>,
    pub fetched: Signal<Fetched>,
    pub replies: Signal<Replies>,
    pub side: Signal<Side>,
}

impl Notes {
    pub fn new(token: Signal<String>) -> Self {
        Self {
            token,
            all: Signal::new(Vec::new()),
            fetched: Signal::new(Fetched::Asking),
            replies: Signal::new(Replies::default()),
            side: Signal::new(Side::default()),
        }
    }

    pub fn get(self, id: &str) -> Option<BetaFeedback> {
        self.all.with(|all| all.iter().find(|f| f.id == id).cloned())
    }

    /// Ask for the list. One that is here stays when it cannot be had again.
    pub fn fetch(self, then: impl Fn() + 'static) {
        if self.fetched.get() == Fetched::Failed {
            self.fetched.set(Fetched::Asking);
        }
        let url = format!("/api/beta/{}/feedback", self.token.get());
        // `unowned`: the answer is for the page, not for whatever asked.
        unowned(|| {
            api::get::<Vec<BetaFeedback>>(&url, move |result| {
                if !self.all.is_alive() {
                    return;
                }
                match result {
                    Ok(all) => {
                        self.all.set(all);
                        self.fetched.set(Fetched::Here);
                        then();
                    }
                    Err(_) if self.fetched.get() == Fetched::Asking => self.fetched.set(Fetched::Failed),
                    Err(_) => {}
                }
            })
        });
    }

    /// A reply, sent from here or heard of. The one sent is heard of too.
    pub fn add_reply(self, reply: BetaFeedbackReply) {
        self.all.update(|all| {
            if let Some(fb) = all.iter_mut().find(|f| f.id == reply.feedback_id)
                && !fb.replies.iter().any(|r| r.id == reply.id)
            {
                fb.replies.push(reply);
            }
        });
    }

    fn send(self, id: &str) {
        let mut content = None;
        self.replies.update(|r| content = r.send(id));
        let (Some(content), Some(fb)) = (content, self.get(id)) else { return };
        let url = format!("/api/beta/{}/feedback/{id}/replies", self.token.get());
        let req = CreateBetaReplyRequest { content: content.clone() };
        unowned(|| {
            api::post::<_, serde_json::Value>(&url, &req, move |result| {
                if !self.replies.is_alive() {
                    return;
                }
                match result {
                    Ok(made) => {
                        self.replies.update(|r| r.sent(&fb.id));
                        self.add_reply(BetaFeedbackReply {
                            id: made["id"].as_str().unwrap_or_default().to_string(),
                            feedback_id: fb.id,
                            author_type: "reader".to_string(),
                            author_name: fb.reader_name,
                            content,
                            created_at: String::new(),
                        });
                        // The author may have answered meanwhile.
                        self.fetch(|| {});
                    }
                    Err(e) => {
                        self.replies.update(|r| r.not_sent(&fb.id, not_done("Your reply was not sent.", &e)));
                        // It may be there all the same: then it is listed, over the field.
                        if e.is_unsure() {
                            self.fetch(|| {});
                        }
                    }
                }
            })
        });
    }
}

/// What was not done, and why.
pub fn not_done(what: &str, e: &api::ApiError) -> String {
    let why = beta_error_text(e);
    if why == e.message { e.after(what) } else { format!("{what} {why}") }
}

/// How a comment is listed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// It leads to its words.
    InText,
    /// They have been changed or cut since: it leads to what is there, or to where they were.
    Changed,
    /// They are not there, nor is it known where they were: it leads to its chapter.
    WordsGone,
    /// Its chapter is not in what the reader can open.
    Unreachable,
}

/// One comment: the words it is about, what the reader said, the replies and a field for
/// another. It reads its comment live, so nothing that happens to one takes the keyboard from
/// a field.
fn card(
    __scope: &mut RenderScope,
    notes: Notes,
    id: String,
    place: impl Fn() -> Place + Copy + 'static,
    go: impl Fn(String) + Copy + 'static,
) -> NodeHandle {
    let id = Signal::new(id);
    let fb = Memo::new(move || id.with(|id| notes.get(id)));
    let resolved = move || fb.get().is_some_and(|f| f.resolved);
    let quote = move || fb.get().map(|f| f.selected_text).filter(|q| !q.trim().is_empty());
    let replies = Memo::new(move || fb.get().map(|f| f.replies).unwrap_or_default());
    let class = move || {
        let current = id.with(|id| notes.side.with(|s| s.current.as_ref() == Some(id)));
        format!(
            "reader-fb-card{}{}",
            if current { " current" } else { "" },
            if resolved() { " resolved" } else { "" }
        )
    };
    let leads = move || place() != Place::Unreachable;
    let open = move || {
        if leads() {
            go(id.get());
        }
    };
    rsx! {
        div { class: {move || class()}, "data-feedback-id": id.get(),
            div {
                class: {move || if leads() { "reader-fb-said leads" } else { "reader-fb-said" }},
                role: {move || if leads() { "button" } else { "group" }},
                tabindex: {move || if leads() { "0" } else { "-1" }},
                title: {move || if leads() { "Show it in the text" } else { "" }},
                onclick: open,
                onkeydown: move |e: &KeyEventData| (e.key == "Enter" || e.is_space()) && { open(); true },
                if quote().is_some() {
                    div { class: "reader-fb-quote", {move || format!("\u{201c}{}\u{201d}", quote().unwrap_or_default())} }
                }
                div { class: "reader-fb-comment", {move || fb.get().map(|f| f.comment).unwrap_or_default()} }
            }
            if matches!(place(), Place::Changed | Place::WordsGone) {
                div { class: "reader-fb-aside", {CHANGED} }
            }
            if resolved() {
                div { class: "reader-fb-aside", "Resolved" }
            }
            if !replies.get().is_empty() {
                div { class: "reader-fb-replies",
                    for r in replies.get() {
                        div { key: r.id.clone(), class: "reader-fb-reply",
                            span { class: "reader-fb-author", {format!("{}: ", r.author_name)} }
                            {r.content.clone()}
                        }
                    }
                }
            }
            {answer(__scope, notes, id)}
        }
    }
}

fn answer(__scope: &mut RenderScope, notes: Notes, id: Signal<String>) -> NodeHandle {
    let sending = move || id.with(|id| notes.replies.with(|r| r.is_sending(id)));
    let why = move || id.with(|id| notes.replies.with(|r| r.why(id)));
    let field = reply_field(
        __scope,
        format!("reader-reply-{}", id.get()),
        move || id.with(|id| notes.replies.with(|r| r.text(id))),
        move |text| notes.replies.update(|r| r.type_in(&id.get(), text)),
        sending,
        move || notes.send(&id.get()),
    );
    rsx! {
        div { class: "reader-fb-answer",
            {field}
            if sending() {
                div { class: "reader-fb-aside", role: "status", "Sending\u{2026}" }
            }
            if why().is_some() {
                div { class: "reader-fb-failed", role: "alert", {move || why().unwrap_or_default()} }
            }
        }
    }
}

/// What stands where there are no comments to list.
fn none_here(
    __scope: &mut RenderScope,
    notes: Notes,
    none: &'static str,
    again: impl Fn() + Copy + 'static,
) -> NodeHandle {
    rsx! {
        div { class: "reader-fb-none",
            p { {move || match notes.fetched.get() {
                Fetched::Here => none,
                Fetched::Asking => "Loading\u{2026}",
                Fetched::Failed => "Your feedback is kept on the server, and could not be fetched.",
            }} }
            if notes.fetched.get() == Fetched::Failed {
                Button { size: "xs", variant: "light", onclick: move || again(), "Try again" }
            }
        }
    }
}

const NONE_HERE: &str = "You have left no feedback on this page. Select some words in the text to leave some.";
const NONE_AT_ALL: &str = "You have left no feedback yet. Select some words in the text to leave some.";
// The desktop app has no selection in the reader yet.
const NONE_HERE_DESKTOP: &str = "You have left no feedback on this page.";
const NONE_AT_ALL_DESKTOP: &str = "You have left no feedback yet.";

/// The open page's comments, beside the text (a sheet over it where there is no room).
/// `here`: [`on_page`].
pub fn sidebar(
    __scope: &mut RenderScope,
    notes: Notes,
    here: Memo<Vec<(String, Place)>>,
    go: impl Fn(String) + Copy + 'static,
    close: impl Fn() + Copy + 'static,
    again: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let ids = Memo::new(move || here.get().into_iter().map(|(id, _)| id).collect::<Vec<_>>());
    let none = if crate::platform::is_web() { NONE_HERE } else { NONE_HERE_DESKTOP };
    rsx! {
        Fragment {
            div { class: "reader-fb-backdrop", onclick: move || close() }
            aside { class: "reader-fb", aria-label: "Your feedback on this page",
                div { class: "reader-fb-head",
                    "Your feedback on this page"
                    ActionIcon {
                        variant: "subtle",
                        size: "sm",
                        aria_label: "Close",
                        onclick: move || close(),
                        {render_tabler_icon(__scope, TablerIcon::X, TablerIconStyle::Outline)}
                    }
                }
                div { class: "reader-fb-list",
                    if ids.get().is_empty() {
                        {none_here(__scope, notes, none, again)}
                    }
                    for id in ids.get() {
                        div { key: id.clone(),
                            {{
                                let of = Signal::new(id.clone());
                                let place = move || {
                                    of.with(|of| here.get().iter().find(|(id, _)| id == of).map_or(Place::InText, |h| h.1))
                                };
                                card(__scope, notes, id.clone(), place, go)
                            }}
                        }
                    }
                }
            }
        }
    }
}

/// Everything the reader left, chapter by chapter. `pages` are the book's.
pub fn everything(
    __scope: &mut RenderScope,
    notes: Notes,
    pages: Memo<Vec<ReaderPage>>,
    book: impl Fn() -> String + Copy + 'static,
    go: impl Fn(String) + Copy + 'static,
    back: impl Fn() + Copy + 'static,
    again: impl Fn() + Copy + 'static,
) -> NodeHandle {
    let groups = Memo::new(move || notes.all.with(|all| by_chapter(all, &pages.get())));
    let keys = Memo::new(move || groups.get().into_iter().map(|g| g.page).collect::<Vec<_>>());
    let none = if crate::platform::is_web() { NONE_AT_ALL } else { NONE_AT_ALL_DESKTOP };
    rsx! {
        div { class: "reader-all", id: "reader-all-feedback",
            div { class: "reader-all-bar",
                button { class: "reader-all-back", r#type: "button", onclick: move || back(), "\u{2190} Back to reading" }
            }
            div { class: "reader-all-scroll",
                div { class: "reader-all-column",
                    h1 { "Your feedback" }
                    div { class: "reader-all-book", {move || book()} }
                    if groups.get().is_empty() {
                        {none_here(__scope, notes, none, again)}
                    }
                    for page in keys.get() {
                        section { key: page.clone().unwrap_or_default(), class: "reader-all-chapter",
                            {chapter(__scope, notes, groups, page.clone(), go)}
                        }
                    }
                }
            }
        }
    }
}

fn chapter(
    __scope: &mut RenderScope,
    notes: Notes,
    groups: Memo<Vec<Group>>,
    page: Option<String>,
    go: impl Fn(String) + Copy + 'static,
) -> NodeHandle {
    let place = if page.is_some() { Place::InText } else { Place::Unreachable };
    let page = Signal::new(page);
    let group = Memo::new(move || page.with(|p| groups.get().into_iter().find(|g| g.page == *p)));
    let ids = Memo::new(move || group.get().map(|g| g.comments).unwrap_or_default());
    rsx! {
        Fragment {
            h2 { {move || group.get().map(|g| g.title).unwrap_or_default()} }
            if page.get().is_none() {
                p { class: "reader-all-gone",
                    "These were left on chapters this link does not show now. The author still has them."
                }
            }
            for id in ids.get() {
                div { key: id.clone(),
                    {card(__scope, notes, id.clone(), move || place, go)}
                }
            }
        }
    }
}

pub const CSS: &str = r#"
/* ── The reader's own feedback ────────────────────────────────────────────
   Beside the text on demand, never there unasked: closed, the text has the room. */
.reader-main { flex: 1; display: flex; min-height: 0; min-width: 0; }

.reader-fb-toggle {
    display: inline-flex;
    align-items: center;
    gap: 4px;
    min-height: 26px;
    padding: 0 6px;
    border: 0;
    border-radius: var(--pw-radius-sm);
    background: transparent;
    color: inherit;
    font: inherit;
    font-size: var(--pw-text-xs);
    cursor: pointer;
}
.reader-fb-toggle svg { width: 16px; height: 16px; }
.reader-fb-toggle:hover { background: var(--rinch-color-surface); }
.reader-fb-toggle.on { background: var(--rinch-color-surface); color: var(--rinch-color-teal-4); }
.reader-fb-toggle:focus-visible, .reader-contents-feedback:focus-visible,
.reader-all-back:focus-visible, .reader-fb-said.leads:focus-visible {
    outline: 2px solid var(--rinch-color-teal-4);
    outline-offset: 2px;
}

.reader-fb-backdrop { display: none; }
.reader-fb {
    width: 300px;
    height: 100%;
    flex: none;
    display: flex;
    flex-direction: column;
    overflow: hidden;
    background: var(--pw-color-deep);
    border-left: 1px solid var(--rinch-color-border);
}
.reader-fb-head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    flex: none;
    padding: var(--pw-space-xs) var(--pw-space-sm) var(--pw-space-xs) var(--pw-space-md);
    border-bottom: 1px solid var(--pw-hairline);
    font-size: var(--pw-text-sm);
}
.reader-fb-list { flex: 1; min-height: 0; overflow-y: auto; padding: var(--pw-space-xs); }

.reader-fb-card {
    margin-bottom: var(--pw-space-xs);
    padding: var(--pw-space-sm);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-surface);
    font-size: var(--pw-text-sm);
    line-height: 1.55;
}
.reader-fb-card.current { border-color: var(--rinch-color-teal-6); }
.reader-fb-card.resolved .reader-fb-said { opacity: 0.65; }
.reader-fb-said { border-radius: var(--pw-radius-sm); }
.reader-fb-said.leads { cursor: pointer; }
.reader-fb-said.leads:hover .reader-fb-quote { color: var(--rinch-color-text); }
.reader-fb-quote {
    margin-bottom: var(--pw-space-2xs);
    padding-left: var(--pw-space-xs);
    border-left: 2px solid var(--rinch-color-teal-7);
    color: var(--rinch-color-dimmed);
    font-size: var(--pw-text-xs);
    font-style: italic;
    overflow-wrap: anywhere;
}
.reader-fb-comment, .reader-fb-reply { overflow-wrap: anywhere; white-space: pre-wrap; }
.reader-fb-aside { margin-top: var(--pw-space-2xs); font-size: var(--pw-text-xs); color: var(--rinch-color-dimmed); }
.reader-fb-failed { margin-top: var(--pw-space-2xs); font-size: var(--pw-text-xs); color: var(--rinch-color-red-6); }
.reader-fb-replies {
    margin-top: var(--pw-space-xs);
    padding-top: var(--pw-space-2xs);
    border-top: 1px solid var(--pw-hairline);
    font-size: var(--pw-text-xs);
}
.reader-fb-reply { padding: 2px 0; }
.reader-fb-author { font-weight: 600; color: var(--rinch-color-teal-4); }
.reader-fb-answer { margin-top: var(--pw-space-xs); }
.reader-fb-answer .feedback-reply-input { display: flex; align-items: flex-end; gap: 4px; }
.reader-fb-answer textarea {
    flex: 1;
    min-width: 0;
    box-sizing: border-box;
    min-height: 32px;
    max-height: 160px;
    padding: 5px 8px;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-body);
    color: var(--rinch-color-text);
    font-size: var(--pw-text-xs);
    font-family: inherit;
    line-height: 1.5;
    resize: none;
    outline: none;
    overflow-y: auto;
}
.reader-fb-answer textarea:focus { border-color: var(--rinch-color-teal-7); }
.reader-fb-none { padding: var(--pw-space-sm); font-size: var(--pw-text-sm); color: var(--rinch-color-dimmed); }
.reader-fb-none p { margin: 0 0 var(--pw-space-sm); }

/* The colours of selected text, as the author's rail shows a quote; written out, because the
   desktop's renderer leaves out a keyframe's `var()`. */
@keyframes rd-mark-shown { 0%, 60% { background-color: #099268; color: #c3fae8; } }
.reader-content mark.rd-mark.shown { animation: rd-mark-shown 2s ease-out; }

/* Something that could not be done, said under the text. */
.reader-said { flex: none; padding: var(--pw-space-xs) var(--pw-space-lg); font-size: var(--pw-text-xs); color: var(--rinch-color-red-6); text-align: center; }

.reader-contents-feedback {
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
    flex: none;
    width: 100%;
    min-height: 40px;
    box-sizing: border-box;
    padding: var(--pw-space-xs) var(--pw-space-md);
    border: 0;
    border-bottom: 1px solid var(--pw-hairline);
    background: transparent;
    color: var(--rinch-color-text);
    font: inherit;
    font-size: var(--pw-text-sm);
    text-align: left;
    cursor: pointer;
}
.reader-contents-feedback svg { width: 16px; height: 16px; color: var(--rinch-color-dimmed); }
.reader-contents-feedback:hover { background: var(--rinch-color-surface); }
.reader-contents-feedback-n { margin-left: auto; color: var(--rinch-color-dimmed); font-variant-numeric: tabular-nums; }

/* Everything they left: a page of its own over the text, which stays laid out under it
   (hidden, so nothing in it can be reached) and is where it was on the way back. */
.reader-under { flex: 1; min-height: 0; display: flex; flex-direction: column; position: relative; }
.reader-under.covered { visibility: hidden; }
.reader-under.covered * { visibility: hidden !important; }
.reader-all {
    position: absolute;
    top: 0; right: 0; bottom: 0; left: 0;
    z-index: calc(var(--pw-z-sheet) + 1);
    display: flex;
    flex-direction: column;
    background: var(--rinch-color-body);
}
.reader-all-bar { flex: none; padding: var(--pw-space-xs) var(--pw-space-md); border-bottom: 1px solid var(--pw-hairline); }
.reader-all-back {
    min-height: 30px;
    padding: 0 var(--pw-space-xs);
    border: 0;
    border-radius: var(--pw-radius-sm);
    background: transparent;
    color: var(--rinch-color-text);
    font: inherit;
    font-size: var(--pw-text-sm);
    cursor: pointer;
}
.reader-all-back:hover { background: var(--rinch-color-surface); }
.reader-all-scroll { flex: 1; min-height: 0; overflow-y: auto; }
.reader-all-column { box-sizing: border-box; width: 100%; max-width: 640px; margin: 0 auto; padding: var(--pw-space-xl) var(--pw-space-md) var(--pw-space-2xl); }
.reader-all-column h1 { margin: 0; font-family: var(--pw-font-display); font-size: 1.8em; font-weight: 400; line-height: 1.2; }
.reader-all-column h2 { margin: 0 0 var(--pw-space-sm); font-family: var(--pw-font-display); font-size: 1.25em; font-weight: 400; line-height: 1.3; overflow-wrap: anywhere; }
.reader-all-book { margin-top: var(--pw-space-2xs); font-size: var(--pw-text-xs); color: var(--rinch-color-dimmed); }
.reader-all-chapter { margin-top: var(--pw-space-xl); }
.reader-all-gone { margin: 0 0 var(--pw-space-sm); font-size: var(--pw-text-xs); color: var(--rinch-color-dimmed); }
.reader-all .reader-fb-none { padding: var(--pw-space-xl) 0; }

@media (max-width: 960px) {
    .reader-fb {
        position: fixed;
        left: 0; right: 0; bottom: 0;
        width: 100%;
        height: 60vh;
        z-index: var(--pw-z-sheet);
        border-left: 0;
        border-top: 1px solid var(--rinch-color-border);
        border-radius: var(--pw-radius-lg) var(--pw-radius-lg) 0 0;
    }
    .reader-fb-backdrop {
        display: block;
        position: fixed;
        top: 0; right: 0; bottom: 0; left: 0;
        background: rgba(0, 0, 0, 0.3);
        z-index: calc(var(--pw-z-sheet) - 1);
    }
}
/* Fingers; and a field under 16px is zoomed into on an iPhone. */
@media (max-width: 768px) {
    .reader-fb-toggle, .reader-all-back { min-width: 44px; min-height: 44px; justify-content: center; }
    .reader-contents-feedback { min-height: 48px; }
    .reader-fb-answer textarea { font-size: 16px; min-height: 40px; }
    .reader-fb .rinch-action-icon, .reader-all .rinch-action-icon { min-width: 40px; min-height: 40px; }
}
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use plotweb_common::tree::PageKind;

    fn left(id: &str, section: &str, quote: &str) -> BetaFeedback {
        BetaFeedback {
            id: id.into(),
            link_id: "l".into(),
            chapter_id: section.into(),
            selected_text: quote.into(),
            context_block: String::new(),
            comment: "c".into(),
            reader_name: "R".into(),
            resolved: false,
            created_at: String::new(),
            replies: Vec::new(),
            source: "reader".into(),
            anchor: None,
        }
    }

    fn page(id: &str, sections: &[&str]) -> ReaderPage {
        ReaderPage {
            id: id.into(),
            title: id.to_uppercase(),
            kind: PageKind::Text,
            depth: 0,
            sections: sections.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn the_sidebar_stays_as_it_is_when_the_chapter_turns() {
        let mut side = Side::default();
        side.turned();
        assert!(!side.open, "turning a page opens nothing");
        side.show("a");
        assert_eq!(side, Side { open: true, current: Some("a".into()) });
        side.turned();
        assert_eq!(side, Side { open: true, current: None });
        side.show("b");
        side.close();
        assert_eq!(side, Side::default());
        side.toggle();
        assert_eq!(side, Side { open: true, current: None });
    }

    #[test]
    fn a_reply_is_sent_once_and_never_lost() {
        let mut r = Replies::default();
        assert_eq!(r.send("a"), None, "nothing typed");
        r.type_in("a", " \n ".into());
        assert_eq!(r.send("a"), None, "nothing but blanks");
        r.type_in("a", "\n one\n\ntwo \n".into());
        r.type_in("b", "another".into());
        assert_eq!(r.send("a").as_deref(), Some("one\n\ntwo"));
        assert_eq!(r.send("a"), None, "already on its way");
        r.type_in("a", "typed over it".into());
        assert_eq!(r.text("a"), "\n one\n\ntwo \n");
        r.not_sent("a", "offline".into());
        assert_eq!((r.text("a").as_str(), r.why("a").as_deref()), ("\n one\n\ntwo \n", Some("offline")));
        // Asked again: the reason goes, and so does the text once it is there.
        assert!(r.send("a").is_some());
        assert_eq!(r.why("a"), None);
        r.sent("a");
        assert_eq!((r.text("a"), r.is_sending("a")), (String::new(), false));
        assert_eq!(r.text("b"), "another");
    }

    #[test]
    fn words_run_on_through_formatting_and_stop_at_blocks() {
        assert_eq!(words("<p>sil<em>ver</em> &amp; gold</p><p>next</p>").trim(), "silver & gold  next");
        assert_eq!(words("no tags"), "no tags");
        assert_eq!(words("cut <off"), "cut ");
    }

    #[test]
    fn a_page_lists_its_sections_comments_where_their_words_stand() {
        // Newest first, as the server sends them.
        let all =
            [left("late", "s2", "gulls"), left("gone", "s1", "cut words"), left("else", "s9", "x"), left("b", "s1", "road"), left("a", "s1", "salt")];
        let text = |of: &str| VisibleText::of(of.to_string());
        let sections = [("s1".to_string(), text("the salt road")), ("s2".to_string(), text("gulls"))];
        let none = FeedbackPlaces::new();
        let got = on_page(&all, &sections, &none);
        let got: Vec<_> = got.iter().map(|(id, place)| (id.as_str(), *place)).collect();
        use Place::*;
        assert_eq!(got, [("a", InText), ("b", InText), ("gone", WordsGone), ("late", InText)]);
        assert_eq!(on_page(&all, &[], &none), []);
        // The server knows where the words that are gone were.
        let spot = plotweb_common::feedback_place::TextSpot { start: 3, end: 3, within: sections[0].1.fingerprint().into() };
        let places = [("gone".to_string(), plotweb_common::feedback_place::FeedbackPlace { spot, changed: true, leads: false })].into();
        let got = on_page(&all, &sections, &places);
        let got: Vec<_> = got.iter().map(|(id, place)| (id.as_str(), *place)).collect();
        assert_eq!(got, [("gone", Changed), ("a", InText), ("b", InText), ("late", InText)]);
    }

    #[test]
    fn everything_is_in_reading_order_and_what_cannot_be_opened_comes_last() {
        let all = [left("4", "s3", "x"), left("3", "cut", "x"), left("2", "s1", "x"), left("1", "s1", "x")];
        let pages = [page("s1", &["s1", "s2"]), page("empty", &["empty"]), page("s3", &["s3"])];
        let got = by_chapter(&all, &pages);
        let got: Vec<_> = got.iter().map(|g| (g.page.as_deref(), g.comments.join(" "))).collect();
        assert_eq!(got, [(Some("s1"), "1 2".into()), (Some("s3"), "4".into()), (None, "3".into())]);
        assert_eq!(by_chapter(&[], &pages), []);
    }

    /// The width in the stylesheet and the one the code goes by.
    #[test]
    fn the_sheet_is_a_sheet_at_one_width() {
        assert!(CSS.contains(&format!("@media (max-width: {SHEET_MAX}px)")));
        assert!(is_sheet(960.0) && !is_sheet(961.0));
    }

    #[test]
    fn why_a_reply_did_not_go() {
        let e = |status, message: &str| api::ApiError { status, message: message.into() };
        let paused = not_done("Not sent.", &e(403, plotweb_common::MANUSCRIPT_PAUSED));
        assert!(paused.starts_with("Not sent. The author has taken this manuscript down"), "{paused}");
        assert_eq!(not_done("Not sent.", &e(404, "feedback not found")), "Not sent. feedback not found");
    }
}
