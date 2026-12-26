use serde::{Deserialize, Deserializer, Serialize};

pub mod client;
pub mod markdown;
pub mod reports;
pub mod text_preset;
pub use markdown::markdown_to_html;

/// Custom deserializer for `Option<Option<T>>` fields in update requests.
/// Makes JSON `null` deserialize as `Some(None)` (meaning "set to null")
/// rather than `None` (meaning "don't update").
fn deserialize_double_option<'de, T, D>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Ok(Some(Option::deserialize(deserializer)?))
}

// ── User ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
    pub email: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub remember_me: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub email: String,
    pub password: String,
}

/// Body for `POST /api/auth/forgot-password` — request a reset link by email.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ForgotPasswordRequest {
    pub email: String,
}

/// Body for `POST /api/auth/reset-password` — redeem a token for a new password.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResetPasswordRequest {
    pub token: String,
    pub new_password: String,
}

// ── Font Settings ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct FontSettings {
    pub h1: Option<String>,
    pub h2: Option<String>,
    pub h3: Option<String>,
    pub body: Option<String>,
    pub quote: Option<String>,
    pub code: Option<String>,
    pub paragraph_spacing: Option<f64>,
    pub paragraph_indent: Option<f64>,
    pub heading_indent: Option<f64>,
}

// ── Book ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Book {
    pub id: String,
    pub title: String,
    pub description: String,
    pub created_at: String,
    pub updated_at: String,
    pub chapter_count: Option<i64>,
    #[serde(default)]
    pub word_count: Option<u64>,
    pub font_settings: Option<FontSettings>,
    #[serde(default)]
    pub cover_image: Option<String>,
    /// Whether this book reads from the canonical CRDT rather than git.
    ///
    /// The client needs this to tell the author the truth about where their writing
    /// goes: for a cut-over book, sync is how an edit reaches the server, so a device
    /// with sync off is writing only to itself. Nothing in the UI used to say that, and
    /// "Saved" meant two different things depending on a flag the author could not see.
    #[serde(default)]
    pub cutover: bool,
    /// The book's calendar — how a note's time reads. `None` for every book that never
    /// set one, which reads through [`Calendar::default`]; so a book that never touches
    /// the calendar serialises exactly as it did before there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub calendar: Option<Calendar>,
    /// How the timeline's event ribbon draws a parent event against its children —
    /// see [`SpanRule`]. `None` for every book that never chose, which reads as
    /// [`SpanRule::Fit`]; stored beside the calendar and absent in exactly the same way,
    /// so a book that never touches it serialises as it did before there was one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span_rule: Option<SpanRule>,
    /// Which document carries this book's structure (phase P, P3). `book` (the
    /// default, and absent on the wire) for every book today; `project` once the server
    /// serves the book from its `project:{id}` document. A schema-2 client switches to
    /// the project document when it reads `project` here; an older client never gets
    /// this far for such a book (its writes and syncs answer 426).
    #[serde(default, skip_serializing_if = "StructureModel::is_book")]
    pub model: StructureModel,
    /// The project's manuscripts, in the project's order, each with its word count
    /// (phase P, P6: what the dashboard's project card lists). A book served from
    /// `book:` is one manuscript. Every project has exactly one until P9; an empty list
    /// is a project with no manuscript yet. `None` (absent on the wire) when the server
    /// could not tell, or from a server before P6: read it as one manuscript holding
    /// `word_count`. Additive: older clients ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscripts: Option<Vec<ManuscriptSummary>>,
    /// Notes in the project: live nodes outside every manuscript (phase P, P6). `None`
    /// when unknown (absent on the wire).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_count: Option<u64>,
    /// `Some(true)` when the book's binder is switched on (phase P, P7a:
    /// `PLOTWEB_BINDER_BOOKS`, and a pre-binder backup covers it). Such a book requires
    /// client schema 3; a P7c client shows the binder for it. Absent on the wire for
    /// every other book, so nothing changes for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binder: Option<bool>,
}

/// One manuscript of a project as the dashboard card shows it (phase P, P6) — see
/// [`Book::manuscripts`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManuscriptSummary {
    /// The manuscript's root node id (a migrated book's is the book's own id).
    pub id: String,
    pub title: String,
    /// Words in the manuscript's **included** sections (the count P5's dashboard
    /// shows: nothing excluded, trashed or outside the manuscript).
    pub word_count: u64,
    /// Its chapters, counted as [`Book::chapter_count`] counts the primary's (its
    /// included sections at the level named "Chapter", else its top level), with this
    /// manuscript's own level stack (phase P, P9a). `None` from an older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_count: Option<u64>,
}

