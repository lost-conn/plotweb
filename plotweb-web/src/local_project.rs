//! The client's structure writes to a project-backed book, as native tree operations
//! (phase P, P7b; `docs/phase-p7-binder.md` §2.1).
//!
//! From P3 to P6 every structure **and metadata** edit of a project book was made on a
//! book-shaped shadow and diffed into the project by the legacy adapter
//! (`apply_legacy_edit`), which refuses everything once the project is not flat. Now
//! each edit is the matching operation of `plotweb_crdt::project::native` — **the very
//! code the server's REST and MCP writes run** (P7a) — on this device's copy of the
//! project, inside one Automerge change with the link relink ([`edit`]), then persisted
//! and synced as before. The shadow `book:` view stays, read-only: the notes list, its
//! filter, the timeline and Find read it.
//!
//! On a flat book (every book until the binder is switched on) each op produces exactly
//! what the adapter produced, as every reader sees it (legacy view, REST, export, sync),
//! and keeps the book flat; `plotweb-crdt`'s `native` tests and `tests/project_props.rs`
//! prove it, including a device on the old build and one on this build editing one
//! project concurrently. Differences, all deliberate: a chapter drag moves only the
//! dragged chapter (the adapter planned the whole list, which wrote the same single
//! move), and the note edges are relinked after **every** write, as the server's native
//! path does (the shadow path relinked after note edits only).
//!
//! **Body names.** A node made here gets its body when it is created: `chapter:{id}`
//! for a chapter, `note:{id}` for a note, minted on this device ([`born_here`]). An
//! editor opens a node's body by the name the tree gives it ([`body_to_open`]), and
//! **opening never writes**. A node that names no body (only a node the binder or a
//! restore made) is treated as the server treats it (P7a): the chapter editor shows it
//! read-only, with a notice (REST refuses text on a bodiless top-level node with 409);
//! the note editor edits `note:{id}` locally and names it on the node at the note's
//! **first local edit** (deferred out of the editor callback; again at the save, if that
//! has not happened), i.e. only once text is actually written, the very name the
//! server's REST text write would give it ([`name_note_body`]). From then on the body
//! is marked unsent and synced, open or closed. If it can no longer be named (the note
//! was deleted or moved into a manuscript elsewhere), the text is kept as a rescued
//! copy, never left unmarked (`local_store`'s pending names).
//!
//! **Refusals.** `NativeError::Refused` is the edit's own refusal (a note that is gone,
//! a move into its own subtree): logged, not shown, as the legacy path did. Anything
//! else (`DidNotLand`, a move the tree refuses, a project without a manuscript) shows
//! `local_book::CONFLICT_NOTICE`. A project that has not loaded yet says so. Either way
//! nothing is written and the view is put back.

use plotweb_common::FontSettings;
use plotweb_crdt::project::Project;
use plotweb_crdt::project::native::{self, FacetPatch, MetaEdit, NativeError, NoteEdit};

use crate::local_book::{self, Native};
use crate::local_store::BodyKind;

/// What a project that has not finished loading says to a structure edit.
pub(crate) const WAITING_NOTICE: &str = "This project has moved to a new format and has not finished loading on \
     this device; connect to the internet and reload before changing its chapters or notes.";

/// What a change to a book that has no binder here says ([`local_book::can_edit`]).
pub(crate) const READ_ONLY_NOTICE: &str = "This project can only be read here for now, so that change was not \
     made.";

/// Run `op` as one native write on the open project (see the module docs for what is
/// said when it is not made). `Some` with the op's value if it was made (or had nothing
/// to change); `None` if it was refused, or `book_id` is not open as a project.
pub(crate) fn edit<T>(book_id: &str, op: impl FnOnce(&mut Project) -> Result<T, NativeError>) -> Option<T> {
    match local_book::edit_native(book_id, op) {
        Native::Landed { value, .. } => Some(value),
        Native::NotOpen => None,
        Native::Waiting => {
            local_book::notice(WAITING_NOTICE);
            None
        }
        Native::ReadOnly => {
            local_book::notice(READ_ONLY_NOTICE);
            None
        }
        Native::Refused(NativeError::Refused(why)) => {
            log::warn!("local-first project: edit not made: {why}");
            // Taking the role off a part that counts (the row changed under the menu):
            // said in its own words (P7c review).
            // A card write's refusal too (P8b): a target that is not a note, a status
            // no longer in the list, a time placed against nothing it can be.
            if let Some(text) =
                crate::binder_model::op_refusal_text(&why).or_else(|| crate::scene_card_model::refusal_text(&why))
            {
                local_book::notice(text);
            }
            None
        }
        Native::Refused(NativeError::Project(plotweb_crdt::project::ProjectError::Move(why))) => {
            // A move the tree refuses has a reason the author can act on (P7c): said in
            // its own words, not as a sync conflict. Into itself says nothing.
            log::warn!("local-first project: move refused: {why}");
            if let Some(text) = crate::binder_model::refusal_text(why) {
                local_book::notice(text);
            }
            None
        }
        Native::Refused(e) => {
            log::warn!("local-first project: edit refused: {e}");
            local_book::notice(local_book::CONFLICT_NOTICE);
            None
        }
    }
}

/// A body whose id was just minted on this device: no copy of it exists anywhere else,
/// so whatever copy the server later holds is built from this device's own pushes. It
/// shares the server's history by construction (design §D8), which lets the closed-body
/// delivery carry it even if it is written offline and closed before its first exchange.
fn born_here(doc_id: String) {
    crate::local_store::spawn(async move {
        if let Err(e) = crate::local_store::mark_body_born_here(&doc_id).await {
            log::warn!("local-first project: {doc_id}: {e}");
        }
    });
}

// ── Chapters ─────────────────────────────────────────────────────────────────

/// The chapter editor's title field. Nested and cut nodes open there too (P7c), so this
/// is the node's title, whatever it is.
pub(crate) fn rename_chapter(book_id: &str, id: &str, title: &str) -> bool {
    binder_rename(book_id, id, title)
}

// ── Notes ────────────────────────────────────────────────────────────────────

/// A new note at the end of `parent`'s children (or the notes root), made on this
/// device, marked an entity in the same change when `entity`. Its id, if made.
pub(crate) fn create_note(
    book_id: &str,
    title: &str,
    parent: Option<&str>,
    color: Option<&str>,
    entity: bool,
) -> Option<String> {
    let id = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| {
        native::create_note(p, &id, title, parent, color, None)?;
        if entity {
            let facets = FacetPatch { is_entity: Some(true), ..Default::default() };
            native::update_note(p, &id, NoteEdit { facets, ..Default::default() })?;
        }
        Ok(())
    })?;
    born_here(format!("note:{id}"));
    Some(id)
}

/// What a note save's structure writes came to (`pages::book::flush`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoteSave {
    /// Made (or nothing to change).
    Saved,
    /// The project has not loaded on this device yet, or the book is read-only here
    /// (no binder): nothing written; try again.
    Waiting,
    /// Refused: nothing written.
    Refused,
    /// The note's text could not be given its body name; it is kept as a rescued copy
    /// (`local_store`'s pending names), not in the note.
    Stranded,
}

impl NoteSave {
    /// The outcome of two writes of one save: the worst of the two.
    pub(crate) fn and(self, other: NoteSave) -> NoteSave {
        use NoteSave::*;
        match (self, other) {
            (Stranded, _) | (_, Stranded) => Stranded,
            (Refused, _) | (_, Refused) => Refused,
            (Waiting, _) | (_, Waiting) => Waiting,
            _ => Saved,
        }
    }
}

