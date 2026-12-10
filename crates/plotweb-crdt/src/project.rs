//! The `project:{id}` structure document (phase P, slice P1).
//!
//! **A library only, wired into nothing.** No route, sync path or UI reads or writes a
//! project document yet; P2 puts the server behind a flag, P3 teaches the client. The
//! tree logic itself is not here: it is [`plotweb_common::tree`], shared with the
//! client, and this module only stores its records in Automerge and reads them back.
//!
//! # Schema (v1)
//!
//! ```text
//! ROOT
//!   schema:      1
//!   meta:        Map { title, description, cover_ref?, created_at, calendar? (JSON str),
//!                      span_rule? (word), primary? (the manuscript a legacy reader sees) }
//!   manuscripts: Map<root node id, Map { levels (JSON array str), numbering (word),
//!                                        font_settings (JSON str) }>
//!   nodes:       Map<node id, Map {
//!     title, kind ("manuscript" | "node"), role?, numbered (bool), excluded (bool),
//!     body? (body document id), loc (Loc JSON — see below),
//!     color?, collapsed?, span? (JSON), relative? (JSON), entity?, pinned?,
//!     event_parent?, links? (JSON)
//!   }>
//! ```
//!
//! The project document has the **same id as its book**, and a migrated book's one
//! manuscript root has that id too.
//!
//! # `loc` is one value, and its conflicts are read in full
//!
//! A node's parent, position, stamp and previous placement are one JSON string
//! ([`Loc::to_json`]), so a parent and a position written by different devices can never
//! be combined into a placement nobody chose. Two devices moving the same node offline
//! leave two conflicting values behind, and Automerge's own pick between them follows
//! its internal op ids, not our stamps. The tree is replayed in **stamp** order, so the
//! value a node uses has to be the highest-stamped one: [`Project::records`] reads every
//! conflicting value (`get_all`) and takes [`Loc::latest`]. The other fields are plain
//! last-writer-wins registers; Automerge's winner for them is already the same on every
//! replica and nothing else depends on which one it is, so they are read normally.
//!
//! # Facets need no tombstones here
//!
//! The `book:` document stores a cleared facet as a tombstone because a client fills
//! absent keys from REST. Nothing seeds a project document from REST (P3 fetches the
//! canonical one), so here a cleared facet is simply absent.
//!
//! # Today's book, through the project: the legacy adapter
//!
//! While the primary manuscript is flat (a list of chapters, nothing nested, nothing
//! excluded), a project can stand in for today's book exactly: [`legacy_view`] reads it
//! back as a [`BookStructure`] and [`apply_legacy_edit`] turns an edit made on one into
//! tree operations. [`project_from_book`] builds the project in the first place.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use automerge::transaction::Transactable;
use automerge::{AutoCommit, ObjId, ObjType, ROOT, ReadDoc};

use plotweb_common::tree::{
    self, Facets, Kind, Loc, MANUSCRIPTS_ROOT, ManuscriptMeta, MoveRefusal, NOTES_ROOT, NodeId,
    NodeRecord, Numbering, PosKey, Prev, Role, Stamp, Tree,
};
use plotweb_common::{NoteLinks, RelativeTime, TimeSpan};

use crate::book::BookStructure;

/// The project document's schema version, stored at `ROOT.schema`.
pub const PROJECT_SCHEMA: u64 = 1;

/// The level stack a migrated book's manuscript gets: today every book is a flat list
/// of chapters.
pub const MIGRATED_LEVELS: &[&str] = &["Chapter"];

/// Project-wide metadata (`meta`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProjectMeta {
    pub title: String,
    pub description: String,
    pub cover_ref: Option<String>,
    pub created_at: String,
    /// Stored JSON, like `book:`'s, carried untouched.
    pub calendar_json: Option<String>,
    /// Stored word, like `book:`'s, carried untouched.
    pub span_rule: Option<String>,
    /// The manuscript [`legacy_view`] serves. Falls back to the first manuscript when
    /// unset or no longer a manuscript.
    pub primary: Option<NodeId>,
}

/// Why a project write refused. Nothing is written when one is returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectError {
    /// The bytes are not an Automerge document.
    Load(String),
    /// An Automerge operation failed (the write was rolled back).
    Automerge(String),
    NoSuchNode(NodeId),
    /// The id is empty, reserved (`~…`), or already a node.
    BadId(NodeId),
    IdInUse(NodeId),
    /// The placement is not allowed (see [`tree::validate_move`]); for a create, the
    /// parent is missing or the kind does not fit it.
    Move(MoveRefusal),
    /// [`Project::set_fields`] may not change a node's id, kind or loc.
    FixedField(&'static str),
}

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProjectError::Load(e) => write!(f, "project document did not load: {e}"),
            ProjectError::Automerge(e) => write!(f, "project write failed: {e}"),
            ProjectError::NoSuchNode(id) => write!(f, "no node {id}"),
            ProjectError::BadId(id) => write!(f, "{id:?} cannot be a node id"),
            ProjectError::IdInUse(id) => write!(f, "{id} is already a node"),
            ProjectError::Move(why) => write!(f, "{why}"),
            ProjectError::FixedField(field) => write!(f, "a node's {field} cannot be edited"),
        }
    }
}

impl std::error::Error for ProjectError {}

impl From<automerge::AutomergeError> for ProjectError {
    fn from(e: automerge::AutomergeError) -> Self {
        ProjectError::Automerge(e.to_string())
    }
}

/// A `project:` document.
pub struct Project {
    doc: AutoCommit,
}

impl Project {
    /// An empty project: metadata, no manuscripts, no nodes.
    pub fn new(meta: &ProjectMeta) -> Project {
        let mut project = Project {
            doc: AutoCommit::new(),
        };
        // Fresh maps on a fresh document cannot fail.
        let _ = project.doc.put(ROOT, "schema", PROJECT_SCHEMA);
        for (section, kind) in [
            ("meta", ObjType::Map),
            ("manuscripts", ObjType::Map),
            ("nodes", ObjType::Map),
        ] {
            let _ = project.doc.put_object(ROOT, section, kind);
        }
        let _ = project.set_meta(meta);
        project
    }

    /// Load a stored project document. The loaded copy writes as a new actor.
    pub fn load(bytes: &[u8]) -> Result<Project, ProjectError> {
        AutoCommit::load(bytes)
            .map(|doc| Project { doc })
            .map_err(|e| ProjectError::Load(e.to_string()))
    }

    pub fn save(&mut self) -> Vec<u8> {
        self.doc.save()
    }

    pub fn doc(&self) -> &AutoCommit {
        &self.doc
    }

    pub fn doc_mut(&mut self) -> &mut AutoCommit {
        &mut self.doc
    }

