//! Send feedback (`/reports`): a problem or an idea for whoever runs PlotWeb, and what
//! became of the ones sent before. And the inbox (`/reports/inbox`): all of them, for the
//! accounts the server names (`PLOTWEB_INBOX_ACCOUNTS`); it tells anyone else that nothing
//! is there, and so does this page.
//!
//! In code these are *reports*: *feedback* is a beta reader's comment on a manuscript.
//!
//! What is fetched lives in the page's own signals, so it goes with the page (a switch of
//! account leaves it, `crate::account`); only what is typed and not sent outlives it
//! (`AppStore::report_draft`). A report is a stranger's text: shown as text, never as HTML.

use std::collections::HashMap;

use plotweb_common::reports::{
    CreateReportRequest, InboxPage, InboxReport, MyReport, ReportKind,
    ReportStatus, ReportsSummary, SeenReport, UpdateReportRequest,
};
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::api;
use crate::pages::settings::{SETTINGS_CSS, format_date, platform_name};
use crate::router;
use crate::store::{AppStore, ReportDraft, Route};

const REPORTS_CSS: &str = r#"
.report-form {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--pw-space-sm);
    margin-top: var(--pw-space-md);
}

.report-form .rinch-textarea,
.report-answer .rinch-textarea {
    width: 100%;
}

.report-form textarea,
.report-answer textarea {
    font-family: var(--pw-font-ui);
    font-size: var(--pw-text-md);
}

.report-entry,
.report-chips {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--pw-space-xs);
}

.report-chips + .report-chips {
    margin-top: var(--pw-space-xs);
}

.report-chips-label {
    min-width: 48px;
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.report-chip {
    padding: var(--pw-space-2xs) var(--pw-space-sm);
    font-family: var(--pw-font-ui);
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
    background: none;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-full);
    cursor: pointer;
}

.report-chip:hover {
    border-color: var(--rinch-color-teal-6);
}

.report-chip[aria-pressed="true"] {
    background: var(--pw-wash);
    border-color: var(--rinch-color-teal-6);
}

.report-chip:focus-visible,
.report-open:focus-visible {
    outline: none;
    box-shadow: var(--pw-focus-ring);
}

.report-hint {
    font-size: var(--pw-text-xs);
    line-height: var(--pw-lh-ui);
    color: var(--rinch-color-dimmed);
}

.report-said {
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
}

.report-list {
    display: flex;
    flex-direction: column;
    margin-top: var(--pw-space-sm);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-md);
    background: var(--rinch-color-surface);
}

.report-row {
    padding: var(--pw-space-sm) var(--pw-space-md);
    border-top: 1px solid var(--pw-hairline);
}

.report-list > :first-child,
.report-list > :first-child .report-row {
    border-top: none;
}

.report-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--pw-space-xs);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.report-status {
    padding: 0 var(--pw-space-2xs);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
    color: var(--rinch-color-text);
}

.report-status[data-status="planned"],
.report-status[data-status="done"],
.report-changed {
    border-color: var(--rinch-color-teal-6);
}

.report-changed {
    padding: 0 var(--pw-space-2xs);
    border-radius: var(--pw-radius-sm);
    background: var(--rinch-color-teal-7);
    color: #fff;
}

.report-text {
    margin-top: var(--pw-space-2xs);
    font-size: var(--pw-text-md);
    line-height: var(--pw-lh-ui);
    color: var(--rinch-color-text);
    white-space: pre-wrap;
    overflow-wrap: anywhere;
}

.report-reply {
    margin-top: var(--pw-space-sm);
    padding-left: var(--pw-space-sm);
    border-left: 2px solid var(--rinch-color-teal-6);
}

.report-reply-by {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.report-open {
    display: block;
    width: 100%;
    padding: 0;
    font-family: var(--pw-font-ui);
    text-align: left;
    background: none;
    border: none;
    border-radius: var(--pw-radius-sm);
    cursor: pointer;
}

.report-line {
    display: block;
    margin-top: var(--pw-space-2xs);
    font-size: var(--pw-text-md);
    color: var(--rinch-color-text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
}

.report-answer {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--pw-space-sm);
    margin-top: var(--pw-space-sm);
}
"#;

const KIND_NAMES: [(ReportKind, &str); 2] = [(ReportKind::Bug, "A problem"), (ReportKind::Idea, "An idea")];

fn kind_name(kind: ReportKind) -> &'static str {
    match kind {
        ReportKind::Bug => "Problem",
        ReportKind::Idea => "Idea",
    }
}

