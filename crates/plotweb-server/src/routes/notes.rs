use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::Json;
use plotweb_common::*;
use serde_json::json;
use uuid::Uuid;

use crate::auth::AuthSession;
use crate::routes::verify_book_ownership;
use crate::AppState;

/// A note as git holds it, with its link index derived from the body git holds.
///
/// The one adaptation, so a facet cannot reach the list and miss the single-note read.
/// Edges are derived rather than stored (see `plotweb_common::note_links`), and this is
/// the non-cut-over path — a cut-over read overlays the canonical structure's copy on
/// top, because git's body lags it by the mirror's debounce.
fn git_note(book_id: &str, n: plotweb_git::note::NoteData, index: &LinkIndex) -> Note {
    Note {
        links: extract_note_links_in(&n.content, index),
        id: n.id,
        book_id: book_id.to_string(),
        title: n.title,
        content: n.content,
        color: n.color,
        created_at: n.created_at,
        updated_at: n.updated_at,
        span: n.span,
        relative: n.relative,
        is_entity: n.is_entity,
        event_parent: n.event_parent,
        pinned: n.pinned,
    }
}

/// One note of a cut-over book, as the API serves it: title, colour, facets and edges
/// from the canonical structure; body and timestamps from the note's own document and
/// manifest; git's copy (`git`, when it has the note) only where the store has none.
fn canonical_note(
    state: &AppState,
    book_id: &str,
    id: &str,
    structure: &plotweb_crdt::BookStructure,
    git: Option<plotweb_git::note::NoteData>,
) -> Result<Note, String> {
    let doc_id = format!("note:{id}");
    let (created_at, updated_at) = super::canonical_times(state, book_id, &doc_id);
    let content = super::body_for_api(state, book_id, &doc_id, git.as_ref().map(|n| n.content.as_str()))?;
    Ok(Note {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: structure.note_titles.get(id).cloned().unwrap_or_default(),
        content,
        color: structure.note_colors.get(id).cloned(),
        created_at: created_at
            .or_else(|| git.as_ref().map(|n| n.created_at.clone()))
            .unwrap_or_default(),
        updated_at: updated_at
            .or_else(|| git.as_ref().map(|n| n.updated_at.clone()))
            .unwrap_or_default(),
        span: structure.note_spans.get(id).cloned(),
        relative: structure.note_relatives.get(id).cloned(),
        is_entity: structure.note_entities.contains(id),
        event_parent: structure.note_event_parents.get(id).cloned(),
        pinned: structure.note_pinned.contains(id),
        links: structure.note_links.get(id).cloned().unwrap_or_default(),
    })
}

/// One note of a project-backed book, as the API serves it (phase P, P7a): title,
/// colour, facets and edges from its node; body and timestamps from **the body its node
/// names** — not one built from its id, which a chapter cut to the notes (body
/// `chapter:X`) does not have. On a flat book this is exactly [`canonical_note`].
fn project_note(
    state: &AppState,
    book_id: &str,
    tree: &plotweb_common::tree::Tree,
    id: &str,
    git: Option<plotweb_git::note::NoteData>,
) -> Result<Note, String> {
    let record = tree.record(id);
    let doc_id = record
        .and_then(|r| r.body.clone())
        .unwrap_or_else(|| format!("note:{id}"));
    let (created_at, updated_at) = super::canonical_times(state, book_id, &doc_id);
    let content = super::body_for_api(state, book_id, &doc_id, git.as_ref().map(|n| n.content.as_str()))?;
    let facets = record.map(|r| r.facets.clone()).unwrap_or_default();
    Ok(Note {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: record.map(|r| r.title.clone()).unwrap_or_default(),
        content,
        color: facets.color,
        created_at: created_at
            .or_else(|| git.as_ref().map(|n| n.created_at.clone()))
            .unwrap_or_default(),
        updated_at: updated_at
            .or_else(|| git.as_ref().map(|n| n.updated_at.clone()))
            .unwrap_or_default(),
        span: facets.span,
        relative: facets.relative,
        is_entity: facets.entity,
        event_parent: facets.event_parent,
        pinned: facets.pinned,
        links: facets.links.unwrap_or_default(),
    })
}

/// A rule a note write must pass **on the tree it is about to change, inside the
/// write's lock** (the MCP agent rule, phase P, P7a). Its refusal text is returned with
/// [`RULE_REFUSED`] in front.
pub type TreeRule =
    Box<dyn FnOnce(&plotweb_common::tree::Tree) -> Result<(), String> + Send>;

/// The marker in front of a [`TreeRule`]'s refusal, so a caller can tell it apart.
pub const RULE_REFUSED: &str = "refused: ";

fn check_rule(
    rule: Option<TreeRule>,
    p: &plotweb_crdt::project::Project,
) -> Result<(), crate::projects::NativeError> {
    match rule {
        Some(rule) => rule(&p.tree())
            .map_err(|why| crate::projects::NativeError::Refused(format!("{RULE_REFUSED}{why}"))),
        None => Ok(()),
    }
}