    /// Merge another replica's changes into this one.
    pub fn merge(&mut self, other: &mut Project) -> Result<(), ProjectError> {
        self.doc.merge(&mut other.doc)?;
        Ok(())
    }

    /// This replica's Automerge actor, hex — the actor in the stamps it writes.
    pub fn actor(&self) -> String {
        self.doc.get_actor().to_hex_string()
    }

    // ── Reading ──────────────────────────────────────────────────────────────

    pub fn meta(&self) -> ProjectMeta {
        let Some(meta) = get_obj(&self.doc, &ROOT, "meta") else {
            return ProjectMeta::default();
        };
        let s = |key: &str| get_str(&self.doc, &meta, key);
        ProjectMeta {
            title: s("title").unwrap_or_default(),
            description: s("description").unwrap_or_default(),
            cover_ref: s("cover_ref"),
            created_at: s("created_at").unwrap_or_default(),
            calendar_json: s("calendar"),
            span_rule: s("span_rule"),
            primary: s("primary").map(NodeId::from),
        }
    }

    /// Every manuscript's settings, by root id.
    pub fn manuscripts(&self) -> BTreeMap<NodeId, ManuscriptMeta> {
        let mut out = BTreeMap::new();
        let Some(all) = get_obj(&self.doc, &ROOT, "manuscripts") else {
            return out;
        };
        for key in self.doc.keys(&all) {
            let Some(obj) = get_obj(&self.doc, &all, &key) else {
                continue;
            };
            out.insert(NodeId::from(key), read_manuscript(&self.doc, &obj));
        }
        out
    }

    /// Every stored node, as the pure tree layer takes them. Order is irrelevant to
    /// [`tree::materialize`].
    pub fn records(&self) -> Vec<NodeRecord> {
        let Some(nodes) = get_obj(&self.doc, &ROOT, "nodes") else {
            return Vec::new();
        };
        self.doc
            .keys(&nodes)
            .filter_map(|key| {
                let obj = get_obj(&self.doc, &nodes, &key)?;
                Some(read_record(&self.doc, &key, &obj))
            })
            .collect()
    }

    /// The materialised tree.
    pub fn tree(&self) -> Tree {
        tree::materialize(self.records())
    }

    /// Every id the `nodes` map holds.
    pub fn node_ids(&self) -> BTreeSet<String> {
        get_obj(&self.doc, &ROOT, "nodes")
            .map(|nodes| self.doc.keys(&nodes).collect())
            .unwrap_or_default()
    }

    /// The highest stamp counter anywhere in the document, conflicting values included.
    fn max_counter(&self) -> u64 {
        let Some(nodes) = get_obj(&self.doc, &ROOT, "nodes") else {
            return 0;
        };
        self.doc
            .keys(&nodes)
            .filter_map(|key| get_obj(&self.doc, &nodes, &key))
            .flat_map(|obj| all_locs(&self.doc, &obj))
            .map(|loc| loc.stamp.counter)
            .max()
            .unwrap_or(0)
    }

    /// The stamp this replica's next placement write gets.
    pub fn next_stamp(&self) -> Stamp {
        Stamp {
            counter: self.max_counter() + 1,
            actor: self.actor(),
        }
    }

    // ── Writing ──────────────────────────────────────────────────────────────

    /// Write the metadata fields that differ.
    pub fn set_meta(&mut self, want: &ProjectMeta) -> Result<(), ProjectError> {
        let have = self.meta();
        let meta = ensure_obj(&mut self.doc, &ROOT, "meta", ObjType::Map)?;
        let d = &mut self.doc;
        put_str(d, &meta, "title", Some(&have.title), &want.title)?;
        put_str(
            d,
            &meta,
            "description",
            Some(&have.description),
            &want.description,
        )?;
        put_opt(
            d,
            &meta,
            "cover_ref",
            Some(have.cover_ref.as_deref()),
            want.cover_ref.as_deref(),
        )?;
        put_str(
            d,
            &meta,
            "created_at",
            Some(&have.created_at),
            &want.created_at,
        )?;
        put_opt(
            d,
            &meta,
            "calendar",
            Some(have.calendar_json.as_deref()),
            want.calendar_json.as_deref(),
        )?;
        put_opt(
            d,
            &meta,
            "span_rule",
            Some(have.span_rule.as_deref()),
            want.span_rule.as_deref(),
        )?;
        put_opt(
            d,
            &meta,
            "primary",
            Some(have.primary.as_ref().map(NodeId::as_str)),
            want.primary.as_ref().map(NodeId::as_str),
        )?;
        Ok(())
    }

    /// Write a manuscript's settings (the fields that differ).
    pub fn set_manuscript_meta(
        &mut self,
        id: &NodeId,
        want: &ManuscriptMeta,
    ) -> Result<(), ProjectError> {
        let all = ensure_obj(&mut self.doc, &ROOT, "manuscripts", ObjType::Map)?;
        let existing = get_obj(&self.doc, &all, id.as_str());
        let have = existing.as_ref().map(|obj| read_manuscript(&self.doc, obj));
        let obj = match existing {
            Some(obj) => obj,
            None => self.doc.put_object(&all, id.as_str(), ObjType::Map)?,
        };
        let levels = serde_json::to_string(&want.levels).unwrap_or_else(|_| "[]".into());
        if have.as_ref().map(|h| &h.levels) != Some(&want.levels) {
            self.doc.put(&obj, "levels", levels)?;
        }
        if have.as_ref().map(|h| h.numbering) != Some(want.numbering) {
            self.doc.put(&obj, "numbering", want.numbering.as_str())?;
        }
        if have.as_ref().map(|h| &h.font_settings_json) != Some(&want.font_settings_json) {
            self.doc
                .put(&obj, "font_settings", want.font_settings_json.as_str())?;
        }
        Ok(())
    }

    /// Create a node under `parent` at `pos`. Its `loc` is ignored and written fresh.
    /// A manuscript root must go under [`MANUSCRIPTS_ROOT`]; anything else under the
    /// notes root or an existing node.
    pub fn create_node(
        &mut self,
        mut record: NodeRecord,
        parent: &NodeId,
        pos: PosKey,
    ) -> Result<Loc, ProjectError> {
        self.check_new_id(&record.id)?;
        let placement_ok = match record.kind {
            Kind::Manuscript => parent.as_str() == MANUSCRIPTS_ROOT,
            Kind::Node => parent.as_str() == NOTES_ROOT || self.tree().contains(parent.as_str()),
        };
        if !placement_ok {
            return Err(ProjectError::Move(match record.kind {
                Kind::Manuscript => MoveRefusal::ManuscriptRootsDoNotMove,
                Kind::Node if parent.as_str() == MANUSCRIPTS_ROOT => MoveRefusal::NotAManuscript,
                Kind::Node => MoveRefusal::NoSuchParent,
            }));
        }
        let loc = Loc {
            parent: parent.clone(),
            pos,
            stamp: self.next_stamp(),
            prev: None,
        };
        record.loc = Some(loc.clone());
        self.write_new(&record)?;
        Ok(loc)
    }