fn status_name(status: ReportStatus) -> &'static str {
    match status {
        ReportStatus::New => "New",
        ReportStatus::Planned => "Planned",
        ReportStatus::Done => "Done",
        ReportStatus::Declined => "Declined",
    }
}

/// A failed request in words: the server's own, or that it was not reached.
fn why(e: &api::ApiError) -> String {
    if e.status == 0 {
        "PlotWeb could not be reached. Check your connection and try again.".to_string()
    } else {
        e.message.clone()
    }
}

/// `GET /api/reports/summary`, empty until it answers (and if it does not: the entry then
/// marks nothing).
pub(crate) fn summary() -> Signal<ReportsSummary> {
    let summary = Signal::new(ReportsSummary::default());
    api::get::<ReportsSummary>("/api/reports/summary", move |result| {
        if let Ok(s) = result {
            summary.set(s);
        }
    });
    summary
}

/// Whether the entry to the page carries its mark.
pub(crate) fn is_marked(s: &ReportsSummary) -> bool {
    s.changed > 0 || s.inbox_new.is_some_and(|n| n > 0)
}

/// The entry's name, saying what its mark means.
pub(crate) fn entry_label(s: &ReportsSummary) -> String {
    let mut label = "Send feedback".to_string();
    if s.changed > 0 {
        label.push_str(" (something you sent has an update)");
    }
    if let Some(n) = s.inbox_new.filter(|n| *n > 0) {
        label.push_str(&format!(" ({n} new in the inbox)"));
    }
    label
}

fn inbox_label(s: &ReportsSummary) -> String {
    match s.inbox_new {
        Some(n) if n > 0 => format!("Open the inbox ({n} new)"),
        _ => "Open the inbox".to_string(),
    }
}

/// The way in from Settings, and (without `send`) from the Send feedback page to the inbox,
/// for an account that has one.
pub(crate) fn entry_buttons(__scope: &mut RenderScope, send: bool) -> NodeHandle {
    let summary = summary();
    rsx! {
        div { class: "report-entry", style: "display: flex; flex-wrap: wrap; gap: var(--pw-space-xs);",
            if send {
                Button {
                    variant: "light",
                    onclick: move || router::navigate(Route::Reports),
                    {move || if summary.get().changed > 0 { "Send feedback (you have an update)" } else { "Send feedback" }}
                }
            }
            if summary.get().inbox_new.is_some() {
                Button {
                    variant: "subtle",
                    onclick: move || router::navigate(Route::ReportsInbox),
                    {move || inbox_label(&summary.get())}
                }
            }
        }
    }
}

fn topbar(__scope: &mut RenderScope, title: &'static str) -> NodeHandle {
    let back = move || router::navigate(Route::Dashboard);
    rsx! {
        div { class: "settings-topbar",
            ActionIcon {
                variant: "subtle",
                size: "sm",
                aria_label: "Back to the library",
                onclick: back,
                {render_tabler_icon(__scope, TablerIcon::ArrowLeft, TablerIconStyle::Outline)}
            }
            Button { variant: "subtle", size: "xs", onclick: back, "Library" }
            span { style: "flex: 1;" }
            Title { order: 3, {title} }
        }
    }
}

fn section_rule(__scope: &mut RenderScope, label: &'static str) -> NodeHandle {
    rsx! {
        div { class: "settings-rule",
            h2 { class: "settings-rule-label", style: "font-family: var(--pw-font-ui); font-weight: 400;", {label} }
            span { class: "settings-rule-line" }
        }
    }
}

// ── The sender's page ───────────────────────────────────────────────────────

/// What goes with a report, said before it is sent.
fn sent_with(kind: ReportKind) -> String {
    match kind {
        ReportKind::Bug => format!(
            "Sent with it: your username, PlotWeb's version ({}) and where it runs ({}). Nothing from your projects is attached.",
            crate::client_id::VERSION,
            crate::client_id::platform(),
        ),
        ReportKind::Idea => "Sent with it: your username. Nothing from your projects is attached.".to_string(),
    }
}