/// Which notes a book has and where each sits — for a project-backed book every note
/// in [`crate::native::is_note`]'s sense (chapter-local notes too), otherwise the notes
/// tree. What the MCP tools validate ids and positions against.
pub(crate) struct NoteIndex {
    pub ids: std::collections::HashSet<String>,
    places: std::collections::HashMap<String, (Option<String>, usize)>,
    counts: std::collections::HashMap<Option<String>, usize>,
}

impl NoteIndex {
    /// A note's (parent, index among its siblings); `None` parent = the notes root.
    pub fn place(&self, id: &str) -> Option<(Option<String>, usize)> {
        self.places.get(id).cloned()
    }

    /// How many children `parent` (`None`: the notes root) has.
    pub fn child_count(&self, parent: Option<&str>) -> usize {
        self.counts.get(&parent.map(str::to_string)).copied().unwrap_or(0)
    }
}

pub(crate) async fn note_index(state: &AppState, book_id: &str) -> NoteIndex {
    if let crate::projects::Current::Project(project) = crate::projects::current(state, book_id).await {
        let tree = project.tree();
        let ids: std::collections::HashSet<String> = crate::native::notes(&tree).into_iter().collect();
        let places = ids
            .iter()
            .filter_map(|id| crate::native::place(&tree, id).map(|p| (id.clone(), p)))
            .collect();
        let mut counts = std::collections::HashMap::new();
        counts.insert(None, tree.top_notes().len());
        for placed in tree.live_nodes() {
            let id = placed.record.id.as_str();
            counts.insert(Some(id.to_string()), tree.children(id).len());
        }
        return NoteIndex { ids, places, counts };
    }
    let listed = list_notes_inner(state, book_id).await;
    let mut places = std::collections::HashMap::new();
    let mut counts = std::collections::HashMap::new();
    counts.insert(None, listed.tree.root_order.len());
    for (i, id) in listed.tree.root_order.iter().enumerate() {
        places.insert(id.clone(), (None, i));
    }
    for (parent, kids) in &listed.tree.children {
        counts.insert(Some(parent.clone()), kids.len());
        for (i, id) in kids.iter().enumerate() {
            places.entry(id.clone()).or_insert((Some(parent.clone()), i));
        }
    }
    NoteIndex {
        ids: listed.notes.into_iter().map(|n| n.id).collect(),
        places,
        counts,
    }
}

pub async fn list(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Query(q): Query<super::UnreadableQuery>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    let unreadable = super::OnUnreadable::param(q.unreadable.as_deref());
    match list_notes_impl(&state, &book_id, unreadable).await {
        Ok(resp) => (StatusCode::OK, Json(serde_json::to_value(resp).unwrap())),
        Err(e) => {
            eprintln!("[notes] book:{book_id}: {e}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "a note could not be read", "detail": e })),
            )
        }
    }
}

/// A book's notes and tree for callers that only need ids, titles and the tree: a note
/// whose body cannot be read is listed with an empty body rather than failing the list.
/// Anything that serves bodies uses [`list_notes_checked`].
pub(crate) async fn list_notes_inner(state: &AppState, book_id: &str) -> NotesResponse {
    let mark = super::OnUnreadable::param(Some("mark"));
    list_notes_impl(state, book_id, mark).await.unwrap_or_else(|_| unreachable_notes())
}

/// A book's notes and tree, as `GET /api/books/{id}/notes` serves them. `Err` when a
/// note's canonical body is unreadable and there is nothing to serve instead — never a
/// blank body (phase F, F6).
pub(crate) async fn list_notes_checked(state: &AppState, book_id: &str) -> Result<NotesResponse, String> {
    list_notes_impl(state, book_id, super::OnUnreadable::refuse()).await
}

fn unreachable_notes() -> NotesResponse {
    NotesResponse {
        notes: Vec::new(),
        tree: NoteTree {
            root_order: Vec::new(),
            children: std::collections::HashMap::new(),
            collapsed: Vec::new(),
        },
        unreadable: Vec::new(),
    }
}