    /// Create a node at `index` among `parent`'s children, re-keying neighbours only if
    /// a tie leaves no room.
    pub fn create_at(
        &mut self,
        record: NodeRecord,
        parent: &NodeId,
        index: usize,
    ) -> Result<(), ProjectError> {
        let plan = self.tree().plan_insert(parent.as_str(), index, &record.id);
        let own = plan
            .iter()
            .find(|(id, _)| *id == record.id)
            .map(|(_, k)| k.clone());
        let own = own.unwrap_or_else(PosKey::first);
        self.check_new_id(&record.id)?;
        self.create_node(record.clone(), parent, own)?;
        for (id, key) in plan.into_iter().filter(|(id, _)| *id != record.id) {
            self.move_node(&id, parent, key)?;
        }
        Ok(())
    }

    /// Create a manuscript root and its settings.
    pub fn create_manuscript(
        &mut self,
        id: &NodeId,
        title: &str,
        meta: &ManuscriptMeta,
        pos: PosKey,
    ) -> Result<(), ProjectError> {
        let mut record = NodeRecord::new(id.clone(), Kind::Manuscript);
        record.title = title.to_string();
        self.create_node(record, &NodeId::manuscripts_root(), pos)?;
        self.set_manuscript_meta(id, meta)
    }

    /// Move a node: a new loc with a fresh stamp, `prev` = where it is now. Refuses a
    /// cycle (or any move [`tree::validate_move`] refuses) before writing.
    pub fn move_node(
        &mut self,
        id: &NodeId,
        new_parent: &NodeId,
        pos: PosKey,
    ) -> Result<Loc, ProjectError> {
        let tree = self.tree();
        tree::validate_move(&tree, id.as_str(), new_parent.as_str()).map_err(ProjectError::Move)?;
        let placed = tree
            .get(id.as_str())
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        let loc = Loc {
            parent: new_parent.clone(),
            pos,
            stamp: self.next_stamp(),
            prev: placed.pos.clone().map(|pos| Prev {
                parent: placed.parent.clone(),
                pos,
            }),
        };
        let obj = self
            .node_obj(id)
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        self.doc.put(&obj, "loc", loc.to_json())?;
        Ok(loc)
    }

    /// Move a node to `index` among `new_parent`'s children (counted without it).
    pub fn move_to(
        &mut self,
        id: &NodeId,
        new_parent: &NodeId,
        index: usize,
    ) -> Result<(), ProjectError> {
        let tree = self.tree();
        tree::validate_move(&tree, id.as_str(), new_parent.as_str()).map_err(ProjectError::Move)?;
        let plan = tree.plan_insert(new_parent.as_str(), index, id);
        // The moving node first, then any neighbour a tie forced to re-key.
        let (own, others): (Vec<_>, Vec<_>) = plan.into_iter().partition(|(n, _)| n == id);
        for (node, key) in own.into_iter().chain(others) {
            self.move_node(&node, new_parent, key)?;
        }
        Ok(())
    }

    /// Edit a node's fields; only what changed is written. The id, kind and loc are
    /// not fields — moving is [`Project::move_node`].
    pub fn set_fields(
        &mut self,
        id: &NodeId,
        edit: impl FnOnce(&mut NodeRecord),
    ) -> Result<(), ProjectError> {
        let obj = self
            .node_obj(id)
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        let have = read_record(&self.doc, id.as_str(), &obj);
        let mut want = have.clone();
        edit(&mut want);
        if want.id != have.id {
            return Err(ProjectError::FixedField("id"));
        }
        if want.kind != have.kind {
            return Err(ProjectError::FixedField("kind"));
        }
        if want.loc != have.loc {
            return Err(ProjectError::FixedField("loc"));
        }
        write_fields(&mut self.doc, &obj, Some(&have), &want)
    }

    /// Delete one node. Anything filed under it becomes an orphan (recovered to the
    /// notes root by the tree) — use [`Project::delete_subtree`] to take it all.
    pub fn delete_node(&mut self, id: &NodeId) -> Result<(), ProjectError> {
        let nodes = get_obj(&self.doc, &ROOT, "nodes")
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        if get_obj(&self.doc, &nodes, id.as_str()).is_none() {
            return Err(ProjectError::NoSuchNode(id.clone()));
        }
        self.doc.delete(&nodes, id.as_str())?;
        if let Some(all) = get_obj(&self.doc, &ROOT, "manuscripts")
            && get_obj(&self.doc, &all, id.as_str()).is_some()
        {
            self.doc.delete(&all, id.as_str())?;
        }
        Ok(())
    }

    /// Delete a node and everything under it (as the tree shows it now). Returns the ids
    /// deleted.
    pub fn delete_subtree(&mut self, id: &NodeId) -> Result<Vec<NodeId>, ProjectError> {
        let gone = self.tree().subtree(id.as_str());
        if gone.is_empty() {
            return Err(ProjectError::NoSuchNode(id.clone()));
        }
        for node in &gone {
            self.delete_node(node)?;
        }
        Ok(gone)
    }

    fn node_obj(&self, id: &NodeId) -> Option<ObjId> {
        let nodes = get_obj(&self.doc, &ROOT, "nodes")?;
        get_obj(&self.doc, &nodes, id.as_str())
    }

    fn check_new_id(&self, id: &NodeId) -> Result<(), ProjectError> {
        if !id.is_node_id() {
            return Err(ProjectError::BadId(id.clone()));
        }
        if self.node_obj(id).is_some() {
            return Err(ProjectError::IdInUse(id.clone()));
        }
        Ok(())
    }

    /// Write a brand-new node object with every field of `record`, loc included.
    fn write_new(&mut self, record: &NodeRecord) -> Result<(), ProjectError> {
        let nodes = ensure_obj(&mut self.doc, &ROOT, "nodes", ObjType::Map)?;
        let obj = self
            .doc
            .put_object(&nodes, record.id.as_str(), ObjType::Map)?;
        write_fields(&mut self.doc, &obj, None, record)?;
        if let Some(loc) = &record.loc {
            self.doc.put(&obj, "loc", loc.to_json())?;
        }
        Ok(())
    }

    /// Run `f` as one all-or-nothing write: on error, everything it wrote is discarded.
    fn atomically<T>(
        &mut self,
        f: impl FnOnce(&mut Project) -> Result<T, ProjectError>,
    ) -> Result<T, ProjectError> {
        self.doc.commit();
        match f(self) {
            Ok(v) => {
                self.doc.commit();
                Ok(v)
            }
            Err(e) => {
                self.doc.rollback();
                Err(e)
            }
        }
    }
}