fn my_row(__scope: &mut RenderScope, r: MyReport) -> NodeHandle {
    let reply = r.reply.clone();
    let has_reply = reply.is_some();
    rsx! {
        div { class: "report-row", data-report: {r.id.clone()},
            div { class: "report-head",
                span { {format!("{} \u{b7} {}", kind_name(r.kind), format_date(&r.created_at))} }
                span { class: "report-status", data-status: {r.status.key()}, {status_name(r.status)} }
                if r.changed {
                    span { class: "report-changed", "Updated" }
                }
            }
            div { class: "report-text", {r.text.clone()} }
            if has_reply {
                div { class: "report-reply",
                    div { class: "report-reply-by", "Reply from PlotWeb" }
                    div { class: "report-text", {reply.clone().unwrap_or_default()} }
                }
            }
        }
    }
}

#[component]
pub fn reports_page() -> NodeHandle {
    let store = use_store::<AppStore>();
    let draft = store.report_draft;
    let mine: Signal<Option<Vec<MyReport>>> = Signal::new(None);
    let list_error: Signal<Option<String>> = Signal::new(None);
    let sending = Signal::new(false);
    let send_error: Signal<Option<String>> = Signal::new(None);
    let sent = Signal::new(false);

    let load = move || {
        list_error.set(None);
        api::get::<Vec<MyReport>>("/api/reports", move |result| match result {
            Ok(list) => {
                // Shown now: the mark goes, here still saying which until the page is left.
                let seen: Vec<SeenReport> = list
                    .iter()
                    .filter(|r| r.changed)
                    .map(|r| SeenReport { id: r.id.clone(), changes: r.changes })
                    .collect();
                mine.set(Some(list));
                if !seen.is_empty() {
                    api::post::<_, serde_json::Value>("/api/reports/seen", &seen, |_| {});
                }
            }
            Err(e) => list_error.set(Some(why(&e))),
        });
    };
    load();

    let send = move || {
        if sending.get() {
            return;
        }
        let ReportDraft { kind, text } = draft.get();
        sent.set(false);
        if text.trim().is_empty() {
            send_error.set(Some("Write something first.".into()));
            return;
        }
        send_error.set(None);
        sending.set(true);
        let req = CreateReportRequest { kind, text: text.clone() };
        api::post::<_, MyReport>("/api/reports", &req, move |result| {
            sending.set(false);
            match result {
                Ok(report) => {
                    // Not what was typed on while it was sent.
                    if draft.get().text == text {
                        draft.update(|d| d.text.clear());
                    }
                    sent.set(true);
                    if mine.get().is_some() {
                        mine.update(|list| {
                            if let Some(list) = list {
                                list.retain(|r| r.id != report.id);
                                list.insert(0, report);
                            }
                        });
                    } else {
                        load();
                    }
                }
                Err(e) => send_error.set(Some(why(&e))),
            }
        });
    };

    rsx! {
        div { class: "settings-page", id: "reports-page",
            style { {SETTINGS_CSS} }
            style { {REPORTS_CSS} }
            {topbar(__scope, "Send feedback")}
            div { class: "settings-body",
                div { class: "settings-col",
                    h2 { class: "settings-h", "Report a problem or an idea" }
                    p { class: "settings-lede",
                        "This goes to the people who run PlotWeb. To comment on a manuscript you were sent, use its own page instead."
                    }
                    {entry_buttons(__scope, false)}
                    div { class: "report-form",
                        div { class: "report-chips", role: "group", aria-label: "What are you sending?",
                            for (kind, name) in KIND_NAMES.to_vec() {
                                button {
                                    key: name,
                                    class: "report-chip",
                                    "type": "button",
                                    aria-pressed: {move || (draft.get().kind == kind).to_string()},
                                    onclick: move || draft.update(|d| d.kind = kind),
                                    {name}
                                }
                            }
                        }
                        Textarea {
                            label: "In your own words",
                            placeholder: "What happened, or what would help?",
                            min_rows: 5,
                            value_fn: move || draft.get().text,
                            oninput: move |v: String| {
                                sent.set(false);
                                draft.update(|d| d.text = v);
                            },
                        }
                        div { class: "report-hint", {move || sent_with(draft.get().kind)} }
                        if let Some(err) = send_error.get() {
                            div { class: "token-form-error", role: "alert", {err} }
                        }
                        Button {
                            onclick: send,
                            {move || if sending.get() { "Sending\u{2026}" } else { "Send" }}
                        }
                        div { class: "report-said", role: "status",
                            {move || if sent.get() { "Sent. Thank you." } else { "" }}
                        }
                    }

                    {section_rule(__scope, "What you've sent")}
                    if let Some(err) = list_error.get() {
                        div { class: "token-form-error", role: "alert", {err} }
                        Button { size: "xs", variant: "subtle", onclick: load, "Try again" }
                    }
                    if mine.get().is_some_and(|l| l.is_empty()) {
                        div { class: "token-empty", "Nothing yet. What you send is listed here, with its status and any reply." }
                    }
                    if mine.get().is_some_and(|l| !l.is_empty()) {
                        div { class: "report-list", id: "my-reports",
                            for r in mine.get().unwrap_or_default() {
                                div { key: r.id.clone(), {my_row(__scope, r.clone())} }
                            }
                        }
                    }
                }
            }
        }
    }
}