/// [`edit`] for a note save, keeping "not loaded yet" apart from a refusal.
fn save_edit(book_id: &str, op: impl FnOnce(&mut Project) -> Result<(), NativeError>) -> NoteSave {
    if local_book::structure_of(book_id).is_some() && !local_book::can_edit(book_id) {
        return NoteSave::Waiting;
    }
    match edit(book_id, op) {
        Some(()) => NoteSave::Saved,
        None => NoteSave::Refused,
    }
}

/// A note's title and colour (`None`: leave it).
pub(crate) fn note_meta(book_id: &str, id: &str, title: Option<&str>, color: Option<&str>) -> NoteSave {
    let edit_ = NoteEdit {
        title: title.map(str::to_string),
        color: color.map(str::to_string),
        ..Default::default()
    };
    save_edit(book_id, |p| native::update_note(p, id, edit_))
}

/// A note's facets, as a patch (`None`: leave it, `Some(None)`: clear it); whether it was
/// made.
pub(crate) fn note_facets(book_id: &str, id: &str, facets: FacetPatch) -> bool {
    edit(book_id, |p| native::update_note(p, id, NoteEdit { facets, ..Default::default() })).is_some()
}

/// A note's link index, from the body just saved (resolved against the project's
/// titles as they stand; an empty index removes the stored one).
///
/// A bodiless note open in the editor is named first if its first edit has not done
/// so yet (`local_store::name_pending_note`; see [`name_note_body`]).
pub(crate) fn note_links(book_id: &str, id: &str, content: &str) -> NoteSave {
    if crate::local_store::name_pending_note(book_id, id) {
        return NoteSave::Stranded;
    }
    save_edit(book_id, |p| native::set_note_links(p, id, content))
}

// ── Note saves kept on the device until their project is stored ─────────────
//
// A note save writes the note's title, colour and link index into the project, and the
// project is stored as a whole snapshot: several IndexedDB round trips, queued behind
// the edit. The note's text went into its own document at every keystroke, one small
// write each. A reload, a closed tab or a killed app in between used to keep the text and
// lose the save: the chapter's "Notes here" strip, the note's rail and the timeline were
// wrong on every device until the note was next edited (the server's own derivation,
// `note_index`, now heals the index too, but only once the body has been quiet a while).
//
// So the save is kept too, in `localStorage`, written before the save returns
// (`plotweb_note_save/{book}/{note}`, [`keep_until_stored`]; an IndexedDB write issued as
// the page goes does not survive it), and forgotten once the project that holds it is
// stored. A save still kept when the book next opens with its project is made again
// ([`apply_queued_note_saves`]), unless the project already holds it, and only as far
// as nothing has changed since:
// - the title and the colour only where the note still has the value it had just before
//   the save ([`Was`]): a rename made since, here or on another device, is never undone;
// - the link index derived again from the note's text **as this device stores it now**,
//   never from a copy kept with the save (the entry holds no text), and only while the
//   note's index is still the one it had before the save;
// Two saves of one note before either is stored keep one entry: the later edits over
// the earlier ones, and every value the note held before either ([`Was`] holds a set),
// so the second never undoes the first, whichever of them the project kept.
// A save made while the project had not loaded at all (`Structure::Waiting`) is kept the
// same way in the store (`_note_saves/{book}/{note}`), as is one `localStorage` cannot
// take; those are never dropped for age (an author offline for days keeps them). Only
// `localStorage` is swept: of entries past [`KEPT_FOR_SECS`], and of the account's
// entries for books the server says it has no more ([`sweep_kept_saves_of_missing`]). The desktop app has no `localStorage`: a save there is kept in the store only,
// which a reload does not threaten (there is none).

/// How long a save kept in `localStorage` stays there: past it the sign-in sweep removes
/// it (its project write was almost always stored long before; the text is in its own
/// document, and the server derives the index from it). The store's queue is never aged.
pub(crate) const KEPT_FOR_SECS: i64 = 24 * 60 * 60;

/// What a note held just before a save, so the save made again later writes only what
/// nobody has changed since: each field is every value the note may hold if nothing but
/// this device's own saves moved it (one, or more once two saves are kept as one:
/// [`QueuedNoteSave::merged_onto`]). `None` in a field: not known, not checked (a save
/// from before this record, or one made while the project had not loaded: no index
/// known).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Was {
    pub title: Option<Vec<String>>,
    pub color: Option<Vec<Option<String>>>,
    /// [`links_digest`]s of the note's stored index.
    pub links: Option<Vec<String>>,
}

impl Was {
    /// What a note holds now: one value a field.
    pub(crate) fn one(title: String, color: Option<String>, links: Option<String>) -> Was {
        Was { title: Some(vec![title]), color: Some(vec![color]), links: links.map(|l| vec![l]) }
    }

    /// Every value either allows; a field either does not check is not checked.
    fn union(&self, other: &Was) -> Was {
        fn both<T: Clone + PartialEq>(a: &Option<Vec<T>>, b: &Option<Vec<T>>) -> Option<Vec<T>> {
            let (a, b) = (a.as_ref()?, b.as_ref()?);
            let mut all = a.clone();
            all.extend(b.iter().filter(|v| !a.contains(v)).cloned());
            Some(all)
        }
        Was { title: both(&self.title, &other.title), color: both(&self.color, &other.color), links: both(&self.links, &other.links) }
    }
}

/// Whether `value` is one `allowed` lets through (`None`: not checked).
fn allows<T: PartialEq>(allowed: &Option<Vec<T>>, value: &T) -> bool {
    allowed.as_ref().is_none_or(|all| all.contains(value))
}

/// A short, stable fingerprint of a stored link index (FNV-1a over its JSON), so a kept
/// save can tell whether the index moved without holding a copy of it.
pub(crate) fn links_digest(links: Option<&plotweb_common::NoteLinks>) -> String {
    let json = serde_json::to_string(&links).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in json.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// What `note_id` holds now in the open project, as a [`Was`] (`None`: not open here, or
/// no such node).
pub(crate) fn note_was(book_id: &str, note_id: &str) -> Option<Was> {
    local_book::with_open_project(book_id, |p| was_in(p, note_id)).flatten()
}

fn was_in(project: &Project, note_id: &str) -> Option<Was> {
    let tree = project.tree();
    let record = tree.record(note_id)?;
    Some(Was::one(
        record.title.clone(),
        record.facets.color.clone(),
        Some(links_digest(record.facets.links.as_ref())),
    ))
}

/// A note save kept on this device: made while the project had not loaded (`made` is
/// `None`), or made and not yet known to be stored (`made`: the project's heads just
/// after it). It holds no text: the index is derived again from the stored body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QueuedNoteSave {
    /// The title, if the author changed it ([`crate::pages::book`]'s `flush`).
    pub title: Option<String>,
    pub color: Option<String>,
    /// What the note held just before the save.
    pub was: Was,
    /// The project's heads once the save was made on it, hex. A project holding all of
    /// them holds the save, and it is not made again.
    pub made: Option<Vec<String>>,
    /// When it was made, UTC seconds (`None`: before this record).
    pub at: Option<i64>,
    /// The account it was made under (for the sweep of books an account no longer has).
    pub account: Option<String>,
}

