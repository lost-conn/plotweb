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
//!                      span_rule? (word), primary? (the manuscript a legacy reader sees),
//!                      statuses? (JSON array of {key, label}: the scene status list, P8;
//!                      absent = the starting list idea / draft / revised; written whole
//!                      by `card::set_statuses`, read as the union of its conflicting
//!                      values, P8d),
//!                      preset:{id}? (JSON str): the project's text presets, one key each,
//!                      [`presets`] }
//!   manuscripts: Map<root node id, Map { levels (JSON array str), numbering (word),
//!                                        font_settings (JSON str),
//!                                        goal_day?, goal_week? (integer), goal_count?
//!                                        (word), words:{date}:{writer}? (JSON array
//!                                        str): word count goals, [`goal`];
//!                                        link_limit? (integer),
//!                                        link_limit_node? (JSON), link_pinned? (bool):
//!                                        what a new beta link starts from,
//!                                        [`link_defaults`];
//!                                        spellcheck? (bool, `false` = off),
//!                                        [`spellcheck`] }>
//!   nodes:       Map<node id, Map {
//!     title, kind ("manuscript" | "node"), role?, numbered (bool), excluded (bool),
//!     body? (body document id), loc (Loc JSON — see below),
//!     took? (JSON array of node ids: what the node's last delete took),
//!     color?, collapsed?, span? (JSON), relative? (JSON), entity?, pinned?,
//!     event_parent?, links? (JSON),
//!     pov? (node id), setting? (node id), status? (key), synopsis? (text),
//!     cast:{node id}? (integer: the order it was added), one key per cast member,
//!     source? (P9e: on a copied manuscript's root, JSON {manuscript, at}; on a copied
//!              node, the id it was copied from; written once, at creation)
//!   }>
//! ```
//!
//! # The scene card (P8)
//!
//! `pov`, `setting`, `status`, `synopsis` and the `cast:{id}` keys are a node's card
//! ([`tree::Card`]; its *When* is `span`/`relative`). All are optional and additive, so
//! `ROOT.schema` stays 1: an older build neither reads them nor writes them, and since
//! writes touch only fields that changed it leaves them as they are. The cast is one key
//! per member directly on the node map, never one object (two devices each creating the
//! object would lose one's members), so different members added concurrently both land
//! and a re-add beats a concurrent remove. A conflicting `synopsis` is read in full
//! (`get_all`) so the losing text can be shown; any write of it replaces them all. Only
//! [`card::set`] writes a card. No reading surface reads one, and [`check_legacy`] does
//! not look at it, so a card never makes a book non-flat. **Frozen format once P8b
//! ships:** these keys, their value shapes, and one `cast:` key per member.
//!
//! **Frozen format (client schema 2, once P3 ships):** the `loc` JSON shape, the
//! position-key grammar ([`tree::pos`]), [`tree::MAX_KEY_LEN`], [`tree::MAX_DEPTH`],
//! [`tree::MAX_COUNTER`], and `took`: a JSON array of id strings, written by a delete
//! together with its trash `loc`, read as the union of all its conflicting values,
//! never written otherwise ([`tree::NodeRecord::took`]). Every replica must read them
//! identically, so none may change without a schema bump.
//!
//! The project document has the **same id as its book**, and a migrated book's one
//! manuscript root has that id too.
//!
//! **No key under `nodes` is ever deleted.** Deleting a node moves it to the trash
//! ([`tree::TRASH_ROOT`]); see [`Project::delete_subtree`]. A deleted key would take
//! with it every descendant some other device had not yet moved out — Automerge's
//! delete beats concurrent writes inside the deleted object — so the only way to keep
//! "descendants that were moved away survive" is to never delete the object. Emptying
//! the trash is later work (it needs to know every device has caught up).
//!
//! # `loc` is one value, and its conflicts are read in full
//!
//! A node's parent, position, stamp and previous placement are one JSON string
//! ([`Loc::to_json`]), so a parent and a position written by different devices can never
//! be combined into a placement nobody chose. Two devices moving the same node offline
//! leave two conflicting values behind, and Automerge's own pick between them follows
//! its internal op ids, not our stamps. The tree is replayed in **stamp** order, so the
//! value a node uses has to be the highest-stamped one: [`Project::records`] reads every
//! conflicting value (`get_all`) and picks with [`Loc::read`], which ranks by stamp
//! *before* parsing the rest, so a newer build's value this one cannot read is flagged
//! ([`tree::Recovery::UnreadableLocation`]) instead of quietly replaced by an older one.
//! The other fields are plain last-writer-wins registers; Automerge's winner for them is
//! already the same on every replica and nothing else depends on which one it is, so
//! they are read normally.
//!
//! # Positions a replica writes are unique
//!
//! Every position key this module writes on a device's behalf ends in that device's
//! [`Salt`] (from its actor id), so two devices inserting into the same gap offline
//! never produce equal keys, and no write ever re-keys a neighbour: a node's `loc` is
//! written only when that node is moved, created or deleted, or settled (below). See
//! [`tree::pos`].
//!
//! # Undone moves are settled before every structural write
//!
//! The tree keeps only each node's winning `loc`, so a move [`tree::materialize`]
//! undid (it would have made a cycle) stays undone only while what undid it lasts. Once
//! another node's `loc` changes, the replay can apply the old move after all — and the
//! new move may be the one undone instead. So every structural write here (create,
//! move, delete, restore, [`apply_legacy_edit`]) first **settles**, in the same change:
//! each node whose move is undone, and each [`Recovery::NoFallback`] node, gets a new
//! `loc` naming where it is shown now (its `prev` is the same place). The undone value
//! is overwritten, so nothing can revive it; nothing visible changes. The settle
//! **reuses the stamp of the move it undoes**, counter and actor, so it takes exactly
//! that move's place in the replay — where the node was already being put back to
//! exactly this placement (its `prev`, or the notes root), which nothing earlier in the
//! replay can make a cycle — and it never outranks a move anyone makes after seeing
//! the conflict: a deliberate later move of the node always wins over a settle, on
//! every actor ordering. (Nothing reads a stamp's actor as an identity; it only breaks
//! ties.) Two replicas settling one node usually write the identical value; if they saw
//! different trees, the tie between equal stamps is broken by the raw value, the same on
//! every replica. A node whose `loc` already names where it is shown is not rewritten.
//! Nodes recovered for other reasons
//! are not settled: an orphan's `loc` must keep naming its missing or deleted parent,
//! so that restoring the parent brings it back. The one exception: a move (or
//! restore) that puts a deleted node below a node rescued from it would close a cycle
//! with the rescued node's stored placement, so that rescued node is settled where it
//! is shown first, giving up its link back. As a safety net, [`Project::move_to`],
//! [`Project::create_at`] and [`Project::restore`] check the tree they produced and
//! refuse ([`ProjectError::DidNotLand`]) if the node is not where it was asked to go or
//! anything else moved, and [`apply_legacy_edit`] refuses unless the result reads back
//! as exactly the edited book. A delete always lands: a move to the trash root can
//! never close a cycle.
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

use automerge::transaction::{CommitOptions, Transactable};
use automerge::{ActorId, AutoCommit, ObjId, ObjType, ROOT, ReadDoc};
use sha2::{Digest, Sha256};

use plotweb_common::tree::cards::{CAST_PREFIX, Status};
use plotweb_common::tree::{
    self, Card, Facets, Kind, Loc, MANUSCRIPTS_ROOT, MAX_DEPTH, ManuscriptMeta, MoveRefusal,
    NOTES_ROOT, NodeId, NodeRecord, Numbering, PosKey, Prev, Recovery, Role, Salt, Stamp,
    TRASH_ROOT, Tree,
};
use plotweb_common::{NoteLinks, RelativeTime, TimeSpan};

use crate::book::BookStructure;

/// The project document's schema version, stored at `ROOT.schema`.
pub const PROJECT_SCHEMA: u64 = 1;

/// The level stack a migrated book's manuscript gets: today every book is a flat list
/// of chapters.
pub const MIGRATED_LEVELS: &[&str] = &["Chapter"];

/// See [`Project::mark`].
#[derive(Clone, Debug)]
pub(crate) enum Mark {
    Heads(Vec<automerge::ChangeHash>),
    Pending(usize),
}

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
    /// The node is deleted (in the trash); restore it first.
    Deleted(NodeId),
    /// [`Project::restore`]: the node is not one the trash holds directly.
    NotInTrash(NodeId),
    /// No position key fits there without passing `MAX_KEY_LEN` (thousands of inserts
    /// at exactly one spot). A later slice can add an explicit respacing write.
    NoRoom,
    /// The write would not have put the node where it was asked to go, or would have
    /// moved something else too (a conflict in the document that settling could not
    /// remove). Nothing was written.
    DidNotLand(NodeId),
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
            ProjectError::Deleted(id) => write!(f, "{id} is deleted"),
            ProjectError::NotInTrash(id) => write!(f, "{id} is not in the trash"),
            ProjectError::NoRoom => write!(f, "no room for a position there"),
            ProjectError::DidNotLand(id) => write!(
                f,
                "{id} would not land where it was put (a conflicting placement in the project)"
            ),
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
    /// How many [`Project::change`]s are running (nested ones included).
    depth: usize,
    /// The first failure of a step nested inside the running change: the whole change
    /// rolls back even if the closure carried on (see [`Project::change`]).
    failed: Option<ProjectError>,
}