/// A git read failure answers an empty list, as the route always has.
async fn list_notes_impl(
    state: &AppState,
    book_id: &str,
    mut unreadable: super::OnUnreadable,
) -> Result<NotesResponse, String> {
    let book_id = book_id.to_string();
    // A project-backed book: the notes tree, each body read by the name its node gives
    // (phase P, P7a). Everything else as for any cut-over book.
    if let crate::projects::Current::Project(project) = crate::projects::current(state, &book_id).await {
        let structure = plotweb_crdt::project::legacy_view(&project);
        let tree = project.tree();
        let git = match state.live_git() {
            Some(git) => git.list_notes(&book_id).await.map(|(n, _)| n).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut notes = Vec::with_capacity(structure.note_titles.len());
        for id in structure.note_titles.keys() {
            let g = git.iter().find(|n| &n.id == id).cloned();
            match project_note(state, &book_id, &tree, id, g) {
                Ok(n) => notes.push(n),
                Err(e) => {
                    unreadable.met(id, e)?;
                    notes.push(canonical_note_shell(&book_id, id, &structure));
                }
            }
        }
        let tree = NoteTree {
            root_order: structure.root_order.clone(),
            children: structure.children.clone().into_iter().collect(),
            collapsed: structure.collapsed.iter().cloned().collect(),
        };
        return Ok(NotesResponse { notes, tree, unreadable: unreadable.marked.into_iter().collect() });
    }
    // Cut over: notes, tree, bodies and timestamps all from the canonical store
    // (phase F, F3), git consulted only for a value the store lacks.
    if let Some(structure) = super::cutover_structure(state, &book_id).await {
        let git = match state.live_git() {
            Some(git) => git.list_notes(&book_id).await.map(|(n, _)| n).unwrap_or_default(),
            None => Vec::new(),
        };
        let mut notes = Vec::with_capacity(structure.note_titles.len());
        for id in structure.note_titles.keys() {
            let g = git.iter().find(|n| &n.id == id).cloned();
            match canonical_note(state, &book_id, id, &structure, g) {
                Ok(n) => notes.push(n),
                Err(e) => {
                    unreadable.met(id, e)?;
                    notes.push(canonical_note_shell(&book_id, id, &structure));
                }
            }
        }
        let tree = NoteTree {
            root_order: structure.root_order.clone(),
            children: structure.children.clone().into_iter().collect(),
            collapsed: structure.collapsed.iter().cloned().collect(),
        };
        return Ok(NotesResponse { notes, tree, unreadable: unreadable.marked.into_iter().collect() });
    }
    // Frozen git (F6) is no copy of the book: without a canonical structure there is
    // nothing current to list.
    let listed = match state.live_git() {
        Some(git) => git.list_notes(&book_id).await.map_err(|e| e.to_string()),
        None => Err("git is a frozen archive".to_string()),
    };
    match listed {
        Ok((notes, tree)) => {
            // No canonical structure: git's notes and tree, with edges resolved here.
            let index = crate::structure::read_link_index(&state.books, &book_id).await;
            let notes = notes.into_iter().map(|n| git_note(&book_id, n, &index)).collect();
            let tree = NoteTree {
                root_order: tree.root_order,
                children: tree.children,
                collapsed: tree.collapsed,
            };
            Ok(NotesResponse { notes, tree, unreadable: Vec::new() })
        }
        Err(_) => Ok(unreachable_notes()),
    }
}

/// A note's structure-side fields with no body, for an id/tree listing.
fn canonical_note_shell(book_id: &str, id: &str, structure: &plotweb_crdt::BookStructure) -> Note {
    Note {
        id: id.to_string(),
        book_id: book_id.to_string(),
        title: structure.note_titles.get(id).cloned().unwrap_or_default(),
        content: String::new(),
        color: structure.note_colors.get(id).cloned(),
        created_at: String::new(),
        updated_at: String::new(),
        span: structure.note_spans.get(id).cloned(),
        relative: structure.note_relatives.get(id).cloned(),
        is_entity: structure.note_entities.contains(id),
        event_parent: structure.note_event_parents.get(id).cloned(),
        pinned: structure.note_pinned.contains(id),
        links: structure.note_links.get(id).cloned().unwrap_or_default(),
    }
}

pub async fn get(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match get_note_inner(&state, &book_id, &note_id).await {
        Ok(Some(note)) => (StatusCode::OK, Json(serde_json::to_value(note).unwrap())),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "note not found" })),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": NOTE_UNREADABLE, "detail": e })),
        ),
    }
}

