use plotweb_common::{Book, Chapter, Note, NoteTree, SharedBook, User};
use rinch_core::Signal;

#[derive(Clone, Copy)]
pub struct AppStore {
    pub current_user: Signal<Option<User>>,
    pub current_route: Signal<Route>,
    pub books: Signal<Vec<Book>>,
    pub shared_books: Signal<Vec<SharedBook>>,
    pub current_book: Signal<Option<Book>>,
    pub chapters: Signal<Vec<Chapter>>,
    pub notes: Signal<Vec<Note>>,
    pub note_tree: Signal<Option<NoteTree>>,
    pub loading: Signal<bool>,
    pub error: Signal<Option<String>>,
    pub dark_mode: Signal<bool>,
    pub sidebar_open: Signal<bool>,
    /// Copies of documents this device kept when the server replaced them
    /// (`local_store::rescued_copies`), as `(doc_id, slot)`.
    ///
    /// Non-empty means this browser was holding writing the server had never seen.
    /// Nothing in the UI used to say so, which is how a lost session looked identical
    /// to a session that simply ended.
    pub rescued: Signal<Vec<(String, String)>>,
    /// The rescue currently open in the viewer, with its projected text.
    pub rescue_open: Signal<Option<(String, String)>>,
    pub rescue_text: Signal<Option<String>>,
    /// The body text of each chapter loaded in an editor, by body document id: one entry
    /// per open body (one per pane at most, P10b; `pages::book::panes::note_open_body`).
    ///
    /// The comparison base for a rescued copy. It cannot come from `chapters`: under
    /// local-first that list is projected from the `book:` structure document, which
    /// carries order and titles but no body text. The editor's own content is the only
    /// thing on this device that knows what the chapter currently says.
    pub open_body: Signal<std::collections::HashMap<String, String>>,
    /// The signed-in account's custom spellcheck words — the ones they told the
    /// editor were not mistakes.
    ///
    /// Mirrored local-first (see [`crate::local_dictionary`]): this signal is the
    /// render-side copy, local storage is the durable one, and the server holds the
    /// union across devices.
    pub user_dictionary: Signal<Vec<String>>,
    /// Which manuscripts of the open project are not spellchecked (synced with it;
    /// `binder_model::Spelling`).
    pub spelling: Signal<crate::binder_model::Spelling>,
    /// The bars of the book page collapsed on this device (see [`crate::chrome_settings`]).
    pub collapsed: Signal<crate::chrome_settings::Collapsed>,
    /// Whether a project's page can show panes side by side on **this device** (phase P,
    /// P10c; see [`crate::panes_settings`]). On by default since P10f; a device that turned
    /// it off keeps it off.
    pub split_panes: Signal<bool>,
    /// Whether **this device** lays a scene out in two columns where the pane has room
    /// (experimental, web only, off by default; see [`crate::editor_columns_settings`]).
    pub editor_columns: Signal<bool>,
    /// Books this build is too old to sync: the server answered `426` for them, so the
    /// sync engine holds them (no requests, nothing replaced, edits kept here) until a
    /// reload. Drives the "needs a newer PlotWeb" banner. See `sync`'s upgrade hold.
    pub sync_holds: Signal<Vec<SyncHold>>,
    /// One line about the open book's structure the author must hear (phase P, P3): a
    /// structure edit that was refused (a sync conflict), or what the legacy replay
    /// could not carry over. Dismissable; cleared when a book is entered.
    pub structure_notice: Signal<Option<String>>,
    /// Books whose structure document (`book:`/`project:`) holds edits the server has
    /// not confirmed yet (phase P, P7b): what a settings save says "Saved on this
    /// device" by while it is offline, until sync confirms it.
    pub structure_unsent: Signal<Vec<String>>,
    /// Body documents (`chapter:`/`note:`/`node:`) whose edits are on this device only: the
    /// last attempt to send them failed or was refused. "Saved" says "on this device" for
    /// them until the server takes them. See `sync::publish_bodies_kept`.
    pub bodies_kept: Signal<Vec<String>>,
    /// Documents holding work this device could not store when it last tried (its storage is
    /// full, say), until it can. Drives the banner that says so, on every page. See
    /// `unstored::publish_not_stored`.
    pub not_stored: Signal<Vec<NotStored>>,
    /// The open book's binder (phase P, P7c): `Some` only for a book whose binder is
    /// switched on (`Book::binder`) and whose project is open here. Built from the
    /// project after every local op and every merged sync round
    /// (`local_book::project`).
    pub binder: Signal<Option<crate::binder_model::BinderView>>,
    /// How the text of each of the open project's presets looks
    /// (`plotweb_common::text_preset`): of any project open here, its binder on or not. Empty
    /// for a book that is none, whose texts then show as normal text.
    pub text_presets: Signal<plotweb_common::text_preset::Looks>,
    /// The same presets as they are listed, with their names: for the author's own controls.
    pub preset_list: Signal<Vec<plotweb_common::text_preset::Preset>>,
    /// The book the page has open and the document its structure is read from, set each
    /// time its view is rebuilt (`local_book::project`); `None` while it is opening.
    /// With `binder` it says whether the page shows the binder or, read-only, a plain
    /// list (`pages::book::plain_list`, P7d).
    pub opened: Signal<Option<(String, crate::local_book::Structure)>>,
    /// This device would not open its storage for the open page (a browser set to block
    /// it), so its project cannot be edited here (`local_book::enter`).
    pub no_storage: Signal<bool>,
    /// This tab let go of its account because another tab of the browser signed out or in
    /// as someone else (`account::follow_other_tab`): the sign-in page says why.
    pub signed_elsewhere: Signal<bool>,
    /// The author signed out but the server could not be reached, so the session there is
    /// still open until it is (`logout`): the sign-in page says so.
    pub logout_unconfirmed: Signal<bool>,
    /// Whether the account shown is the server's word or this device's (`crate::session`).
    pub session: Signal<crate::session::Phase>,
    /// Moves when the server can be reached again after it could not.
    pub reached: Signal<u32>,
    /// The open book's included sections as the server lists them (`/sections`: nested
    /// ones too, in reading order), without their text: what a book whose project is not
    /// on this device lists beside its chapters (`pages/book/plain_list.rs`).
    pub sections: Signal<Vec<Chapter>>,
    /// What is typed on the Send feedback page and not sent yet (`pages::reports`): kept
    /// while the author looks elsewhere, dropped with the account (`account::forget`).
    pub report_draft: Signal<ReportDraft>,
    /// Word counts by body document (`GET /api/books/{id}/word-counts`), with the open
    /// body's live count laid over them. Read by the binder only.
    pub word_counts: Signal<std::collections::HashMap<String, u64>>,
    /// The open project's word count goals and where each stands, by manuscript: only
    /// manuscripts that have one, so empty for most projects (`crate::word_goals`).
    pub word_goals: Signal<std::collections::BTreeMap<String, crate::word_goals::Shown>>,
}

