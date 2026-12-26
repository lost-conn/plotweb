//! Account settings (`/settings`). Its main sections: **Desktop app** (download links
//! for the native builds on the web; on the desktop app, which version this is and
//! where newer ones are), **Devices** — every device that has synced with the
//! account and the PlotWeb version it last used (phase P, P0) — and **Agent access**:
//! personal access tokens an AI assistant uses to read the author's books, organise
//! and write in notes and leave review comments.
//!
//! The raw token is shown exactly once, straight out of the create response, and
//! is held only in a component-local signal until the author presses Done. It is
//! never written to local storage or the store.

use std::collections::HashSet;

use plotweb_common::client::{DeviceInfo, DevicesResponse};
use plotweb_common::{ApiTokenInfo, Book, CreateApiTokenRequest, CreateApiTokenResponse};
use rinch::prelude::*;
use rinch_core::use_store;
use rinch_tabler_icons::{TablerIcon, TablerIconStyle, render_tabler_icon};

use crate::api;
use crate::components::dialog::{DIALOG_CSS, Dialog};
use crate::router;
use crate::store::{AppStore, Route};

pub(crate) const SETTINGS_CSS: &str = r#"
.settings-page {
    height: 100%;
    display: flex;
    flex-direction: column;
    overflow: hidden;
}

.settings-topbar {
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
    padding: var(--pw-space-sm) var(--pw-space-lg);
    border-bottom: 1px solid var(--rinch-color-border);
    background: var(--pw-color-deep);
    flex-shrink: 0;
}

.settings-body {
    flex: 1;
    min-height: 0;
    overflow-y: auto;
    padding: var(--pw-space-xl) var(--pw-space-2xl);
}

.settings-col {
    max-width: var(--pw-pane-max);
    margin: 0 auto;
    font-family: var(--pw-font-ui);
}

.settings-h {
    font-family: var(--pw-font-display);
    font-size: var(--pw-text-xl);
    line-height: var(--pw-lh-tight);
    color: var(--rinch-color-text);
    font-weight: 400;
}

.settings-lede {
    margin-top: var(--pw-space-xs);
    font-size: var(--pw-text-md);
    line-height: var(--pw-lh-ui);
    color: var(--rinch-color-dimmed);
}

.settings-rule {
    display: flex;
    align-items: center;
    gap: var(--pw-space-sm);
    margin: var(--pw-space-xl) 0 var(--pw-space-sm);
}

.settings-rule-label {
    font-size: var(--pw-text-2xs);
    letter-spacing: .08em;
    text-transform: uppercase;
    color: var(--rinch-color-dimmed);
    white-space: nowrap;
}

.settings-rule-line {
    flex: 1;
    height: 1px;
    background: var(--pw-hairline);
}

.token-list,
.device-list {
    display: flex;
    flex-direction: column;
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-md);
    background: var(--rinch-color-surface);
}

.token-row,
.device-row {
    display: flex;
    align-items: center;
    gap: var(--pw-space-md);
    padding: var(--pw-space-sm) var(--pw-space-md);
    border-top: 1px solid var(--pw-hairline);
}

.token-row:first-child,
.device-row:first-child {
    border-top: none;
}

.token-main {
    flex: 1;
    min-width: 0;
}

.token-label {
    font-size: var(--pw-text-md);
    font-weight: 600;
    color: var(--rinch-color-text);
    word-break: break-word;
}

.token-prefix {
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    margin-left: var(--pw-space-xs);
    font-weight: 400;
}

.token-meta {
    margin-top: var(--pw-space-3xs);
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
    line-height: var(--pw-lh-ui);
}

.token-empty {
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-dimmed);
}

.token-reveal {
    margin-top: var(--pw-space-lg);
    padding: var(--pw-space-md);
    border: 1px solid var(--rinch-color-teal-6);
    border-radius: var(--pw-radius-md);
    background: var(--rinch-color-surface);
    box-shadow: var(--pw-shadow-1);
}

.token-reveal-title {
    font-size: var(--pw-text-md);
    font-weight: 600;
    color: var(--rinch-color-text);
}

.token-reveal-warning {
    margin-top: var(--pw-space-2xs);
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-dimmed);
}

.token-reveal-value {
    margin-top: var(--pw-space-sm);
    padding: var(--pw-space-xs) var(--pw-space-sm);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
    background: var(--pw-color-deepest);
    border-radius: var(--pw-radius-sm);
    word-break: break-all;
    user-select: all;
}