/// One note as `GET /api/books/{id}/notes/{nid}` serves it (and the MCP tools read it):
/// `Ok(None)` when it does not exist, `Err` when its body exists but cannot be read.
pub(crate) async fn get_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
) -> Result<Option<Note>, String> {
    // A project-backed book: any note (P7a: one a manuscript holds too, so the agent can
    // read the chapter-local note it may file things under), its body by its node's
    // body name.
    if let crate::projects::Current::Project(project) = crate::projects::current(state, book_id).await {
        let tree = project.tree();
        if !crate::native::is_note(&tree, note_id) {
            return Ok(None);
        }
        let git = match state.live_git() {
            Some(git) => git.get_note(book_id, note_id).await.ok(),
            None => None,
        };
        return project_note(state, book_id, &tree, note_id, git).map(Some);
    }
    // Cut over: the canonical structure decides whether the note exists, so one filed
    // on a device is readable before git has it (F3).
    if let Some(structure) = super::cutover_structure(state, book_id).await {
        if !structure.note_titles.contains_key(note_id) {
            return Ok(None);
        }
        let git = match state.live_git() {
            Some(git) => git.get_note(book_id, note_id).await.ok(),
            None => None,
        };
        return canonical_note(state, book_id, note_id, &structure, git).map(Some);
    }
    let Some(git) = state.live_git() else { return Ok(None) };
    let Ok(n) = git.get_note(book_id, note_id).await else { return Ok(None) };
    // Cut over: the body comes from the canonical document, with git as the
    // fallback when there is no canonical copy (see routes::cutover_body).
    let content = match super::cutover_body(
        state,
        book_id,
        &format!("note:{}", n.id),
        &n.content,
        plotweb_crdt::BodyKind::Note,
    ) {
        super::CutoverRead::Git => n.content.clone(),
        super::CutoverRead::Canonical(content) => content,
    };
    let index = crate::structure::read_link_index(&state.books, book_id).await;
    let mut note = git_note(book_id, n, &index);
    note.content = content;
    Ok(Some(note))
}

pub async fn create(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<CreateNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    if req.title.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "title is required" })),
        );
    }

    match create_note_inner(
        &state,
        &book_id,
        &req.title,
        req.parent_id.as_deref(),
        req.color.as_deref(),
        None,
        None,
    )
    .await
    {
        Ok(note) => (
            StatusCode::CREATED,
            Json(serde_json::to_value(note).unwrap()),
        ),
        Err(e) if e == super::CONFLICT_ERROR => super::conflict_reply(),
        Err(e) => {
            eprintln!("Failed to create note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to create note" })),
            )
        }
    }
}