impl Book {
    /// The manuscripts a card shows: [`Book::manuscripts`], or when the server did not
    /// say (an older server, a list built offline), the book itself as one manuscript.
    pub fn card_manuscripts(&self) -> Vec<ManuscriptSummary> {
        match &self.manuscripts {
            Some(list) => list.clone(),
            None => vec![ManuscriptSummary {
                id: self.id.clone(),
                title: self.title.clone(),
                word_count: self.word_count.unwrap_or(0),
                chapter_count: self.chapter_count.map(|n| n.max(0) as u64),
            }],
        }
    }
}

/// Where a book's structure lives — see [`Book::model`].
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum StructureModel {
    /// The `book:{id}` document (every book before phase P's flip).
    #[default]
    Book,
    /// The `project:{id}` document (phase P).
    Project,
}

impl StructureModel {
    pub fn is_book(&self) -> bool {
        *self == StructureModel::Book
    }

    pub fn is_project(&self) -> bool {
        *self == StructureModel::Project
    }
}

/// The per-book rule for drawing a nested event against its parent on the ribbon.
///
/// Every rule is applied **when drawing** only. None of them ever rewrites a typed span:
/// a fitted parent's dates are what the ribbon computes, not what the note stores.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum SpanRule {
    /// A parent is drawn across its own dates plus its children's (fitted, recursively),
    /// unless the parent is [`Note::pinned`]. The default.
    #[default]
    Fit,
    /// A parent's typed dates win; a child running past them is drawn cut off at the
    /// parent's edge, with a marker. A parent with no dates of its own clamps nothing.
    Clamp,
    /// Everything is drawn as typed; a child escaping its parent pokes out and is flagged.
    Free,
}

impl SpanRule {
    /// The rule a book actually draws with: its own, or [`SpanRule::Fit`].
    pub fn effective(rule: Option<SpanRule>) -> SpanRule {
        rule.unwrap_or_default()
    }

    /// The word stored for it — `meta.span_rule` in the `book:` document, and the JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            SpanRule::Fit => "fit",
            SpanRule::Clamp => "clamp",
            SpanRule::Free => "free",
        }
    }

    /// Read a stored word back. Anything else is `None` — which draws as
    /// [`SpanRule::Fit`], never as an error.
    pub fn parse(word: &str) -> Option<SpanRule> {
        match word {
            "fit" => Some(SpanRule::Fit),
            "clamp" => Some(SpanRule::Clamp),
            "free" => Some(SpanRule::Free),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBookRequest {
    pub title: String,
    pub description: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateBookRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub font_settings: Option<FontSettings>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub cover_image: Option<Option<String>>,
    /// A patch, like `cover_image`: absent leaves the calendar alone, `null` returns the
    /// book to the default calendar, a value replaces it whole.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub calendar: Option<Option<Calendar>>,
    /// A patch, like `calendar`: absent leaves the rule alone, `null` returns the book to
    /// the default ([`SpanRule::Fit`]), a value sets it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub span_rule: Option<Option<SpanRule>>,
    /// The manuscript whose typography `font_settings` is (phase P, P9a); absent is the
    /// primary, as every older client means it. Not a live manuscript: 404.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscript: Option<String>,
}

// ── Chapter ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Chapter {
    pub id: String,
    pub book_id: String,
    pub title: String,
    pub content: String,
    pub sort_order: i64,
    #[serde(default)]
    pub word_count: u64,
    pub created_at: String,
    pub updated_at: String,
}

/// A chapter as the author's lists give it (`/chapters`, `/sections`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Listed {
    #[serde(flatten)]
    pub chapter: Chapter,
    /// The server holds its text and cannot read it: `content` is empty and is not the
    /// chapter's. Only in the answer to `?unreadable=mark`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreadable: bool,
}

impl Listed {
    /// `chapters`, those among `unreadable` marked.
    pub fn mark(chapters: Vec<Chapter>, unreadable: &std::collections::BTreeSet<String>) -> Vec<Listed> {
        chapters
            .into_iter()
            .map(|chapter| Listed { unreadable: unreadable.contains(&chapter.id), chapter })
            .collect()
    }
}

/// What `GET …/chapters/{id}` says (500) of a chapter whose text it holds and cannot read.
/// The client knows the case by it: never reworded.
pub const CHAPTER_UNREADABLE: &str = "this chapter could not be read";

/// [`CHAPTER_UNREADABLE`], for `GET …/notes/{id}`.
pub const NOTE_UNREADABLE: &str = "this note could not be read";