// ── Record ⇄ Automerge ───────────────────────────────────────────────────────

fn read_manuscript(doc: &AutoCommit, obj: &ObjId) -> ManuscriptMeta {
    ManuscriptMeta {
        levels: get_str(doc, obj, "levels")
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default(),
        numbering: get_str(doc, obj, "numbering")
            .map(|w| Numbering::parse(&w))
            .unwrap_or_default(),
        font_settings_json: get_str(doc, obj, "font_settings").unwrap_or_default(),
    }
}

/// Every readable loc value at `obj.loc`, conflicts included.
fn all_locs(doc: &AutoCommit, obj: &ObjId) -> Vec<Loc> {
    doc.get_all(obj, "loc")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(v, _)| v.to_str().and_then(Loc::from_json))
        .collect()
}

fn read_record(doc: &AutoCommit, id: &str, obj: &ObjId) -> NodeRecord {
    let s = |key: &str| get_str(doc, obj, key);
    let b = |key: &str| get_bool(doc, obj, key);
    NodeRecord {
        id: NodeId::from(id),
        title: s("title").unwrap_or_default(),
        kind: s("kind").map(|k| Kind::parse(&k)).unwrap_or_default(),
        role: s("role").map(Role),
        numbered: b("numbered").unwrap_or(true),
        excluded: b("excluded").unwrap_or(false),
        body: s("body"),
        facets: Facets {
            color: s("color"),
            collapsed: b("collapsed").unwrap_or(false),
            // A value this build cannot parse reads as absent, never as a default
            // (an unreadable span must not become a date) — and since writes touch only
            // what changed, it stays in the document untouched.
            span: s("span").and_then(|j| serde_json::from_str::<TimeSpan>(&j).ok()),
            relative: s("relative").and_then(|j| serde_json::from_str::<RelativeTime>(&j).ok()),
            entity: b("entity").unwrap_or(false),
            pinned: b("pinned").unwrap_or(false),
            event_parent: s("event_parent"),
            links: s("links").and_then(|j| serde_json::from_str::<NoteLinks>(&j).ok()),
        },
        loc: Loc::latest(all_locs(doc, obj)),
    }
}

/// Write the fields of `want` that differ from `have` (`None`: a new node, so write
/// everything that is set). `id`, `kind` and `loc` are handled by the callers; `kind`
/// is written here only for a new node.
fn write_fields(
    doc: &mut AutoCommit,
    obj: &ObjId,
    have: Option<&NodeRecord>,
    want: &NodeRecord,
) -> Result<(), ProjectError> {
    put_str(doc, obj, "title", have.map(|h| &h.title), &want.title)?;
    if have.is_none() {
        doc.put(obj, "kind", want.kind.as_str())?;
    }
    let role = |r: &NodeRecord| r.role.as_ref().map(|r| r.0.clone());
    put_opt(
        doc,
        obj,
        "role",
        have.map(role).as_ref().map(|r| r.as_deref()),
        role(want).as_deref(),
    )?;
    put_bool(
        doc,
        obj,
        "numbered",
        have.map(|h| h.numbered),
        want.numbered,
        true,
    )?;
    put_bool(
        doc,
        obj,
        "excluded",
        have.map(|h| h.excluded),
        want.excluded,
        true,
    )?;
    put_opt(
        doc,
        obj,
        "body",
        have.map(|h| h.body.as_deref()),
        want.body.as_deref(),
    )?;

    let (hf, wf) = (have.map(|h| &h.facets), &want.facets);
    put_opt(
        doc,
        obj,
        "color",
        hf.map(|f| f.color.as_deref()),
        wf.color.as_deref(),
    )?;
    put_bool(
        doc,
        obj,
        "collapsed",
        hf.map(|f| f.collapsed),
        wf.collapsed,
        false,
    )?;
    put_bool(doc, obj, "entity", hf.map(|f| f.entity), wf.entity, false)?;
    put_bool(doc, obj, "pinned", hf.map(|f| f.pinned), wf.pinned, false)?;
    put_opt(
        doc,
        obj,
        "event_parent",
        hf.map(|f| f.event_parent.as_deref()),
        wf.event_parent.as_deref(),
    )?;
    // Whole-value JSON facets: compared as values, so an unchanged one is never
    // re-serialised (and an unparseable stored one, read as absent, is never touched
    // unless the edit sets it).
    if hf.map(|f| &f.span) != Some(&wf.span) {
        put_json(doc, obj, "span", have.is_some(), wf.span.as_ref())?;
    }
    if hf.map(|f| &f.relative) != Some(&wf.relative) {
        put_json(doc, obj, "relative", have.is_some(), wf.relative.as_ref())?;
    }
    if hf.map(|f| &f.links) != Some(&wf.links) {
        put_json(doc, obj, "links", have.is_some(), wf.links.as_ref())?;
    }
    Ok(())
}

fn put_json<T: serde::Serialize>(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    existing: bool,
    value: Option<&T>,
) -> Result<(), ProjectError> {
    match value.and_then(|v| serde_json::to_string(v).ok()) {
        Some(json) => doc.put(obj, key, json)?,
        None if existing && doc.get(obj, key)?.is_some() => doc.delete(obj, key)?,
        None => {}
    }
    Ok(())
}

fn put_str(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    have: Option<&String>,
    want: &str,
) -> Result<(), ProjectError> {
    if have.map(String::as_str) != Some(want) {
        doc.put(obj, key, want)?;
    }
    Ok(())
}

/// `have`: `None` for a new object, else the current value. `None` wanted deletes.
fn put_opt(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    have: Option<Option<&str>>,
    want: Option<&str>,
) -> Result<(), ProjectError> {
    if have == Some(want) {
        return Ok(());
    }
    match want {
        Some(v) => doc.put(obj, key, v)?,
        None if doc.get(obj, key)?.is_some() => doc.delete(obj, key)?,
        None => {}
    }
    Ok(())
}

/// A bool; on a new object it is written when `always` or when true.
fn put_bool(
    doc: &mut AutoCommit,
    obj: &ObjId,
    key: &str,
    have: Option<bool>,
    want: bool,
    always: bool,
) -> Result<(), ProjectError> {
    match have {
        Some(h) if h == want => {}
        None if !always && !want => {}
        _ => doc.put(obj, key, want)?,
    }
    Ok(())
}

fn get_obj(doc: &AutoCommit, parent: &ObjId, prop: &str) -> Option<ObjId> {
    match doc.get(parent, prop) {
        Ok(Some((v, id))) if v.is_object() => Some(id),
        _ => None,
    }
}

fn get_str(doc: &AutoCommit, obj: &ObjId, prop: &str) -> Option<String> {
    doc.get(obj, prop)
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_str().map(str::to_string))
}