/// Create a note, optionally with an initial body — the shared half of
/// `POST /api/books/{id}/notes` (which never sends a body) and the MCP `create_note`
/// tool (which may).
///
/// # Why an initial body is safe here when a later REST body write is not
///
/// For a cut-over book, sync is the only writer of a body *that already has a
/// canonical document* — `update` drops a REST body there, deliberately. A note being
/// created has no canonical document and no client can have one either: its id does
/// not exist anywhere until this function records it. So the body is written to git
/// and projected as the note's first canonical document **before** the note is
/// published into the book's structure, which is the only way a syncing client learns
/// the id. Nothing can race it into a sync-owned state, and both stores agree from the
/// first moment the note is visible. (A client that later claims the provisional
/// document seeds its claim from the REST read, which serves this same body.)
///
/// Returns the note as the single-note read would serve it. `rule` (the MCP agent
/// rule) is checked on a project-backed book's tree inside the write's lock.
pub async fn create_note_inner(
    state: &AppState,
    book_id: &str,
    title: &str,
    parent_id: Option<&str>,
    color: Option<&str>,
    body: Option<&str>,
    rule: Option<TreeRule>,
) -> Result<Note, String> {
    let id = Uuid::new_v4().to_string();
    let now = chrono::Utc::now()
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();

    let body = body.filter(|b| !b.trim().is_empty());

    let Some(body) = body else {
        // Canonical first (phase F, F2): filed into the book document's own tree, so
        // nothing else in it is rewritten. Git follows as the mirror.
        let canonical = {
            let (id, title) = (id.clone(), title.to_string());
            let (parent, color) = (parent_id.map(str::to_string), color.map(str::to_string));
            let (nid, ntitle, nparent, ncolor) = (id.clone(), title.clone(), parent.clone(), color.clone());
            super::edit_cutover_structure(
                state,
                book_id,
                move |s| {
                    if let Some(parent) = &parent
                        && !s.has_note(parent)
                    {
                        return Err(crate::native::NO_PARENT.to_string());
                    }
                    s.add_note(&id, &title, parent.as_deref(), color.as_deref());
                    Ok(Vec::new())
                },
                move |p| {
                    check_rule(rule, p)?;
                    crate::native::create_note(p, &nid, &ntitle, nparent.as_deref(), ncolor.as_deref(), None)
                },
            )
            .await
        };
        if let super::CanonicalWrite::Refused(e) = canonical {
            return Err(e);
        }
        if let super::CanonicalWrite::Failed(e) = canonical {
            return Err(e);
        }
        if let super::CanonicalWrite::Conflict(e) = canonical {
            eprintln!("[projects] note {id} not created: {e}");
            return Err(super::CONFLICT_ERROR.to_string());
        }
        let created = match state.live_git() {
            Some(git) => git.create_note(book_id, &id, title, parent_id, color, &now).await,
            None => Err(plotweb_git::error::GitStoreError::ReadOnly),
        };
        if canonical.is_legacy() {
            let n = created.map_err(|e| e.to_string())?;
            super::apply_cutover_structure(state, book_id, &[]).await;
            // A new note is lore — no span, no entity mark, no event parent, and an
            // empty body, so no edges either. Facets only ever arrive by a later edit.
            return Ok(git_note(book_id, n, &LinkIndex::new()));
        }
        // The note exists — the canonical document is the book — whether or not git
        // took it (a parent filed on a device has not reached git yet, say).
        let n = created.unwrap_or_else(|e| {
            if state.git_is_live() {
                eprintln!("[cutover] book:{book_id}: note {id} is canonical, git will catch up: {e}");
            }
            plotweb_git::note::NoteData {
                id: id.clone(),
                title: title.to_string(),
                content: String::new(),
                color: color.map(str::to_string),
                created_at: now.clone(),
                updated_at: now.clone(),
                span: None,
                relative: None,
                is_entity: false,
                event_parent: None,
                pinned: false,
            }
        });
        return Ok(git_note(book_id, n, &LinkIndex::new()));
    };

    // With a body, the body is stored (and projected) before the note is published into
    // the structure, which is how a syncing client learns the id — see above.
    //
    // While git is live it goes first: it is the store every read falls back to.
    if let Some(git) = state.live_git() {
        git.create_note(book_id, &id, title, parent_id, color, &now)
            .await
            .map_err(|e| e.to_string())?;
        git.update_note(
            book_id,
            &id,
            None,
            Some(body),
            None,
            plotweb_git::note::NoteFacetPatch::default(),
        )
        .await
        .map_err(|e| format!("note created, but its body could not be saved: {e}"))?;
    }
    // Then the canonical document, for a cut-over book. There is none yet, so this is
    // a fresh projection rather than an edit (see `sync::apply_body_content`). While git
    // is live a failure is logged there and git still holds the body, which the read
    // path falls back to — the same degradation every REST write accepts. Once git is
    // frozen (F6) this is the only copy, so a failure fails the create before the note
    // is published anywhere.
    let stored = super::apply_cutover_body(
        state,
        book_id,
        &format!("note:{id}"),
        "note",
        body,
        plotweb_crdt::BodyKind::Note,
    )
    .await;
    if !stored && !state.git_is_live() {
        return Err(format!("note {id}: its body could not be stored"));
    }
    // Only now publish the note into the book's structure, with its link index derived
    // from the body just written — as one edit to the canonical document.
    let canonical = {
        let (nid, title, body) = (id.clone(), title.to_string(), body.to_string());
        let (parent, color) = (parent_id.map(str::to_string), color.map(str::to_string));
        let (tid, ttitle, tbody, tparent, tcolor) =
            (nid.clone(), title.clone(), body.clone(), parent.clone(), color.clone());
        super::edit_cutover_structure(
            state,
            book_id,
            move |s| {
                s.add_note(&nid, &title, parent.as_deref(), color.as_deref());
                set_links(s, &nid, &body);
                Ok(Vec::new())
            },
            move |p| {
                check_rule(rule, p)?;
                crate::native::create_note(
                    p,
                    &tid,
                    &ttitle,
                    tparent.as_deref(),
                    tcolor.as_deref(),
                    Some(&tbody),
                )
            },
        )
        .await
    };
    // Refused (the agent rule under the lock, a parent that is not a note), failed or
    // in conflict: nothing names the body stored above, so it goes, with its owner
    // record (as a refused import's do). Git's copy, while git is live, is the F5
    // mirror's to reconcile.
    let refused = match &canonical {
        super::CanonicalWrite::Refused(e) => Some(e.clone()),
        super::CanonicalWrite::Failed(e) => Some(e.clone()),
        super::CanonicalWrite::Conflict(e) => {
            eprintln!("[projects] note {id} not created: {e}");
            Some(super::CONFLICT_ERROR.to_string())
        }
        _ => None,
    };
    if let Some(e) = refused {
        if stored {
            super::discard_body(state, book_id, &format!("note:{id}"), "[notes]").await;
        }
        return Err(e);
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure_with_note_body(state, book_id, &id, body).await;
    }

    get_note_inner(state, book_id, &id)
        .await?
        .ok_or_else(|| "note created, but could not be read back".to_string())
}

pub async fn update(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
    Json(req): Json<UpdateNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match update_note_inner(&state, &book_id, &note_id, req, None).await {
        Ok(receipt) => (StatusCode::OK, Json(serde_json::to_value(receipt).unwrap())),
        Err(e) if e == super::CONFLICT_ERROR => super::conflict_reply(),
        Err(e) => {
            eprintln!("Failed to update note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to save note" })),
            )
        }
    }
}