/// What the sync routes say (500) of a body whose stored copy cannot be read, when the
/// request cannot replace it.
pub const BODY_UNREADABLE: &str = "unreadable_body";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateChapterRequest {
    pub title: String,
}

/// What a body write actually did, returned by the chapter/note update routes.
///
/// A save that reaches the server and persists nothing used to answer `200 {"ok":true}`
/// — the client showed "Saved" while the content went nowhere, and it stayed invisible
/// for two days. The write path can legitimately take several routes (git, the
/// canonical document, or deliberately neither when the client's own sync engine is
/// carrying the body), so the response says which one it took rather than asserting
/// success.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SaveReceipt {
    /// The content was written to the git store.
    pub git: bool,
    /// The content was applied to the canonical CRDT document.
    pub canonical: bool,
    /// The server deliberately left this content to the client's sync engine, having
    /// confirmed the canonical document is one it can actually read and write.
    pub deferred_to_sync: bool,
    /// Author-facing explanation of a degraded or refused write. Present when a
    /// cut-over book's canonical document could not carry the edit after all, and when
    /// nothing was persisted at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

impl SaveReceipt {
    /// Whether this request's content is accounted for: written somewhere durable, or
    /// knowingly left to a sync engine that can deliver it.
    pub fn is_durable(&self) -> bool {
        self.git || self.canonical || self.deferred_to_sync
    }
}


#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateChapterRequest {
    pub title: Option<String>,
    /// Absent for a cut-over book: there, sync is the only writer of a body, so a
    /// whole-state copy can only be a stale duplicate of what the ops already said.
    ///
    /// This used to be accompanied by a `sync_owned` declaration, and the two of them
    /// were a negotiation between two writers over who should stand down — a
    /// negotiation whose failures cost, in order, two days of silently dropped writes,
    /// the reappearing-text bug, and a writing session. There is one writer now, so
    /// there is nothing to declare.
    pub content: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReorderChaptersRequest {
    pub chapter_ids: Vec<String>,
}

// ── Beta Reader ──

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BetaReaderLink {
    pub id: String,
    pub book_id: String,
    pub token: String,
    pub reader_name: String,
    pub max_chapter_index: Option<i64>,
    pub active: bool,
    pub created_at: String,
    #[serde(default)]
    pub pinned_commit: Option<String>,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// The manuscript the link reads (phase P, P9a); absent for a link on the primary,
    /// which is every link made before P9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscript_id: Option<String>,
    /// Its reader may download the book ([`BetaReaderView::downloads`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_downloads: bool,
    /// How far it reads, in the words of its manuscript; absent for a link with no limit,
    /// and from an older server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<LinkLimit>,
}

/// A limited beta link's stop ([`link_limit`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LinkLimit {
    /// The chapter or scene chosen; absent for a count
    /// ([`BetaReaderLink::max_chapter_index`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    /// The title of what it stops after now; absent when nothing is readable, or when that
    /// could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// The chosen one's title, once it is gone from the manuscript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gone: Option<String>,
}

/// A place a beta link may stop at: `GET /api/books/{id}/beta-links/{link}/outline`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LinkPlace {
    pub id: String,
    pub title: String,
    /// 1 for the manuscript's top level.
    pub depth: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBetaLinkRequest {
    pub reader_name: String,
    /// The first so many of its top level (a place, from 0). Beside a `limit_node` it is
    /// what a server from before there were nodes goes by, and says no more than it.
    pub max_chapter_index: Option<i64>,
    /// The chapter or scene its reader may read up to, and it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_node: Option<String>,
    #[serde(default)]
    pub pinned_commit: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    /// The manuscript the link reads (phase P, P9a); absent is the primary. Not a live
    /// manuscript of the book: 404.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manuscript_id: Option<String>,
    /// Absent is off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_downloads: bool,
}

/// A patch of a link: a field left out is left as it is, and `null` clears the ones that
/// can be cleared. An unchanged field must not be written as `null`, hence the
/// `skip_serializing_if`s. Clients from before that did write every field: the server
/// reads theirs by its shape (`routes::beta::update_link`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateBetaLinkRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reader_name: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub max_chapter_index: Option<Option<i64>>,
    /// As [`CreateBetaLinkRequest::limit_node`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub pinned_commit: Option<Option<String>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub username: Option<Option<String>>,
    /// Absent (every client from before the setting) leaves it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_downloads: Option<bool>,
}