.token-reveal-actions {
    margin-top: var(--pw-space-sm);
    display: flex;
    align-items: center;
    gap: var(--pw-space-xs);
}

.token-reveal-hint {
    font-size: var(--pw-text-xs);
    color: var(--rinch-color-dimmed);
}

.token-form {
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-sm);
}

.token-books {
    display: flex;
    flex-direction: column;
    gap: var(--pw-space-2xs);
    max-height: 260px;
    overflow-y: auto;
    padding: var(--pw-space-xs) var(--pw-space-sm);
    border: 1px solid var(--rinch-color-border);
    border-radius: var(--pw-radius-sm);
}

.token-form-error {
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-red-6);
}

.desktop-dl {
    margin-top: var(--pw-space-md);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--pw-space-xs);
}

.desktop-dl a {
    display: inline-flex;
    align-items: center;
    gap: var(--pw-space-2xs);
    padding: var(--pw-space-2xs) var(--pw-space-sm);
    border-radius: var(--pw-radius-sm);
    font-size: var(--pw-text-sm);
    font-weight: 600;
    text-decoration: none;
    border: 1px solid var(--rinch-color-border);
    color: var(--rinch-color-text);
    background: var(--rinch-color-surface);
}

.desktop-dl a:hover {
    border-color: var(--rinch-color-teal-6);
}

.desktop-dl a.primary {
    background: var(--rinch-color-teal-7);
    border-color: var(--rinch-color-teal-7);
    color: #fff;
}

.desktop-dl a.primary:hover {
    background: var(--rinch-color-teal-6);
}

.desktop-dl a.quiet {
    border-color: transparent;
    background: none;
    font-weight: 400;
    color: var(--rinch-color-dimmed);
}

.desktop-dl a svg {
    width: 16px;
    height: 16px;
}

.desktop-hint {
    margin-top: var(--pw-space-xs);
    font-size: var(--pw-text-xs);
    line-height: var(--pw-lh-ui);
    color: var(--rinch-color-dimmed);
}

.settings-section + .settings-section {
    margin-top: var(--pw-space-2xl);
}

.device-row .token-label {
    display: flex;
    align-items: center;
    flex-wrap: wrap;
    gap: var(--pw-space-xs);
}

.device-badge {
    display: inline-block;
    padding: 0 var(--pw-space-2xs);
    border-radius: var(--pw-radius-sm);
    font-size: var(--pw-text-2xs);
    font-weight: 600;
    letter-spacing: .04em;
    text-transform: uppercase;
    vertical-align: middle;
}

.device-badge.this {
    color: var(--rinch-color-teal-4);
    border: 1px solid var(--rinch-color-teal-7);
}

.device-badge.update {
    color: #F2B37B;
    border: 1px solid #A8643A;
}

.device-url {
    margin-top: var(--pw-space-xs);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: var(--pw-text-sm);
    color: var(--rinch-color-text);
    word-break: break-all;
    user-select: all;
}

@media (max-width: 640px) {
    .settings-body {
        padding: var(--pw-space-lg) var(--pw-space-md);
    }
    .token-row,
    .device-row {
        flex-wrap: wrap;
    }
}
"#;

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// `"2026-09-23 14:05:00"` → `"23 Sep 2026"`; anything unparseable is shown as-is.
pub(crate) fn format_date(ts: &str) -> String {
    let date = ts.split(' ').next().unwrap_or(ts);
    let mut parts = date.split('-');
    let (Some(y), Some(m), Some(d)) = (parts.next(), parts.next(), parts.next()) else {
        return ts.to_string();
    };
    let (Ok(m), Ok(d)) = (m.parse::<usize>(), d.parse::<u32>()) else {
        return ts.to_string();
    };
    match MONTHS.get(m.wrapping_sub(1)) {
        Some(month) => format!("{d} {month} {y}"),
        None => ts.to_string(),
    }
}

/// "All books", or the scoped books' titles. A book deleted since the token was
/// made is no longer reachable by it, so it is simply left out of the list.
fn scope_label(book_ids: &Option<Vec<String>>, books: &[Book]) -> String {
    let Some(ids) = book_ids else {
        return "All projects".to_string();
    };
    let titles: Vec<String> = ids
        .iter()
        .filter_map(|id| books.iter().find(|b| &b.id == id).map(|b| b.title.clone()))
        .collect();
    if titles.is_empty() {
        "No projects (they have been deleted)".to_string()
    } else {
        titles.join(", ")
    }
}

/// One rendered row: the token plus its display strings, computed up front so the
/// row itself reads no signals.
#[derive(Clone, PartialEq)]
struct TokenRow {
    id: String,
    label: String,
    prefix: String,
    meta: String,
}