impl QueuedNoteSave {
    /// A save of `title`/`color` (each `None`: not changed) made now, by whoever is signed
    /// in, over a note that held `was`.
    pub(crate) fn new(title: Option<String>, color: Option<String>, was: Was) -> QueuedNoteSave {
        QueuedNoteSave {
            title,
            color,
            was,
            made: None,
            at: Some(crate::platform::now_epoch_secs()),
            account: crate::account::current(),
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut v = serde_json::json!({ "title": self.title, "color": self.color });
        let mut was = serde_json::Map::new();
        if let Some(title) = &self.was.title {
            was.insert("title".into(), serde_json::json!(title));
        }
        if let Some(color) = &self.was.color {
            was.insert("color".into(), serde_json::json!(color));
        }
        if let Some(links) = &self.was.links {
            was.insert("links".into(), serde_json::json!(links));
        }
        if !was.is_empty() {
            v["was"] = serde_json::Value::Object(was);
        }
        if let Some(made) = &self.made {
            v["made"] = serde_json::json!(made);
        }
        if let Some(at) = self.at {
            v["at"] = serde_json::json!(at);
        }
        if let Some(account) = &self.account {
            v["account"] = serde_json::json!(account);
        }
        v.to_string().into_bytes()
    }

    /// The record as stored. One from an earlier build (with the note's text in it, and no
    /// `was`/`at`) reads too: its text is not used, its fields are not checked.
    fn decode(bytes: &[u8]) -> Option<QueuedNoteSave> {
        let v: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let text = |v: &serde_json::Value, key: &str| v.get(key).and_then(|t| t.as_str()).map(str::to_string);
        let was = v.get("was");
        Some(QueuedNoteSave {
            title: v.get("title")?.as_str().map(str::to_string),
            color: text(&v, "color"),
            was: Was {
                title: was.and_then(|w| w.get("title")).map(|t| one_or_many(t, |v| v.as_str().map(str::to_string))),
                color: was
                    .and_then(|w| w.get("color"))
                    .map(|c| one_or_many(c, |v| Some(v.as_str().map(str::to_string)))),
                links: was.and_then(|w| w.get("links")).map(|l| one_or_many(l, |v| v.as_str().map(str::to_string))),
            },
            made: v
                .get("made")
                .and_then(|m| m.as_array())
                .map(|m| m.iter().filter_map(|h| h.as_str().map(str::to_string)).collect()),
            at: v.get("at").and_then(|a| a.as_i64()),
            account: text(&v, "account"),
        })
    }

    /// This save, made after `earlier` (kept for the same note and not yet stored), as one
    /// entry: this save's edits over the earlier's, and every value the note may hold
    /// before either. A save of another account's is not merged (this one replaces it).
    pub(crate) fn merged_onto(self, earlier: &QueuedNoteSave) -> QueuedNoteSave {
        if earlier.account != self.account {
            return self;
        }
        QueuedNoteSave {
            title: self.title.or_else(|| earlier.title.clone()),
            color: self.color.or_else(|| earlier.color.clone()),
            was: earlier.was.union(&self.was),
            ..self
        }
    }

    /// Whether `project` already holds this save: it was made on a project, and every head
    /// that project had just after it is in this one. A head that does not parse counts
    /// as missing (the save is made again; making it again writes only what differs).
    fn held_by(&self, project: &Project) -> bool {
        use automerge::ReadDoc;
        let Some(made) = &self.made else { return false };
        let heads: Option<Vec<automerge::ChangeHash>> = made.iter().map(|h| h.parse().ok()).collect();
        heads.is_some_and(|heads| project.doc().get_missing_deps(&heads).is_empty())
    }

    /// Too old to be made again at `now` (UTC seconds).
    fn too_old(&self, now: i64) -> bool {
        self.at.is_some_and(|at| now.saturating_sub(at) > KEPT_FOR_SECS)
    }

    /// Whether the note's index is still the one it had before the save.
    fn index_unchanged(&self, project: &Project, note_id: &str) -> bool {
        let tree = project.tree();
        let Some(record) = tree.record(note_id) else { return false };
        allows(&self.was.links, &links_digest(record.facets.links.as_ref()))
    }
}

/// A `was` field: a list, or (as a hand-written or earlier entry may hold) one value.
fn one_or_many<T>(value: &serde_json::Value, read: impl Fn(&serde_json::Value) -> Option<T>) -> Vec<T> {
    match value.as_array() {
        Some(all) => all.iter().filter_map(&read).collect(),
        None => read(value).into_iter().collect(),
    }
}

/// What making a kept save again comes to on `project` (see this section's header).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Remake {
    /// The project already holds it.
    Held,
    /// The note is gone: nothing to make.
    Gone,
    /// The title and colour to write (each `None`: leave it), and the body to derive the
    /// index from (`None`: the index moved since; leave it).
    Make { title: Option<String>, color: Option<String>, index_from: Option<String> },
}

fn remake(save: &QueuedNoteSave, project: &Project, note_id: &str) -> Remake {
    if save.held_by(project) {
        return Remake::Held;
    }
    let tree = project.tree();
    let Some(record) = tree.record(note_id) else { return Remake::Gone };
    let title = save
        .title
        .clone()
        .filter(|title| *title != record.title)
        .filter(|_| allows(&save.was.title, &record.title));
    let color = save
        .color
        .clone()
        .filter(|color| record.facets.color.as_ref() != Some(color))
        .filter(|_| allows(&save.was.color, &record.facets.color));
    let index_from = save
        .index_unchanged(project, note_id)
        .then(|| record.body.clone().unwrap_or_else(|| format!("note:{note_id}")));
    Remake::Make { title, color, index_from }
}

/// The open project's heads (`None`: `book_id` is not open as a project here).
pub(crate) fn project_heads(book_id: &str) -> Option<Vec<automerge::ChangeHash>> {
    local_book::open_project_heads(book_id)
}

/// A note save was just made on the open project (its heads were `before` it): keep it on
/// this device, in `localStorage` before this returns, until the project holding it is
/// stored; then forget it, if it is still the latest kept for the note. Nothing is kept for
/// a save that changed nothing. See this section's header.
pub(crate) fn keep_until_stored(book_id: &str, note_id: &str, before: &[automerge::ChangeHash], save: QueuedNoteSave) {
    let Some(after) = project_heads(book_id) else { return };
    if after == before {
        return;
    }
    let save = QueuedNoteSave { made: Some(after.iter().map(|h| h.to_string()).collect()), ..save };
    // An earlier save of this note not yet stored is kept in this one (see the header).
    let save = match crate::local_store::kept_note_save(book_id, note_id).as_deref().and_then(QueuedNoteSave::decode) {
        Some(earlier) => save.merged_onto(&earlier),
        None => save,
    };
    let bytes = save.encode();
    // In `localStorage`, written before this returns; else in the store, written as the
    // project is (and as likely to be lost with it, but kept if the page stays).
    let local = crate::local_store::keep_note_save_now(book_id, note_id, &bytes);
    if !local {
        keep(book_id, note_id, save.clone());
    }
    let (book, note) = (book_id.to_string(), note_id.to_string());
    local_book::on_stored(book_id, move |stored| {
        if !stored {
            // Kept: made again at the next open unless the project holds it by then.
            return;
        }
        if local {
            crate::local_store::forget_kept_note_save_if(&book, &note, &bytes);
            return;
        }
        crate::local_store::spawn(async move {
            if let Err(e) = crate::local_store::forget_queued_note_save_if(&book, &note, &bytes).await {
                log::warn!("local-first project: note {note}: could not forget its stored save: {e}");
            }
        });
    });
}

/// Keep `save` as `note_id`'s latest save until `book_id` is next opened with its
/// project (`Structure::Waiting` lasts the session; reloading online brings it). No
/// timer: nothing here reads the page once it is gone.
pub(crate) fn queue_note_save(book_id: &str, note_id: &str, save: QueuedNoteSave) {
    keep(book_id, note_id, save);
}

/// Keep `save` as `note_id`'s latest save in the store, over an earlier one kept there
/// ([`QueuedNoteSave::merged_onto`]).
fn keep(book_id: &str, note_id: &str, save: QueuedNoteSave) {
    let (book, note) = (book_id.to_string(), note_id.to_string());
    crate::local_store::spawn(async move {
        let earlier = match crate::local_store::queued_note_saves(&book).await {
            Ok(saves) => saves.into_iter().find(|(id, _)| *id == note).and_then(|(_, b)| QueuedNoteSave::decode(&b)),
            Err(e) => {
                log::warn!("local-first project: note {note}: could not read its kept save: {e}");
                None
            }
        };
        let save = match earlier {
            Some(earlier) => save.merged_onto(&earlier),
            None => save,
        };
        if let Err(e) = crate::local_store::queue_note_save(&book, &note, &save.encode()).await {
            log::warn!("local-first project: note {note}: could not keep its save: {e}");
        }
    });
}