impl Project {
    /// An empty project: metadata, no manuscripts, no nodes. Writes as a fresh random
    /// actor.
    pub fn new(meta: &ProjectMeta) -> Project {
        Project::with_doc(AutoCommit::new(), meta)
    }

    /// `doc` (fresh) with the skeleton every project has, and `meta`.
    fn with_doc(doc: AutoCommit, meta: &ProjectMeta) -> Project {
        let mut project = Project::wrap(doc);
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
            .map(Project::wrap)
            .map_err(|e| ProjectError::Load(e.to_string()))
    }

    fn wrap(doc: AutoCommit) -> Project {
        Project { doc, depth: 0, failed: None }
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

    /// The tail of every position key this replica writes.
    pub fn salt(&self) -> Salt {
        Salt::from_actor(&self.actor())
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

    /// The project's scene status list (`meta.statuses`, P8): the stored list, or the
    /// starting one ([`tree::cards::starting_statuses`]) when none is stored.
    ///
    /// Read from **every** stored value (P8d): two devices that edited the list at once
    /// leave one value each, and the list is their union
    /// ([`tree::cards::statuses_from_values`]), so an entry one of them added is never
    /// lost. Writing it ([`card::set_statuses`]) replaces them all.
    pub fn statuses(&self) -> Vec<Status> {
        tree::cards::statuses_from_values(&self.status_values())
    }

    /// Every stored value of `meta.statuses` as text, Automerge's winner first, then the
    /// values it beat in their stored order (the same on every replica).
    pub(crate) fn status_values(&self) -> Vec<String> {
        let Some(meta) = get_obj(&self.doc, &ROOT, "meta") else {
            return Vec::new();
        };
        let winner = self.doc.get(&meta, "statuses").ok().flatten().map(|(_, op)| op);
        let mut values: Vec<(bool, String)> = self
            .doc
            .get_all(&meta, "statuses")
            .unwrap_or_default()
            .into_iter()
            .map(|(v, op)| (Some(&op) == winner.as_ref(), v.to_str().map(str::to_string).unwrap_or_default()))
            .collect();
        // The winner first; the rest keep their order (a stable sort).
        values.sort_by_key(|(won, _)| !*won);
        values.into_iter().map(|(_, v)| v).collect()
    }

    /// Every manuscript's settings, by root id (a deleted manuscript's are kept).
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

    /// Every id the `nodes` map holds — deleted nodes included, since no key is ever
    /// removed.
    pub fn node_ids(&self) -> BTreeSet<String> {
        get_obj(&self.doc, &ROOT, "nodes")
            .map(|nodes| self.doc.keys(&nodes).collect())
            .unwrap_or_default()
    }

    /// Every id the `nodes` map holds, the node made first in front: by the operation that
    /// made it, which is the same on every replica and which nothing changes later. Two
    /// made at once stand by actor.
    pub fn oldest_first(&self) -> Vec<String> {
        let Some(nodes) = get_obj(&self.doc, &ROOT, "nodes") else {
            return Vec::new();
        };
        let mut made: Vec<(u64, Vec<u8>, String)> = self
            .doc
            .keys(&nodes)
            .filter_map(|key| match get_obj(&self.doc, &nodes, &key)? {
                ObjId::Id(counter, actor, _) => Some((counter, actor.to_bytes().to_vec(), key)),
                ObjId::Root => None,
            })
            .collect();
        made.sort();
        made.into_iter().map(|(_, _, key)| key).collect()
    }

    /// The highest stamp counter anywhere in the document: every conflicting value, and
    /// the counter of a value whose other parts are unreadable. Counters past
    /// [`tree::MAX_COUNTER`] are not counted (they are unreadable).
    fn max_counter(&self) -> u64 {
        let Some(nodes) = get_obj(&self.doc, &ROOT, "nodes") else {
            return 0;
        };
        self.doc
            .keys(&nodes)
            .filter_map(|key| get_obj(&self.doc, &nodes, &key))
            .flat_map(|obj| raw_locs(&self.doc, &obj))
            .filter_map(|raw| Loc::raw_counter(&raw))
            .max()
            .unwrap_or(0)
    }

    /// The stamp this replica's next placement write gets.
    pub fn next_stamp(&self) -> Stamp {
        Stamp {
            counter: tree::next_counter(self.max_counter()),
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

    /// Store `json` as the whole status list (`meta.statuses`), replacing every value
    /// it holds, conflicting ones included. Only [`card::set_statuses`] calls it.
    pub(crate) fn put_statuses(&mut self, json: &str) -> Result<(), ProjectError> {
        let meta = ensure_obj(&mut self.doc, &ROOT, "meta", ObjType::Map)?;
        self.doc.put(&meta, "statuses", json)?;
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
        // How readers see the manuscript in pages. Absent = default, so nothing is
        // written for a manuscript whose author never chose; older builds neither read
        // nor write these two keys.
        let have = have.unwrap_or_default();
        put_opt(
            &mut self.doc,
            &obj,
            "page_level",
            Some(have.page_level.as_deref()),
            want.page_level.as_deref(),
        )?;
        put_bool(&mut self.doc, &obj, "show_titles", Some(have.show_titles), want.show_titles, false)?;
        Ok(())
    }

    /// Create a node under `parent` at `pos`. Its `loc` is ignored and written fresh.
    /// A manuscript root must go under [`MANUSCRIPTS_ROOT`]; anything else under the
    /// notes root or a live (not deleted) node, no deeper than [`MAX_DEPTH`].
    pub fn create_node(
        &mut self,
        mut record: NodeRecord,
        parent: &NodeId,
        pos: PosKey,
    ) -> Result<Loc, ProjectError> {
        self.check_new_id(&record.id)?;
        let tree = self.tree();
        let refusal = match record.kind {
            Kind::Manuscript if parent.as_str() != MANUSCRIPTS_ROOT => {
                Some(MoveRefusal::ManuscriptRootsDoNotMove)
            }
            Kind::Manuscript => None,
            Kind::Node if parent.as_str() == MANUSCRIPTS_ROOT => Some(MoveRefusal::NotAManuscript),
            Kind::Node if parent.as_str() == TRASH_ROOT => Some(MoveRefusal::IntoTrash),
            Kind::Node if parent.as_str() == NOTES_ROOT => None,
            Kind::Node if !tree.contains(parent.as_str()) => Some(MoveRefusal::NoSuchParent),
            Kind::Node if tree.is_deleted(parent.as_str()) => Some(MoveRefusal::ParentDeleted),
            Kind::Node if tree.level(parent.as_str()).unwrap_or(0) >= MAX_DEPTH => {
                Some(MoveRefusal::TooDeep)
            }
            Kind::Node => None,
        };
        if let Some(why) = refusal {
            return Err(ProjectError::Move(why));
        }
        let loc = Loc {
            parent: parent.clone(),
            pos,
            stamp: self.next_stamp(),
            prev: None,
        };
        record.loc = Some(loc.clone());
        record.loc_unreadable = false;
        self.write_new(&record)?;
        Ok(loc)
    }

    /// Create a node at `index` among `parent`'s children, as one change. Only the new
    /// node is written (after settling; see the module docs); its key is salted, so no
    /// neighbour is ever re-keyed. Refuses with [`ProjectError::DidNotLand`] if the
    /// result would not show it under `parent` with everything else where it was.
    pub fn create_at(
        &mut self,
        record: NodeRecord,
        parent: &NodeId,
        index: usize,
    ) -> Result<(), ProjectError> {
        self.atomically(|p| {
            p.check_new_id(&record.id)?;
            let before = p.tree();
            p.settle(&[])?;
            let id = record.id.clone();
            let pos = p
                .tree()
                .plan_insert(parent.as_str(), index, &record.id, &p.salt())
                .ok_or(ProjectError::NoRoom)?;
            p.create_node(record, parent, pos)?;
            p.check_landed(&before, &id, parent)
        })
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
        self.create_manuscript_record(record, meta, pos)
    }

    /// [`Project::create_manuscript`] from a whole record (a copy's, P9e: its body and
    /// `source` written with it). `record.kind` must be [`Kind::Manuscript`].
    pub fn create_manuscript_record(
        &mut self,
        record: NodeRecord,
        meta: &ManuscriptMeta,
        pos: PosKey,
    ) -> Result<(), ProjectError> {
        if record.kind != Kind::Manuscript {
            return Err(ProjectError::Move(MoveRefusal::NotAManuscript));
        }
        self.atomically(|p| {
            let id = record.id.clone();
            p.settle(&[])?;
            p.create_node(record, &NodeId::manuscripts_root(), pos)?;
            p.set_manuscript_meta(&id, meta)
        })
    }

    /// Move a node: a new loc with a fresh stamp, `prev` = where it is now. Refuses a
    /// cycle (or any move [`tree::validate_move`] refuses) before writing. Moving a
    /// deleted node to a live parent restores it there.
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
            prev: prev_of(placed),
        };
        self.write_loc(id, &loc)?;
        Ok(loc)
    }

    /// Move a node to `index` among `new_parent`'s children (counted without it), as
    /// one change. Only the moving node is written (after settling; see the module
    /// docs). Refuses with [`ProjectError::DidNotLand`] if the result would not show it
    /// under `new_parent` with everything else where it was.
    pub fn move_to(
        &mut self,
        id: &NodeId,
        new_parent: &NodeId,
        index: usize,
    ) -> Result<(), ProjectError> {
        self.atomically(|p| {
            let before = p.tree();
            tree::validate_move(&before, id.as_str(), new_parent.as_str())
                .map_err(ProjectError::Move)?;
            let in_the_way = rescued_in_the_way(&before, id, new_parent);
            p.settle(&in_the_way)?;
            let pos = p
                .tree()
                .plan_insert(new_parent.as_str(), index, id, &p.salt())
                .ok_or(ProjectError::NoRoom)?;
            p.move_node(id, new_parent, pos)?;
            p.check_landed(&before, id, new_parent)
        })
    }

    /// Settle every undone move (and every [`Recovery::NoFallback`] node), plus the
    /// rescued nodes in `also` (see [`rescued_in_the_way`]): write each such node a
    /// `loc` naming where it is shown now, `prev` the same place, with the stamp of the
    /// loc it replaces, so that no later write can revive the move that was undone. See
    /// the module docs. Writes nothing when no move is undone and `also` is empty;
    /// changes nothing visible. Not atomic by itself: callers run it inside their own
    /// change. Returns the nodes written.
    fn settle(&mut self, also: &[NodeId]) -> Result<Vec<NodeId>, ProjectError> {
        let tree = self.tree();
        let mut ids: BTreeSet<NodeId> = tree
            .undone()
            .iter()
            .map(|u| u.node.clone())
            // An orphan (or a node cut loose) keeps its loc: it must go on naming the
            // parent it lost, so restoring that parent brings it back.
            .filter(|id| {
                tree.recovered()
                    .get(id)
                    .is_none_or(|why| *why == Recovery::NoFallback)
            })
            .collect();
        ids.extend(
            tree.recovered()
                .iter()
                .filter(|(_, why)| **why == Recovery::NoFallback)
                .map(|(id, _)| id.clone()),
        );
        ids.extend(also.iter().cloned());
        let mut written = Vec::new();
        for id in ids {
            let Some(placed) = tree.get(id.as_str()) else {
                continue;
            };
            if placed.record.loc_unreadable {
                continue;
            }
            let (Some(here), Some(old)) = (prev_of(placed), placed.record.loc.as_ref()) else {
                continue;
            };
            if old.parent == here.parent && old.pos == here.pos {
                // Already names where it is shown: nothing to revive.
                continue;
            }
            // The stamp of the loc being replaced (the undone move's, or a rescued
            // node's own), not a fresh one: the settle takes that loc's exact place in
            // the replay, where the node was already being put back here, and any move
            // made after seeing the conflict outranks it. See the module docs.
            let loc = Loc {
                parent: here.parent.clone(),
                pos: here.pos.clone(),
                stamp: old.stamp.clone(),
                prev: Some(here),
            };
            self.write_loc(&id, &loc)?;
            written.push(id);
        }
        Ok(written)
    }

    /// After a create or move of `id` to `parent`: refuse unless `id` is shown under
    /// `parent`, neither undone nor recovered, and every other node is where it was in
    /// `before`. A node that comes back into `id`'s subtree because it was rescued from
    /// it while `id` was deleted (moving a deleted node out restores it) does not count.
    fn check_landed(
        &self,
        before: &Tree,
        id: &NodeId,
        parent: &NodeId,
    ) -> Result<(), ProjectError> {
        let after = self.tree();
        let landed = after.parent(id.as_str()) == Some(parent)
            && !after.is_recovered(id.as_str())
            && !after.undone().iter().any(|u| u.node == *id);
        let mut skip: BTreeSet<NodeId> = after
            .subtree(id.as_str())
            .into_iter()
            .filter(|n| before.recovered().get(n) == Some(&Recovery::ParentDeleted))
            .collect();
        skip.insert(id.clone());
        if !landed || layout(before, &skip) != layout(&after, &skip) {
            return Err(ProjectError::DidNotLand(id.clone()));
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
        if want.loc != have.loc || want.loc_unreadable != have.loc_unreadable {
            return Err(ProjectError::FixedField("loc"));
        }
        if want.took != have.took {
            return Err(ProjectError::FixedField("took"));
        }
        // Provenance (P9e): written once, when the server makes a copy, never after.
        if want.source != have.source {
            return Err(ProjectError::FixedField("source"));
        }
        write_fields(&mut self.doc, &obj, Some(&have), &want)
    }

    /// Delete a node and, with it, everything under it — by moving **only this node**
    /// to the trash and recording what it takes (its `took`: the subtree here, itself
    /// included), as one change. Nothing else is written and nothing is removed from
    /// the document: whatever was under it here is deleted with it, a descendant
    /// another device moved elsewhere meanwhile is not, and a node another device moved
    /// or created *into* it meanwhile (so not in `took`) reappears at the notes root,
    /// recovered ([`Recovery::ParentDeleted`](plotweb_common::tree::Recovery::ParentDeleted)).
    /// A node whose loc this build cannot read can be deleted: that overwrites it.
    /// Returns the ids that disappear here and now (the subtree in this replica's
    /// tree, the same as `took`). Restore with [`Project::restore`].
    pub fn delete_subtree(&mut self, id: &NodeId) -> Result<Vec<NodeId>, ProjectError> {
        self.atomically(|p| {
            p.settle(&[])?;
            let tree = p.tree();
            let placed = tree
                .get(id.as_str())
                .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
            if tree.is_deleted(id.as_str()) {
                return Err(ProjectError::Deleted(id.clone()));
            }
            // An unreadable loc is overwritten: deleting it is the user's own act.
            let took = tree.subtree(id.as_str());
            p.write_delete(placed, &took)?;
            // No landing check needed: a move to the trash root can never close a
            // cycle, and only the node itself is written.
            Ok(took)
        })
    }

    /// Delete `placed`: its trash loc and, with it, what it takes (`took`, its
    /// materialised subtree, itself included). See [`tree::NodeRecord::took`].
    fn write_delete(&mut self, placed: &tree::Placed, took: &[NodeId]) -> Result<(), ProjectError> {
        let id = &placed.record.id;
        let loc = Loc {
            parent: NodeId::trash_root(),
            pos: PosKey::first(),
            stamp: self.next_stamp(),
            prev: prev_of(placed),
        };
        self.write_loc(id, &loc)?;
        let obj = self
            .node_obj(id)
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        write_took(&mut self.doc, &obj, &took.iter().cloned().collect())
    }

    /// Take a node the trash holds directly back out, with its subtree, as one change:
    /// to where it was deleted from if that place is still live (at its old position),
    /// else to the end of the notes root (a manuscript root: back to the top). Returns
    /// where it went. A node rescued from it to the notes root because it was moved in
    /// concurrently with the delete goes back to where that move put it (its loc still
    /// says so), unflagged; nothing is ever shown twice.
    pub fn restore(&mut self, id: &NodeId) -> Result<NodeId, ProjectError> {
        self.atomically(|p| {
            p.settle(&[])?;
            let tree = p.tree();
            if !tree.trash().contains(id) {
                return Err(ProjectError::NotInTrash(id.clone()));
            }
            let placed = tree
                .get(id.as_str())
                .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
            let prev = placed.record.loc.as_ref().and_then(|l| l.prev.clone());
            let (parent, pos) = match (placed.record.kind, prev) {
                (Kind::Manuscript, prev) => {
                    let pos = match prev {
                        Some(prev) if prev.parent.as_str() == MANUSCRIPTS_ROOT => prev.pos,
                        _ => tree
                            .plan_insert(MANUSCRIPTS_ROOT, usize::MAX, id, &p.salt())
                            .ok_or(ProjectError::NoRoom)?,
                    };
                    (NodeId::manuscripts_root(), pos)
                }
                (Kind::Node, Some(prev))
                    if tree::validate_move(&tree, id.as_str(), prev.parent.as_str()).is_ok() =>
                {
                    (prev.parent, prev.pos)
                }
                (Kind::Node, _) => {
                    let pos = tree
                        .plan_insert(NOTES_ROOT, usize::MAX, id, &p.salt())
                        .ok_or(ProjectError::NoRoom)?;
                    (NodeId::notes_root(), pos)
                }
            };
            let in_the_way = rescued_in_the_way(&tree, id, &parent);
            if !in_the_way.is_empty() {
                p.settle(&in_the_way)?;
            }
            let loc = Loc {
                parent: parent.clone(),
                pos,
                stamp: p.next_stamp(),
                prev: prev_of(placed),
            };
            p.write_loc(id, &loc)?;
            p.check_landed(&tree, id, &parent)?;
            Ok(parent)
        })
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

    /// Write a node's `loc` (the node must exist). No validation: callers check.
    fn write_loc(&mut self, id: &NodeId, loc: &Loc) -> Result<(), ProjectError> {
        let obj = self
            .node_obj(id)
            .ok_or_else(|| ProjectError::NoSuchNode(id.clone()))?;
        self.doc.put(&obj, "loc", loc.to_json())?;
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
        if let Some(took) = &record.took {
            write_took(&mut self.doc, &obj, took)?;
        }
        Ok(())
    }

    /// Run `f` as one all-or-nothing change: see [`Project::change`].
    fn atomically<T>(
        &mut self,
        f: impl FnOnce(&mut Project) -> Result<T, ProjectError>,
    ) -> Result<T, ProjectError> {
        self.run(f, Clone::clone)
    }

    /// Run `f` as **one** Automerge change, all or nothing (phase P, P7: the native write
    /// path's unit of work, e.g. "move into a manuscript and take a role", or "create a
    /// node, then set its colour"): if `f` returns an error, everything it wrote is
    /// discarded and nothing is committed.
    ///
    /// Changes nest. The composite writes (`create_at`, `move_to`, `delete_subtree`,
    /// `restore`, [`apply_legacy_edit`]) are changes themselves; called inside `f` they
    /// join the outer change instead of committing on their own. None of them reads the
    /// heads inside a change ([`Project::mark`]; [`restore_manuscript`] neither, so it
    /// too may run inside `f`). Do not call [`Project::save`], [`Project::merge`] or
    /// `doc_mut().get_heads()` inside `f`: each closes the open change. **A step that fails
    /// inside a change fails the whole change**, even if `f` catches the error and goes
    /// on: Automerge cannot roll back part of a change, so the outer change is rolled
    /// back and answers the first failure (`E::from` it). Propagate errors with `?`.
    /// Single-step writes (`set_fields`, `move_node`, `set_meta`, …) never commit by
    /// themselves; inside `f` they are part of the change too.
    pub fn change<T, E: From<ProjectError>>(
        &mut self,
        f: impl FnOnce(&mut Project) -> Result<T, E>,
    ) -> Result<T, E> {
        self.run(f, |_| {
            ProjectError::Automerge("a step of this change failed".to_string())
        })
    }

    /// A point to ask [`Project::changed_since`] from. Outside a change it is the heads
    /// (reading them commits pending single-step writes, as it always did); **inside a
    /// change it never commits**: `AutoCommit::get_heads` would close the open
    /// transaction, so a later failing step could no longer roll back what came before
    /// (automerge 0.5). There it is the count of the change's pending operations, which
    /// only grows while the change is open.
    pub(crate) fn mark(&mut self) -> Mark {
        if self.depth > 0 {
            Mark::Pending(self.doc.pending_ops())
        } else {
            Mark::Heads(self.doc.get_heads())
        }
    }

    /// Whether anything was written since `mark` (see [`Project::mark`]). Ask at the
    /// depth the mark was taken at.
    pub(crate) fn changed_since(&mut self, mark: &Mark) -> bool {
        match mark {
            Mark::Heads(heads) => {
                debug_assert_eq!(self.depth, 0, "a heads mark is asked outside a change");
                self.doc.get_heads() != *heads
            }
            Mark::Pending(n) => self.doc.pending_ops() != *n,
        }
    }

    /// [`Project::change`]'s engine. `record` turns a nested step's error into the
    /// failure the outer change answers if the closure swallows it.
    fn run<T, E: From<ProjectError>>(
        &mut self,
        f: impl FnOnce(&mut Project) -> Result<T, E>,
        record: impl FnOnce(&E) -> ProjectError,
    ) -> Result<T, E> {
        if self.depth > 0 {
            // Nested: the outermost change commits or rolls back.
            self.depth += 1;
            let result = f(self);
            self.depth -= 1;
            if let Err(e) = &result
                && self.failed.is_none()
            {
                self.failed = Some(record(e));
            }
            return result;
        }
        // Whatever single-step writes are pending were made before this change: keep
        // them out of its rollback.
        self.doc.commit();
        self.depth = 1;
        self.failed = None;
        let result = f(self);
        self.depth = 0;
        let failed = self.failed.take();
        match (result, failed) {
            (Ok(v), None) => {
                self.doc.commit();
                Ok(v)
            }
            (Ok(_), Some(e)) => {
                self.doc.rollback();
                Err(E::from(e))
            }
            (Err(e), _) => {
                self.doc.rollback();
                Err(e)
            }
        }
    }
}

/// The rescued nodes ([`Recovery::ParentDeleted`]) at or above `new_parent` whose
/// `loc` still names a node in `node`'s subtree. Moving `node` (typically: restoring a
/// deleted node) under `new_parent` would make their stored placement and its own a
/// cycle on replay, so the move would be undone. The user is putting `node` below
/// where such a node is shown, so it is settled where it is shown (its link back into
/// the deleted subtree given up) before the move.
fn rescued_in_the_way(tree: &Tree, node: &NodeId, new_parent: &NodeId) -> Vec<NodeId> {
    let inside: BTreeSet<NodeId> = tree.subtree(node.as_str()).into_iter().collect();
    let mut out = Vec::new();
    let mut at = tree.get(new_parent.as_str());
    while let Some(placed) = at {
        let id = &placed.record.id;
        if tree.recovered().get(id) == Some(&Recovery::ParentDeleted)
            && placed
                .record
                .loc
                .as_ref()
                .is_some_and(|l| inside.contains(&l.parent))
        {
            out.push(id.clone());
        }
        at = tree.get(placed.parent.as_str());
    }
    out
}

/// Every parent's children in order (virtual roots included), leaving out `skip`.
fn layout(tree: &Tree, skip: &BTreeSet<NodeId>) -> BTreeMap<NodeId, Vec<NodeId>> {
    let roots = [MANUSCRIPTS_ROOT, NOTES_ROOT, TRASH_ROOT].map(NodeId::from);
    roots
        .into_iter()
        .chain(tree.nodes().map(|p| p.record.id.clone()))
        .filter_map(|parent| {
            let kids: Vec<NodeId> = tree
                .children(parent.as_str())
                .iter()
                .filter(|k| !skip.contains(*k))
                .cloned()
                .collect();
            (!kids.is_empty()).then_some((parent, kids))
        })
        .collect()
}

/// Where `placed` is now, as the `prev` of a write that moves it.
fn prev_of(placed: &tree::Placed) -> Option<Prev> {
    placed.pos.clone().map(|pos| Prev {
        parent: placed.parent.clone(),
        pos,
    })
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
        page_level: get_str(doc, obj, "page_level"),
        show_titles: get_bool(doc, obj, "show_titles").unwrap_or_default(),
    }
}

/// Every raw value at `obj.loc`, conflicts included.
fn raw_locs(doc: &AutoCommit, obj: &ObjId) -> Vec<String> {
    // A value that is not a string at all is kept (as text nothing can parse), so a
    // node whose only loc is one reads as unreadable rather than missing.
    doc.get_all(obj, "loc")
        .unwrap_or_default()
        .into_iter()
        .map(|(v, _)| v.to_str().map(str::to_string).unwrap_or_default())
        .collect()
}

fn read_record(doc: &AutoCommit, id: &str, obj: &ObjId) -> NodeRecord {
    let s = |key: &str| get_str(doc, obj, key);
    let b = |key: &str| get_bool(doc, obj, key);
    let mut record = NodeRecord {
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
        card: read_card(doc, obj),
        loc: None,
        loc_unreadable: false,
        took: None,
        source: s("source"),
    };
    let raw = raw_locs(doc, obj);
    record.set_loc(Loc::read(raw.iter().map(String::as_str)));
    record.took = read_took(doc, obj);
    record
}

/// A node's scene card. A value of the wrong type reads as absent (and, as writes touch
/// only what changed, stays in the document untouched); a cast member whose order is not
/// a non-negative integer is still a member, ordered last.
fn read_card(doc: &AutoCommit, obj: &ObjId) -> Card {
    let s = |key: &str| get_str(doc, obj, key);
    let mut cast = BTreeMap::new();
    for key in doc.keys(obj) {
        let Some(member) = key.strip_prefix(CAST_PREFIX) else {
            continue;
        };
        let order = doc
            .get(obj, key.as_str())
            .ok()
            .flatten()
            .and_then(|(v, _)| cast_order(&v))
            .unwrap_or(u64::MAX);
        cast.insert(NodeId::from(member), order);
    }
    let mut synopses: Vec<String> = doc
        .get_all(obj, "synopsis")
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(v, _)| v.to_str().map(str::to_string))
        .collect();
    let synopsis = s("synopsis");
    // The same text written on two devices is no conflict to the author.
    synopses.retain(|v| Some(v) != synopsis.as_ref());
    synopses.sort();
    synopses.dedup();
    Card {
        pov: s("pov").map(NodeId::from),
        setting: s("setting").map(NodeId::from),
        cast,
        status: s("status"),
        synopsis,
        synopsis_also: synopses,
    }
}

/// A `cast:` value as an order: a non-negative integer, nothing else.
pub(crate) fn cast_order(value: &automerge::Value<'_>) -> Option<u64> {
    match value.to_scalar()? {
        automerge::ScalarValue::Uint(n) => Some(*n),
        automerge::ScalarValue::Int(n) => u64::try_from(*n).ok(),
        _ => None,
    }
}

/// Write the card fields of `want` that differ from `have` (`None`: a new node). A
/// synopsis is also written when `have` held conflicting values and `want` holds none:
/// writing it is how the author keeps one.
fn write_card(
    doc: &mut AutoCommit,
    obj: &ObjId,
    have: Option<&Card>,
    want: &Card,
) -> Result<(), ProjectError> {
    let id = |n: &Option<NodeId>| n.as_ref().map(|n| n.0.clone());
    put_opt(
        doc,
        obj,
        "pov",
        have.map(|h| id(&h.pov)).as_ref().map(|v| v.as_deref()),
        id(&want.pov).as_deref(),
    )?;
    put_opt(
        doc,
        obj,
        "setting",
        have.map(|h| id(&h.setting)).as_ref().map(|v| v.as_deref()),
        id(&want.setting).as_deref(),
    )?;
    put_opt(
        doc,
        obj,
        "status",
        have.map(|h| h.status.as_deref()),
        want.status.as_deref(),
    )?;
    let synopsis_changed = match have {
        None => want.synopsis.is_some(),
        Some(h) => {
            h.synopsis != want.synopsis
                || (!h.synopsis_also.is_empty() && want.synopsis_also.is_empty())
        }
    };
    if synopsis_changed {
        match &want.synopsis {
            Some(text) => doc.put(obj, "synopsis", text.as_str())?,
            None if doc.get(obj, "synopsis")?.is_some() => doc.delete(obj, "synopsis")?,
            None => {}
        }
    }
    let empty = BTreeMap::new();
    let had = have.map(|h| &h.cast).unwrap_or(&empty);
    for member in had.keys().filter(|m| !want.cast.contains_key(*m)) {
        doc.delete(obj, format!("{CAST_PREFIX}{member}").as_str())?;
    }
    for (member, order) in &want.cast {
        if had.get(member) != Some(order) {
            doc.put(obj, format!("{CAST_PREFIX}{member}").as_str(), *order)?;
        }
    }
    Ok(())
}

/// A node's `took`: the union of every conflicting stored value (concurrent deletes of
/// one node each took what they saw; a node any of them saw was in it). Values that do
/// not parse are skipped; `None` if none parses.
fn read_took(doc: &AutoCommit, obj: &ObjId) -> Option<BTreeSet<NodeId>> {
    let values = doc.get_all(obj, "took").ok()?;
    let mut out: Option<BTreeSet<NodeId>> = None;
    for (value, _) in values {
        let Some(ids) = value
            .to_str()
            .and_then(|json| serde_json::from_str::<Vec<String>>(json).ok())
        else {
            continue;
        };
        out.get_or_insert_with(BTreeSet::new)
            .extend(ids.into_iter().map(NodeId::from));
    }
    out
}

/// Write a node's `took` (a delete does, with its trash loc).
fn write_took(
    doc: &mut AutoCommit,
    obj: &ObjId,
    took: &BTreeSet<NodeId>,
) -> Result<(), ProjectError> {
    let ids: Vec<&str> = took.iter().map(NodeId::as_str).collect();
    let json = serde_json::to_string(&ids).unwrap_or_default();
    doc.put(obj, "took", json)?;
    Ok(())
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
    // A copy's provenance (P9e): only ever written with a new node ([`Project::set_fields`]
    // refuses a change), so an existing value is never touched.
    if have.is_none()
        && let Some(source) = &want.source
    {
        doc.put(obj, "source", source.as_str())?;
    }
    write_card(doc, obj, have.map(|h| &h.card), &want.card)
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
/// [`apply_legacy_edit`] refuses an edited book with a
/// [`structural`](LegacyAnomaly::is_structural) one, since it would change what a reader
/// sees; the rest are entries no reader can see (a colour for a note that does not
/// exist, say), dropped. [`project_from_book`] instead repairs what it can
/// ([`normalize_book`]) and refuses only what cannot be repaired without losing a
/// document.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LegacyAnomaly {
    /// An id that is empty or begins with `~` (reserved for the tree's virtual roots).
    BadId(String),
    /// A chapter listed twice.
    DuplicateChapter(String),
    /// An id that is both a chapter and a note (in the note list, or filed as one).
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
    /// A note nested deeper than [`MAX_DEPTH`].
    TooDeep(String),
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
            LegacyAnomaly::TooDeep(id) => write!(f, "note {id} is nested too deep"),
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
    // Reachability (and depth) from the root.
    let mut reached: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<(&str, usize)> = book.root_order.iter().map(|id| (id.as_str(), 1)).collect();
    while let Some((at, level)) = stack.pop() {
        if !reached.insert(at) {
            continue;
        }
        if level > MAX_DEPTH {
            out.insert(LegacyAnomaly::TooDeep(at.to_string()));
        }
        stack.extend(
            book.children
                .get(at)
                .into_iter()
                .flatten()
                .map(|k| (k.as_str(), level + 1)),
        );
    }
    for id in &notes {
        if !reached.contains(id) {
            out.insert(LegacyAnomaly::UnfiledNote(id.to_string()));
        }
    }

    for (field, id) in stray_metadata(book, &notes) {
        out.insert(LegacyAnomaly::StrayMetadata { field, id });
    }
    out.into_iter().collect()
}

/// Facet, colour and collapse entries for ids that are not notes, field by field.
fn stray_metadata(book: &BookStructure, notes: &BTreeSet<&str>) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let mut stray = |field: &'static str, ids: &mut dyn Iterator<Item = &String>| {
        for id in ids {
            if !notes.contains(id.as_str()) {
                out.push((field, id.clone()));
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
    out
}

/// Why an entry in a notes child list was dropped by [`normalize_book`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DropReason {
    /// The entry is not a note (a ghost reference, or a chapter's id).
    NotANote,
    /// The note was already filed earlier in depth-first order.
    AlreadyFiled,
    /// The list belongs to something that is not a note.
    ParentNotANote,
    /// Filing it there would nest it deeper than [`MAX_DEPTH`]; it is re-filed at the
    /// notes root instead (a [`MigrationFix::Refiled`] follows).
    TooDeep,
}

/// One change [`normalize_book`] made so that a tree can hold a book. None of them
/// loses a titled chapter or note: they drop references and entries no reader can see,
/// or re-file a note at the notes root.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum MigrationFix {
    /// A later listing of a chapter already listed; the first stays.
    DroppedDuplicateChapter(String),
    /// The entry `id` in `parent`'s child list (`None`: the notes root) was dropped.
    DroppedEntry {
        parent: Option<String>,
        id: String,
        why: DropReason,
    },
    /// The note was appended to the notes root: it was filed nowhere reachable, only
    /// under a non-note, only inside a loop, or too deep.
    Refiled(String),
    /// An empty child list was dropped (a read never produces one).
    DroppedEmptyChildList(String),
    /// A facet, colour or collapse mark for an id that is not a note was dropped.
    DroppedStrayMetadata { field: &'static str, id: String },
}

impl fmt::Display for MigrationFix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrationFix::DroppedDuplicateChapter(id) => {
                write!(f, "dropped a repeated listing of chapter {id}")
            }
            MigrationFix::DroppedEntry { parent, id, why } => write!(
                f,
                "dropped {id} from {}'s children ({why:?})",
                parent.as_deref().unwrap_or("the notes root")
            ),
            MigrationFix::Refiled(id) => write!(f, "re-filed note {id} at the notes root"),
            MigrationFix::DroppedEmptyChildList(id) => {
                write!(f, "dropped {id}'s empty child list")
            }
            MigrationFix::DroppedStrayMetadata { field, id } => {
                write!(f, "dropped the {field} entry for {id}, which is not a note")
            }
        }
    }
}