// ── The inbox ───────────────────────────────────────────────────────────────

/// The first line of a report, for its row while closed.
fn first_line(text: &str) -> String {
    text.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().to_string()
}

fn inbox_url(status: Option<ReportStatus>, kind: Option<ReportKind>, offset: usize) -> String {
    let mut url = format!("/api/reports/inbox?offset={offset}");
    if let Some(s) = status {
        url.push_str(&format!("&status={}", s.key()));
    }
    if let Some(k) = kind {
        url.push_str(&format!("&kind={}", k.key()));
    }
    url
}

/// "alice · 23 Dec 2026", and for a problem what it was sent from.
fn sender_line(r: &InboxReport) -> String {
    let mut line = format!(
        "{} \u{b7} {}",
        r.sender.as_deref().unwrap_or("unknown account"),
        format_date(&r.created_at)
    );
    if let Some(version) = &r.client_version {
        line.push_str(&format!(" \u{b7} version {version}"));
    }
    if let Some(platform) = &r.platform {
        line.push_str(&format!(" \u{b7} {}", platform_name(platform)));
    }
    line
}

/// The inbox page's signals.
#[derive(Clone, Copy)]
struct Inbox {
    reports: Signal<Vec<InboxReport>>,
    open: Signal<Option<String>>,
    /// Replies typed and not saved, by report.
    drafts: Signal<HashMap<String, String>>,
    saving: Signal<bool>,
    /// What saving said, about the open report.
    said: Signal<Option<Result<&'static str, String>>>,
}

impl Inbox {
    fn save(self, id: String, req: UpdateReportRequest) {
        if self.saving.get() {
            return;
        }
        self.saving.set(true);
        self.said.set(None);
        let reply = req.reply.clone();
        api::put::<_, InboxReport>(&format!("/api/reports/inbox/{id}"), &req, move |result| {
            self.saving.set(false);
            let said = match result {
                Ok(report) => {
                    if self.drafts.get().get(&id) == reply.as_ref() {
                        self.drafts.update(|d| {
                            d.remove(&id);
                        });
                    }
                    self.reports.update(|list| {
                        if let Some(r) = list.iter_mut().find(|r| r.id == report.id) {
                            *r = report;
                        }
                    });
                    Ok("Saved. The sender sees it.")
                }
                Err(e) => Err(why(&e)),
            };
            if self.open.get().as_ref() == Some(&id) {
                self.said.set(Some(said));
            }
        });
    }
}

/// One report: its row, which opens it. The row reads its report from the list as it
/// changes, so saving redraws nothing the keyboard is on.
fn inbox_row(__scope: &mut RenderScope, inbox: Inbox, id: String) -> NodeHandle {
    let find = id.clone();
    let report = Memo::new(move || inbox.reports.get().into_iter().find(|r| r.id == find));
    let this = id.clone();
    let is_open = Memo::new(move || inbox.open.get().as_ref() == Some(&this));
    let read = move |f: fn(&InboxReport) -> String| report.get().as_ref().map(f).unwrap_or_default();
    let (toggle, row_id) = (id.clone(), id.clone());
    rsx! {
        div { class: "report-row", data-report: {row_id.clone()},
            button {
                class: "report-open",
                "type": "button",
                aria-expanded: {move || is_open.get().to_string()},
                onclick: move || {
                    let next = (!is_open.get()).then(|| toggle.clone());
                    inbox.said.set(None);
                    inbox.open.set(next);
                },
                span { class: "report-head",
                    span { {move || read(|r| format!("{} \u{b7} {}", kind_name(r.kind), sender_line(r)))} }
                    span {
                        class: "report-status",
                        data-status: {move || read(|r| r.status.key().to_string())},
                        {move || read(|r| status_name(r.status).to_string())}
                    }
                    span { {move || read(|r| if r.reply.is_some() { "Answered".to_string() } else { String::new() })} }
                }
                if !is_open.get() {
                    span { class: "report-line", {move || read(|r| first_line(&r.text))} }
                }
            }
            if is_open.get() {
                {opened(__scope, inbox, id.clone(), report)}
            }
        }
    }
}