/// Whether a kept save is kept after trying it: only while the project is still not
/// here. Made, refused (the note is gone, say) or stranded, it is done with;
/// the body is in its own document either way.
fn keep_queued(outcome: NoteSave) -> bool {
    outcome == NoteSave::Waiting
}

/// Make a kept save on the open project, as far as nothing has changed since (see this
/// section's header).
async fn make_kept(book: &str, note_id: &str, bytes: &[u8]) -> NoteSave {
    // Never dropped here for age: only the `localStorage` sweep ages entries.
    let Some(save) = QueuedNoteSave::decode(bytes) else { return NoteSave::Refused };
    let Some(plan) = local_book::with_open_project(book, |p| remake(&save, p, note_id)) else {
        return NoteSave::Waiting;
    };
    let (title, color, index_from) = match plan {
        // Stored after all (the page went before it could forget it), or pushed and back
        // from the server: nothing to make.
        Remake::Held => return NoteSave::Saved,
        Remake::Gone => return NoteSave::Refused,
        Remake::Make { title, color, index_from } => (title, color, index_from),
    };
    let mut outcome = if title.is_some() || color.is_some() {
        note_meta(book, note_id, title.as_deref(), color.as_deref())
    } else {
        NoteSave::Saved
    };
    if let Some(doc) = index_from {
        match crate::local_store::stored_body_content(&doc).await {
            // Checked again: the project can have moved while the text was read.
            Ok(Some(content))
                if local_book::with_open_project(book, |p| save.index_unchanged(p, note_id)) == Some(true) =>
            {
                outcome = outcome.and(note_links(book, note_id, &content));
            }
            Ok(_) => {}
            Err(e) => log::warn!("local-first project: note {note_id}: could not read its text: {e}"),
        }
    }
    if outcome != NoteSave::Saved {
        log::warn!("local-first project: note {note_id}: a save kept on this device: {outcome:?}");
    }
    outcome
}

/// `book_id` has just opened with its project: make the note saves kept on this device
/// (while it was loading, or not yet known to be stored when the page went), then forget
/// them. Called once the open book is installed, outside its borrow.
pub(crate) fn apply_queued_note_saves(book_id: &str) {
    let book = book_id.to_string();
    crate::local_store::spawn(async move {
        for (note_id, bytes) in crate::local_store::kept_note_saves(&book) {
            if !keep_queued(make_kept(&book, &note_id, &bytes).await) {
                crate::local_store::forget_kept_note_save_if(&book, &note_id, &bytes);
            }
        }
        let saves = match crate::local_store::queued_note_saves(&book).await {
            Ok(saves) => saves,
            Err(e) => {
                log::warn!("local-first project: {book}: could not read the note saves kept here: {e}");
                return;
            }
        };
        for (note_id, bytes) in saves {
            if !keep_queued(make_kept(&book, &note_id, &bytes).await)
                && let Err(e) = crate::local_store::forget_queued_note_save_if(&book, &note_id, &bytes).await
            {
                log::warn!("local-first project: note {note_id}: could not forget its kept save: {e}");
            }
        }
    });
}

/// Whether the sign-in sweep removes a save kept in `localStorage`: unreadable, or past
/// [`KEPT_FOR_SECS`] (or with no time, which no build of this writes).
fn aged(save: &str, now: i64) -> bool {
    QueuedNoteSave::decode(save.as_bytes()).is_none_or(|save| save.at.is_none() || save.too_old(now))
}

/// Whether a save kept in `localStorage` for `book_id` was made under `account` and names
/// a book the server's list for it (`listed`) does not: one to ask the server about.
fn unlisted(book_id: &str, save: &str, account: &str, listed: &std::collections::HashSet<String>) -> bool {
    !listed.contains(book_id)
        && QueuedNoteSave::decode(save.as_bytes()).is_some_and(|save| save.account.as_deref() == Some(account))
}

/// Remove the saves kept in `localStorage` past their age, whoever made them (at every
/// sign-in).
pub(crate) fn sweep_kept_saves() {
    let now = crate::platform::now_epoch_secs();
    let gone = crate::local_store::sweep_kept_note_saves(|_book, _note, save| aged(save, now));
    if gone > 0 {
        log::info!("local-first project: {gone} note save(s) kept on this device removed (past their age)");
    }
}

/// The dashboard has the server's list of `account`'s books (`listed`): remove the saves
/// that account kept in `localStorage` for books the server says it has no more. Never on
/// the list alone (a list that came back empty after a failure would take every one):
/// only for ids `POST /api/books/missing` names as missing; no answer removes nothing.
pub(crate) fn sweep_kept_saves_of_missing(account: &str, listed: &[String]) {
    let listed: std::collections::HashSet<String> = listed.iter().cloned().collect();
    let mut ask: Vec<String> = crate::local_store::all_kept_note_saves()
        .into_iter()
        .filter(|(book, _, save)| unlisted(book, save, account, &listed))
        .map(|(book, _, _)| book)
        .collect();
    ask.sort();
    ask.dedup();
    ask.truncate(plotweb_common::MAX_MISSING_BOOK_IDS);
    if ask.is_empty() {
        return;
    }
    let account = account.to_string();
    let request = plotweb_common::MissingBooksRequest { ids: ask };
    rinch_core::reactive::unowned(|| {
        crate::api::post::<_, plotweb_common::MissingBooksResponse>("/api/books/missing", &request, move |result| {
            let Ok(answer) = result else { return };
            let missing: std::collections::HashSet<String> = answer.missing.into_iter().collect();
            let gone = crate::local_store::sweep_kept_note_saves(|book, _note, save| {
                missing.contains(book)
                    && QueuedNoteSave::decode(save.as_bytes()).is_some_and(|s| s.account.as_deref() == Some(account.as_str()))
            });
            if gone > 0 {
                log::info!("local-first project: {gone} note save(s) kept on this device removed (their book is gone)");
            }
        })
    });
}

// ── Book metadata ────────────────────────────────────────────────────────────

// Each says whether it was made: for a project book this write **is** the save (the
// project carries it to the server; no REST `PUT /api/books/{id}` is sent beside it).

/// The typography of manuscript `manuscript` (P9c: `None` is the primary's, the edit
/// every client before P9 made).
pub(crate) fn set_font_settings(book_id: &str, font_settings: &FontSettings, manuscript: Option<&str>) -> bool {
    let json = serde_json::to_string(font_settings).unwrap_or_else(|_| "{}".to_string());
    set_meta(
        book_id,
        MetaEdit {
            font_settings_json: Some(json),
            manuscript: manuscript.map(plotweb_common::tree::NodeId::from),
            ..Default::default()
        },
    )
}

pub(crate) fn set_calendar(book_id: &str, calendar: Option<&plotweb_common::Calendar>) -> bool {
    let json = calendar.and_then(|c| serde_json::to_string(c).ok());
    set_meta(book_id, MetaEdit { calendar_json: Some(json), ..Default::default() })
}

pub(crate) fn set_span_rule(book_id: &str, rule: Option<plotweb_common::SpanRule>) -> bool {
    let rule = rule.map(|r| r.as_str().to_string());
    set_meta(book_id, MetaEdit { span_rule: Some(rule), ..Default::default() })
}