/// The shared half of `PUT /api/books/{id}/notes/{nid}` and the MCP `update_note` tool
/// (which never sends `content` — see there).
pub(crate) async fn update_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    req: UpdateNoteRequest,
    rule: Option<TreeRule>,
) -> Result<SaveReceipt, String> {
    // See `chapters::update`: for a cut-over book sync is the only writer of a body,
    // and only where the server can confirm the canonical document is one it can
    // actually read — otherwise nothing carries the edit at all. Title and colour are
    // structure, which REST still carries for every book.
    //
    // The body is the one the note's node names on a project-backed book (phase P,
    // P7a): a chapter cut to the notes keeps `chapter:X`, a chapter-local note may be
    // `node:x1`. Building `note:{id}` there would write the text into a document no node
    // names, and it would be lost. A node with no body gets `note:{id}`, named on the
    // node in the same structure change that takes this request (`native::update_note`).
    // Only a request carrying text resolves (and owner-checks) the body: a title, colour
    // or facets edit touches no body and answers exactly as it always has.
    let legacy_doc = format!("note:{note_id}");
    let doc_id = if req.content.is_none() {
        legacy_doc
    } else {
        match super::body_target(state, book_id, note_id, legacy_doc).await {
            Ok(super::BodyTarget::Doc(doc)) => doc,
            Ok(super::BodyTarget::NoBody) => format!("note:{note_id}"),
            Err(e) => {
                eprintln!("[notes] book:{book_id}: note {note_id} not saved: {e}");
                return Err(e);
            }
        }
    };
    let cut_over = state.cutover.is_cut_over(book_id);
    let sync_owns_body = cut_over && super::canonical_is_authoritative(state, book_id, &doc_id);
    let degraded = cut_over && !sync_owns_body && req.content.is_some() && state.git_is_live();

    let carries_content = req.content.is_some();
    let content = if sync_owns_body { None } else { req.content.clone() };

    // Facets are structure, like the title: REST carries them for every book, cut over
    // or not, and they go to git even when sync owns the body.
    let facets = plotweb_git::note::NoteFacetPatch {
        span: req.span.clone(),
        relative: req.relative.clone(),
        is_entity: req.is_entity,
        event_parent: req.event_parent.clone(),
        pinned: req.pinned,
    };
    let wrote_to_git = state.git_is_live()
        && (content.is_some() || req.title.is_some() || req.color.is_some() || !facets.is_empty());

    // Title, colour, facets and — when a body came with the request — the link index
    // derived from it are structure: canonical first (phase F, F2), as an edit to this
    // one note. The body is used for its links even when sync owns it, because git has
    // not seen this text yet and the canonical structure must not wait for it.
    let touches_structure =
        req.title.is_some() || req.color.is_some() || !facets.is_empty() || req.content.is_some();
    let canonical = if touches_structure {
        let nid = note_id.to_string();
        let (title, color, body, facets) =
            (req.title.clone(), req.color.clone(), req.content.clone(), facets.clone());
        let tid = nid.clone();
        let edit = crate::native::NoteEdit {
            title: title.clone(),
            color: color.clone(),
            facets: crate::native::facet_patch(facets.clone()),
            body: body.clone(),
        };
        super::edit_cutover_structure(
            state,
            book_id,
            move |s| {
                if !s.has_note(&nid) {
                    return Err(crate::native::NO_NOTE.to_string());
                }
                if let Some(title) = title {
                    s.note_titles.insert(nid.clone(), title);
                }
                if let Some(color) = color {
                    s.note_colors.insert(nid.clone(), color);
                }
                apply_facets(s, &nid, facets);
                if let Some(body) = body {
                    set_links(s, &nid, &body);
                }
                Ok(Vec::new())
            },
            move |p| {
                check_rule(rule, p)?;
                crate::native::update_note(p, &tid, edit)
            },
        )
        .await
    } else {
        super::CanonicalWrite::Legacy
    };
    if let super::CanonicalWrite::Refused(e) = canonical {
        return Err(e);
    }
    if let super::CanonicalWrite::Failed(e) = canonical {
        return Err(e);
    }
    if let super::CanonicalWrite::Conflict(e) = canonical {
        eprintln!("[projects] note {note_id} not saved: {e}");
        return Err(super::CONFLICT_ERROR.to_string());
    }
    let structure_is_canonical = matches!(canonical, super::CanonicalWrite::Applied);

    // For color, if it's present in the request we pass Some(value), otherwise None (don't update)
    let color = req.color.as_ref().map(|c| Some(c.as_str()));

    let mut wrote_to_git = wrote_to_git;
    let mirrored = match state.live_git() {
        Some(git) => {
            git.update_note(
                book_id,
                note_id,
                req.title.as_deref(),
                content.as_deref(),
                color,
                facets.clone(),
            )
            .await
        }
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        // Structure the canonical document has already taken is saved; git is the
        // mirror and will catch up. A body git was meant to hold is still a failure.
        if structure_is_canonical && content.is_none() {
            eprintln!("[cutover] book:{book_id}: note {note_id} is canonical, git will catch up: {e}");
            wrote_to_git = false;
        } else {
            return Err(e.to_string());
        }
    }

    // The canonical copy could not carry it: clear the claim, so the next write does
    // not stand down for a writer that cannot deliver.
    if degraded {
        let crdt_dir = state.crdt_dir.clone();
        let doc = doc_id.clone();
        if let Ok(Err(e)) =
            tokio::task::spawn_blocking(move || crate::sync::disown_canonical(&crdt_dir, &doc))
                .await
        {
            eprintln!("[cutover] {doc_id}: could not clear a stale sync claim: {e}");
        }
    }

    let applied_to_canonical = match content.as_deref() {
        Some(content) => {
            super::apply_cutover_body(
                state,
                book_id,
                &doc_id,
                "note",
                content,
                plotweb_crdt::BodyKind::Note,
            )
            .await
        }
        None => false,
    };
    // A note's title, colour and facets live in the book structure — and so, since the
    // notes revamp, does the link index derived from its body. So an autosave of the
    // body alone no longer skips the book read: the timeline is drawn from the structure
    // document, and stale `$ref` edges there would put a character in the wrong scene.
    //
    // The body is passed through rather than re-read, because when sync owns it git has
    // not seen this text yet and would yield the *previous* index.
    if !structure_is_canonical {
        match req.content.as_deref() {
            Some(content) => {
                super::apply_cutover_structure_with_note_body(state, book_id, note_id, content)
                    .await
            }
            None if req.title.is_some() || req.color.is_some() || !facets.is_empty() => {
                super::apply_cutover_structure(state, book_id, &[]).await
            }
            None => {}
        }
    }

    let mut receipt = SaveReceipt {
        git: wrote_to_git,
        canonical: applied_to_canonical,
        deferred_to_sync: sync_owns_body,
        warning: None,
    };
    receipt.warning = super::save_warning(degraded, carries_content, receipt.is_durable());
    Ok(receipt)
}