fn opened(__scope: &mut RenderScope, inbox: Inbox, id: String, report: Memo<Option<InboxReport>>) -> NodeHandle {
    let saved_reply = move || report.get().and_then(|r| r.reply).unwrap_or_default();
    let (shown_id, typed_id, save_id) = (id.clone(), id.clone(), id.clone());
    let typed = Memo::new(move || inbox.drafts.get().get(&shown_id).cloned().unwrap_or_else(saved_reply));
    rsx! {
        div { class: "report-answer",
            div { class: "report-text", {move || report.get().map(|r| r.text).unwrap_or_default()} }
            div { class: "report-chips", role: "group", aria-label: "Status",
                for status in ReportStatus::ALL.to_vec() {
                    button {
                        key: status.key(),
                        class: "report-chip",
                        "type": "button",
                        aria-pressed: {move || report.get().is_some_and(|r| r.status == status).to_string()},
                        onclick: {
                            let id = id.clone();
                            move || inbox.save(id.clone(), UpdateReportRequest { status: Some(status), reply: None })
                        },
                        {status_name(status)}
                    }
                }
            }
            Textarea {
                label: "Reply",
                description: "The sender sees one reply; saving a new one replaces it.",
                min_rows: 3,
                value_fn: move || typed.get(),
                oninput: move |v: String| {
                    let id = typed_id.clone();
                    inbox.said.set(None);
                    inbox.drafts.update(|d| {
                        d.insert(id, v);
                    });
                },
            }
            Button {
                size: "xs",
                onclick: move || inbox.save(
                    save_id.clone(),
                    UpdateReportRequest { status: None, reply: Some(typed.get()) },
                ),
                "Save reply"
            }
            div { class: "report-said", role: "status",
                {move || match inbox.said.get() {
                    Some(Ok(said)) => said.to_string(),
                    _ => String::new(),
                }}
            }
            if let Some(Err(err)) = inbox.said.get() {
                div { class: "token-form-error", role: "alert", {err} }
            }
        }
    }
}