fn get_bool(doc: &AutoCommit, obj: &ObjId, prop: &str) -> Option<bool> {
    doc.get(obj, prop)
        .ok()
        .flatten()
        .and_then(|(v, _)| v.to_bool())
}

fn ensure_obj(
    doc: &mut AutoCommit,
    parent: &ObjId,
    prop: &str,
    kind: ObjType,
) -> Result<ObjId, ProjectError> {
    match get_obj(doc, parent, prop) {
        Some(id) => Ok(id),
        None => Ok(doc.put_object(parent, prop, kind)?),
    }
}

// ── Today's book ⇄ the project ───────────────────────────────────────────────

/// Something about a [`BookStructure`] that a tree cannot hold exactly.
///
/// [`structural`](LegacyAnomaly::is_structural) ones would change what a reader sees, so
/// [`project_from_book`] and [`apply_legacy_edit`] refuse them. The rest are entries no
/// reader can see (a colour for a note that does not exist, say); they are dropped and
/// reported.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LegacyAnomaly {
    /// An id that is empty or begins with `~` (reserved for the tree's virtual roots).
    BadId(String),
    /// A chapter listed twice.
    DuplicateChapter(String),
    /// An id that is both a chapter and a note.
    ChapterIsAlsoNote(String),
    /// A chapter or note with the manuscript root's (the book's) id.
    ClashesWithManuscript(String),
    /// Filed in the notes tree, but not a note.
    GhostNote(String),
    /// A note filed nowhere reachable from the root (or only inside a loop).
    UnfiledNote(String),
    /// A note filed in more than one place.
    FiledTwice(String),
    /// A child list under something that is not a note.
    ParentNotANote(String),
    /// Harmless: a facet, colour or collapse mark for an id that is not a note.
    StrayMetadata { field: &'static str, id: String },
    /// Harmless: an empty child list (a read never produces one).
    EmptyChildList(String),
}

impl LegacyAnomaly {
    pub fn is_structural(&self) -> bool {
        !matches!(
            self,
            LegacyAnomaly::StrayMetadata { .. } | LegacyAnomaly::EmptyChildList(_)
        )
    }
}

impl fmt::Display for LegacyAnomaly {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LegacyAnomaly::BadId(id) => write!(f, "{id:?} is not a usable id"),
            LegacyAnomaly::DuplicateChapter(id) => write!(f, "chapter {id} is listed twice"),
            LegacyAnomaly::ChapterIsAlsoNote(id) => write!(f, "{id} is both a chapter and a note"),
            LegacyAnomaly::ClashesWithManuscript(id) => {
                write!(f, "{id} is the manuscript's own id")
            }
            LegacyAnomaly::GhostNote(id) => {
                write!(f, "{id} is filed in the notes tree but is not a note")
            }
            LegacyAnomaly::UnfiledNote(id) => {
                write!(f, "note {id} is not reachable in the notes tree")
            }
            LegacyAnomaly::FiledTwice(id) => write!(f, "note {id} is filed more than once"),
            LegacyAnomaly::ParentNotANote(id) => write!(f, "{id} has children but is not a note"),
            LegacyAnomaly::StrayMetadata { field, id } => {
                write!(f, "{field} entry for {id}, which is not a note")
            }
            LegacyAnomaly::EmptyChildList(id) => write!(f, "{id} has an empty child list"),
        }
    }
}

/// Everything about `book` a project cannot hold exactly, given the manuscript root's
/// id. Empty for every book today's code writes in the normal course of things.
pub fn legacy_anomalies(book: &BookStructure, manuscript_id: &str) -> Vec<LegacyAnomaly> {
    let mut out: BTreeSet<LegacyAnomaly> = BTreeSet::new();
    let notes: BTreeSet<&str> = book.note_titles.keys().map(String::as_str).collect();
    let bad = |id: &str| !NodeId::from(id).is_node_id();

    let mut filed: BTreeMap<&str, usize> = BTreeMap::new();
    for id in book
        .root_order
        .iter()
        .chain(book.children.values().flatten())
    {
        *filed.entry(id.as_str()).or_default() += 1;
    }

    let mut chapters: BTreeSet<&str> = BTreeSet::new();
    for (id, _) in &book.chapters {
        if bad(id) {
            out.insert(LegacyAnomaly::BadId(id.clone()));
        }
        if !chapters.insert(id.as_str()) {
            out.insert(LegacyAnomaly::DuplicateChapter(id.clone()));
        }
        if id == manuscript_id {
            out.insert(LegacyAnomaly::ClashesWithManuscript(id.clone()));
        }
        if notes.contains(id.as_str()) || filed.contains_key(id.as_str()) {
            out.insert(LegacyAnomaly::ChapterIsAlsoNote(id.clone()));
        }
    }
    for id in &notes {
        if bad(id) {
            out.insert(LegacyAnomaly::BadId(id.to_string()));
        }
        if *id == manuscript_id {
            out.insert(LegacyAnomaly::ClashesWithManuscript(id.to_string()));
        }
    }
    for (id, count) in &filed {
        if !notes.contains(id) {
            out.insert(LegacyAnomaly::GhostNote(id.to_string()));
        } else if *count > 1 {
            out.insert(LegacyAnomaly::FiledTwice(id.to_string()));
        }
    }
    for (parent, kids) in &book.children {
        if !notes.contains(parent.as_str()) {
            out.insert(LegacyAnomaly::ParentNotANote(parent.clone()));
        } else if kids.is_empty() {
            out.insert(LegacyAnomaly::EmptyChildList(parent.clone()));
        }
    }
    // Reachability from the root.
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = book.root_order.iter().map(String::as_str).collect();
    while let Some(at) = stack.pop() {
        if !reached.insert(at) {
            continue;
        }
        stack.extend(
            book.children
                .get(at)
                .into_iter()
                .flatten()
                .map(String::as_str),
        );
    }
    for id in &notes {
        if !reached.contains(id) {
            out.insert(LegacyAnomaly::UnfiledNote(id.to_string()));
        }
    }

    let mut stray = |field: &'static str, ids: &mut dyn Iterator<Item = &String>| {
        for id in ids {
            if !notes.contains(id.as_str()) {
                out.insert(LegacyAnomaly::StrayMetadata {
                    field,
                    id: id.clone(),
                });
            }
        }
    };
    stray("collapsed", &mut book.collapsed.iter());
    stray("colors", &mut book.note_colors.keys());
    stray("spans", &mut book.note_spans.keys());
    stray("relatives", &mut book.note_relatives.keys());
    stray("entities", &mut book.note_entities.iter());
    stray("pinned", &mut book.note_pinned.iter());
    stray("event_parents", &mut book.note_event_parents.keys());
    stray("links", &mut book.note_links.keys());

    out.into_iter().collect()
}

