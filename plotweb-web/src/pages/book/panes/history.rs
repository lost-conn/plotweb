//! Version History pane: commit list, expandable diff/preview, and "load more".
//!
//! Two sections, paged separately so neither can push the other out of reach: the
//! recent versions (checkpoints; the plain git log for a book without any), then —
//! once the book has checkpoints — the archive of versions from before they began,
//! loaded on demand below a "Before <date>" divider.

use rinch::prelude::*;
use plotweb_common::{Chapter, CommitDiff, CommitInfo};
use serde::Deserialize;

use crate::api;

use super::super::BookPane;
use super::super::state::{BookState, PaneState};

/// One passage a restore kept aside (`GET …/history/{cp}/aside`, phase P, P5): text
/// that was outside the manuscript when a version was restored over it. Read-only.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub(in crate::pages::book) struct AsidePassage {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub word_count: u64,
}

/// "1 passage kept aside" / "3 passages kept aside".
pub(in crate::pages::book) fn aside_label(n: usize) -> String {
    if n == 1 { "1 passage kept aside".to_string() } else { format!("{n} passages kept aside") }
}

/// The read-only lines of a kept passage. An older body carries HTML entities as literal
/// text: decoded with the export's decoder.
fn aside_text(content: &str) -> String {
    plotweb_common::markdown::decode_entities(&plotweb_common::note_links::note_plain_text(content))
}

fn render_aside(__scope: &mut RenderScope, oid: Signal<String>, history_aside: Signal<Option<(String, Vec<AsidePassage>)>>) -> NodeHandle {
    let open = Signal::new(false);
    let passages = move || {
        history_aside
            .get()
            .filter(|(cp, _)| *cp == oid.get())
            .map(|(_, p)| p)
            .unwrap_or_default()
    };
    rsx! {
        div { class: "history-aside",
            if !passages().is_empty() {
                div {
                    class: "history-aside-toggle",
                    onclick: move || open.update(|o| *o = !*o),
                    {move || format!("{} {}", if open.get() { "\u{25be}" } else { "\u{25b8}" }, aside_label(passages().len()))}
                }
                if open.get() {
                    for passage in passages() {
                        div {
                            key: passage.id.clone(),
                            class: "history-aside-passage",
                            div { class: "history-aside-head",
                                Text { size: "sm", weight: "500", {passage.title.clone()} }
                                Text { size: "xs", color: "dimmed", {format!("{} {}", passage.word_count, crate::binder_model::word_noun(passage.word_count))} }
                                Button {
                                    variant: "subtle",
                                    size: "xs",
                                    onclick: {
                                        let text = aside_text(&passage.content);
                                        move || {
                                            crate::platform::copy_text(&text, |_| {});
                                        }
                                    },
                                    "Copy text"
                                }
                            }
                            div { class: "history-aside-text", {aside_text(&passage.content)} }
                        }
                    }
                }
            }
        }
    }
}

/// History says this, and why, when its versions did not come.
const NOT_SHOWN: &str = "Versions are kept on the server, and could not be fetched.";

/// Entries the server returns per page.
const PAGE: usize = 50;

/// A full page means there may be more behind it.
fn has_more(page_len: usize) -> bool {
    page_len >= PAGE
}

/// What History says over the versions of a manuscript in the trash (P9d).
fn in_trash_text(title: &str) -> String {
    let what = if title.trim().is_empty() { "This manuscript" } else { title };
    format!("{what} is in the trash. Its versions can be read here; restore it from the trash to restore one.")
}

/// The divider above the archive: the day version history began.
fn divider_label(started_at: &str) -> String {
    format!("Before {}", started_at.get(..10).unwrap_or(started_at))
}

#[derive(Deserialize)]
struct HistoryStart {
    started_at: Option<String>,
}

/// The history pane's lists. `started` is when the book's checkpoints began (`None`:
/// it has none, so `recent` is its whole git log and there is no archive section).
#[derive(Clone, Copy)]
pub struct HistoryLists {
    pub recent: Signal<Vec<CommitInfo>>,
    recent_more: Signal<bool>,
    started: Signal<Option<String>>,
    archive: Signal<Vec<CommitInfo>>,
    archive_more: Signal<bool>,
    /// The author asked to see the archive.
    archive_shown: Signal<bool>,
    /// Why what was asked for last did not come. Versions are kept on the server only.
    failed: Signal<Option<String>>,
    /// The manuscript these versions are of (phase P, P9c, §2.7), as every history request
    /// names it: `None` for a project with one (its requests unchanged).
    pub ms: Signal<Option<String>>,
}