/// Why a book could not become a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MigrationRefusal {
    /// What cannot be repaired without losing a document: a chapter or note id that
    /// cannot be stored ([`LegacyAnomaly::BadId`], [`LegacyAnomaly::ClashesWithManuscript`])
    /// or an id that is both a chapter and a note ([`LegacyAnomaly::ChapterIsAlsoNote`]:
    /// two documents, one id).
    pub anomalies: Vec<LegacyAnomaly>,
    /// Writing the seed failed (a bug, not a property of the book).
    pub write_failed: Option<String>,
}

impl fmt::Display for MigrationRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(e) = &self.write_failed {
            return write!(f, "writing the project failed: {e}");
        }
        let reasons: Vec<String> = self.anomalies.iter().map(ToString::to_string).collect();
        write!(
            f,
            "book cannot become a project without losing a document: {}",
            reasons.join("; ")
        )
    }
}

impl std::error::Error for MigrationRefusal {}

/// Repair `book` into a shape a tree holds exactly, reporting every change. Rules:
///
/// - a chapter listed twice keeps its first listing;
/// - in the notes tree, walked depth first from the root, an entry that is not a note
///   is dropped, a note already filed keeps its first filing, and a note that would
///   sit deeper than [`MAX_DEPTH`] is re-filed at the root;
/// - every child list under something that is not a note is dropped entry by entry,
///   and its notes are re-filed at the root (in that list's order, lists by parent id);
/// - every titled note still filed nowhere — a loop, say — is re-filed at the root (by
///   id), bringing its own children;
/// - empty child lists and stray metadata (for ids that are not notes) are dropped.
///
/// Every chapter and every note in `note_titles` survives. Each entry of each child
/// list either survives (in order) or has exactly one [`MigrationFix::DroppedEntry`];
/// the root's list is the survivors followed by the [`MigrationFix::Refiled`] notes in
/// report order. A well-formed book comes back unchanged with no fixes.
///
/// Refused, because no repair keeps every document: a chapter or note id that is
/// empty, reserved or the book's own, and an id in both the chapter and note lists.
pub fn normalize_book(
    book: &BookStructure,
    manuscript_id: &str,
) -> Result<(BookStructure, Vec<MigrationFix>), MigrationRefusal> {
    let notes: BTreeSet<&str> = book.note_titles.keys().map(String::as_str).collect();
    let bad = |id: &str| !NodeId::from(id).is_node_id();
    let mut refused: BTreeSet<LegacyAnomaly> = BTreeSet::new();
    if bad(manuscript_id) {
        refused.insert(LegacyAnomaly::BadId(manuscript_id.to_string()));
    }
    for id in book
        .chapters
        .iter()
        .map(|(id, _)| id.as_str())
        .chain(notes.iter().copied())
    {
        if bad(id) {
            refused.insert(LegacyAnomaly::BadId(id.to_string()));
        }
        if id == manuscript_id {
            refused.insert(LegacyAnomaly::ClashesWithManuscript(id.to_string()));
        }
    }
    for (id, _) in &book.chapters {
        if notes.contains(id.as_str()) {
            refused.insert(LegacyAnomaly::ChapterIsAlsoNote(id.clone()));
        }
    }
    if !refused.is_empty() {
        return Err(MigrationRefusal {
            anomalies: refused.into_iter().collect(),
            write_failed: None,
        });
    }

    let mut fixes: Vec<MigrationFix> = Vec::new();
    let mut out = BookStructure {
        chapters: Vec::new(),
        root_order: Vec::new(),
        children: BTreeMap::new(),
        ..book.clone()
    };

    let mut listed: BTreeSet<&str> = BTreeSet::new();
    for (id, title) in &book.chapters {
        if listed.insert(id.as_str()) {
            out.chapters.push((id.clone(), title.clone()));
        } else {
            fixes.push(MigrationFix::DroppedDuplicateChapter(id.clone()));
        }
    }

    for (parent, kids) in &book.children {
        if kids.is_empty() {
            fixes.push(MigrationFix::DroppedEmptyChildList(parent.clone()));
        }
    }

    // The notes tree, depth first. `kept[None]` is the root's list.
    let mut kept: BTreeMap<Option<String>, Vec<String>> = BTreeMap::new();
    let mut filed: BTreeSet<String> = BTreeSet::new();
    let no_kids: Vec<String> = Vec::new();
    let walk = |parent: Option<String>,
                level: usize,
                list: &[String],
                kept: &mut BTreeMap<Option<String>, Vec<String>>,
                filed: &mut BTreeSet<String>,
                fixes: &mut Vec<MigrationFix>| {
        walk_notes(book, &notes, parent, level, list, kept, filed, fixes)
    };
    walk(None, 1, &book.root_order, &mut kept, &mut filed, &mut fixes);

    // Lists under things that are not notes: every entry goes; their notes are
    // re-filed at the root if nothing has filed them yet.
    for (parent, kids) in &book.children {
        if notes.contains(parent.as_str()) {
            continue;
        }
        for id in kids {
            fixes.push(MigrationFix::DroppedEntry {
                parent: Some(parent.clone()),
                id: id.clone(),
                why: DropReason::ParentNotANote,
            });
        }
        for id in kids {
            if notes.contains(id.as_str()) && !filed.contains(id) {
                fixes.push(MigrationFix::Refiled(id.clone()));
                filed.insert(id.clone());
                kept.entry(None).or_default().push(id.clone());
                let own = book.children.get(id).unwrap_or(&no_kids);
                walk(Some(id.clone()), 2, own, &mut kept, &mut filed, &mut fixes);
            }
        }
    }
    // Anything still filed nowhere (a loop, say), by id.
    for id in &notes {
        if !filed.contains(*id) {
            fixes.push(MigrationFix::Refiled(id.to_string()));
            filed.insert(id.to_string());
            kept.entry(None).or_default().push(id.to_string());
            let own = book.children.get(*id).unwrap_or(&no_kids);
            walk(
                Some(id.to_string()),
                2,
                own,
                &mut kept,
                &mut filed,
                &mut fixes,
            );
        }
    }
    for (parent, list) in kept {
        match parent {
            None => out.root_order = list,
            Some(p) => {
                out.children.insert(p, list);
            }
        }
    }

    for (field, id) in stray_metadata(book, &notes) {
        match field {
            "collapsed" => out.collapsed.remove(&id),
            "colors" => out.note_colors.remove(&id).is_some(),
            "spans" => out.note_spans.remove(&id).is_some(),
            "relatives" => out.note_relatives.remove(&id).is_some(),
            "entities" => out.note_entities.remove(&id),
            "pinned" => out.note_pinned.remove(&id),
            "event_parents" => out.note_event_parents.remove(&id).is_some(),
            _ => out.note_links.remove(&id).is_some(),
        };
        fixes.push(MigrationFix::DroppedStrayMetadata { field, id });
    }
    Ok((out, fixes))
}