pub async fn delete(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path((book_id, note_id)): Path<(String, String)>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    // As with chapters: removal from the tree is the deletion (§D7), and stated rather
    // than inferred from absence. Git deletes the whole subtree, so the canonical edit
    // does too — including notes filed under this one on a device git has not seen.
    let canonical = {
        let (nid, tid) = (note_id.clone(), note_id.clone());
        super::edit_cutover_structure(
            &state,
            &book_id,
            move |s| Ok(s.remove_note_subtree(&nid)),
            move |p| crate::native::delete_note(p, &tid),
        )
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.delete_note(&book_id, &note_id).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to delete note: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to delete note" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: note {note_id} deleted canonically, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[note_id.clone()]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}

pub async fn move_note(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<MoveNoteRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    match move_note_inner(&state, &book_id, &req.note_id, req.new_parent_id.as_deref(), req.index, None)
        .await
    {
        Ok(()) => (StatusCode::OK, Json(json!({ "ok": true }))),
        Err(plotweb_git::error::GitStoreError::CircularReference) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "cannot move note into its own subtree" })),
        ),
        Err(plotweb_git::error::GitStoreError::Task(e)) if e == super::CONFLICT_ERROR => {
            super::conflict_reply()
        }
        Err(e) => {
            eprintln!("Failed to move note: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to move note" })),
            )
        }
    }
}

/// The shared half of `PUT /api/books/{id}/notes/move` and the MCP `update_note` tool.
pub async fn move_note_inner(
    state: &AppState,
    book_id: &str,
    note_id: &str,
    new_parent_id: Option<&str>,
    index: usize,
    rule: Option<TreeRule>,
) -> Result<(), plotweb_git::error::GitStoreError> {
    use plotweb_git::error::GitStoreError;
    let canonical = {
        let (nid, parent) = (note_id.to_string(), new_parent_id.map(str::to_string));
        let (tid, tparent) = (nid.clone(), parent.clone());
        super::edit_cutover_structure(
            state,
            book_id,
            move |s| {
                if let Some(parent) = &parent
                    && !s.has_note(parent)
                {
                    return Err(MOVE_NO_PARENT.to_string());
                }
                match s.move_note(&nid, parent.as_deref(), index) {
                    Ok(()) => Ok(Vec::new()),
                    Err(plotweb_crdt::MoveError::IntoOwnSubtree) => Err(MOVE_CIRCULAR.to_string()),
                    Err(plotweb_crdt::MoveError::NoSuchNote) => Err(MOVE_NO_NOTE.to_string()),
                }
            },
            move |p| {
                check_rule(rule, p)?;
                crate::native::move_note(p, &tid, tparent.as_deref(), index)
            },
        )
        .await
    };
    match &canonical {
        super::CanonicalWrite::Refused(e) if e.starts_with(RULE_REFUSED) => {
            return Err(GitStoreError::Task(e.clone()));
        }
        super::CanonicalWrite::Refused(e) if e == MOVE_CIRCULAR => {
            return Err(GitStoreError::CircularReference);
        }
        super::CanonicalWrite::Refused(e) if e == MOVE_NO_PARENT => {
            return Err(GitStoreError::NoteNotFound(new_parent_id.unwrap_or_default().to_string()));
        }
        super::CanonicalWrite::Refused(_) => {
            return Err(GitStoreError::NoteNotFound(note_id.to_string()));
        }
        super::CanonicalWrite::Failed(e) => {
            return Err(GitStoreError::Task(e.clone()));
        }
        super::CanonicalWrite::Conflict(e) => {
            eprintln!("[projects] note {note_id} not moved: {e}");
            return Err(GitStoreError::Task(super::CONFLICT_ERROR.to_string()));
        }
        _ => {}
    }

    let moved = match state.live_git() {
        Some(git) => git.move_note(book_id, note_id, new_parent_id, index).await,
        None => Ok(()),
    };
    if canonical.is_legacy() {
        moved?;
        super::apply_cutover_structure(state, book_id, &[]).await;
    } else if let Err(e) = moved {
        eprintln!("[cutover] book:{book_id}: note {note_id} moved canonically, git will catch up: {e}");
    }
    Ok(())
}