/// A comment anchored to a passage of a chapter.
///
/// Most come from beta readers (through a [`BetaReaderLink`]); some come from the
/// author's own AI agent over the MCP endpoint, as review comments. The two share one
/// shape so the author's feedback rail treats them alike — [`BetaFeedback::source`]
/// is what tells them apart. Agent feedback has an empty `link_id` (it arrived through
/// no link) and `reader_name` is the agent's token label as it was when it commented.
/// Beta readers never see agent feedback.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BetaFeedback {
    pub id: String,
    pub link_id: String,
    pub chapter_id: String,
    pub selected_text: String,
    pub context_block: String,
    pub comment: String,
    pub reader_name: String,
    pub resolved: bool,
    pub created_at: String,
    pub replies: Vec<BetaFeedbackReply>,
    /// Who left it: [`FEEDBACK_SOURCE_READER`] or [`FEEDBACK_SOURCE_AGENT`]. Absent on
    /// anything written before agents could comment, which were all readers.
    #[serde(default = "default_feedback_source")]
    pub source: String,
    /// Where its passage is in the text's document. The author's only, and only while that
    /// document is the one it was made in; without it the quote is searched for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<feedback_place::FeedbackAnchor>,
}

/// What a live beta link answers (403) while its manuscript is in the trash (phase P,
/// P9a/P9d, Q9): it reads again once the manuscript is restored. The reader shows its own
/// words for it (`plotweb-web`, `pages::reader::beta_error_text`).
pub const MANUSCRIPT_PAUSED: &str = "this manuscript is not available right now";

/// [`BetaFeedback::source`] for a beta reader's comment.
pub const FEEDBACK_SOURCE_READER: &str = "reader";
/// [`BetaFeedback::source`] for a review comment left by the author's AI agent.
pub const FEEDBACK_SOURCE_AGENT: &str = "agent";
/// [`BetaFeedbackReply::author_type`] for a reply left by the author's AI agent
/// (alongside `"owner"` and `"reader"`).
pub const REPLY_AUTHOR_AGENT: &str = "agent";

fn default_feedback_source() -> String {
    FEEDBACK_SOURCE_READER.to_string()
}

impl BetaFeedback {
    /// Whether this comment came from the author's AI agent rather than a reader.
    pub fn is_agent(&self) -> bool {
        self.source == FEEDBACK_SOURCE_AGENT
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBetaFeedbackRequest {
    pub chapter_id: String,
    pub selected_text: String,
    pub context_block: String,
    pub comment: String,
    /// Where in the section's text, as this reader has it, the words were selected. Older
    /// clients do not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<feedback_place::TextSpot>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BetaFeedbackReply {
    pub id: String,
    pub feedback_id: String,
    pub author_type: String,
    pub author_name: String,
    pub content: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBetaReplyRequest {
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BetaReaderView {
    pub book_title: String,
    pub book_description: String,
    pub reader_name: String,
    pub chapters: Vec<BetaChapterSummary>,
    pub font_settings: Option<FontSettings>,
    #[serde(default)]
    pub cover_image: Option<String>,
    /// Improved reader mode: the chapter/page the reader last left off at, and
    /// their saved bookmarks. `last_chapter_id` is `None`/`last_page` is 0 when
    /// nothing has been read yet.
    #[serde(default)]
    pub last_chapter_id: Option<String>,
    #[serde(default)]
    pub last_page: i64,
    #[serde(default)]
    pub bookmarks: Vec<BetaBookmark>,
    /// The manuscript composed into pages ([`tree::compose`]): chapters with their
    /// scenes in them, title pages for parts. Absent when each entry of `chapters` is a
    /// page of its own (a flat book, a copy pinned before pages existed) and from older
    /// servers: read it as that, each section fetched from `…/chapters/{id}`. `chapters`
    /// always stays the section list older readers open one by one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<Vec<ReaderPage>>,
    /// This link's reader may download the book (`GET /api/beta/{token}/download`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub downloads: bool,
    /// How the text of each preset looks that the text this reader may open uses
    /// ([`text_preset`]). Never a preset's name, nor one that is not used.
    #[serde(default, skip_serializing_if = "text_preset::Looks::is_empty")]
    pub presets: text_preset::Looks,
}

/// One page of a manuscript as a reader turns through it: an entry of the contents.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderPage {
    /// The id of the section the page opens with.
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: tree::PageKind,
    /// How many title pages it is listed under.
    #[serde(default)]
    pub depth: usize,
    /// Every section on the page, in order, the first being `id`: where a bookmark, a
    /// reading position or a comment (all kept by section) is found.
    pub sections: Vec<String>,
}

/// A page's text (`GET /api/beta/{token}/pages/{id}`, `GET /api/books/{id}/reader/pages/{id}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderPageContent {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub kind: tree::PageKind,
    pub sections: Vec<ReaderPageSection>,
    /// Where the passages of this reader's comments are on it, by comment. One that is not
    /// here is searched for.
    #[serde(default, skip_serializing_if = "FeedbackPlaces::is_empty")]
    pub places: FeedbackPlaces,
}

/// See [`ReaderPageContent::places`].
pub type FeedbackPlaces = std::collections::BTreeMap<String, feedback_place::FeedbackPlace>;

/// One section read by itself (`GET /api/beta/{token}/chapters/{id}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderChapter {
    #[serde(flatten)]
    pub chapter: Chapter,
    /// As [`ReaderPageContent::places`].
    #[serde(default, skip_serializing_if = "FeedbackPlaces::is_empty")]
    pub places: FeedbackPlaces,
}

/// One section's text on a page. Feedback, marks and reading positions name its `id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ReaderPageSection {
    pub id: String,
    /// What comes before the text.
    #[serde(default)]
    pub opening: tree::Opening,
    /// The section's title, only when `opening` shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The heading level of that title below the page's own (1: one level down).
    #[serde(default)]
    pub level: usize,
    /// Stored content, as [`Chapter::content`].
    pub content: String,
}