fn set_meta(book_id: &str, meta: MetaEdit) -> bool {
    edit(book_id, |p| native::set_book_meta(p, meta)).is_some()
}

// ── The binder (P7c) ─────────────────────────────────────────────────────────
// Each is one `plotweb_crdt::project::binder` op in one native change (see that module
// for what they mean). Only a book whose binder is switched on calls these.

/// A new node under `parent` (a node, a manuscript root, or the notes root) at `index`,
/// its body named by where it is made, minted here. Its id, if it was made.
pub(crate) fn binder_create(
    book_id: &str,
    parent: &str,
    index: usize,
    title: &str,
    what: plotweb_crdt::project::binder::NewNode,
) -> Option<String> {
    let id = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| plotweb_crdt::project::binder::create(p, &id, title, parent, index, what))?;
    if let Some(body) = local_book::named_body(book_id, &id) {
        born_here(body);
    }
    Some(id)
}

/// Move `id` to `index` among `parent`'s children (counted without it); what it did.
pub(crate) fn binder_move(
    book_id: &str,
    id: &str,
    parent: &str,
    index: usize,
) -> Option<plotweb_crdt::project::binder::Moved> {
    edit(book_id, |p| plotweb_crdt::project::binder::move_node(p, id, parent, index))
}

/// Roles an edit gave, as (node, role) pairs of plain strings, for an Undo to hold.
pub(crate) type GivenRoles = Vec<(String, String)>;

/// [`GivenRoles`] from what an op reports.
pub(crate) fn given_roles(given: &[(plotweb_common::tree::NodeId, plotweb_common::tree::Role)]) -> GivenRoles {
    given.iter().map(|(n, r)| (n.0.clone(), r.0.clone())).collect()
}

fn roles_of(given: &[(String, String)]) -> Vec<(plotweb_common::tree::NodeId, plotweb_common::tree::Role)> {
    given
        .iter()
        .map(|(n, r)| (plotweb_common::tree::NodeId::from(n.as_str()), plotweb_common::tree::Role(r.clone())))
        .collect()
}

/// Undo a binder move: `id` back to `index` under `parent`, and the roles that move gave
/// (still held as given) taken off again, in one change.
pub(crate) fn binder_move_back(book_id: &str, id: &str, parent: &str, index: usize, roles: &[(String, String)]) -> bool {
    let roles = roles_of(roles);
    edit(book_id, |p| plotweb_crdt::project::binder::move_back(p, id, parent, index, &roles)).is_some()
}

/// Undo a restore: `id` back to the trash, and the roles the restore gave (still held as
/// given) taken off again, in one change.
pub(crate) fn binder_delete_back(book_id: &str, id: &str, roles: &[(String, String)]) -> bool {
    let roles = roles_of(roles);
    edit(book_id, |p| plotweb_crdt::project::binder::delete_back(p, id, &roles)).is_some()
}

pub(crate) fn binder_keep_here(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::keep_here(p, id)).is_some()
}

pub(crate) fn binder_set_excluded(book_id: &str, id: &str, excluded: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_excluded(p, id, excluded)).is_some()
}

pub(crate) fn binder_set_role(book_id: &str, id: &str, role: Option<&str>) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_role(p, id, role)).is_some()
}

pub(crate) fn binder_set_numbered(book_id: &str, id: &str, numbered: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_numbered(p, id, numbered)).is_some()
}

pub(crate) fn binder_rename(book_id: &str, id: &str, title: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::rename(p, id, title)).is_some()
}

pub(crate) fn binder_set_collapsed(book_id: &str, id: &str, collapsed: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_collapsed(p, id, collapsed)).is_some()
}

/// `id` and its subtree to the trash (restorable: [`binder_restore`]).
pub(crate) fn binder_delete(book_id: &str, id: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::delete(p, id)).is_some()
}

/// `id` out of the trash; the roles it gave, for the Undo ([`binder_delete_back`]).
pub(crate) fn binder_restore(book_id: &str, id: &str) -> Option<GivenRoles> {
    edit(book_id, |p| plotweb_crdt::project::binder::restore(p, id)).map(|r| given_roles(&r.roles_given))
}

/// A new manuscript titled `title` with settings `meta`, at the end of the manuscripts
/// (P9d, §3.1): one change, no body (front matter is named later, as for any root). Its
/// root id, minted here, if it was made.
pub(crate) fn binder_create_manuscript(
    book_id: &str,
    title: &str,
    meta: &plotweb_common::tree::ManuscriptMeta,
) -> Option<String> {
    let id = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| plotweb_crdt::project::binder::create_manuscript(p, &id, title, meta))?;
    Some(id)
}

pub(crate) fn binder_set_levels(book_id: &str, root: &str, levels: &[String]) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_levels(p, root, levels)).is_some()
}

pub(crate) fn binder_set_numbering(book_id: &str, root: &str, numbering: plotweb_common::tree::Numbering) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_numbering(p, root, numbering)).is_some()
}

/// The level whose sections start a new page for readers (a name from the stack).
pub(crate) fn binder_set_page_level(book_id: &str, root: &str, level: &str) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_page_level(p, root, Some(level))).is_some()
}

/// Whether readers see the titles of what flows inside a page.
pub(crate) fn binder_set_show_titles(book_id: &str, root: &str, show: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::binder::set_show_titles(p, root, show)).is_some()
}

/// Give a bodiless node text of its own, on the author's explicit ask (never on open):
/// `note:{id}`, the one name anything gives a node after its creation (the server's REST
/// note write gives the same), so two devices can never name it two ways.
pub(crate) fn give_text(book_id: &str, id: &str) -> Option<String> {
    // Not `born_here`: another device may name the same document concurrently (that is
    // the point of one name), so this copy is not the only one there will be.
    edit(book_id, |p| native::ensure_body(p, id))
}

// ── Scene cards (P8b) ─────────────────────────────────────────────────────────

/// Edit node `id`'s scene card: one `plotweb_crdt::project::card::set` in one native
/// change, on this device's copy (no REST write: sync carries it). The caller passes
/// only what changed (`crate::scene_card_model`'s patch builders). A refusal writes
/// nothing and is said as every structure refusal is ([`edit`]).
pub(crate) fn set_card(book_id: &str, id: &str, patch: plotweb_crdt::project::card::CardPatch) -> bool {
    edit(book_id, |p| plotweb_crdt::project::card::set(p, id, patch)).is_some()
}

/// The project's status list (P8d) as `change` leaves the list this device's copy holds
/// **now** (read in the same change, never from a rendered snapshot that may be a write
/// behind): one `plotweb_crdt::project::card::set_statuses` in one native change, synced
/// as `project:` (no REST write), made only if it changes anything. The list editor's
/// only write. `false` only when a write was refused (a key empty, too long or there
/// twice writes nothing).
pub(crate) fn change_statuses(
    book_id: &str,
    change: impl FnOnce(&[plotweb_common::tree::cards::Status]) -> Vec<plotweb_common::tree::cards::Status>,
) -> bool {
    edit(book_id, |p| {
        let list = p.statuses();
        let next = change(&list);
        if next == list { Ok(()) } else { plotweb_crdt::project::card::set_statuses(p, &next) }
    })
    .is_some()
}

/// Edit the project's text presets (`plotweb_crdt::project::presets`, one native change,
/// synced as `project:`). A refusal is the caller's to show, beside the list; `Err(None)` was
/// said already.
pub(crate) fn edit_presets<T>(
    book_id: &str,
    op: impl FnOnce(&mut Project) -> Result<T, NativeError>,
) -> Result<T, Option<String>> {
    let mut refused = None;
    let made = edit(book_id, |p| {
        op(p).inspect_err(|e| {
            if let NativeError::Refused(why) = e {
                refused = Some(crate::preset_model::refusal_text(why));
            }
        })
    });
    made.ok_or(refused)
}