/// Why a book could not become a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationRefusal {
    /// The structural anomalies; see [`legacy_anomalies`].
    pub anomalies: Vec<LegacyAnomaly>,
}

impl fmt::Display for MigrationRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reasons: Vec<String> = self.anomalies.iter().map(ToString::to_string).collect();
        write!(
            f,
            "book cannot become a project losslessly: {}",
            reasons.join("; ")
        )
    }
}

impl std::error::Error for MigrationRefusal {}

fn facets_of(book: &BookStructure, id: &str) -> Facets {
    Facets {
        color: book.note_colors.get(id).cloned(),
        collapsed: book.collapsed.contains(id),
        span: book.note_spans.get(id).cloned(),
        relative: book.note_relatives.get(id).cloned(),
        entity: book.note_entities.contains(id),
        pinned: book.note_pinned.contains(id),
        event_parent: book.note_event_parents.get(id).cloned(),
        links: book.note_links.get(id).cloned(),
    }
}

fn chapter_record(id: &str, title: &str, levels: &[String]) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Node);
    r.title = title.to_string();
    r.role = tree::default_role(levels, 1);
    r.body = Some(format!("chapter:{id}"));
    r
}

fn note_record(book: &BookStructure, id: &str) -> NodeRecord {
    let mut r = NodeRecord::new(id, Kind::Node);
    r.title = book.note_titles.get(id).cloned().unwrap_or_default();
    r.body = Some(format!("note:{id}"));
    r.facets = facets_of(book, id);
    r
}

/// Build the `project:{book_id}` document for a book (P1: built, never stored).
///
/// - Project `meta` takes the book's title, description, cover, creation time, calendar
///   and span rule; `meta.primary` names the one manuscript.
/// - One manuscript root with the **book's id**, titled like the book, with level stack
///   [`MIGRATED_LEVELS`], continuous numbering and the book's font settings.
/// - Each chapter becomes a node under it, in order: same id, role "Chapter", body
///   `chapter:{id}`.
/// - The notes tree goes under the notes root as it is, order, nesting, collapse, colours
///   and facets included; body `note:{id}`.
///
/// Every loc is written with stamp counter 1: a migrated tree has no history to replay.
///
/// Lossless for every well-formed book: `legacy_view(&project_from_book(id, b)?.0) == b`.
/// A book with a structural anomaly is refused; harmless ones (entries no reader can see)
/// are dropped and returned beside the project.
pub fn project_from_book(
    book_id: &str,
    book: &BookStructure,
) -> Result<(Project, Vec<LegacyAnomaly>), MigrationRefusal> {
    let anomalies = legacy_anomalies(book, book_id);
    let (structural, dropped): (Vec<_>, Vec<_>) = anomalies
        .into_iter()
        .partition(LegacyAnomaly::is_structural);
    let manuscript_id = NodeId::from(book_id);
    if !manuscript_id.is_node_id() {
        return Err(MigrationRefusal {
            anomalies: vec![LegacyAnomaly::BadId(book_id.to_string())],
        });
    }
    if !structural.is_empty() {
        return Err(MigrationRefusal {
            anomalies: structural,
        });
    }

    let mut project = Project::new(&ProjectMeta {
        title: book.title.clone(),
        description: book.description.clone(),
        cover_ref: book.cover_ref.clone(),
        created_at: book.created_at.clone(),
        calendar_json: book.calendar_json.clone(),
        span_rule: book.span_rule.clone(),
        primary: Some(manuscript_id.clone()),
    });
    let levels: Vec<String> = MIGRATED_LEVELS.iter().map(|s| s.to_string()).collect();
    let stamp = Stamp {
        counter: 1,
        actor: project.actor(),
    };
    let placed = |parent: &NodeId, pos: PosKey| Loc {
        parent: parent.clone(),
        pos,
        stamp: stamp.clone(),
        prev: None,
    };

    let mut records: Vec<NodeRecord> = Vec::new();
    let mut root = NodeRecord::new(manuscript_id.clone(), Kind::Manuscript);
    root.title = book.title.clone();
    root.loc = Some(placed(&NodeId::manuscripts_root(), PosKey::first()));
    records.push(root);

    let keys = tree::keys_between(None, None, book.chapters.len());
    for ((id, title), key) in book.chapters.iter().zip(keys) {
        let mut r = chapter_record(id, title, &levels);
        r.loc = Some(placed(&manuscript_id, key));
        records.push(r);
    }

    let mut lists: Vec<(NodeId, &Vec<String>)> = vec![(NodeId::notes_root(), &book.root_order)];
    lists.extend(
        book.children
            .iter()
            .map(|(p, kids)| (NodeId::from(p.as_str()), kids)),
    );
    for (parent, kids) in lists {
        let keys = tree::keys_between(None, None, kids.len());
        for (id, key) in kids.iter().zip(keys) {
            let mut r = note_record(book, id);
            r.loc = Some(placed(&parent, key));
            records.push(r);
        }
    }

    // Writing into a fresh document cannot fail; a failure here would be a bug, and
    // is reported as one rather than as a half-built project.
    let written = project.atomically(|p| {
        p.set_manuscript_meta(
            &manuscript_id,
            &ManuscriptMeta {
                levels: levels.clone(),
                numbering: Numbering::Continuous,
                font_settings_json: book.font_settings_json.clone(),
            },
        )?;
        for r in &records {
            p.write_new(r)?;
        }
        Ok(())
    });
    if let Err(e) = written {
        return Err(MigrationRefusal {
            anomalies: vec![LegacyAnomaly::BadId(format!("write failed: {e}"))],
        });
    }
    Ok((project, dropped))
}

/// The manuscript a legacy reader sees: `meta.primary` if it is still a manuscript, else
/// the first one.
pub fn primary_manuscript(meta: &ProjectMeta, tree: &Tree) -> Option<NodeId> {
    meta.primary
        .as_ref()
        .filter(|id| {
            tree.record(id.as_str())
                .is_some_and(|r| r.kind == Kind::Manuscript)
        })
        .cloned()
        .or_else(|| tree.manuscripts().first().cloned())
}