/// [`normalize_book`]'s depth-first filing of one list and, as each note is kept, its
/// own list (iteratively).
#[allow(clippy::too_many_arguments)]
fn walk_notes(
    book: &BookStructure,
    notes: &BTreeSet<&str>,
    parent: Option<String>,
    level: usize,
    list: &[String],
    kept: &mut BTreeMap<Option<String>, Vec<String>>,
    filed: &mut BTreeSet<String>,
    fixes: &mut Vec<MigrationFix>,
) {
    let no_kids: Vec<String> = Vec::new();
    let mut stack: Vec<(Option<String>, usize, &[String], usize)> = vec![(parent, level, list, 0)];
    while let Some((parent, level, list, i)) = stack.pop() {
        let Some(id) = list.get(i) else { continue };
        stack.push((parent.clone(), level, list, i + 1));
        let drop = |why| MigrationFix::DroppedEntry {
            parent: parent.clone(),
            id: id.clone(),
            why,
        };
        if !notes.contains(id.as_str()) {
            fixes.push(drop(DropReason::NotANote));
            continue;
        }
        if filed.contains(id) {
            fixes.push(drop(DropReason::AlreadyFiled));
            continue;
        }
        filed.insert(id.clone());
        let level = if level > MAX_DEPTH {
            fixes.push(drop(DropReason::TooDeep));
            fixes.push(MigrationFix::Refiled(id.clone()));
            kept.entry(None).or_default().push(id.clone());
            1
        } else {
            kept.entry(parent.clone()).or_default().push(id.clone());
            level
        };
        let kids = book.children.get(id).unwrap_or(&no_kids);
        stack.push((Some(id.clone()), level + 1, kids.as_slice(), 0));
    }
}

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