impl HistoryLists {
    pub fn new() -> Self {
        Self {
            recent: Signal::new(Vec::new()),
            recent_more: Signal::new(false),
            started: Signal::new(None),
            archive: Signal::new(Vec::new()),
            archive_more: Signal::new(false),
            archive_shown: Signal::new(false),
            failed: Signal::new(None),
            ms: Signal::new(None),
        }
    }

    /// `manuscript=` for the manuscript these versions are of, after `sep`.
    pub fn q(self, sep: char) -> String {
        super::super::open_ms::query(self.ms.get().as_deref(), sep)
    }

    /// What was asked for came, or why it did not.
    fn said<T>(self, result: Result<T, api::ApiError>) -> Option<T> {
        match result {
            Ok(answer) => {
                self.failed.set_if_changed(None);
                Some(answer)
            }
            Err(e) => {
                self.failed.set(Some(e.after(NOT_SHOWN)));
                None
            }
        }
    }

    /// Whether an answer asked for manuscript `asked` still belongs in these lists: the
    /// pane may have been opened for another meanwhile, whose lists it must not land in.
    fn still_for(self, asked: &Option<String>) -> bool {
        self.ms.get() == *asked
    }

    /// Fetch the first page of recent versions of manuscript `ms` (`None`: the only one)
    /// and when history began; the archive collapses again.
    pub fn reload(self, bid: &str, ms: Option<String>) {
        if self.ms.get() != ms {
            self.recent.set(Vec::new());
            self.started.set(None);
        }
        self.ms.set(ms.clone());
        let q = self.q('&');
        self.archive.set(Vec::new());
        self.archive_more.set(false);
        self.archive_shown.set(false);
        self.failed.set(None);
        let asked = ms.clone();
        api::get::<Vec<CommitInfo>>(
            &format!("/api/books/{bid}/history?archived=false&limit={PAGE}{q}"),
            move |result| {
                if self.still_for(&asked) && let Some(list) = self.said(result) {
                    self.land_recent(&asked, list);
                }
            },
        );
        let q = self.q('?');
        api::get::<HistoryStart>(&format!("/api/books/{bid}/history-start{q}"), move |result| {
            if !self.still_for(&ms) {
                return;
            }
            if let Ok(start) = result {
                self.started.set(start.started_at);
            }
        });
    }

    /// The first page of versions asked for manuscript `asked` has come: shown only if
    /// the pane is still that manuscript's (an answer for one it no longer shows is
    /// dropped, never shown under another's title). Whether it was shown.
    fn land_recent(self, asked: &Option<String>, list: Vec<CommitInfo>) -> bool {
        if !self.still_for(asked) {
            return false;
        }
        self.recent_more.set(has_more(list.len()));
        self.recent.set(list);
        true
    }

    fn load_more_recent(self, bid: &str) {
        let offset = self.recent.get().len();
        let q = self.q('&');
        let asked = self.ms.get();
        api::get::<Vec<CommitInfo>>(
            &format!("/api/books/{bid}/history?archived=false&limit={PAGE}&offset={offset}{q}"),
            move |result| {
                if !self.still_for(&asked) {
                    return;
                }
                if let Some(more) = self.said(result) {
                    self.recent_more.set(has_more(more.len()));
                    self.recent.update(|list| list.extend(more));
                }
            },
        );
    }