#[component]
pub fn inbox_page() -> NodeHandle {
    let inbox = Inbox {
        reports: Signal::new(Vec::new()),
        open: Signal::new(None),
        drafts: Signal::new(HashMap::new()),
        saving: Signal::new(false),
        said: Signal::new(None),
    };
    let status: Signal<Option<ReportStatus>> = Signal::new(None);
    let kind: Signal<Option<ReportKind>> = Signal::new(None);
    let total: Signal<Option<i64>> = Signal::new(None);
    let error: Signal<Option<String>> = Signal::new(None);
    // The server says there is nothing here: not an inbox account.
    let nothing_here = Signal::new(false);
    // Only the last question's answer counts.
    let asked = Signal::new(0u32);

    let fetch = move |more: bool| {
        let offset = if more { inbox.reports.get().len() } else { 0 };
        asked.update(|n| *n += 1);
        let this = asked.get();
        error.set(None);
        api::get::<InboxPage>(&inbox_url(status.get(), kind.get(), offset), move |result| {
            if asked.get() != this {
                return;
            }
            match result {
                Ok(page) => {
                    total.set(Some(page.total));
                    if more {
                        // One that arrived since moved the rest along: no row twice.
                        inbox.reports.update(|list| {
                            for r in page.reports {
                                if !list.iter().any(|have| have.id == r.id) {
                                    list.push(r);
                                }
                            }
                        });
                    } else {
                        inbox.reports.set(page.reports);
                    }
                }
                Err(e) if e.status == 404 => nothing_here.set(true),
                Err(e) => error.set(Some(why(&e))),
            }
        });
    };
    fetch(false);

    let statuses: Vec<(Option<ReportStatus>, &'static str)> = std::iter::once((None, "All"))
        .chain(ReportStatus::ALL.into_iter().map(|s| (Some(s), status_name(s))))
        .collect();
    let kinds = vec![(None, "All"), (Some(ReportKind::Bug), "Problems"), (Some(ReportKind::Idea), "Ideas")];

    rsx! {
        div { class: "settings-page", id: "inbox-page",
            style { {SETTINGS_CSS} }
            style { {REPORTS_CSS} }
            {topbar(__scope, "Inbox")}
            div { class: "settings-body",
                div { class: "settings-col",
                    if nothing_here.get() {
                        p { class: "settings-lede", role: "status", "There is nothing here." }
                    }
                    if !nothing_here.get() {
                        h2 { class: "settings-h", "Problems and ideas" }
                        p { class: "settings-lede", "What people using PlotWeb have sent you, newest first." }
                        Space { h: "md" }
                        div { class: "report-chips", role: "group", aria-label: "Filter by status",
                            span { class: "report-chips-label", "Status" }
                            for (value, name) in statuses.clone() {
                                button {
                                    key: name,
                                    class: "report-chip",
                                    "type": "button",
                                    aria-pressed: {move || (status.get() == value).to_string()},
                                    onclick: move || {
                                        status.set(value);
                                        fetch(false);
                                    },
                                    {name}
                                }
                            }
                        }
                        div { class: "report-chips", role: "group", aria-label: "Filter by kind",
                            span { class: "report-chips-label", "Kind" }
                            for (value, name) in kinds.clone() {
                                button {
                                    key: name,
                                    class: "report-chip",
                                    "type": "button",
                                    aria-pressed: {move || (kind.get() == value).to_string()},
                                    onclick: move || {
                                        kind.set(value);
                                        fetch(false);
                                    },
                                    {name}
                                }
                            }
                        }
                        Space { h: "md" }
                        if let Some(err) = error.get() {
                            div { class: "token-form-error", role: "alert", {err} }
                            Button { size: "xs", variant: "subtle", onclick: move || fetch(false), "Try again" }
                        }
                        if total.get() == Some(0) {
                            div { class: "token-empty",
                                {move || if status.get().is_none() && kind.get().is_none() {
                                    "Nothing has been sent yet."
                                } else {
                                    "Nothing matches this filter."
                                }}
                            }
                        }
                        if !inbox.reports.get().is_empty() {
                            div { class: "report-list", id: "inbox-reports",
                                for id in inbox.reports.get().into_iter().map(|r| r.id).collect::<Vec<_>>() {
                                    div { key: id.clone(), {inbox_row(__scope, inbox, id.clone())} }
                                }
                            }
                        }
                        if total.get().is_some_and(|t| t > inbox.reports.get().len() as i64) {
                            Space { h: "sm" }
                            Button { variant: "subtle", size: "xs", onclick: move || fetch(true), "Show more" }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entry_says_what_its_mark_means() {
        let quiet = ReportsSummary::default();
        assert!(!is_marked(&quiet));
        assert_eq!(entry_label(&quiet), "Send feedback");
        let told = ReportsSummary { changed: 1, inbox_new: None };
        assert!(is_marked(&told));
        assert_eq!(entry_label(&told), "Send feedback (something you sent has an update)");
        // An inbox account with nothing new has no mark.
        assert!(!is_marked(&ReportsSummary { changed: 0, inbox_new: Some(0) }));
        let inbox = ReportsSummary { changed: 0, inbox_new: Some(3) };
        assert!(is_marked(&inbox));
        assert_eq!(entry_label(&inbox), "Send feedback (3 new in the inbox)");
        assert_eq!(inbox_label(&inbox), "Open the inbox (3 new)");
    }

    #[test]
    fn a_closed_row_shows_the_first_line_with_words() {
        assert_eq!(first_line("\n  \n  The fog\nstays"), "The fog");
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn the_inbox_asks_only_for_what_is_filtered() {
        assert_eq!(inbox_url(None, None, 0), "/api/reports/inbox?offset=0");
        assert_eq!(
            inbox_url(Some(ReportStatus::Planned), Some(ReportKind::Bug), 50),
            "/api/reports/inbox?offset=50&status=planned&kind=bug"
        );
    }
}