/// A new chapter of a manuscript whose level stack is `levels`, as every writer makes
/// one: a node with the top level's default role and its own body `chapter:{id}`. Its
/// `loc` is unset (the create writes it).
pub fn chapter_record(id: &str, title: &str, levels: &[String]) -> NodeRecord {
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

/// The commit message of a migrated project's seed change.
pub const SEED_MESSAGE: &str = "plotweb: project seeded from book";

/// The actor a migrated project's seed change is written as: derived from the book id
/// alone (SHA-256 of a tagged string, first 16 bytes), so every migration of one book
/// writes as the same actor.
pub fn seed_actor(book_id: &str) -> ActorId {
    let digest = Sha256::digest(format!("plotweb/project-seed/v1\0{book_id}").as_bytes());
    ActorId::from(&digest[..16])
}

/// A book turned into a project.
pub struct Migration {
    /// The project, writing as a fresh random actor (the seed change itself is the
    /// book's [`seed_actor`]'s).
    pub project: Project,
    /// The book as migrated: `book` after [`normalize_book`]. `legacy_view(&project) ==
    /// book` exactly.
    pub book: BookStructure,
    /// Every change [`normalize_book`] made, in order. Empty for a well-formed book.
    pub fixes: Vec<MigrationFix>,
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
/// The book is first repaired by [`normalize_book`] (refused only where a repair would
/// lose a document); `legacy_view(&m.project) == m.book` for the result `m`, and
/// `m.book == book` with no fixes for every well-formed book.
///
/// # The seed is deterministic, so a repeated migration is harmless
///
/// Everything is written as **one change** by [`seed_actor`]`(book_id)`, at time 0,
/// with message [`SEED_MESSAGE`], in a fixed order, with unsalted keys and stamp
/// counter 1 throughout. Two migrations of the same book on two machines therefore
/// produce byte-identical changes with the same hash, and merging them is a no-op:
/// a race between two servers (or a retry after a crash) cannot fork the project into
/// two concatenated histories (the D8 problem). The returned project then switches to a
/// random actor, so every later write is its own.
///
/// **P2 must still create a project exactly once and never re-project over an existing
/// document.** The guarantee holds only for the *same* input: migrating a book that has
/// changed since gives a *different* first change by the same actor with the same
/// sequence number, which Automerge cannot merge with the first and which would wreck
/// the document. Create once (under the `project:{id}` lock), and if a project document
/// exists, use it.
pub fn project_from_book(
    book_id: &str,
    book: &BookStructure,
) -> Result<Migration, MigrationRefusal> {
    let (book, fixes) = normalize_book(book, book_id)?;
    let manuscript_id = NodeId::from(book_id);

    let doc = AutoCommit::new().with_actor(seed_actor(book_id));
    let mut project = Project::with_doc(
        doc,
        &ProjectMeta {
            title: book.title.clone(),
            description: book.description.clone(),
            cover_ref: book.cover_ref.clone(),
            created_at: book.created_at.clone(),
            calendar_json: book.calendar_json.clone(),
            span_rule: book.span_rule.clone(),
            primary: Some(manuscript_id.clone()),
        },
    );
    let levels: Vec<String> = MIGRATED_LEVELS.iter().map(|s| s.to_string()).collect();
    let records = seed_records(&manuscript_id, &book, &levels, &project.actor());

    let written: Result<(), ProjectError> = (|| {
        project.set_manuscript_meta(
            &manuscript_id,
            &ManuscriptMeta {
                levels: levels.clone(),
                numbering: Numbering::Continuous,
                font_settings_json: book.font_settings_json.clone(),
                ..ManuscriptMeta::default()
            },
        )?;
        for r in &records {
            project.write_new(r)?;
        }
        Ok(())
    })();
    // Writing into a fresh document cannot fail; a failure would be a bug, reported as
    // one rather than as a half-built project.
    if let Err(e) = written {
        return Err(MigrationRefusal {
            anomalies: Vec::new(),
            write_failed: Some(e.to_string()),
        });
    }
    project.doc.commit_with(
        CommitOptions::default()
            .with_message(SEED_MESSAGE.to_string())
            .with_time(0),
    );
    project.doc.set_actor(ActorId::random());
    Ok(Migration {
        project,
        book,
        fixes,
    })
}

/// The records of a migrated book, in the fixed order the seed writes them: the
/// manuscript root (the book's id), its chapters, then the notes tree list by list.
/// `book` is already normalized; every loc has stamp counter 1 by `actor` and unsalted
/// keys. Shared by [`project_from_book`] (which writes them) and
/// [`ManuscriptView::of_book`] (which only materializes them), so a book served from
/// `book:` reads exactly as its project would.
pub(crate) fn seed_records(
    manuscript_id: &NodeId,
    book: &BookStructure,
    levels: &[String],
    actor: &str,
) -> Vec<NodeRecord> {
    let stamp = Stamp {
        counter: 1,
        actor: actor.to_string(),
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
        let mut r = chapter_record(id, title, levels);
        r.loc = Some(placed(manuscript_id, key));
        records.push(r);
    }

    // `children` is a BTreeMap, so this order — and with it the seed's bytes — is fixed.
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
    records
}

/// The manuscript a legacy reader sees: `meta.primary` if it is still a live
/// manuscript, else the first one.
pub fn primary_manuscript(meta: &ProjectMeta, tree: &Tree) -> Option<NodeId> {
    meta.primary
        .as_ref()
        .filter(|id| {
            tree.is_live(id.as_str())
                && tree
                    .record(id.as_str())
                    .is_some_and(|r| r.kind == Kind::Manuscript)
        })
        .cloned()
        .or_else(|| tree.manuscripts().first().cloned())
}

/// The project as today's code sees a book: the primary manuscript's chapters (its
/// direct children, in order) and the notes tree, with the book-level metadata.
/// Nothing in the trash is in it.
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
    legacy_view_of(meta, font_settings_json, primary.as_ref(), &tree)
}

/// [`legacy_view`] from an already materialised tree: the project's metadata, the
/// primary manuscript's typography, the primary manuscript and the tree.
pub(crate) fn legacy_view_of(
    meta: ProjectMeta,
    font_settings_json: String,
    primary: Option<&NodeId>,
    tree: &Tree,
) -> BookStructure {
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

/// The titles a sigil in this project's notes can name: the legacy view's link index
/// ([`BookStructure::link_index`]: the notes tree first, then the primary manuscript's
/// top level). Native writes (phase P, P7) resolve and relink against exactly this, so a
/// flat book's edges come out as the legacy adapter's did.
pub fn link_index(project: &Project) -> plotweb_common::LinkIndex {
    legacy_view(project).link_index()
}

/// Re-resolve every live node's stored edges (`links`) against [`link_index`], writing
/// only the nodes whose edges change — the native write path's
/// `BookStructure::relink_notes` (phase P, P7), so a rename resolves (or unresolves) the
/// sigils that name it wherever the note sits. Not a change by itself: run it inside
/// one ([`Project::change`]). Returns how many nodes it wrote.
pub fn relink(project: &mut Project) -> Result<usize, ProjectError> {
    let index = link_index(project);
    let tree = project.tree();
    let stale: Vec<(NodeId, NoteLinks)> = tree
        .live_nodes()
        .filter_map(|placed| {
            let links = placed.record.facets.links.as_ref()?;
            let fresh = index.relink(links);
            (fresh != *links).then(|| (placed.record.id.clone(), fresh))
        })
        .collect();
    let written = stale.len();
    for (id, links) in stale {
        project.set_fields(&id, |r| r.facets.links = Some(links))?;
    }
    Ok(written)
}

/// Why [`apply_legacy_edit`] refused. Nothing is written when it does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LegacyRefusal {
    /// The project has no manuscript for chapters to live in.
    NoManuscript,
    /// The primary manuscript (or the notes tree) holds something a flat book cannot
    /// express; the reason says what.
    NotFlat(String),
    /// A node's location was written in a form this build cannot read (a newer
    /// version's); writing through the legacy shape could overwrite it.
    Unreadable(String),
    /// `before` is not the project's current legacy view, so the edit was computed
    /// against something else.
    Stale,
    /// `after` is not a shape today's code produces.
    Malformed(Vec<LegacyAnomaly>),
    /// A new chapter or note reuses the id of a live node the legacy view does not
    /// show.
    IdInUse(String),
    /// An id that turns from a chapter into a note or back.
    ChangesKind(String),
    /// The edit, written, would not have read back as `after` (a conflict in the
    /// document); it was rolled back.
    DidNotLand,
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
            LegacyRefusal::Unreadable(id) => {
                write!(
                    f,
                    "{id} was placed by a newer version and cannot be edited here"
                )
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
            LegacyRefusal::DidNotLand => {
                write!(
                    f,
                    "the edit conflicts with the project's current placements"
                )
            }
            LegacyRefusal::Write(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for LegacyRefusal {}

/// Whether the project can be read and written as today's book: there is a primary
/// manuscript, every node in it is a direct child that is neither excluded nor carrying
/// a body other than its own `chapter:{id}`, every node in the notes tree carries
/// `note:{id}`, and no node's location is unreadable here. (Legacy readers derive a
/// body's id from the chapter/note list it is in, so a node whose body name disagrees
/// cannot be shown to them.)
pub fn check_legacy(project: &Project) -> Result<(), LegacyRefusal> {
    let tree = project.tree();
    check_legacy_tree(&project.meta(), &tree).map(|_| ())
}

fn check_legacy_tree(meta: &ProjectMeta, tree: &Tree) -> Result<NodeId, LegacyRefusal> {
    if let Some(p) = tree.nodes().find(|p| p.record.loc_unreadable) {
        return Err(LegacyRefusal::Unreadable(p.record.id.0.clone()));
    }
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
/// metadata changed. Each difference becomes the matching tree operation:
///
/// - an added chapter or note is a created node — or, if its id is a node in the
///   trash with the matching body (a restore from history, say), that node moved back
///   out of the trash;
/// - a reorder or re-filing is a new `loc` for exactly the nodes that moved (with
///   `prev` set, salted keys, and stamps issued parents-first so the moves replay as
///   written); a neighbour is never re-keyed and never sent anywhere else;
/// - a removed chapter or note is a move to the trash of **only the removed nodes
///   whose parent stays**: a removed note's removed descendants go with it unwritten,
///   so a descendant another device moved elsewhere meanwhile survives;
/// - a change of title, facet or metadata is a field write.
///
/// `after` is taken literally: a chapter or note absent from it is deleted. A caller
/// that cannot tell "deleted" from "not heard of yet" must put the latter back first
/// (as `book.rs`'s `keeping_unmirrored` does for `book:`).
///
/// Valid **only while the primary manuscript is flat** ([`check_legacy`]). Otherwise —
/// or when `before` is stale, `after` is malformed, a new id is a live node elsewhere,
/// an id switches between chapter and note, restoring a chapter would bring back
/// nested or excluded nodes, or the written result would not read back as exactly
/// `after` ([`LegacyRefusal::DidNotLand`]: checked at run time, then rolled back) — it
/// refuses rather than guess, and writes nothing.
///
/// Harmless anomalies in `after` (a colour for an id that is not a note, say — see
/// [`LegacyAnomaly::is_structural`]) are not written; no reader could see them.
///
/// Returns whether anything was written. Everything is one change.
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
    // New ids: brand new, or restored from the trash.
    let mut restored: BTreeSet<&str> = BTreeSet::new();
    for id in after_chapters
        .difference(&before_chapters)
        .chain(after_notes.difference(&before_notes))
    {
        let Some(placed) = tree.get(id) else {
            continue;
        };
        if !tree.is_deleted(id) || placed.record.kind != Kind::Node {
            return Err(LegacyRefusal::IdInUse(id.to_string()));
        }
        let chapter = after_chapters.contains(id);
        let body = if chapter {
            format!("chapter:{id}")
        } else {
            format!("note:{id}")
        };
        if placed.record.body.as_deref() != Some(body.as_str()) {
            return Err(LegacyRefusal::ChangesKind(id.to_string()));
        }
        if chapter && (placed.record.excluded || !tree.children(id).is_empty()) {
            return Err(LegacyRefusal::NotFlat(format!(
                "restoring chapter {id} would bring back nested or excluded nodes"
            )));
        }
        restored.insert(id);
    }

    // Every placement to write: (depth, node, parent, key). Parents-first by depth in
    // `after`. A node whose parent stays and whose key is still in order is not in it.
    let salt = project.salt();
    let mut placements: Vec<(usize, NodeId, NodeId, PosKey)> = Vec::new();
    let plan_list = |parent: &NodeId,
                     depth: usize,
                     kids: &[String],
                     placements: &mut Vec<_>|
     -> Result<(), LegacyRefusal> {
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
        let plan = tree::plan_order(&items, &salt)
            .ok_or_else(|| LegacyRefusal::Write(ProjectError::NoRoom.to_string()))?;
        for (i, key) in plan {
            placements.push((depth, items[i].0.clone(), parent.clone(), key));
        }
        Ok(())
    };
    let chapter_ids: Vec<String> = after.chapters.iter().map(|(id, _)| id.clone()).collect();
    plan_list(&primary, 1, &chapter_ids, &mut placements)?;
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
    plan_list(&NodeId::notes_root(), 1, &after.root_order, &mut placements)?;
    for (parent, kids) in &after.children {
        if kids.is_empty() {
            continue;
        }
        let depth = note_depth.get(parent.as_str()).copied().unwrap_or(1) + 1;
        plan_list(&NodeId::from(parent.as_str()), depth, kids, &mut placements)?;
    }
    placements.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let levels = project
        .manuscripts()
        .get(&primary)
        .map(|m| m.levels.clone())
        .unwrap_or_default();
    // Never `get_heads` here: inside an open change it would commit (Project::mark).
    let heads_before = project.mark();

    // Rescued nodes a placement would put a node they still point into below.
    let mut in_the_way: Vec<NodeId> = placements
        .iter()
        .filter(|(_, id, _, _)| tree.contains(id.as_str()))
        .flat_map(|(_, id, parent, _)| rescued_in_the_way(&tree, id, parent))
        .collect();
    in_the_way.sort();
    in_the_way.dedup();

    let result = project.atomically(|p| {
        // Settle undone moves first (module docs), and those rescued nodes. It changes
        // nothing visible, so the legacy view `before` was checked against, and every
        // placement planned from `tree`, still hold.
        p.settle(&in_the_way)?;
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

        // Each placement write gets the next stamp, in order.
        let actor = p.actor();
        let mut counter = p.max_counter();
        let mut stamp = || {
            counter = tree::next_counter(counter);
            Stamp {
                counter,
                actor: actor.clone(),
            }
        };

        // Placements: creates, restores and moves, parents first.
        for (_, id, parent, key) in &placements {
            match tree.get(id.as_str()) {
                Some(placed) => {
                    let loc = Loc {
                        parent: parent.clone(),
                        pos: key.clone(),
                        stamp: stamp(),
                        prev: prev_of(placed),
                    };
                    p.write_loc(id, &loc)?;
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
                        stamp: stamp(),
                        prev: None,
                    });
                    p.write_new(&r)?;
                }
            }
        }

        // Field changes on nodes that stay (or come back).
        let stays = |id: &str, old: &BTreeSet<&str>| old.contains(id) || restored.contains(id);
        for (id, title) in &after.chapters {
            if stays(id, &before_chapters) {
                p.set_fields(&NodeId::from(id.as_str()), |r| r.title = title.clone())?;
            }
        }
        for id in after_notes.iter().filter(|id| stays(id, &before_notes)) {
            let title = after.note_titles.get(*id).cloned().unwrap_or_default();
            let facets = facets_of(after, id);
            p.set_fields(&NodeId::from(*id), |r| {
                r.title = title;
                r.facets = facets;
            })?;
        }

        // Deletions last, against the tree as it now stands: whatever the legacy view
        // would show that `after` does not have goes to the trash — only the topmost
        // such node of each branch; the rest go with it, unwritten.
        let now = p.tree();
        let wanted =
            |id: &NodeId| after_chapters.contains(id.as_str()) || after_notes.contains(id.as_str());
        let mut trash: Vec<NodeId> = Vec::new();
        let mut walk: Vec<&NodeId> = now.children(primary.as_str()).iter().collect();
        walk.extend(now.top_notes());
        while let Some(id) = walk.pop() {
            if !wanted(id) {
                trash.push(id.clone());
                continue;
            }
            if now.root_of(id.as_str()).as_ref().map(NodeId::as_str) == Some(NOTES_ROOT) {
                walk.extend(now.children(id.as_str()));
            }
        }
        trash.sort();
        for id in trash {
            let Some(placed) = now.get(id.as_str()) else {
                continue;
            };
            p.write_delete(placed, &now.subtree(id.as_str()))?;
        }

        // The landing check: the project must now read back as exactly the edited
        // book (less the harmless metadata a project cannot hold).
        let expected = normalize_book(after, primary.as_str())
            .map(|(book, _)| book)
            .unwrap_or_else(|_| after.clone());
        if legacy_view(p) != expected {
            return Err(ProjectError::DidNotLand(primary.clone()));
        }
        Ok(())
    });
    result.map_err(|e| match e {
        ProjectError::DidNotLand(_) => LegacyRefusal::DidNotLand,
        e => LegacyRefusal::Write(e.to_string()),
    })?;
    Ok(project.changed_since(&heads_before))
}

mod push;
pub use push::{PushRefusal, check_push, is_body_name, is_own_body};
mod replay;
pub use replay::{ReplayPlan, local_work, replay_plan};
mod view;
pub use view::ManuscriptView;
mod restore;
pub use restore::{RestoreNode, RestoreReport, restore_manuscript};
pub mod native;
pub mod binder;
pub mod card;
pub mod duplicate;
pub mod goal;
pub mod link_defaults;
pub mod spellcheck;
pub mod presets;

#[cfg(test)]
mod tests;