/// A problem or an idea being written (`AppStore::report_draft`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReportDraft {
    pub kind: plotweb_common::reports::ReportKind,
    pub text: String,
}

impl Default for ReportDraft {
    fn default() -> Self {
        Self { kind: plotweb_common::reports::ReportKind::Bug, text: String::new() }
    }
}

/// A document with work this device could not store (`AppStore::not_stored`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotStored {
    /// `project:…`, `chapter:…`, `note:…`, `node:…`.
    pub doc_id: String,
    /// The server has confirmed that it holds all of it.
    pub on_server: bool,
}

/// One book held for an upgrade (`AppStore::sync_holds`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncHold {
    pub book_id: String,
    /// The client schema the server asked for.
    pub required_schema: u32,
    /// Documents of the book holding edits the server has not confirmed.
    pub unsent: usize,
}

impl AppStore {
    pub fn new() -> Self {
        Self {
            current_user: Signal::new(None),
            current_route: Signal::new(Route::Login),
            books: Signal::new(Vec::new()),
            shared_books: Signal::new(Vec::new()),
            current_book: Signal::new(None),
            chapters: Signal::new(Vec::new()),
            notes: Signal::new(Vec::new()),
            note_tree: Signal::new(None),
            loading: Signal::new(true),
            error: Signal::new(None),
            dark_mode: Signal::new(true),
            sidebar_open: Signal::new(true),
            rescued: Signal::new(Vec::new()),
            rescue_open: Signal::new(None),
            rescue_text: Signal::new(None),
            open_body: Signal::new(std::collections::HashMap::new()),
            user_dictionary: Signal::new(Vec::new()),
            spelling: Signal::new(Default::default()),
            collapsed: Signal::new(Default::default()),
            split_panes: Signal::new(true),
            editor_columns: Signal::new(false),
            sync_holds: Signal::new(Vec::new()),
            structure_unsent: Signal::new(Vec::new()),
            bodies_kept: Signal::new(Vec::new()),
            not_stored: Signal::new(Vec::new()),
            structure_notice: Signal::new(None),
            binder: Signal::new(None),
            text_presets: Signal::new(Default::default()),
            preset_list: Signal::new(Vec::new()),
            opened: Signal::new(None),
            no_storage: Signal::new(false),
            signed_elsewhere: Signal::new(false),
            logout_unconfirmed: Signal::new(false),
            session: Signal::new(Default::default()),
            reached: Signal::new(0),
            sections: Signal::new(Vec::new()),
            report_draft: Signal::new(ReportDraft::default()),
            word_counts: Signal::new(std::collections::HashMap::new()),
            word_goals: Signal::new(std::collections::BTreeMap::new()),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Route {
    Login,
    Register,
    /// Request a password-reset link (enter email).
    ForgotPassword,
    /// Redeem a reset token from an emailed link (`/reset-password/{token}`).
    ResetPassword(String),
    Dashboard,
    /// Account settings (`/settings`) — currently agent access tokens.
    Settings,
    /// Send a problem or an idea to whoever runs PlotWeb, and read their replies
    /// (`/reports`).
    Reports,
    /// Every report users sent (`/reports/inbox`): the server lets only the accounts it
    /// names read them.
    ReportsInbox,
    /// A project (phase P, P6), by its id (the book id: the REST API keeps `/api/books`).
    /// A one-manuscript project — every project until P9 — opens straight into its
    /// manuscript, exactly as a book did. `/project/{id}`; the old `/book/{id}` still
    /// opens it (bookmarks) and is rewritten to the new path once the session is checked.
    Project(String),
    Reader(String),
    /// Everything a beta reader has left through their link (`/read/{token}/feedback`):
    /// over the reader's text, which stays where it was ([`Route::is_page_of`]).
    ReaderFeedback(String),
    /// Author "preview as reader" for a book (by book_id), using the improved
    /// paginated reader without feedback/progress persistence. The second field names the
    /// manuscript (phase P, P9c; `/preview/{book}/{manuscript}`), only for a project with
    /// several: `None` is the primary, the path as it always was. The third is the section
    /// to open it at (`?section={id}`), none for the contents.
    ReaderPreview(String, Option<String>, Option<String>),
    ThemePreview,
    /// Phase-0 dev spike: the rinch-editor-view rich-text editor (`/editor-spike`).
    EditorSpike,
    /// Phase-0 dev spike: OPFS + Automerge persistence (`/opfs-spike`).
    OpfsSpike,
}

impl Route {
    /// Whether the route shows an account's own things (its projects, its settings): only
    /// to whoever is signed in. The beta reader, the sign-in pages and the dev previews do
    /// not ([`crate::router::guard`]).
    pub fn needs_account(&self) -> bool {
        matches!(
            self,
            Route::Dashboard
                | Route::Settings
                | Route::Reports
                | Route::ReportsInbox
                | Route::Project(_)
                | Route::ReaderPreview(..)
        )
    }

    /// Whether going from `other` to here stays on the page that is open: the reader's text
    /// and everything they left on it, of one link, are one page.
    pub fn is_page_of(&self, other: &Route) -> bool {
        use Route::{Reader, ReaderFeedback};
        matches!((self, other), (Reader(a) | ReaderFeedback(a), Reader(b) | ReaderFeedback(b)) if a == b)
    }

    pub fn to_path(&self) -> String {
        match self {
            Route::Dashboard => "/".into(),
            Route::Settings => "/settings".into(),
            Route::Reports => "/reports".into(),
            Route::ReportsInbox => "/reports/inbox".into(),
            Route::Login => "/login".into(),
            Route::Register => "/register".into(),
            Route::ForgotPassword => "/forgot-password".into(),
            Route::ResetPassword(token) => format!("/reset-password/{}", token),
            Route::Project(id) => format!("/project/{}", id),
            Route::Reader(token) => format!("/read/{}", token),
            Route::ReaderFeedback(token) => format!("/read/{}/feedback", token),
            Route::ReaderPreview(book_id, ms, section) => {
                let ms = ms.as_ref().map(|ms| format!("/{ms}")).unwrap_or_default();
                let at = section.as_ref().map(|id| format!("?section={id}")).unwrap_or_default();
                format!("/preview/{book_id}{ms}{at}")
            }
            Route::ThemePreview => "/theme".into(),
            Route::EditorSpike => "/editor-spike".into(),
            Route::OpfsSpike => "/opfs-spike".into(),
        }
    }

    /// The route of a path, with its query (`/preview/{book}?section={id}`) if it has one.
    pub fn from_path(path: &str) -> Self {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let path = path.trim_end_matches('/');
        match path {
            "" | "/" => Route::Dashboard,
            "/login" => Route::Login,
            "/register" => Route::Register,
            "/settings" => Route::Settings,
            "/reports" => Route::Reports,
            "/reports/inbox" => Route::ReportsInbox,
            "/forgot-password" => Route::ForgotPassword,
            "/theme" => Route::ThemePreview,
            "/editor-spike" => Route::EditorSpike,
            "/opfs-spike" => Route::OpfsSpike,
            _ if path.starts_with("/reset-password/") => {
                let token = &path[16..];
                if token.is_empty() {
                    Route::Login
                } else {
                    Route::ResetPassword(token.to_string())
                }
            }
            _ if path.starts_with("/project/") || path.starts_with("/book/") => {
                let id = path
                    .strip_prefix("/project/")
                    .or_else(|| path.strip_prefix("/book/"))
                    .unwrap_or_default();
                if id.is_empty() {
                    Route::Dashboard
                } else {
                    Route::Project(id.to_string())
                }
            }
            _ if path.starts_with("/read/") => {
                let token = &path[6..];
                if token.is_empty() {
                    Route::Dashboard
                } else if let Some(token) = token.strip_suffix("/feedback").filter(|t| !t.is_empty()) {
                    Route::ReaderFeedback(token.to_string())
                } else {
                    Route::Reader(token.to_string())
                }
            }
            _ if path.starts_with("/preview/") => {
                // `/preview/{book}` or `/preview/{book}/{manuscript}`; anything after the
                // manuscript is dropped (it previews that manuscript, never quietly the
                // primary), and a path whose manuscript is empty opens nothing.
                let mut parts = path[9..].split('/');
                let id = parts.next().unwrap_or_default();
                let ms = parts.next();
                match (id, ms) {
                    ("", _) | (_, Some("")) => Route::Dashboard,
                    (id, ms) => {
                        let section = query
                            .split('&')
                            .find_map(|part| part.strip_prefix("section="))
                            .filter(|id| !id.is_empty());
                        Route::ReaderPreview(id.to_string(), ms.map(str::to_string), section.map(str::to_string))
                    }
                }
            }
            _ => Route::Dashboard,
        }
    }
}

#[cfg(test)]
mod route_paths {
    use super::Route;

    #[test]
    fn a_project_has_its_own_path_and_the_old_book_path_still_opens_it() {
        let id = "0b5c47aa-1f3a-4b33-9c00-000000000001";
        assert_eq!(Route::Project(id.into()).to_path(), format!("/project/{id}"));
        assert_eq!(Route::from_path(&format!("/project/{id}")), Route::Project(id.into()));
        assert_eq!(Route::from_path(&format!("/project/{id}/")), Route::Project(id.into()));
        // Bookmarks from before P6.
        assert_eq!(Route::from_path(&format!("/book/{id}")), Route::Project(id.into()));
        assert_eq!(Route::from_path("/project/"), Route::Dashboard);
        assert_eq!(Route::from_path("/book/"), Route::Dashboard);
    }

    #[test]
    fn the_report_pages_have_paths_and_need_an_account() {
        for route in [Route::Reports, Route::ReportsInbox] {
            assert_eq!(Route::from_path(&route.to_path()), route);
            assert!(route.needs_account());
        }
    }

    #[test]
    fn a_readers_feedback_has_an_address_and_is_one_page_with_their_text() {
        let (text, all) = (Route::Reader("t1".into()), Route::ReaderFeedback("t1".into()));
        assert_eq!(all.to_path(), "/read/t1/feedback");
        assert_eq!(Route::from_path("/read/t1/feedback/"), all);
        assert_eq!(Route::from_path("/read/t1"), text);
        assert!(!all.needs_account());
        assert!(all.is_page_of(&text) && text.is_page_of(&all));
        assert!(!all.is_page_of(&Route::Reader("t2".into())));
        // Any other page is made anew, as it always was.
        assert!(!Route::Project("p".into()).is_page_of(&Route::Project("p".into())));
    }

    #[test]
    fn a_preview_names_its_manuscript_only_when_given_one() {
        let id = "0b5c47aa-1f3a-4b33-9c00-000000000001";
        assert_eq!(Route::ReaderPreview(id.into(), None, None).to_path(), format!("/preview/{id}"));
        assert_eq!(Route::from_path(&format!("/preview/{id}")), Route::ReaderPreview(id.into(), None, None));
        assert_eq!(Route::ReaderPreview(id.into(), Some("ms2".into()), None).to_path(), format!("/preview/{id}/ms2"));
        assert_eq!(Route::from_path(&format!("/preview/{id}/ms2")), Route::ReaderPreview(id.into(), Some("ms2".into()), None));
        assert_eq!(Route::from_path(&format!("/preview/{id}/")), Route::ReaderPreview(id.into(), None, None));
        // More after the manuscript: that manuscript still, never the primary.
        assert_eq!(Route::from_path(&format!("/preview/{id}/ms2/extra")), Route::ReaderPreview(id.into(), Some("ms2".into()), None));
        assert_eq!(Route::from_path(&format!("/preview/{id}//extra")), Route::Dashboard);
    }

    #[test]
    fn a_preview_can_name_the_section_it_opens_at() {
        let id = "0b5c47aa-1f3a-4b33-9c00-000000000001";
        for (ms, path) in [(None, format!("/preview/{id}?section=s1")), (Some("ms2".to_string()), format!("/preview/{id}/ms2?section=s1"))] {
            let route = Route::ReaderPreview(id.into(), ms, Some("s1".into()));
            assert_eq!(route.to_path(), path);
            assert_eq!(Route::from_path(&path), route);
        }
        // A query that names none, and one on a page that takes none.
        assert_eq!(Route::from_path(&format!("/preview/{id}?section=")), Route::ReaderPreview(id.into(), None, None));
        assert_eq!(Route::from_path(&format!("/preview/{id}/?utm=x&section=s1")), Route::ReaderPreview(id.into(), None, Some("s1".into())));
        assert_eq!(Route::from_path(&format!("/project/{id}?section=s1")), Route::Project(id.into()));
    }
}