/// Set manuscript `root`'s word count goal, or with nothing in it remove it (one native
/// change, synced as `project:`). Counting starts, or stops, with it.
pub(crate) fn set_word_goal(book_id: &str, root: &str, goal: &plotweb_common::word_goal::WordGoal) -> bool {
    // First, while there is a goal: without one nothing counted is written.
    crate::word_goals::fold();
    let set = edit(book_id, |p| plotweb_crdt::project::goal::set(p, root, goal)).is_some();
    if let Some(store) = local_book::view_store() {
        crate::word_goals::refresh(Some(book_id), store);
    }
    set
}

/// Change what manuscript `root`'s new beta links start from, as this device's copy holds
/// it now (one native change, synced as `project:`); `change` is given the project's tree.
pub(crate) fn change_link_defaults(
    book_id: &str,
    root: &str,
    change: impl FnOnce(&plotweb_common::tree::Tree, &mut plotweb_common::link_defaults::LinkDefaults),
) -> bool {
    use plotweb_crdt::project::link_defaults;
    edit(book_id, |p| {
        let mut want = link_defaults::defaults(p, root);
        change(&p.tree(), &mut want);
        link_defaults::set(p, root, &want)
    })
    .is_some()
}

/// Turn manuscript `root`'s spellcheck on or off (one native change, synced as
/// `project:`).
pub(crate) fn set_spellcheck(book_id: &str, root: &str, on: bool) -> bool {
    edit(book_id, |p| plotweb_crdt::project::spellcheck::set(p, root, on)).is_some()
}

/// A new entity note titled `title` at the end of the notes (as `$` makes one), named
/// in scene `id`'s card `field` in the same change. Its id, if made.
pub(crate) fn set_card_to_new_note(
    book_id: &str,
    id: &str,
    field: &crate::scene_card_model::Field,
    title: &str,
) -> Option<String> {
    let note = uuid::Uuid::new_v4().to_string();
    edit(book_id, |p| {
        native::create_note(p, &note, title, None, None, None)?;
        let facets = FacetPatch { is_entity: Some(true), ..Default::default() };
        native::update_note(p, &note, NoteEdit { facets, ..Default::default() })?;
        let have = crate::scene_card_model::CardData {
            cast: match field {
                crate::scene_card_model::Field::Cast(Some(old)) => vec![old.clone()],
                _ => Vec::new(),
            },
            ..Default::default()
        };
        let patch = crate::scene_card_model::pick_patch(&have, field, &note)
            .ok_or_else(|| NativeError::Refused("nothing to name".into()))?;
        plotweb_crdt::project::card::set(p, id, patch)
    })?;
    born_here(format!("note:{note}"));
    Some(note)
}

// ── Titles ───────────────────────────────────────────────────────────────────

/// `node_id`'s title on this device's project (`None`: the project is not open here, or
/// does not hold the node). The truth an editor shows: the server's reply still carries
/// the old title of a node renamed here a moment ago.
pub(crate) fn node_title(book_id: &str, node_id: &str) -> Option<String> {
    local_book::with_open_project(book_id, |p| p.tree().record(node_id).map(|r| r.title.clone())).flatten()
}

/// [`node_title`] for a note, with its colour.
pub(crate) fn note_heading(book_id: &str, note_id: &str) -> Option<(String, Option<String>)> {
    local_book::with_open_project(book_id, |p| {
        p.tree().record(note_id).map(|r| (r.title.clone(), r.facets.color.clone()))
    })
    .flatten()
}

// ── Body names ───────────────────────────────────────────────────────────────

/// The id-derived body name a `book:` book uses (and the fallback for a node this
/// device's project does not know).
fn derived(node_id: &str, kind: BodyKind) -> String {
    match kind {
        BodyKind::Chapter => format!("chapter:{node_id}"),
        BodyKind::Note => format!("note:{node_id}"),
    }
}

/// The body document an editor shows for `node_id`, read only: the name the open
/// project's tree gives it, else the id-derived one.
pub(crate) fn body_name(book_id: &str, node_id: &str, kind: BodyKind) -> String {
    local_book::named_body(book_id, node_id).unwrap_or_else(|| derived(node_id, kind))
}

/// What an editor opens for a node (see the module docs). Never a write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BodyOpen {
    /// The document the node names (or, off a project, the id-derived one).
    Named(String),
    /// A bodiless note: its text goes into this document (`note:{id}`), which the
    /// project names on the node when the note is first saved ([`note_links`]); not
    /// synced until then.
    NameOnSave(String),
    /// A bodiless node the chapter editor cannot give text to (the server refuses it
    /// too): shown read-only, nothing persisted.
    NoText,
}

/// What the chapter editor shows for a top-level node with no text of its own.
pub(crate) const NO_TEXT_NOTICE: &str = "This section has no text of its own yet, so it opens read-only here; \
     its text can be added once your PlotWeb has the new binder.";

/// [`BodyOpen`] for `node_id` of the open project, as the editor of `kind` opens it
/// (`None`: the project does not hold the node).
pub(crate) fn open_target(p: &Project, node_id: &str, kind: BodyKind) -> Option<BodyOpen> {
    let tree = p.tree();
    let record = tree.record(node_id)?;
    Some(match (&record.body, kind) {
        (Some(body), _) => BodyOpen::Named(body.clone()),
        (None, BodyKind::Note) if record.kind == plotweb_common::tree::Kind::Node => {
            BodyOpen::NameOnSave(format!("note:{node_id}"))
        }
        (None, _) => BodyOpen::NoText,
    })
}

/// The body to **open** for `node_id` of `book_id` (see [`BodyOpen`]): reads the open
/// project only, never writes it.
pub(crate) fn body_to_open(book_id: &str, node_id: &str, kind: BodyKind) -> BodyOpen {
    local_book::with_open_project(book_id, |p| open_target(p, node_id, kind))
        .flatten()
        .unwrap_or_else(|| BodyOpen::Named(derived(node_id, kind)))
}

/// What giving a bodiless note's text its body name came to ([`name_note_body`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Naming {
    /// This change named `doc` on the node.
    Named,
    /// The node already names `doc` (another device, or the server, named it first).
    AlreadyNamed,
    /// `doc` can no longer be the node's body: the note was deleted, moved into a
    /// manuscript, or names another document now, or the project is not open. The
    /// text typed into it must be kept aside (see `local_store`).
    Stranded(String),
    /// The project has not loaded on this device yet: try again later.
    NotYet,
}

/// What a bodiless note's text says when it cannot be given its body name.
pub(crate) const STRANDED_NOTICE: &str = "What you typed could not be saved into this note: before it was \
     saved, the note was deleted or moved, or given different text, on another device. \
     Your text is kept on this device as a rescued copy (open it from the rescued-copies \
     notice).";

/// Name `doc_id` (`note:{node_id}`) as the body of `node_id`, because text is being
/// written into it now; see [`Naming`]. One native change, after which the body syncs.
fn name_for_text(p: &mut Project, node_id: &str, doc_id: &str) -> Result<Naming, NativeError> {
    {
        let tree = p.tree();
        let Some(record) = tree.record(node_id) else {
            return Ok(Naming::Stranded(format!("{node_id} is gone")));
        };
        match &record.body {
            Some(body) if body == doc_id => return Ok(Naming::AlreadyNamed),
            Some(other) => return Ok(Naming::Stranded(format!("{node_id} names {other} now"))),
            None => {}
        }
        if !native::is_note(&tree, node_id) {
            return Ok(Naming::Stranded(format!(
                "{node_id} is no longer a note (deleted, or moved into a manuscript)"
            )));
        }
        if doc_id != format!("note:{node_id}") {
            return Ok(Naming::Stranded(format!("{doc_id} is not {node_id}'s note body")));
        }
    }
    native::ensure_body(p, node_id)?;
    Ok(Naming::Named)
}