/// The project as today's code sees a book: the primary manuscript's chapters (its
/// direct children, in order) and the notes tree, with the book-level metadata.
///
/// Exact while [`check_legacy`] passes. When it does not, this is still a best effort —
/// deeper nodes and other manuscripts are simply not in it — and the adapter refuses to
/// write through it.
pub fn legacy_view(project: &Project) -> BookStructure {
    let meta = project.meta();
    let tree = project.tree();
    let primary = primary_manuscript(&meta, &tree);
    let font_settings_json = primary
        .as_ref()
        .and_then(|m| project.manuscripts().remove(m))
        .map(|m| m.font_settings_json)
        .unwrap_or_default();
    let chapters = primary
        .as_ref()
        .map(|m| {
            tree.children(m.as_str())
                .iter()
                .map(|c| {
                    (
                        c.0.clone(),
                        tree.record(c.as_str())
                            .map(|r| r.title.clone())
                            .unwrap_or_default(),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    let mut book = BookStructure {
        title: meta.title,
        description: meta.description,
        font_settings_json,
        cover_ref: meta.cover_ref,
        created_at: meta.created_at,
        calendar_json: meta.calendar_json,
        span_rule: meta.span_rule,
        chapters,
        root_order: tree.top_notes().iter().map(|n| n.0.clone()).collect(),
        ..Default::default()
    };
    let notes: Vec<NodeId> = tree
        .top_notes()
        .iter()
        .flat_map(|n| tree.subtree(n.as_str()))
        .collect();
    for id in notes {
        let Some(r) = tree.record(id.as_str()) else {
            continue;
        };
        let key = id.0.clone();
        book.note_titles.insert(key.clone(), r.title.clone());
        let kids = tree.children(id.as_str());
        if !kids.is_empty() {
            book.children
                .insert(key.clone(), kids.iter().map(|k| k.0.clone()).collect());
        }
        let f = &r.facets;
        if f.collapsed {
            book.collapsed.insert(key.clone());
        }
        if let Some(c) = &f.color {
            book.note_colors.insert(key.clone(), c.clone());
        }
        if let Some(s) = &f.span {
            book.note_spans.insert(key.clone(), s.clone());
        }
        if let Some(rel) = &f.relative {
            book.note_relatives.insert(key.clone(), rel.clone());
        }
        if f.entity {
            book.note_entities.insert(key.clone());
        }
        if f.pinned {
            book.note_pinned.insert(key.clone());
        }
        if let Some(p) = &f.event_parent {
            book.note_event_parents.insert(key.clone(), p.clone());
        }
        if let Some(l) = &f.links {
            book.note_links.insert(key, l.clone());
        }
    }
    book
}

/// Why [`apply_legacy_edit`] refused. Nothing is written when it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegacyRefusal {
    /// The project has no manuscript for chapters to live in.
    NoManuscript,
    /// The primary manuscript (or the notes tree) holds something a flat book cannot
    /// express; the reason says what.
    NotFlat(String),
    /// `before` is not the project's current legacy view, so the edit was computed
    /// against something else.
    Stale,
    /// `after` is not a shape today's code produces.
    Malformed(Vec<LegacyAnomaly>),
    /// A new chapter or note reuses the id of a node the legacy view does not show.
    IdInUse(String),
    /// An id that turns from a chapter into a note or back.
    ChangesKind(String),
    /// The write itself failed and was rolled back.
    Write(String),
}

impl fmt::Display for LegacyRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LegacyRefusal::NoManuscript => write!(f, "the project has no manuscript"),
            LegacyRefusal::NotFlat(why) => {
                write!(f, "the manuscript is not a flat chapter list: {why}")
            }
            LegacyRefusal::Stale => {
                write!(f, "the edit was made against a stale view of the project")
            }
            LegacyRefusal::Malformed(a) => {
                let reasons: Vec<String> = a.iter().map(ToString::to_string).collect();
                write!(f, "the edited book is malformed: {}", reasons.join("; "))
            }
            LegacyRefusal::IdInUse(id) => write!(f, "{id} is already a node of this project"),
            LegacyRefusal::ChangesKind(id) => {
                write!(f, "{id} cannot change between chapter and note")
            }
            LegacyRefusal::Write(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LegacyRefusal {}

/// Whether the project can be read and written as today's book: there is a primary
/// manuscript, every node in it is a direct child that is neither excluded nor carrying
/// a body other than its own `chapter:{id}`, and every node in the notes tree carries
/// `note:{id}`. (Legacy readers derive a body's id from the chapter/note list it is in,
/// so a node whose body name disagrees cannot be shown to them.)
pub fn check_legacy(project: &Project) -> Result<(), LegacyRefusal> {
    let tree = project.tree();
    check_legacy_tree(&project.meta(), &tree).map(|_| ())
}

fn check_legacy_tree(meta: &ProjectMeta, tree: &Tree) -> Result<NodeId, LegacyRefusal> {
    let primary = primary_manuscript(meta, tree).ok_or(LegacyRefusal::NoManuscript)?;
    for chapter in tree.children(primary.as_str()) {
        let Some(r) = tree.record(chapter.as_str()) else {
            continue;
        };
        if !tree.children(chapter.as_str()).is_empty() {
            return Err(LegacyRefusal::NotFlat(format!("{chapter} has children")));
        }
        if r.excluded {
            return Err(LegacyRefusal::NotFlat(format!("{chapter} is excluded")));
        }
        if r.body.as_deref() != Some(format!("chapter:{chapter}").as_str()) {
            return Err(LegacyRefusal::NotFlat(format!(
                "{chapter}'s body is {:?}",
                r.body
            )));
        }
    }
    for top in tree.top_notes() {
        for id in tree.subtree(top.as_str()) {
            let body = tree.record(id.as_str()).and_then(|r| r.body.clone());
            if body.as_deref() != Some(format!("note:{id}").as_str()) {
                return Err(LegacyRefusal::NotFlat(format!(
                    "note {id}'s body is {body:?}"
                )));
            }
        }
    }
    Ok(primary)
}

/// Record an edit made to today's book shape into the project, as tree operations.
///
/// `before` must be the project's current [`legacy_view`] (computed in the same lock,
/// say) and `after` that view with the edit applied — chapters added, removed, renamed
/// or reordered; notes created, moved, re-filed, updated or deleted; facets and
/// metadata changed. Each difference becomes the matching tree operation: an added
/// chapter or note is a created node, a removed one a deleted node, a reorder or a
/// re-filing a new `loc` for exactly the nodes that moved (with `prev` set, and stamps
/// issued parents-first so the moves replay as written), a change of title, facet or
/// metadata a field write.
///
/// `after` is taken literally: a chapter or note absent from it is deleted. A caller
/// that cannot tell "deleted" from "not heard of yet" must put the latter back first
/// (as `book.rs`'s `keeping_unmirrored` does for `book:`).
///
/// Valid **only while the primary manuscript is flat** ([`check_legacy`]). Otherwise —
/// or when `before` is stale, `after` is malformed, a new id is taken, or an id switches
/// between chapter and note — it refuses rather than guess, and writes nothing.
///
/// Harmless anomalies in `after` (a colour for an id that is not a note, say — see
/// [`LegacyAnomaly::is_structural`]) are not written, exactly as [`project_from_book`]
/// drops them; no reader could see them.
///
/// Returns whether anything was written.
pub fn apply_legacy_edit(
    project: &mut Project,
    before: &BookStructure,
    after: &BookStructure,
) -> Result<bool, LegacyRefusal> {
    let meta = project.meta();
    let tree = project.tree();
    let primary = check_legacy_tree(&meta, &tree)?;
    if legacy_view(project) != *before {
        return Err(LegacyRefusal::Stale);
    }
    let structural: Vec<LegacyAnomaly> = legacy_anomalies(after, primary.as_str())
        .into_iter()
        .filter(LegacyAnomaly::is_structural)
        .collect();
    if !structural.is_empty() {
        return Err(LegacyRefusal::Malformed(structural));
    }
    if before == after {
        return Ok(false);
    }

    let before_chapters: BTreeSet<&str> =
        before.chapters.iter().map(|(id, _)| id.as_str()).collect();
    let after_chapters: BTreeSet<&str> = after.chapters.iter().map(|(id, _)| id.as_str()).collect();
    let before_notes: BTreeSet<&str> = before.note_titles.keys().map(String::as_str).collect();
    let after_notes: BTreeSet<&str> = after.note_titles.keys().map(String::as_str).collect();
    if let Some(id) = after_notes
        .intersection(&before_chapters)
        .chain(after_chapters.intersection(&before_notes))
        .next()
    {
        return Err(LegacyRefusal::ChangesKind(id.to_string()));
    }
    let existing = project.node_ids();
    for id in after_chapters
        .difference(&before_chapters)
        .chain(after_notes.difference(&before_notes))
    {
        if existing.contains(*id) {
            return Err(LegacyRefusal::IdInUse(id.to_string()));
        }
    }

    // Every placement to write: (node, parent, key). Parents-first by depth in `after`.
    let mut placements: Vec<(usize, NodeId, NodeId, PosKey)> = Vec::new();
    let plan_list = |parent: &NodeId, depth: usize, kids: &[String], placements: &mut Vec<_>| {
        let items: Vec<(NodeId, Option<PosKey>)> = kids
            .iter()
            .map(|k| {
                let current = tree
                    .get(k)
                    .filter(|p| p.parent == *parent)
                    .and_then(|p| p.pos.clone());
                (NodeId::from(k.as_str()), current)
            })
            .collect();
        for (i, key) in tree::plan_order(&items) {
            placements.push((depth, items[i].0.clone(), parent.clone(), key));
        }
    };
    let chapter_ids: Vec<String> = after.chapters.iter().map(|(id, _)| id.clone()).collect();
    plan_list(&primary, 1, &chapter_ids, &mut placements);
    let mut note_depth: BTreeMap<&str, usize> = BTreeMap::new();
    let mut stack: Vec<(&str, usize)> =
        after.root_order.iter().map(|id| (id.as_str(), 1)).collect();
    while let Some((id, depth)) = stack.pop() {
        note_depth.insert(id, depth);
        stack.extend(
            after
                .children
                .get(id)
                .into_iter()
                .flatten()
                .map(|k| (k.as_str(), depth + 1)),
        );
    }
    plan_list(&NodeId::notes_root(), 1, &after.root_order, &mut placements);
    for (parent, kids) in &after.children {
        if kids.is_empty() {
            continue;
        }
        let depth = note_depth.get(parent.as_str()).copied().unwrap_or(1) + 1;
        plan_list(&NodeId::from(parent.as_str()), depth, kids, &mut placements);
    }
    placements.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let levels = project
        .manuscripts()
        .get(&primary)
        .map(|m| m.levels.clone())
        .unwrap_or_default();
    let heads_before = project.doc.get_heads();

    let result = project.atomically(|p| {
        // Metadata.
        let mut want_meta = meta.clone();
        want_meta.title = after.title.clone();
        want_meta.description = after.description.clone();
        want_meta.cover_ref = after.cover_ref.clone();
        want_meta.created_at = after.created_at.clone();
        want_meta.calendar_json = after.calendar_json.clone();
        want_meta.span_rule = after.span_rule.clone();
        p.set_meta(&want_meta)?;
        // In a legacy book the book *is* its manuscript, so the title is the root's too.
        if before.title != after.title {
            p.set_fields(&primary, |r| r.title = after.title.clone())?;
        }
        if before.font_settings_json != after.font_settings_json {
            let mut m = p.manuscripts().remove(&primary).unwrap_or_default();
            m.font_settings_json = after.font_settings_json.clone();
            p.set_manuscript_meta(&primary, &m)?;
        }

        // Placements: creates and moves, parents first, each with the next stamp.
        let actor = p.actor();
        let base = p.max_counter();
        for (n, (_, id, parent, key)) in placements.iter().enumerate() {
            let stamp = Stamp {
                counter: base + n as u64 + 1,
                actor: actor.clone(),
            };
            match tree.get(id.as_str()) {
                Some(placed) => {
                    let loc = Loc {
                        parent: parent.clone(),
                        pos: key.clone(),
                        stamp,
                        prev: placed.pos.clone().map(|pos| Prev {
                            parent: placed.parent.clone(),
                            pos,
                        }),
                    };
                    let obj = p
                        .node_obj(id)
                        .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
                    p.doc.put(&obj, "loc", loc.to_json())?;
                }
                None => {
                    let mut r = if after_chapters.contains(id.as_str()) {
                        let title = after
                            .chapters
                            .iter()
                            .find(|(c, _)| c == id.as_str())
                            .map(|(_, t)| t.as_str())
                            .unwrap_or_default();
                        chapter_record(id.as_str(), title, &levels)
                    } else {
                        note_record(after, id.as_str())
                    };
                    r.loc = Some(Loc {
                        parent: parent.clone(),
                        pos: key.clone(),
                        stamp,
                        prev: None,
                    });
                    p.write_new(&r)?;
                }
            }
        }

        // Field changes on nodes that stay.
        for (id, title) in &after.chapters {
            if before_chapters.contains(id.as_str()) {
                let id = NodeId::from(id.as_str());
                p.set_fields(&id, |r| r.title = title.clone())?;
            }
        }
        for id in after_notes.intersection(&before_notes) {
            let title = after.note_titles.get(*id).cloned().unwrap_or_default();
            let facets = facets_of(after, id);
            p.set_fields(&NodeId::from(*id), |r| {
                r.title = title;
                r.facets = facets;
            })?;
        }

        // Deletions last, once everything that stays has its new home.
        for id in before_chapters
            .difference(&after_chapters)
            .chain(before_notes.difference(&after_notes))
        {
            p.delete_node(&NodeId::from(*id))?;
        }
        Ok(())
    });
    result.map_err(|e| LegacyRefusal::Write(e.to_string()))?;
    Ok(project.doc.get_heads() != heads_before)
}

#[cfg(test)]
mod tests;