fn token_rows(tokens: &[ApiTokenInfo], books: &[Book]) -> Vec<TokenRow> {
    let now = crate::platform::now_epoch_secs();
    tokens
        .iter()
        .map(|t| {
            let used = match &t.last_used_at {
                Some(ts) => format!(
                    "last used {}",
                    crate::pages::dashboard::relative_time(ts, now)
                ),
                None => "never used".to_string(),
            };
            TokenRow {
                id: t.id.clone(),
                label: t.label.clone(),
                prefix: format!("pw_{}\u{2026}", t.prefix),
                meta: format!(
                    "{} \u{00B7} created {} \u{00B7} {}",
                    scope_label(&t.book_ids, books),
                    format_date(&t.created_at),
                    used
                ),
            }
        })
        .collect()
}

// ── Desktop app downloads ───────────────────────────────────────────────────

/// Where the desktop builds are published (`.github/workflows/desktop-release.yml`).
pub(crate) const RELEASES_URL: &str = "https://github.com/lost-conn/plotweb/releases";

/// A platform there is a desktop build for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DesktopOs {
    Windows,
    Linux,
}

impl DesktopOs {
    const ALL: [DesktopOs; 2] = [DesktopOs::Windows, DesktopOs::Linux];

    fn name(self) -> &'static str {
        match self {
            DesktopOs::Windows => "Windows",
            DesktopOs::Linux => "Linux",
        }
    }

    /// The release asset. These file names are fixed by the release workflow, and
    /// `latest/download/<name>` always resolves to the newest release's copy.
    fn download_url(self) -> String {
        let asset = match self {
            DesktopOs::Windows => "PlotWeb-windows-x86_64.exe",
            DesktopOs::Linux => "PlotWeb-linux-x86_64.AppImage",
        };
        format!("{RELEASES_URL}/latest/download/{asset}")
    }

    fn icon(self) -> TablerIcon {
        match self {
            DesktopOs::Windows => TablerIcon::BrandWindows,
            DesktopOs::Linux => TablerIcon::BrandUbuntu,
        }
    }

    fn hint(self) -> &'static str {
        match self {
            DesktopOs::Windows => "The app isn't signed yet, so Windows may say it doesn't recognise it. Choose More info, then Run anyway.",
            DesktopOs::Linux => "Make the AppImage executable (right-click → Properties, or chmod +x) and open it. It needs GTK 3, which most desktops already have.",
        }
    }
}

/// Which desktop build suits the browser's machine, from its user agent.
/// `None` for phones, tablets, Chromebooks and Macs: there is no build for them.
fn detect_desktop_os(user_agent: &str) -> Option<DesktopOs> {
    let ua = user_agent.to_ascii_lowercase();
    if ua.contains("windows") && !ua.contains("windows phone") {
        Some(DesktopOs::Windows)
    } else if ua.contains("linux") && !ua.contains("android") && !ua.contains("cros") {
        Some(DesktopOs::Linux)
    } else {
        None
    }
}

fn desktop_app_section(__scope: &mut RenderScope) -> NodeHandle {
    let detected = crate::platform::user_agent().and_then(|ua| detect_desktop_os(&ua));
    // The detected platform leads as the primary button; the other follows.
    let mut order: Vec<DesktopOs> = detected.into_iter().collect();
    order.extend(DesktopOs::ALL.into_iter().filter(|os| Some(*os) != detected));

    rsx! {
        div { class: "settings-section",
            h2 { class: "settings-h", "Desktop app" }
            p { class: "settings-lede",
                "PlotWeb also runs as an app on Windows and Linux. Sign in with this same account; your projects stay in sync, and the app keeps a copy on your computer."
            }
            div { class: "desktop-dl",
                for os in order.clone() {
                    a {
                        key: os.name(),
                        class: if Some(os) == detected { "primary" } else { "" },
                        href: os.download_url(),
                        {render_tabler_icon(__scope, os.icon(), TablerIconStyle::Outline)}
                        {format!("Download for {}", os.name())}
                    }
                }
                a {
                    class: "quiet",
                    href: RELEASES_URL,
                    target: "_blank",
                    rel: "noopener",
                    "All releases"
                }
            }
            if let Some(os) = detected {
                div { class: "desktop-hint", {os.hint()} }
            }
            if detected.is_none() {
                div { class: "desktop-hint", "There's no build for this device yet. You can download one for a Windows or Linux computer here." }
            }
        }
    }
}