/// Give a bodiless note's text its body name on the open project (see [`Naming`]).
/// Run outside any borrow of the open book (`local_store` defers it).
pub(crate) fn name_note_body(book_id: &str, node_id: &str, doc_id: &str) -> Naming {
    match local_book::edit_native(book_id, |p| name_for_text(p, node_id, doc_id)) {
        Native::Landed { value, .. } => value,
        Native::NotOpen => Naming::Stranded("the project is no longer open on this device".to_string()),
        Native::Waiting | Native::ReadOnly => Naming::NotYet,
        Native::Refused(e) => Naming::Stranded(format!("the naming write was refused: {e}")),
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn a_book_body_is_named_after_its_node() {
        assert_eq!(derived("c1", BodyKind::Chapter), "chapter:c1");
        assert_eq!(derived("n1", BodyKind::Note), "note:n1");
        // Nothing open: the id-derived name.
        assert_eq!(body_name("b", "c1", BodyKind::Chapter), "chapter:c1");
        assert_eq!(body_to_open("b", "c1", BodyKind::Chapter), BodyOpen::Named("chapter:c1".into()));
    }

    /// A kept note save holds the heading, what the note held before it and when it was
    /// made, never the text; one from an earlier build (text, no `was`) still reads, its
    /// fields unchecked. It is dropped only once it no longer waits.
    #[test]
    fn a_queued_note_save_round_trips_and_is_kept_only_while_waiting() {
        let save = QueuedNoteSave {
            title: Some("Cast".into()),
            color: Some("teal".into()),
            was: Was {
                title: Some(vec!["Old".into(), "Older".into()]),
                color: Some(vec![None, Some("red".into())]),
                links: Some(vec![links_digest(None)]),
            },
            made: Some(vec!["ab".repeat(32)]),
            at: Some(1_000),
            account: Some("u1".into()),
        };
        assert_eq!(QueuedNoteSave::decode(&save.encode()), Some(save.clone()));
        assert!(!String::from_utf8(save.encode()).unwrap().contains("content"), "no text is kept");
        let plain = QueuedNoteSave {
            title: None,
            color: None,
            was: Was::default(),
            made: None,
            at: None,
            account: None,
        };
        assert_eq!(QueuedNoteSave::decode(&plain.encode()), Some(plain.clone()));
        // An earlier build's record: its text is ignored, nothing in it is checked.
        let older = QueuedNoteSave::decode(br#"{"title":"T","color":null,"content":"{\"x\":1}"}"#).unwrap();
        assert_eq!(older, QueuedNoteSave { title: Some("T".into()), ..plain });
        assert_eq!(QueuedNoteSave::decode(b"not json"), None);
        assert!(keep_queued(NoteSave::Waiting));
        for done in [NoteSave::Saved, NoteSave::Refused, NoteSave::Stranded] {
            assert!(!keep_queued(done));
        }
        assert_eq!(NoteSave::Saved.and(NoteSave::Waiting), NoteSave::Waiting);
        assert_eq!(NoteSave::Waiting.and(NoteSave::Refused), NoteSave::Refused);
        assert_eq!(NoteSave::Refused.and(NoteSave::Stranded), NoteSave::Stranded);
    }

    /// A save kept until its project is stored is made again at the next open only where
    /// the project does not already hold it: a copy stored before the save lacks its
    /// heads, the copy it was made on (or any later one) has them.
    #[test]
    fn a_kept_save_is_held_only_by_a_project_that_has_its_heads() {
        use automerge::transaction::Transactable;
        let mut project = Project::new(&plotweb_crdt::project::ProjectMeta::default());
        let stored_before = Project::load(&project.save()).unwrap();
        project.doc_mut().put(automerge::ROOT, "touched", 1).unwrap();
        let made: Vec<String> = project.doc_mut().get_heads().iter().map(|h| h.to_string()).collect();
        let save = QueuedNoteSave {
            title: None,
            color: None,
            was: Was::default(),
            made: Some(made),
            at: None,
            account: None,
        };
        assert!(save.held_by(&project));
        assert!(save.held_by(&Project::load(&project.save()).unwrap()));
        assert!(!save.held_by(&stored_before), "the save was lost with the reload: made again");
        // Kept while the project had not loaded: always made.
        assert!(!QueuedNoteSave { made: None, ..save.clone() }.held_by(&project));
        // A head that does not parse is missing, never "held".
        assert!(!QueuedNoteSave { made: Some(vec!["zz".into()]), ..save }.held_by(&project));
    }

    /// The review's scenario: the author renames a note and types a sigil, the tab goes
    /// before the project is stored, the note is renamed and edited on another device,
    /// and this browser opens the book later. The kept save writes nothing over that:
    /// not the old title, not an index (and never one from old text: it holds none).
    /// Untouched fields are still made. Age never stops one being made (an offline author's
    /// queued renames, days old, are made; only `localStorage` is swept for age).
    #[test]
    fn a_kept_save_is_made_only_where_nothing_changed_since() {
        let mut p = with_bodiless();
        let was = was_in(&p, "n1").expect("n1 is a note");
        let now = 10 * KEPT_FOR_SECS;
        let save = QueuedNoteSave {
            title: Some("Renamed here".into()),
            color: Some("teal".into()),
            was,
            made: Some(vec!["ab".repeat(32)]),
            at: Some(now),
            account: Some("u1".into()),
        };
        // Nothing moved since: all of it is made, the index from the note's stored body.
        assert_eq!(
            remake(&save, &p, "n1"),
            Remake::Make {
                title: Some("Renamed here".into()),
                color: Some("teal".into()),
                index_from: Some("note:n1".into()),
            }
        );

        // Another device renamed it and its text (so its index) moved: neither is undone.
        native::apply(&mut p, |p| {
            native::update_note(p, "n1", NoteEdit { title: Some("Renamed there".into()), ..Default::default() })?;
            native::set_note_links(p, "n1", r#"{"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"@One"}]}]}"#)
        })
        .unwrap();
        assert_eq!(
            remake(&save, &p, "n1"),
            Remake::Make { title: None, color: Some("teal".into()), index_from: None },
            "only the colour, which nobody changed, is made"
        );
        // A save whose fields were never recorded (an earlier build's) is made as before.
        let unchecked = QueuedNoteSave { was: Was::default(), ..save.clone() };
        assert_eq!(
            remake(&unchecked, &p, "n1"),
            Remake::Make {
                title: Some("Renamed here".into()),
                color: Some("teal".into()),
                index_from: Some("note:n1".into()),
            }
        );
        // A note that is gone: nothing to make.
        assert_eq!(remake(&save, &p, "nobody"), Remake::Gone);
        // Days old (a save queued offline in the store): made all the same.
        let fresh = with_bodiless();
        let days_old = QueuedNoteSave { at: Some(0), was: was_in(&fresh, "n1").unwrap(), ..save };
        assert!(days_old.too_old(now), "past the age only the sweep uses");
        assert_eq!(
            remake(&days_old, &fresh, "n1"),
            Remake::Make {
                title: Some("Renamed here".into()),
                color: Some("teal".into()),
                index_from: Some("note:n1".into()),
            }
        );
    }

    /// Two saves of one note before either is stored are kept as one: the later's edits
    /// over the earlier's, and every value the note held before either. So whichever of
    /// them the project kept, nothing is lost and nothing undone: the earlier's rename is
    /// not dropped by the later save (which did not change the title), and the later's
    /// colour still lands over a project that kept only the earlier save.
    #[test]
    fn two_unstored_saves_of_one_note_keep_both() {
        let mut p = with_bodiless();
        let stored_before = Project::load(&p.save()).unwrap();
        let first = QueuedNoteSave {
            title: Some("Renamed".into()),
            color: None,
            was: was_in(&p, "n1").unwrap(),
            made: Some(vec!["ab".repeat(32)]),
            at: Some(1),
            account: Some("u1".into()),
        };
        native::apply(&mut p, |p| native::update_note(p, "n1", NoteEdit { title: Some("Renamed".into()), ..Default::default() }))
            .unwrap();
        let stored_first = Project::load(&p.save()).unwrap();
        // The second save changes only the colour, over the first's title.
        let second = QueuedNoteSave {
            title: None,
            color: Some("teal".into()),
            was: was_in(&p, "n1").unwrap(),
            made: Some(vec!["cd".repeat(32)]),
            at: Some(2),
            account: Some("u1".into()),
        };
        let merged = second.clone().merged_onto(&first);
        assert_eq!(merged.title.as_deref(), Some("Renamed"), "the first's rename is kept");
        assert_eq!(merged.color.as_deref(), Some("teal"));
        assert_eq!(merged.made, second.made);
        // Nothing stored: both are made.
        assert_eq!(
            remake(&merged, &stored_before, "n1"),
            Remake::Make { title: Some("Renamed".into()), color: Some("teal".into()), index_from: Some("note:n1".into()) }
        );
        // The first stored, not the second: the colour still lands.
        assert_eq!(
            remake(&merged, &stored_first, "n1"),
            Remake::Make { title: None, color: Some("teal".into()), index_from: Some("note:n1".into()) }
        );
        // Without the merge the second alone would have lost the rename.
        assert_eq!(
            remake(&second, &stored_before, "n1"),
            Remake::Make { title: None, color: Some("teal".into()), index_from: Some("note:n1".into()) }
        );
        // Another account's earlier save is replaced, not merged.
        let other = QueuedNoteSave { account: Some("u2".into()), ..first };
        assert_eq!(second.clone().merged_onto(&other), second);
        // It reads back as it was written.
        assert_eq!(QueuedNoteSave::decode(&merged.encode()), Some(merged));
    }

    /// `localStorage` is swept of saves that can no longer be made: at sign-in, the
    /// unreadable and those past their age, whoever made them; from the dashboard, only the
    /// signed-in account's for books the server's list lacks are asked about (and then
    /// removed only if the server says they are missing, never on the list alone).
    #[test]
    fn the_sweep_removes_only_saves_that_can_no_longer_be_made() {
        let now = 10 * KEPT_FOR_SECS;
        let kept = |at: i64, account: &str| {
            String::from_utf8(
                QueuedNoteSave {
                    title: Some("T".into()),
                    color: None,
                    was: Was::default(),
                    made: None,
                    at: Some(at),
                    account: Some(account.into()),
                }
                .encode(),
            )
            .unwrap()
        };
        assert!(!aged(&kept(now, "u1"), now));
        assert!(!aged(&kept(now - KEPT_FOR_SECS, "u1"), now));
        assert!(aged(&kept(now - KEPT_FOR_SECS - 1, "u1"), now), "too old");
        assert!(aged("not json", now));
        assert!(aged(r#"{"title":"T","color":null}"#, now), "no time: from no build of this");
        let listed: std::collections::HashSet<String> = ["listed".to_string()].into();
        assert!(!unlisted("listed", &kept(now, "u1"), "u1", &listed));
        assert!(unlisted("deleted", &kept(now, "u1"), "u1", &listed), "asked about");
        assert!(!unlisted("deleted", &kept(now, "u2"), "u1", &listed), "another account's book");
        assert!(!unlisted("deleted", "not json", "u1", &listed));
        // And the entry stays well under the cap.
        assert!(kept(now, "u1").len() < crate::local_store::KEPT_MAX_BYTES / 4);
    }

    /// A flat project plus a top-level node and a note that name no body (what the
    /// binder or a restore can make).
    fn with_bodiless() -> Project {
        use plotweb_common::tree::NodeId;
        let mut book = plotweb_crdt::BookStructure { title: "B".into(), ..Default::default() };
        book.chapters = vec![("c1".into(), "One".into())];
        book.add_note("n1", "Note", None, None);
        let mut p = plotweb_crdt::project::project_from_book("b", &book).unwrap().project;
        native::apply(&mut p, |p| {
            native::add_chapter(p, "top", "Top")?;
            native::create_note(p, "bare", "Bare", None, None, None)?;
            p.set_fields(&NodeId::from("top"), |r| r.body = None)?;
            p.set_fields(&NodeId::from("bare"), |r| r.body = None)?;
            Ok(())
        })
        .unwrap();
        p
    }

    /// Opening a node never writes the project (P7b review): a bodiless top-level node
    /// opens read-only in the chapter editor (the server refuses its text with 409), a
    /// bodiless note edits `note:{id}`, named only once text is written into it.
    #[test]
    fn opening_a_bodiless_node_writes_nothing() {
        let mut p = with_bodiless();
        let heads = p.doc().clone().get_heads();
        assert_eq!(open_target(&p, "top", BodyKind::Chapter), Some(BodyOpen::NoText));
        assert_eq!(open_target(&p, "bare", BodyKind::Note), Some(BodyOpen::NameOnSave("note:bare".into())));
        assert_eq!(open_target(&p, "c1", BodyKind::Chapter), Some(BodyOpen::Named("chapter:c1".into())));
        assert_eq!(open_target(&p, "n1", BodyKind::Note), Some(BodyOpen::Named("note:n1".into())));
        assert_eq!(open_target(&p, "gone", BodyKind::Note), None);
        assert_eq!(p.doc().clone().get_heads(), heads, "opening wrote nothing");

        // The first edit names it (`name_for_text`), as one native change.
        let named = native::apply(&mut p, |p| name_for_text(&mut *p, "bare", "note:bare")).unwrap();
        assert_eq!(named, Naming::Named);
        assert_eq!(p.tree().record("bare").unwrap().body.as_deref(), Some("note:bare"));
        // Again (or named by another device first): already named, nothing written.
        let heads = p.doc().clone().get_heads();
        assert_eq!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "bare", "note:bare")).unwrap(),
            Naming::AlreadyNamed
        );
        assert_eq!(native::apply(&mut p, |p| name_for_text(&mut *p, "n1", "note:n1")).unwrap(), Naming::AlreadyNamed);
        assert_eq!(p.doc().clone().get_heads(), heads, "naming an already named body writes nothing");
        // A top-level node is never named for a note's text (it is not a note), nor is
        // a node that names another body, nor one that is gone: the text is stranded
        // (kept aside by `local_store`), and nothing is written.
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "top", "note:top")).unwrap(),
            Naming::Stranded(_)
        ));
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "n1", "note:other")).unwrap(),
            Naming::Stranded(_)
        ));
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "gone", "note:gone")).unwrap(),
            Naming::Stranded(_)
        ));
        assert_eq!(p.doc().clone().get_heads(), heads, "a stranded text writes nothing");
        assert_eq!(p.tree().record("top").unwrap().body, None);

        // A bodiless note deleted (on another device, say) before its text was named:
        // stranded, never named into the trash.
        native::apply(&mut p, |p| {
            native::create_note(p, "bare2", "Bare 2", None, None, None)?;
            p.set_fields(&plotweb_common::tree::NodeId::from("bare2"), |r| r.body = None)?;
            Ok(())
        })
        .unwrap();
        native::apply(&mut p, |p| native::delete_note(p, "bare2")).unwrap();
        assert!(matches!(
            native::apply(&mut p, |p| name_for_text(&mut *p, "bare2", "note:bare2")).unwrap(),
            Naming::Stranded(_)
        ));
        assert_eq!(p.tree().record("bare2").unwrap().body, None);
    }
}