    fn load_archive(self, bid: &str) {
        self.archive_shown.set(true);
        let offset = self.archive.get().len();
        let q = self.q('&');
        let asked = self.ms.get();
        api::get::<Vec<CommitInfo>>(
            &format!("/api/books/{bid}/history?archived=true&limit={PAGE}&offset={offset}{q}"),
            move |result| {
                if !self.still_for(&asked) {
                    return;
                }
                if let Some(more) = self.said(result) {
                    self.archive_more.set(has_more(more.len()));
                    self.archive.update(|list| list.extend(more));
                }
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn render_history_commit(
    __scope: &mut RenderScope,
    history: HistoryLists,
    commit: CommitInfo,
    preview_commit: Signal<Option<String>>,
    preview_chapters: Signal<Vec<Chapter>>,
    preview_content: Signal<Option<Chapter>>,
    restore: impl Fn(String) + Copy + 'static,
    bid_signal: Signal<String>,
    history_diff: Signal<Option<CommitDiff>>,
    history_aside: Signal<Option<(String, Vec<AsidePassage>)>>,
    restorable: Memo<bool>,
) -> NodeHandle {
    let oid_signal = Signal::new(commit.oid.clone());
    // A checkpoint's id (`cp-…`) means nothing to an author; a git hash is how the
    // archive has always been labelled.
    let short_oid = if plotweb_common::is_checkpoint_id(&commit.oid) {
        String::new()
    } else {
        commit.oid[..7.min(commit.oid.len())].to_string()
    };
    let is_expanded = move || preview_commit.get().as_deref() == Some(&oid_signal.get());

    rsx! {
        div {
            style: "border: 1px solid var(--rinch-color-border); border-radius: var(--rinch-radius-sm); padding: 12px; margin-bottom: 8px;",

            div {
                style: "display: flex; justify-content: space-between; align-items: flex-start;",
                div {
                    Text { size: "sm", weight: "500", {commit.message.clone()} }
                    div {
                        style: "display: flex; gap: 8px; margin-top: 4px;",
                        Text { size: "xs", color: "dimmed", {commit.created_at.clone()} }
                        Text { size: "xs", color: "dimmed", {short_oid} }
                    }
                }
                div {
                    style: "display: flex; gap: 4px; flex-shrink: 0;",
                    Button {
                        variant: "subtle",
                        size: "xs",
                        onclick: move || {
                            if is_expanded() {
                                preview_commit.set(None);
                                preview_chapters.set(Vec::new());
                                preview_content.set(None);
                                history_diff.set(None);
                            } else {
                                let bid = bid_signal.get();
                                let oid = oid_signal.get();
                                preview_commit.set(Some(oid.clone()));
                                preview_content.set(None);
                                history_diff.set(None);
                                let oid2 = oid.clone();
                                let bid2 = bid.clone();
                                let q = history.q('?');
                                api::get::<Vec<Chapter>>(
                                    &format!("/api/books/{}/history/{}/chapters{q}", bid, oid),
                                    move |result| {
                                        if let Some(chapters) = history.said(result) {
                                            preview_chapters.set(chapters);
                                        }
                                    },
                                );
                                // A project (P7c) also shows what a restore kept
                                // aside: the checkpoint taken just before it.
                                if crate::local_book::is_project(&bid2) && plotweb_common::is_checkpoint_id(&oid2) {
                                    let cp = oid2.clone();
                                    api::get::<Vec<AsidePassage>>(
                                        &format!("/api/books/{}/history/{}/aside{}", bid2, oid2, history.q('?')),
                                        move |result| {
                                            if let Ok(passages) = result {
                                                history_aside.set(Some((cp, passages)));
                                            }
                                        },
                                    );
                                }
                                api::get::<CommitDiff>(
                                    &format!("/api/books/{}/history/{}/diff{q}", bid2, oid2),
                                    move |result| {
                                        if let Ok(diff) = result {
                                            history_diff.set(Some(diff));
                                        }
                                    },
                                );
                            }
                        },
                        {move || if is_expanded() { "Hide" } else { "Preview" }}
                    }
                    if restorable.get() {
                        Button {
                            variant: "light",
                            size: "xs",
                            color: "blue",
                            onclick: move || {
                                restore(oid_signal.get());
                            },
                            "Restore"
                        }
                    }
                }
            }

            if is_expanded() {
                div {
                    style: "margin-top: 12px; border-top: 1px solid var(--rinch-color-border); padding-top: 12px;",

                    {render_aside(__scope, oid_signal, history_aside)}

                    // Show diff hunks for each changed chapter
                    for ch_diff in history_diff.get().map(|d| d.changed_chapters).unwrap_or_default() {
                        {render_chapter_diff(__scope, ch_diff)}
                    }

                    if preview_chapters.get().is_empty() && history_diff.get().is_none() && history.failed.get().is_none() {
                        Text { size: "sm", color: "dimmed", "Loading..." }
                    }

                    // Chapter preview list
                    for ch in preview_chapters.get() {
                        {render_history_chapter_preview(
                            __scope,
                            history,
                            ch.clone(),
                            preview_content,
                            bid_signal,
                            preview_commit,
                        )}
                    }
                }
            }
        }
    }
}

fn render_chapter_diff(
    __scope: &mut RenderScope,
    ch_diff: plotweb_common::ChapterDiff,
) -> NodeHandle {
    // A checkpoint's diff (phase F, F5) is a prose diff, one line per paragraph. A
    // git-era entry's is still libgit2's line diff of the stored content, which for
    // DocNode JSON is a JSON line diff (functional but not prose-friendly).
    // Pre-render all diff lines as HTML
    let mut diff_html = String::new();
    for hunk in &ch_diff.hunks {
        for line in &hunk.lines {
            let bg = match line.origin.as_str() {
                "+" => "background: rgba(40, 167, 69, 0.15);",
                "-" => "background: rgba(220, 53, 69, 0.15); text-decoration: line-through;",
                _ => "",
            };
            let prefix = match line.origin.as_str() {
                "+" => "+ ",
                "-" => "- ",
                _ => "  ",
            };
            let escaped = line.content.trim_end_matches('\n')
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            diff_html.push_str(&format!(
                "<div style=\"padding: 1px 8px; white-space: pre-wrap; {}\">{}{}</div>",
                bg, prefix, escaped
            ));
        }
    }

    let header = format!("{} ({})", ch_diff.chapter_title, ch_diff.change_type);

    // Build the diff pane up-front so we can inject into its handle directly.
    // The old `id` + `spawn_local` + `setTimeout(50ms)` + `query_selector` dance
    // existed only to wait for the node to appear; we have it right here, and
    // `set_inner_html` is cross-platform (web + native).
    let diff_el = rsx! {
        div {
            style: "font-family: monospace; font-size: 13px; line-height: 1.6; margin-top: 4px; border: 1px solid var(--rinch-color-border); border-radius: var(--rinch-radius-sm); overflow: hidden;",
        }
    };
    diff_el.set_inner_html(&diff_html);

    rsx! {
        div {
            style: "margin-bottom: 12px;",
            Text { size: "sm", weight: "600", {header} }
            {diff_el}
        }
    }
}

/// Build the history preview pane and publish its handle into `preview_el`.
///
/// The pane lives inside an rsx `if` (a `show_dom` branch), so the node only
/// exists once it's selected. Publishing the handle from the branch render lets
/// the click handler inject straight into it — no `id`, no `query_selector`.
fn history_preview_node(
    __scope: &mut RenderScope,
    preview_el: Signal<Option<NodeHandle>>,
) -> NodeHandle {
    let el = rsx! {
        div {
            style: "padding: 8px 12px; margin: 4px 0; background: var(--rinch-color-body); border-radius: var(--rinch-radius-sm); border: 1px solid var(--rinch-color-border); max-height: 400px; overflow-y: auto; font-size: 14px; line-height: 1.6;",
        }
    };
    preview_el.set(Some(el.clone()));
    el
}

fn render_history_chapter_preview(
    __scope: &mut RenderScope,
    history: HistoryLists,
    chapter: Chapter,
    preview_content: Signal<Option<Chapter>>,
    bid_signal: Signal<String>,
    preview_commit: Signal<Option<String>>,
) -> NodeHandle {
    let cid_signal = Signal::new(chapter.id.clone());
    // Handle to the preview pane, published by `history_preview_node` when the
    // `if is_selected()` branch renders.
    let preview_el: Signal<Option<NodeHandle>> = Signal::new(None);
    let is_selected = move || {
        preview_content
            .get()
            .as_ref()
            .map(|c| c.id == cid_signal.get())
            .unwrap_or(false)
    };

    rsx! {
        div {
            style: "margin-bottom: 4px;",

            div {
                style: {move || if is_selected() {
                    "cursor: pointer; padding: 6px 8px; border-radius: var(--rinch-radius-sm); background: var(--rinch-color-blue-light);"
                } else {
                    "cursor: pointer; padding: 6px 8px; border-radius: var(--rinch-radius-sm);"
                }},
                onclick: move || {
                    if is_selected() {
                        preview_content.set(None);
                    } else {
                        let bid = bid_signal.get();
                        let ch_id = cid_signal.get();
                        if let Some(commit) = preview_commit.get() {
                            api::get::<Chapter>(
                                &format!("/api/books/{}/history/{}/chapters/{}{}", bid, commit, ch_id, history.q('?')),
                                move |result| {
                                // Closed, or the page left, meanwhile.
                                if !preview_el.is_alive() {
                                    return;
                                }
                                if let Some(full_ch) = history.said(result) {
                                    let html = crate::pages::editor_utils::html_to_show(&crate::pages::editor_utils::content_to_display_html(&full_ch.content));
                                    // Setting `preview_content` queues the render of
                                    // the `if is_selected()` branch below, which
                                    // publishes the pane's handle. A callback is a
                                    // batch in rinch, so flush its effects before
                                    // reading the handle — otherwise the first
                                    // preview finds it `None`. Replaces the old
                                    // `setTimeout(50ms)` + `query_selector` wait.
                                    preview_content.set(Some(full_ch));
                                    rinch_core::reactive::flush_pending_effects();
                                    if let Some(el) = preview_el.get() {
                                        el.set_inner_html(&html);
                                    }
                                }
                                },
                            );
                        }
                    }
                },
                Text { size: "sm", {chapter.title.clone()} }
            }

            if is_selected() {
                {history_preview_node(__scope, preview_el)}
            }
        }
    }
}

/// Render the History pane (CSS toggle, always in DOM).
pub(in crate::pages::book) fn render(
    __scope: &mut RenderScope,
    state: BookState,
    store: crate::store::AppStore,
    pane: PaneState,
) -> NodeHandle {
    let active_pane = pane.view;
    let BookState {
        history,
        history_preview_commit,
        history_preview_chapters,
        history_preview_content,
        show_restore_confirm,
        bid_signal,
        history_diff,
        history_aside,
        ..
    } = state;
    let restore = move |version: String| {
        state.restore_in.set(pane.id);
        show_restore_confirm.set(Some(version));
    };
    let HistoryLists {
        recent,
        recent_more,
        started,
        archive,
        archive_more,
        archive_shown,
        failed,
        ms,
    } = history;
    // Its versions can be restored unless they are of a manuscript now in the trash.
    let restorable = Memo::new(move || {
        ms.get().is_none_or(|root| store.binder.with(|b| b.as_ref().is_none_or(|v| v.is_manuscript(&root))))
    });
    rsx! {
        div {
            class: "book-main-scroll",
            style: {move || if matches!(active_pane.get(), BookPane::History) { "" } else { "display:none;" }},

            div { class: "chapters-pane",
                div { class: "chapters-pane-header",
                    Title { order: 3, "Version History" }
                }

                Space { h: "sm" }
                Text { size: "sm", color: "dimmed",
                    "Browse previous versions of your book. You can preview any version and restore it if needed."
                }
                // A manuscript in the trash keeps its versions, read-only (P9d, §3.2): the
                // server refuses a restore onto it.
                if !restorable.get() {
                    Space { h: "xs" }
                    div { class: "history-of", id: "history-trashed",
                        Text { size: "sm",
                            {move || {
                                let root = ms.get().unwrap_or_default();
                                let title = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))).unwrap_or_default();
                                in_trash_text(&title)
                            }}
                        }
                    }
                }
                // Whose versions, once there are several manuscripts (P9c, §2.7).
                if ms.get().is_some() {
                    Space { h: "xs" }
                    div { class: "history-of", id: "history-of",
                        Text { size: "sm",
                            {move || {
                                let root = ms.get().unwrap_or_default();
                                let title = store.binder.with(|b| b.as_ref().and_then(|v| v.manuscript_title(&root))).unwrap_or_default();
                                format!("Versions of {title}.")
                            }}
                        }
                    }
                }
                Space { h: "md" }

                if failed.get().is_some() {
                    div { id: "history-failed", role: "status",
                        Text { size: "sm", {move || failed.get().unwrap_or_default()} }
                    }
                    Space { h: "sm" }
                }

                if recent.get().is_empty() && started.get().is_none() && failed.get().is_none() {
                    Text { color: "dimmed", "No history available." }
                }

                for commit in recent.get() {
                    {render_history_commit(
                        __scope,
                        history,
                        commit.clone(),
                        history_preview_commit,
                        history_preview_chapters,
                        history_preview_content,
                        restore,
                        bid_signal,
                        history_diff,
                        history_aside,
                        restorable,
                    )}
                }

                if recent_more.get() {
                    Button {
                        variant: "subtle",
                        size: "sm",
                        onclick: move || history.load_more_recent(&bid_signal.get()),
                        "Load older"
                    }
                }

                // The archive: versions from before checkpoints began, loaded only when
                // asked for, with its own paging.
                if started.get().is_some() {
                    div {
                        class: "history-divider",
                        style: "display: flex; align-items: center; gap: 8px; margin: 16px 0 4px;",
                        div { style: "flex: 1; border-top: 1px solid var(--rinch-color-border);" }
                        Text { size: "xs", color: "dimmed",
                            {move || divider_label(&started.get().unwrap_or_default())}
                        }
                        div { style: "flex: 1; border-top: 1px solid var(--rinch-color-border);" }
                    }
                    Text {
                        size: "xs",
                        color: "dimmed",
                        style: "margin-bottom: 8px;",
                        "Earlier versions, from the book's archive."
                    }

                    if !archive_shown.get() {
                        Button {
                            variant: "subtle",
                            size: "sm",
                            onclick: move || history.load_archive(&bid_signal.get()),
                            "Show earlier versions"
                        }
                    }

                    for commit in archive.get() {
                        {render_history_commit(
                            __scope,
                            history,
                            commit.clone(),
                            history_preview_commit,
                            history_preview_chapters,
                            history_preview_content,
                            restore,
                            bid_signal,
                            history_diff,
                            history_aside,
                            restorable,
                        )}
                    }

                    if archive_shown.get() && archive_more.get() {
                        Button {
                            variant: "subtle",
                            size: "sm",
                            onclick: move || history.load_archive(&bid_signal.get()),
                            "Load more"
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_kept_passage_from_an_older_body_reads_without_entities() {
        // Older bodies carry the old editor's entities as literal text.
        assert_eq!(super::aside_text("<p>Salt&comma; and the sea&period;</p>").trim(), "Salt, and the sea.");
        assert_eq!(super::aside_text("<p>It&rsquor;s &ldquo;late&rdquo;</p>").trim(), "It\u{2019}s \u{201c}late\u{201d}");
    }

    use super::*;

    #[test]
    fn the_divider_names_the_day_history_began() {
        assert_eq!(divider_label("2026-12-10 09:00:00"), "Before 2026-12-10");
        assert_eq!(divider_label("2026-12-10"), "Before 2026-12-10");
        // Never panics on an odd stamp.
        assert_eq!(divider_label("soon"), "Before soon");
    }

    #[test]
    fn only_a_full_page_offers_more() {
        assert!(!has_more(0));
        assert!(!has_more(PAGE - 1));
        assert!(has_more(PAGE));
    }

    fn commit(oid: &str) -> CommitInfo {
        CommitInfo { oid: oid.into(), message: String::new(), created_at: String::new(), archived: false }
    }

    /// P9c review gap: an answer for a manuscript the pane no longer shows is dropped.
    /// The pane was opened for Tidewater, then for The Salt Road before Tidewater's list
    /// came: Tidewater's never lands under The Salt Road's title.
    #[test]
    fn a_late_answer_for_a_manuscript_no_longer_shown_is_dropped() {
        let lists = HistoryLists::new();
        let tide = Some("ms2".to_string());
        let salt = Some("b".to_string());
        lists.ms.set(tide.clone());
        lists.ms.set(salt.clone());
        assert!(!lists.land_recent(&tide, vec![commit("cp-tide")]));
        assert!(lists.recent.get().is_empty());
        assert!(lists.land_recent(&salt, vec![commit("cp-salt")]));
        assert_eq!(lists.recent.get()[0].oid, "cp-salt");
        // The only manuscript (no name) is a manuscript of its own here too.
        assert!(!lists.land_recent(&None, vec![commit("cp-none")]));
        assert_eq!(lists.recent.get()[0].oid, "cp-salt");
    }

    #[test]
    fn a_trashed_manuscripts_history_says_how_to_restore_a_version() {
        assert_eq!(
            in_trash_text("Tidewater"),
            "Tidewater is in the trash. Its versions can be read here; restore it from the trash to restore one."
        );
        assert_eq!(
            in_trash_text("  "),
            "This manuscript is in the trash. Its versions can be read here; restore it from the trash to restore one."
        );
    }
}