use crate::native::{MOVE_CIRCULAR, NO_NOTE as MOVE_NO_NOTE, NO_PARENT as MOVE_NO_PARENT};

/// Record `body`'s link index for one note, resolved against the structure's titles.
/// An empty index is stored as no entry, as a projection would.
fn set_links(s: &mut plotweb_crdt::BookStructure, note_id: &str, body: &str) {
    let links = extract_note_links_in(body, &s.link_index());
    if links.is_empty() {
        s.note_links.remove(note_id);
    } else {
        s.note_links.insert(note_id.to_string(), links);
    }
}

/// A facet patch, applied to the stored structure the way `plotweb_git` applies it to a
/// note file: absent leaves a facet alone, `null` clears it, a value sets it.
fn apply_facets(
    s: &mut plotweb_crdt::BookStructure,
    note_id: &str,
    facets: plotweb_git::note::NoteFacetPatch,
) {
    let id = note_id.to_string();
    match facets.span {
        Some(Some(span)) => {
            s.note_spans.insert(id.clone(), span);
        }
        Some(None) => {
            s.note_spans.remove(&id);
        }
        None => {}
    }
    match facets.relative {
        Some(Some(relative)) => {
            s.note_relatives.insert(id.clone(), relative);
        }
        Some(None) => {
            s.note_relatives.remove(&id);
        }
        None => {}
    }
    match facets.event_parent {
        Some(Some(parent)) => {
            s.note_event_parents.insert(id.clone(), parent);
        }
        Some(None) => {
            s.note_event_parents.remove(&id);
        }
        None => {}
    }
    if let Some(entity) = facets.is_entity {
        if entity {
            s.note_entities.insert(id.clone());
        } else {
            s.note_entities.remove(&id);
        }
    }
    if let Some(pinned) = facets.pinned {
        if pinned {
            s.note_pinned.insert(id);
        } else {
            s.note_pinned.remove(&id);
        }
    }
}

pub async fn update_tree(
    State(state): State<AppState>,
    AuthSession(user_id): AuthSession,
    Path(book_id): Path<String>,
    Json(req): Json<UpdateNoteTreeRequest>,
) -> impl IntoResponse {
    if !verify_book_ownership(&state, &book_id, &user_id).await {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "book not found" })),
        );
    }

    let tree = plotweb_git::note::NotesTreeJson {
        root_order: req.tree.root_order,
        children: req.tree.children,
        collapsed: req.tree.collapsed,
    };

    // Canonical first (phase F, F2). A tree from a client a sync behind can omit notes
    // another device has filed since; `replace_note_tree` keeps those where they were
    // rather than leaving them in the book but filed nowhere.
    let canonical = {
        let (tree, t2) = (tree.clone(), tree.clone());
        super::edit_cutover_structure(
            &state,
            &book_id,
            move |s| {
                s.replace_note_tree(tree.root_order, tree.children, tree.collapsed);
                Ok(Vec::new())
            },
            move |p| {
                crate::native::replace_note_tree(
                    p,
                    t2.root_order,
                    t2.children.into_iter().collect(),
                    t2.collapsed,
                )
            },
        )
        .await
    };
    if let Some(reply) = canonical.failed_reply() {
        return reply;
    }

    let mirrored = match state.live_git() {
        Some(git) => git.update_note_tree(&book_id, &tree).await,
        None => Ok(()),
    };
    if let Err(e) = mirrored {
        if canonical.is_legacy() {
            eprintln!("Failed to update note tree: {}", e);
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": "failed to save note tree" })),
            );
        }
        eprintln!("[cutover] book:{book_id}: note tree is canonical, git will catch up: {e}");
    }
    if canonical.is_legacy() {
        super::apply_cutover_structure(&state, &book_id, &[]).await;
    }

    (StatusCode::OK, Json(json!({ "ok": true })))
}