/// Which of `pages` are the chapters a reader reads: the one rule behind the numbers in
/// the contents and the chapter and unread counts. Every page is, but a title page with
/// other pages listed under it: that one is a heading, and what is under it counts. So a
/// part holding only scenes is a chapter (its text is on its title page), and a book of
/// nothing but parts has as many chapters as parts.
pub fn reader_chapters(pages: &[ReaderPage]) -> Vec<bool> {
    // What is listed under a page comes right after it, one step deeper.
    let heads_others = |i: usize| pages.get(i + 1).is_some_and(|next| next.depth > pages[i].depth);
    (0..pages.len()).map(|i| pages[i].kind == tree::PageKind::Text || !heads_others(i)).collect()
}

/// How many chapters `pages` hold ([`reader_chapters`]).
pub fn reader_chapter_total(pages: &[ReaderPage]) -> usize {
    reader_chapters(pages).into_iter().filter(|c| *c).count()
}

/// The number page `id` goes by: its place among the chapters. None for a heading.
pub fn reader_chapter_number(pages: &[ReaderPage], id: &str) -> Option<usize> {
    let chapters = reader_chapters(pages);
    let at = pages.iter().position(|p| p.id == id).filter(|at| chapters[*at])?;
    Some(chapters[..=at].iter().filter(|c| **c).count())
}

/// How many chapters there are, and how many of them come after the page holding section
/// `last_read`; all of them when nothing was read or it is on no page.
pub fn reader_chapter_counts(pages: &[ReaderPage], last_read: Option<&str>) -> (usize, usize) {
    let chapters = reader_chapters(pages);
    let count = |from: usize| chapters[from..].iter().filter(|c| **c).count();
    let unread = last_read
        .and_then(|id| pages.iter().position(|p| p.sections.iter().any(|s| s == id)))
        .map_or(count(0), |at| count(at + 1));
    (count(0), unread)
}

/// A reader's saved bookmark (chapter + page in the paginated reader). `chapter_id` is
/// the section at the top of the marked page and `page` counts from where that section
/// starts, so it holds when the sections around it change.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BetaBookmark {
    pub id: String,
    pub chapter_id: String,
    pub page: i64,
    pub label: String,
    pub created_at: String,
}

/// Body for `PUT /api/beta/{token}/progress` — auto last-page tracking.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateReadingProgressRequest {
    pub chapter_id: String,
    pub page: i64,
}

/// Body for `POST /api/beta/{token}/bookmarks`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBookmarkRequest {
    pub chapter_id: String,
    pub page: i64,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BetaChapterSummary {
    pub id: String,
    pub title: String,
    pub sort_order: i64,
}

// ── Shared Books ──

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SharedBook {
    pub book_title: String,
    pub book_description: String,
    pub token: String,
    pub reader_name: String,
    pub author_username: String,
    #[serde(default)]
    pub cover_image: Option<String>,
    /// Chapters this link can actually reach (respects `max_chapter_index` /
    /// `pinned_commit`), counted as the reader sees them: a chapter with its scenes is
    /// one ([`reader_chapter_counts`]). `None` if it could not be computed.
    #[serde(default)]
    pub chapter_count: Option<i64>,
    /// How many of those come after the one the reader last had open. `None` if it could not be computed; everything is
    /// unread when there is no `last_chapter_id` yet.
    #[serde(default)]
    pub unread_count: Option<i64>,
}