/// The desktop app's counterpart of the download section: which version this is, whether
/// a newer one is on its way (`crate::update`), and where they are published. The desktop
/// shell cannot open links, so the address is shown to be selected and copied.
fn this_app_section(__scope: &mut RenderScope) -> NodeHandle {
    #[cfg(not(target_arch = "wasm32"))]
    use crate::update;
    /// The browser has no updater, and never draws this section.
    #[cfg(target_arch = "wasm32")]
    mod update {
        pub fn available() -> bool { false }
        pub fn enabled() -> bool { false }
        pub fn set_enabled(_: bool) {}
        pub fn message() -> Option<String> { None }
    }
    let automatic = Signal::new(update::enabled());
    let how = if update::available() {
        "New versions are published on GitHub:"
    } else {
        "New versions are published on GitHub: download the one for this computer and use it in place of this one. Your projects stay on this computer and sync again once you sign in."
    };
    rsx! {
        div { class: "settings-section", id: "this-app",
            h2 { class: "settings-h", "Desktop app" }
            p { class: "settings-lede",
                {format!(
                    "This is PlotWeb {} (document schema {}). {how}",
                    crate::client_id::VERSION,
                    crate::client_id::schema(),
                )}
            }
            div { class: "device-url", {format!("{RELEASES_URL}/latest")} }
            if update::available() {
                div { class: "settings-lede", id: "update-status",
                    {|| { automatic.get(); update::message().unwrap_or_default() }}
                }
                Space { h: "sm" }
                Switch {
                    label: "Automatic updates",
                    description: "Download new versions in the background and use them the next time PlotWeb starts.",
                    checked_fn: move || automatic.get(),
                    onchange: move || {
                        let next = !automatic.get();
                        update::set_enabled(next);
                        automatic.set(next);
                    },
                }
            }
        }
    }
}

// ── Devices ─────────────────────────────────────────────────────────────────

/// A device as one row reads it.
#[derive(Clone, PartialEq)]
struct DeviceRow {
    id: String,
    title: String,
    meta: String,
    this_device: bool,
    needs_update: bool,
}

pub(crate) fn platform_name(platform: &str) -> &'static str {
    match platform {
        "web" => "Web browser",
        "linux" => "Linux app",
        "windows" => "Windows app",
        "macos" => "Mac app",
        "desktop" => "Desktop app",
        _ => "Unknown device",
    }
}

fn device_rows(devices: &[DeviceInfo], now: i64) -> Vec<DeviceRow> {
    devices
        .iter()
        .map(|d| {
            let seen = format!(
                "last seen {}",
                crate::pages::dashboard::relative_time(&d.last_seen, now)
            );
            let meta = if d.legacy {
                // An older client says nothing about itself; its user agent is the
                // only thing that tells two of them apart.
                let ua = d
                    .user_agent
                    .as_deref()
                    .map(|ua| match ua.get(..60) {
                        Some(head) if head.len() < ua.len() => format!(" \u{00B7} {head}\u{2026}"),
                        _ => format!(" \u{00B7} {ua}"),
                    })
                    .unwrap_or_default();
                format!("An older PlotWeb that does not report its version \u{00B7} {seen}{ua}")
            } else {
                format!(
                    "Version {} \u{00B7} schema {} \u{00B7} {seen}",
                    if d.client_version.is_empty() { "unknown" } else { &d.client_version },
                    d.schema
                )
            };
            DeviceRow {
                id: d.device_id.clone(),
                title: platform_name(&d.platform).to_string(),
                meta,
                this_device: d.this_device,
                needs_update: d.needs_update,
            }
        })
        .collect()
}

/// "Every device is up to date", or how many are not.
fn devices_summary(devices: &[DeviceInfo]) -> String {
    match devices.iter().filter(|d| d.needs_update).count() {
        0 => "Every device is on the current version.".to_string(),
        1 => "1 device needs updating.".to_string(),
        n => format!("{n} devices need updating."),
    }
}

#[component]
pub fn settings_page() -> NodeHandle {
    let store = use_store::<AppStore>();

    let books: Signal<Vec<Book>> = Signal::new(store.books.get());
    let tokens: Signal<Vec<ApiTokenInfo>> = Signal::new(Vec::new());
    let loaded = Signal::new(false);
    let load_error: Signal<Option<String>> = Signal::new(None);

    let label = Signal::new(String::new());
    let all_books = Signal::new(true);
    let selected: Signal<HashSet<String>> = Signal::new(HashSet::new());
    let form_error: Signal<Option<String>> = Signal::new(None);
    let creating = Signal::new(false);

    // The one-time reveal of a freshly minted token.
    let revealed: Signal<Option<String>> = Signal::new(None);
    let copy_state: Signal<Option<bool>> = Signal::new(None);

    let revoke_target: Signal<Option<(String, String)>> = Signal::new(None);

    let devices: Signal<Option<DevicesResponse>> = Signal::new(None);
    let devices_error: Signal<Option<String>> = Signal::new(None);
    api::get::<DevicesResponse>("/api/devices", move |result| match result {
        Ok(list) => devices.set(Some(list)),
        Err(e) => devices_error.set(Some(e.message)),
    });
    let forget_device = move |id: String| {
        move || {
            let id = id.clone();
            api::delete_req::<serde_json::Value>(&format!("/api/devices/{id}"), move |result| {
                match result {
                    Ok(_) => devices.update(|d| {
                        if let Some(d) = d {
                            d.devices.retain(|x| x.device_id != id);
                        }
                    }),
                    Err(e) => devices_error.set(Some(e.message)),
                }
            });
        }
    };

    // Books first, so a scoped token's titles are known when its row renders.
    api::get::<Vec<Book>>("/api/books", move |books_result| {
        match books_result {
            Ok(list) => books.set(list),
            Err(e) => load_error.set(Some(e.message)),
        }
        api::get::<Vec<ApiTokenInfo>>("/api/tokens", move |result| {
            match result {
                Ok(list) => tokens.set(list),
                Err(e) => load_error.set(Some(e.message)),
            }
            loaded.set(true);
        });
    });

    let back = move || router::navigate(Route::Dashboard);

    let create = move || {
        if creating.get() {
            return;
        }
        let name = label.get().trim().to_string();
        if name.is_empty() {
            form_error.set(Some("Give the token a name, so you can tell it apart later.".into()));
            return;
        }
        let book_ids = if all_books.get() {
            None
        } else {
            let chosen: Vec<String> = books
                .get()
                .iter()
                .filter(|b| selected.get().contains(&b.id))
                .map(|b| b.id.clone())
                .collect();
            if chosen.is_empty() {
                form_error.set(Some("Tick at least one project, or allow all projects.".into()));
                return;
            }
            Some(chosen)
        };
        form_error.set(None);
        creating.set(true);
        let req = CreateApiTokenRequest { label: name, book_ids };
        api::post::<_, CreateApiTokenResponse>("/api/tokens", &req, move |result| {
            creating.set(false);
            match result {
                Ok(resp) => {
                    tokens.update(|list| list.insert(0, resp.info));
                    copy_state.set(None);
                    revealed.set(Some(resp.token));
                    label.set(String::new());
                    all_books.set(true);
                    selected.set(HashSet::new());
                }
                Err(e) => form_error.set(Some(e.message)),
            }
        });
    };

    let copy = move || {
        if let Some(raw) = revealed.get() {
            crate::platform::copy_text(&raw, move |ok| copy_state.set(Some(ok)));
        }
    };

    let done = move || {
        revealed.set(None);
        copy_state.set(None);
    };

    let confirm_revoke = move || {
        let Some((id, _)) = revoke_target.get() else {
            return;
        };
        revoke_target.set(None);
        api::delete_req::<serde_json::Value>(&format!("/api/tokens/{id}"), move |result| {
            match result {
                Ok(_) => tokens.update(|list| list.retain(|t| t.id != id)),
                Err(e) => load_error.set(Some(e.message)),
            }
        });
    };

    rsx! {
        div { class: "settings-page",
            style { {SETTINGS_CSS} }
            style { {DIALOG_CSS} }

            div { class: "settings-topbar",
                ActionIcon {
                    variant: "subtle",
                    size: "sm",
                    onclick: back,
                    {render_tabler_icon(__scope, TablerIcon::ArrowLeft, TablerIconStyle::Outline)}
                }
                Button {
                    variant: "subtle",
                    size: "xs",
                    onclick: back,
                    "Library"
                }
                span { style: "flex: 1;" }
                Title { order: 3, "Settings" }
            }

            div { class: "settings-body",
                div { class: "settings-col",
                    if crate::platform::is_web() {
                        {desktop_app_section(__scope)}
                    }
                    if !crate::platform::is_web() {
                        {this_app_section(__scope)}
                    }

                    div { class: "settings-section", id: "this-device",
                        h2 { class: "settings-h", "This device" }
                        p { class: "settings-lede",
                            "Settings kept on this device only. Your other devices keep their own."
                        }
                        Switch {
                            label: "Split panes",
                            description: "Show up to three columns of panes, up to three high, in a project: the scene you are writing beside its notes, the timeline or another scene. Shift-click something to open it in a new pane beside, Alt-click to open it below.",
                            checked_fn: move || store.split_panes.get(),
                            onchange: move || {
                                let next = !store.split_panes.get();
                                store.split_panes.set(next);
                                crate::panes_settings::persist(next);
                            },
                        }
                        // The browser's columns; the desktop has none to lay text out in.
                        if crate::platform::is_web() {
                            Space { h: "sm" }
                            Switch {
                                label: "Two columns in the editor (experimental)",
                                description: "Lay a scene out like an open book when its pane is wide enough: two columns side by side, turned instead of scrolled.",
                                checked_fn: move || store.editor_columns.get(),
                                onchange: move || {
                                    let next = !store.editor_columns.get();
                                    store.editor_columns.set(next);
                                    crate::editor_columns_settings::persist(next);
                                },
                            }
                        }
                    }

                    div { class: "settings-section devices-section",
                        h2 { class: "settings-h", "Devices" }
                        p { class: "settings-lede",
                            "Every device that has synced with this account, and the version of PlotWeb it last used. Some updates change how projects are stored and need every device on the new version first; this is where you check. Forget a device you no longer use; one still in use reappears the next time it syncs."
                        }

                        div { class: "settings-rule",
                            span { class: "settings-rule-label", "Your devices" }
                            span { class: "settings-rule-line" }
                        }

                        if let Some(err) = devices_error.get() {
                            Text { size: "sm", color: "red", {err} }
                            Space { h: "xs" }
                        }

                        if devices.get().is_some_and(|d| d.devices.is_empty()) {
                            div { class: "token-empty", "No devices have synced yet." }
                        }

                        if let Some(list) = devices.get() {
                            if !list.devices.is_empty() {
                                div { class: "token-meta", style: "margin-bottom: var(--pw-space-xs);",
                                    {devices_summary(&list.devices)}
                                }
                                div { class: "device-list",
                                    for row in device_rows(&list.devices, crate::platform::now_epoch_secs()) {
                                        div {
                                            key: row.id.clone(),
                                            class: "device-row",
                                            div { class: "token-main",
                                                div { class: "token-label",
                                                    {row.title.clone()}
                                                    if row.this_device {
                                                        span { class: "device-badge this", "This device" }
                                                    }
                                                    if row.needs_update {
                                                        span { class: "device-badge update", "Needs update" }
                                                    }
                                                }
                                                div { class: "token-meta", {row.meta.clone()} }
                                            }
                                            if !row.this_device {
                                                Button {
                                                    size: "xs",
                                                    variant: "subtle",
                                                    onclick: forget_device(row.id.clone()),
                                                    "Forget"
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }

                    div { class: "settings-section",
                    h2 { class: "settings-h", "Agent access" }
                    p { class: "settings-lede",
                        "Access tokens let an AI assistant read your projects, organise and write in your notes, and leave review comments. An assistant can add to a note or change a passage in it, but not replace the whole note, and it can never edit your manuscript. Give each assistant its own token, and revoke it when you stop using it."
                    }

                    if let Some(raw) = revealed.get() {
                        div { class: "token-reveal",
                            div { class: "token-reveal-title", "Your new token" }
                            div { class: "token-reveal-warning",
                                "Copy it now and paste it into your assistant's settings. You won't see it again."
                            }
                            div { class: "token-reveal-value", {raw} }
                            div { class: "token-reveal-actions",
                                Button {
                                    size: "xs",
                                    variant: "light",
                                    onclick: copy,
                                    {|| match copy_state.get() {
                                        Some(true) => "Copied",
                                        _ => "Copy",
                                    }}
                                }
                                Button {
                                    size: "xs",
                                    onclick: done,
                                    "Done"
                                }
                                span { class: "token-reveal-hint",
                                    {|| match copy_state.get() {
                                        Some(false) => "Couldn't reach the clipboard here: select the token and copy it by hand.",
                                        _ => "",
                                    }}
                                }
                            }
                        }
                    }

                    div { class: "settings-rule",
                        span { class: "settings-rule-label", "Your tokens" }
                        span { class: "settings-rule-line" }
                    }

                    if let Some(err) = load_error.get() {
                        Text { size: "sm", color: "red", {err} }
                        Space { h: "xs" }
                    }

                    if loaded.get() && tokens.get().is_empty() {
                        div { class: "token-empty", "No tokens yet." }
                    }

                    if !tokens.get().is_empty() {
                        div { class: "token-list",
                            for row in token_rows(&tokens.get(), &books.get()) {
                                div {
                                    key: row.id.clone(),
                                    class: "token-row",
                                    div { class: "token-main",
                                        div { class: "token-label",
                                            {row.label.clone()}
                                            span { class: "token-prefix", {row.prefix.clone()} }
                                        }
                                        div { class: "token-meta", {row.meta.clone()} }
                                    }
                                    Button {
                                        size: "xs",
                                        variant: "subtle",
                                        color: "red",
                                        onclick: {
                                            let id = row.id.clone();
                                            let label = row.label.clone();
                                            move || revoke_target.set(Some((id.clone(), label.clone())))
                                        },
                                        "Revoke"
                                    }
                                }
                            }
                        }
                    }

                    div { class: "settings-rule",
                        span { class: "settings-rule-label", "New token" }
                        span { class: "settings-rule-line" }
                    }

                    div { class: "token-form",
                        TextInput {
                            label: "Name",
                            placeholder: "e.g. Claude on my laptop",
                            value_fn: move || label.get(),
                            oninput: move |v: String| label.set(v),
                            onsubmit: create,
                        }
                        Switch {
                            label: "All projects",
                            description: "Include every project you have now and any you create later.",
                            checked_fn: move || all_books.get(),
                            onchange: move || all_books.update(|v| *v = !*v),
                        }
                        if !all_books.get() {
                            if books.get().is_empty() {
                                div { class: "token-empty", "You don't have any books yet." }
                            }
                            if !books.get().is_empty() {
                                div { class: "token-books",
                                    for book in books.get() {
                                        Checkbox {
                                            key: book.id.clone(),
                                            label: book.title.clone(),
                                            checked_fn: {
                                                let id = book.id.clone();
                                                move || selected.get().contains(&id)
                                            },
                                            onchange: {
                                                let id = book.id.clone();
                                                move || {
                                                    let id = id.clone();
                                                    selected.update(|set| {
                                                        if !set.remove(&id) {
                                                            set.insert(id);
                                                        }
                                                    });
                                                }
                                            },
                                        }
                                    }
                                }
                            }
                        }
                        if let Some(err) = form_error.get() {
                            div { class: "token-form-error", {err} }
                        }
                        div {
                            Button {
                                onclick: create,
                                "Create token"
                            }
                        }
                    }
                    }

                    div { class: "settings-section", id: "settings-reports",
                        h2 { class: "settings-h", "Send feedback" }
                        p { class: "settings-lede",
                            "Tell the people who run PlotWeb about a problem or an idea, and read their replies."
                        }
                        Space { h: "sm" }
                        {crate::pages::reports::entry_buttons(__scope, true)}
                    }

                    div { class: "settings-section", id: "settings-sign-out",
                        h2 { class: "settings-h", "Sign out" }
                        p { class: "settings-lede",
                            {move || match store.current_user.get() {
                                Some(user) => format!("You are signed in as {}.", user.username),
                                None => String::new(),
                            }}
                        }
                        Space { h: "sm" }
                        Button {
                            variant: "default",
                            onclick: move || crate::logout::sign_out(store),
                            "Sign out"
                        }
                    }
                }
            }

            Dialog {
                opened_fn: move || revoke_target.get().is_some(),
                onclose: move || revoke_target.set(None),
                title: {move || {
                    revoke_target.get()
                        .map(|(_, label)| format!("Revoke \"{label}\"?"))
                        .unwrap_or_default()
                }},
                danger: true,
                confirm_label: "Revoke",
                onconfirm: confirm_revoke,
                "Any assistant using this token loses access straight away."
                span { class: "pw-dialog-warning", "This cannot be undone." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: &str, title: &str) -> Book {
        serde_json::from_value(serde_json::json!({
            "id": id, "title": title, "description": "", "created_at": "", "updated_at": "",
            "chapter_count": null,
        }))
        .unwrap()
    }

    #[test]
    fn dates_read_as_day_month_year() {
        assert_eq!(format_date("2026-09-23 14:05:00"), "23 Sep 2026");
        assert_eq!(format_date("2026-01-01 00:00:00"), "1 Jan 2026");
        assert_eq!(format_date("nonsense"), "nonsense");
    }

    #[test]
    fn scope_names_books_or_says_all() {
        let books = vec![book("a", "Alpha"), book("b", "Beta")];
        assert_eq!(scope_label(&None, &books), "All projects");
        assert_eq!(scope_label(&Some(vec!["b".into()]), &books), "Beta");
        assert_eq!(
            scope_label(&Some(vec!["a".into(), "gone".into(), "b".into()]), &books),
            "Alpha, Beta"
        );
        assert_eq!(
            scope_label(&Some(vec!["gone".into()]), &books),
            "No projects (they have been deleted)"
        );
    }
    #[test]
    fn desktop_os_from_user_agent() {
        let win = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
        let linux = "Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0";
        let android = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36";
        let cros = "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 Chrome/131.0 Safari/537.36";
        let mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Version/18.1 Safari/605.1.15";
        let iphone = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148";
        assert_eq!(detect_desktop_os(win), Some(DesktopOs::Windows));
        assert_eq!(detect_desktop_os(linux), Some(DesktopOs::Linux));
        assert_eq!(detect_desktop_os(android), None);
        assert_eq!(detect_desktop_os(cros), None);
        assert_eq!(detect_desktop_os(mac), None);
        assert_eq!(detect_desktop_os(iphone), None);
    }

    fn device(id: &str, platform: &str, version: &str, schema: u32, legacy: bool) -> DeviceInfo {
        DeviceInfo {
            device_id: id.into(),
            platform: platform.into(),
            client_version: version.into(),
            schema,
            user_agent: legacy.then(|| "Mozilla/5.0 (X11; Linux x86_64) Firefox/133.0".into()),
            first_seen: "2026-12-09 10:00:00".into(),
            last_seen: "2026-12-09 10:00:00".into(),
            legacy,
            this_device: false,
            needs_update: schema < plotweb_common::client::CLIENT_SCHEMA,
        }
    }

    #[test]
    fn device_rows_say_what_each_device_is_and_runs() {
        let rows = device_rows(
            &[
                device("d1", "linux", "0.1.0", 7, false),
                device("legacy:ab", "web", "", 0, true),
            ],
            0,
        );
        assert_eq!(rows[0].title, "Linux app");
        assert!(rows[0].meta.starts_with("Version 0.1.0 \u{00B7} schema 7"), "{}", rows[0].meta);
        assert!(!rows[0].needs_update);
        assert_eq!(rows[1].title, "Web browser");
        assert!(rows[1].meta.contains("does not report its version"), "{}", rows[1].meta);
        assert!(rows[1].meta.contains("Firefox"), "the user agent tells legacy rows apart");
        assert!(rows[1].needs_update);
    }

    #[test]
    fn the_summary_counts_devices_that_need_updating() {
        let current = device("d1", "web", "0.1.0", 7, false);
        // A P3–P6 build (schema 2) needs updating too, though it is not locked out.
        let p3 = device("d2", "web", "0.1.0", 2, false);
        assert_eq!(devices_summary(&[current.clone(), p3]), "1 device needs updating.");
        // So does a P7b build (schema 3): held only on binder books (P7c).
        let p7b = device("d3", "linux", "0.1.0", 3, false);
        assert_eq!(devices_summary(&[current.clone(), p7b]), "1 device needs updating.");
        // And a P7c–P8a build (schema 4): it has the binder but no scene card (P8b).
        let p7c = device("d4", "web", "0.1.0", 4, false);
        assert_eq!(devices_summary(&[current.clone(), p7c]), "1 device needs updating.");
        // And a P8b–P9b build (schema 5): it has the card, but shows every surface for
        // the first manuscript only (P9c).
        let p8 = device("d5", "web", "0.1.0", 5, false);
        assert_eq!(devices_summary(&[current.clone(), p8]), "1 device needs updating.");
        // And a P9c build (schema 6): it cannot open a text in a text preset.
        let p9c = device("d6", "web", "0.3.0", 6, false);
        assert_eq!(devices_summary(&[current.clone(), p9c]), "1 device needs updating.");
        let old = device("legacy:ab", "web", "", 0, true);
        assert_eq!(devices_summary(&[current.clone()]), "Every device is on the current version.");
        assert_eq!(devices_summary(&[current, old.clone()]), "1 device needs updating.");
        assert_eq!(devices_summary(&[old.clone(), old]), "2 devices need updating.");
    }

    #[test]
    fn download_urls_name_the_release_assets() {
        assert_eq!(
            DesktopOs::Windows.download_url(),
            "https://github.com/lost-conn/plotweb/releases/latest/download/PlotWeb-windows-x86_64.exe"
        );
        assert_eq!(
            DesktopOs::Linux.download_url(),
            "https://github.com/lost-conn/plotweb/releases/latest/download/PlotWeb-linux-x86_64.AppImage"
        );
    }
}