// ── Import ──

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImportPreviewChapter {
    pub title: String,
    pub content_preview: String,
    pub word_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportPreviewResponse {
    pub chapters: Vec<ImportPreviewChapter>,
    pub filename: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportConfirmRequest {
    pub chapters: Vec<ImportChapter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportChapter {
    pub title: String,
    pub content: String,
}

// ── Notes ──

pub mod calendar;
pub mod note_links;
pub mod note_time;
/// Phase P1 tree core (projects: manuscripts as trees + project-wide notes). A library
/// only: nothing calls it yet.
pub mod tree;
pub mod feedback_place;
pub mod link_defaults;
pub mod link_limit;
pub mod word_goal;

pub use calendar::{Calendar, CalendarUnit, ShownBelow};

pub use note_links::{
    extract_note_links, extract_note_links_in, fold_token, note_plain_text, token_for_title,
    LinkIndex, LinkTarget, NoteLink, NoteLinks,
};
pub use note_time::{RelativeTime, TimePoint, TimeRelation, TimeSpan, TICKS_PER_BASE_UNIT};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    pub id: String,
    pub book_id: String,
    pub title: String,
    pub content: String,
    pub color: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    /// When this note happens, if it happens at all. `Some` is what makes a note act
    /// as an **event**; `None` is lore. See [`note_time`] for the representation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub span: Option<TimeSpan>,
    /// A constraint against another note ("after the parley") for a note whose place
    /// in time is known only relative to something else. Independent of [`Note::span`]:
    /// a note may carry both, neither, or either.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<RelativeTime>,
    /// The **entity** facet: this note is a person, place or thing that can appear in
    /// events and gets a lane on the timeline. Orthogonal to the event facet — a
    /// character with a lifespan is one note carrying both.
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_entity: bool,
    /// The note that contains this one **in time** — the siege that holds the breach.
    ///
    /// Deliberately **not** the tree parent. [`NoteTree`] says where the author filed
    /// a note; this says what contains it on the timeline. Neither implies the other,
    /// and this is only ever set explicitly — never inferred from two spans
    /// overlapping, because two events can coincide without one containing the other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_parent: Option<String>,
    /// Pinned in time: under the book's [`SpanRule::Fit`] the ribbon draws this note
    /// across its own typed dates only, never stretched to fit its children. A facet
    /// like [`Note::is_entity`], and carried the same way (a clear is a `false`
    /// tombstone in the `book:` document).
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// What this note's body points at — derived from the body on every write, never
    /// authored. Served alongside the note so the editor's context rail, and later the
    /// timeline, can draw the graph from the notes list alone rather than opening
    /// every `note:{id}` document. See [`note_links`].
    #[serde(default, skip_serializing_if = "NoteLinks::is_empty")]
    pub links: NoteLinks,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl Note {
    /// Whether this note is placed in time at all — by a span, or by a constraint
    /// against another note. The **event** facet; [`Note::is_entity`] is the other.
    pub fn is_event(&self) -> bool {
        self.span.is_some() || self.relative.is_some()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NoteTree {
    pub root_order: Vec<String>,
    pub children: std::collections::HashMap<String, Vec<String>>,
    #[serde(default)]
    pub collapsed: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NotesResponse {
    pub notes: Vec<Note>,
    pub tree: NoteTree,
    /// The notes above whose text the server holds and cannot read; their `content` is empty
    /// and is not the note's. Only in the answer to `?unreadable=mark`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateNoteRequest {
    pub title: String,
    pub parent_id: Option<String>,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UpdateNoteRequest {
    pub title: Option<String>,
    pub content: Option<String>,
    /// See [`UpdateChapterRequest::content`]. Title and colour are structure, which
    /// REST still carries for every book.
    pub color: Option<String>,
    /// The facet fields are **patches**: absent leaves the stored value alone, an
    /// explicit `null` clears it, a value sets it. A bare `Option` cannot say "clear
    /// this note's span", which is a gesture card 4 needs.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub span: Option<Option<TimeSpan>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub relative: Option<Option<RelativeTime>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_entity: Option<bool>,
    /// Containment in time. Always stated by the client, never derived here — see
    /// [`Note::event_parent`].
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_double_option"
    )]
    pub event_parent: Option<Option<String>>,
    /// See [`Note::pinned`]. A patch like `is_entity`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveNoteRequest {
    pub note_id: String,
    pub new_parent_id: Option<String>,
    pub index: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateNoteTreeRequest {
    pub tree: NoteTree,
}

// ── History ──

/// One entry in a book's version history.
///
/// Since phase F (F5) a cut-over book's history is **checkpoints** of its canonical
/// documents, whose `oid` is `cp-<uuid>` (never a 40-hex git id). The book's git log
/// from before checkpoints began is listed after them with `archived` set: the history
/// panel draws a "before <date>" divider above the first archived entry. Older servers
/// do not send the field, which reads as `false`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommitInfo {
    pub oid: String,
    pub message: String,
    pub created_at: String,
    /// A git-era entry listed below the checkpoints (read-only archive).
    #[serde(default)]
    pub archived: bool,
}

/// Whether a history id names a checkpoint (`cp-…`) rather than a git commit.
pub fn is_checkpoint_id(id: &str) -> bool {
    id.starts_with("cp-")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CommitDiff {
    pub changed_chapters: Vec<ChapterDiff>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChapterDiff {
    pub chapter_id: String,
    pub chapter_title: String,
    pub change_type: String,
    pub hunks: Vec<DiffHunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffHunk {
    pub lines: Vec<DiffLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiffLine {
    pub origin: String,
    pub content: String,
}

// ── Images ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUploadResponse {
    pub url: String,
    pub filename: String,
}

// ── User dictionary (spellcheck) ──

/// `GET /api/me/dictionary` — the signed-in user's custom spellcheck words.
///
/// `words` is normalised by the server (trimmed, de-duplicated, sorted); an account
/// that has never saved one gets an empty list and an empty `updated_at`, so the
/// client never has to distinguish "no row" from "an empty list".
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UserDictionary {
    pub words: Vec<String>,
    pub updated_at: String,
}

/// Body for `POST /api/books/missing`: book ids named by the account's local book list
/// (`user:{id}`) that `GET /api/books` did not return.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MissingBooksRequest {
    pub ids: Vec<String>,
}

/// Which of the asked ids the server has **no book** for. Only ids it looked up and did
/// not find: a lookup that fails is an error for the whole request, never a "missing".
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MissingBooksResponse {
    pub missing: Vec<String>,
}

/// The most ids one `POST /api/books/missing` may ask about; more is a 400.
pub const MAX_MISSING_BOOK_IDS: usize = 500;

/// Body for `PUT /api/me/dictionary` — replaces the whole list.
///
/// A replace rather than an append because the client is the local-first owner of
/// this list: it holds the union of what every device has added and pushes that
/// whole set. See `plotweb-web/src/local_dictionary.rs`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UpdateUserDictionaryRequest {
    pub words: Vec<String>,
}

/// The most words one account's custom dictionary may hold. A list beyond this is
/// refused rather than truncated — silently dropping an author's words is worse
/// than telling them the list is full.
pub const MAX_USER_DICTIONARY_WORDS: usize = 10_000;

/// The longest a single custom word may be. Anything longer is not a word.
pub const MAX_USER_DICTIONARY_WORD_LEN: usize = 64;

// ── Personal access tokens (agent access) ──

/// Every raw personal access token starts with this marker, so a leaked one is
/// recognisable (and greppable) as a PlotWeb credential.
pub const API_TOKEN_MARKER: &str = "pw_";

/// The longest a token's label may be, in characters (after trimming).
pub const MAX_API_TOKEN_LABEL_LEN: usize = 64;

/// A personal access token as the account's owner sees it: metadata only. The
/// raw token is shown once, in [`CreateApiTokenResponse`]; its hash never leaves
/// the server.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ApiTokenInfo {
    pub id: String,
    pub label: String,
    /// A short, non-secret slice of the token (the characters just after
    /// [`API_TOKEN_MARKER`]), shown as `pw_<prefix>…` so the owner can tell their
    /// tokens apart.
    pub prefix: String,
    /// `None` = every book the account owns (including ones created later);
    /// `Some(ids)` = only these books.
    pub book_ids: Option<Vec<String>>,
    pub created_at: String,
    pub last_used_at: Option<String>,
}

/// Body for `POST /api/tokens`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateApiTokenRequest {
    pub label: String,
    /// `null`/absent = all books; a list = only those (every one must be the
    /// caller's, and the list must not be empty).
    #[serde(default)]
    pub book_ids: Option<Vec<String>>,
}

/// Response to `POST /api/tokens` — the only time the raw token is ever sent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CreateApiTokenResponse {
    pub token: String,
    pub info: ApiTokenInfo,
}

/// Response to `GET /api/tokens/whoami` (bearer auth): who a token acts as and
/// what it can reach. For debugging an agent's setup.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenWhoAmI {
    pub user_id: String,
    pub username: String,
    pub token_label: String,
    pub book_ids: Option<Vec<String>>,
}

// ── Error ──

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

#[cfg(test)]
mod feedback_source_tests {
    use super::*;

    #[test]
    fn feedback_serialized_before_agents_reads_as_a_reader() {
        // The wire shape every client and websocket message had before `source`.
        let old = r#"{"id":"f","link_id":"l","chapter_id":"c","selected_text":"s",
            "context_block":"b","comment":"x","reader_name":"Ann","resolved":false,
            "created_at":"2026-01-01 00:00:00","replies":[]}"#;
        let fb: BetaFeedback = serde_json::from_str(old).expect("old shape still parses");
        assert_eq!(fb.source, FEEDBACK_SOURCE_READER);
        assert!(!fb.is_agent());
    }

    #[test]
    fn agent_feedback_round_trips() {
        let fb = BetaFeedback {
            id: "f".into(),
            link_id: String::new(),
            chapter_id: "c".into(),
            selected_text: "s".into(),
            context_block: "b".into(),
            comment: "x".into(),
            reader_name: "Claude".into(),
            resolved: false,
            created_at: "2026-01-01 00:00:00".into(),
            replies: vec![],
            source: FEEDBACK_SOURCE_AGENT.into(),
            anchor: None,
        };
        let back: BetaFeedback =
            serde_json::from_str(&serde_json::to_string(&fb).unwrap()).unwrap();
        assert!(back.is_agent());
        assert_eq!(back, fb);
    }
}

#[cfg(test)]
mod reader_chapter_tests {
    use super::*;
    use tree::PageKind::{self, Text, Title};

    fn page(id: &str, kind: PageKind, depth: usize, sections: &[&str]) -> ReaderPage {
        ReaderPage {
            id: id.into(),
            title: id.to_uppercase(),
            kind,
            depth,
            sections: sections.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// The contents as a reader sees them: each page with its number, if it has one.
    fn numbers(pages: &[ReaderPage]) -> Vec<Option<usize>> {
        pages.iter().map(|p| reader_chapter_number(pages, &p.id)).collect()
    }

    #[test]
    fn a_part_is_a_heading_to_the_chapters_under_it() {
        let pages = [
            page("p1", Title, 0, &["p1", "prologue"]),
            page("c1", Text, 1, &["c1", "s1"]),
            page("p2", Title, 0, &["p2"]),
            page("c2", Text, 1, &["c2"]),
        ];
        assert_eq!(numbers(&pages), [None, Some(1), None, Some(2)]);
        assert_eq!(reader_chapter_total(&pages), 2);
        assert_eq!(reader_chapter_number(&pages, "s1"), None, "a section is not a page");
        for (last, unread) in [(None, 2), (Some("p1"), 2), (Some("s1"), 1), (Some("p2"), 1), (Some("c2"), 0), (Some("gone"), 2)] {
            assert_eq!(reader_chapter_counts(&pages, last), (2, unread), "{last:?}");
        }
    }

    #[test]
    fn a_part_with_nothing_under_it_is_a_chapter() {
        // Scenes straight in a part read on its title page.
        let pages = [
            page("p1", Title, 0, &["p1"]),
            page("c1", Text, 1, &["c1"]),
            page("p2", Title, 0, &["p2", "s1", "s2"]),
        ];
        assert_eq!(numbers(&pages), [None, Some(1), Some(2)]);
        assert_eq!(reader_chapter_counts(&pages, Some("c1")), (2, 1));
        assert_eq!(reader_chapter_counts(&pages, Some("s2")), (2, 0));
        // Nothing but parts.
        let parts = [page("p1", Title, 0, &["p1"]), page("p2", Title, 0, &["p2", "s1"])];
        assert_eq!(numbers(&parts), [Some(1), Some(2)]);
        assert_eq!(reader_chapter_counts(&parts, Some("p1")), (2, 1));
        // A part of parts heads them.
        let nested = [page("v1", Title, 0, &["v1"]), page("p1", Title, 1, &["p1", "s1"]), page("v2", Title, 0, &["v2"])];
        assert_eq!(numbers(&nested), [None, Some(1), Some(2)]);
        assert_eq!(reader_chapter_counts(&[], None), (0, 0));
    }
}
