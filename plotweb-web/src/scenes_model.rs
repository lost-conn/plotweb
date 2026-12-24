//! Where a scene shows outside its own editor (phase P, P8c; `docs/phase-p8-scene-card.md`
//! §3, §4): the timeline's Manuscripts zone, and a note's "Appears in" and "Scenes during
//! this event".
//!
//! Pure, like [`crate::binder_model`], and built with it ([`crate::binder_model::build`]),
//! so it is worked out once per write of the project and never per note: "Appears in" for
//! every note at once comes from one walk ([`cards::appearances`]). Everything here reads
//! the structure document alone; no body is opened.

use std::collections::BTreeMap;

use plotweb_common::tree::cards::{self, Appearance, Status};
use plotweb_common::tree::{Kind, ManuscriptMeta, NodeId, Tree};
use plotweb_common::{RelativeTime, TimeSpan};

use crate::scene_card_model::{StatusView, status_view, target_name};

/// Where a scene is, for a reader of its manuscript.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In a manuscript, counted: a reader meets it.
    Included,
    /// In a manuscript under its own or an ancestor's `excluded` flag.
    Excluded,
    /// Cut to the notes tree (it kept its role, P7 §1.6).
    Cut,
}

impl Place {
    /// The word an entry is marked with ("" for an included scene).
    pub fn word(self) -> &'static str {
        match self {
            Place::Included => "",
            Place::Excluded => "excluded",
            Place::Cut => "cut",
        }
    }
}

/// One live scene (a node with a card, §1.4), as the timeline and the note rail read it.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneLine {
    pub id: String,
    pub title: String,
    /// Its manuscript's root; `None` for a cut scene.
    pub manuscript: Option<String>,
    pub place: Place,
    /// Its role and number ("Chapter 2"), the role alone when it is not numbered.
    pub label: String,
    /// Where it sits, as a rail entry says it ([`place_label`]; "" when cut): the same
    /// words in "Appears in" and "Scenes during this event".
    pub place_label: String,
    /// The *When*: the node's own time facets.
    pub span: Option<TimeSpan>,
    pub relative: Option<RelativeTime>,
    /// The POV note's title.
    pub pov: Option<String>,
    /// The notes the card names, by id: who tells it, where it is set, who else is in it
    /// (in the order they were added).
    pub pov_id: Option<String>,
    pub setting: Option<String>,
    pub cast: Vec<String>,
    pub synopsis: Option<String>,
    pub status: Option<StatusView>,
    /// It is one of the units the manuscript filter matches and the counts count
    /// ([`crate::binder_model::units`]): a scene, not a chapter holding scenes. A
    /// container keeps its own tick on the timeline but is never counted (P8d).
    pub unit: bool,
}

impl SceneLine {
    /// What it is called where its title is empty.
    pub fn shown_title(&self) -> String {
        if self.title.trim().is_empty() { "Untitled".to_string() } else { self.title.clone() }
    }
}

/// One entry of a note's "Appears in" (§4.2), or of "Scenes during this event" (§4.3).
#[derive(Clone, Debug, PartialEq)]
pub struct RailScene {
    pub scene: String,
    pub title: String,
    /// Where it sits ("Chapter 2": its parent's label, or its own at the top of a
    /// manuscript).
    pub place_label: String,
    /// What the note is in it; `None` in "Scenes during this event".
    pub how: Option<Appearance>,
    pub place: Place,
}

impl RailScene {
    /// The line beside the title: "Chapter 2 · POV · excluded".
    pub fn detail(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.place_label.is_empty() {
            parts.push(&self.place_label);
        }
        if let Some(how) = self.how {
            parts.push(how_word(how));
        }
        if self.place != Place::Included {
            parts.push(self.place.word());
        }
        parts.join(" \u{b7} ")
    }

    /// The entry's spoken name: what it opens, and everything the eye reads off it
    /// (excluded and cut are said, never only dimmed).
    pub fn aria(&self) -> String {
        let detail = self.detail();
        if detail.is_empty() {
            format!("Open scene {}", self.title)
        } else {
            format!("Open scene {}, {}", self.title, detail.replace(" \u{b7} ", ", "))
        }
    }
}

/// What a note is in a scene, as the rail says it.
pub fn how_word(how: Appearance) -> &'static str {
    match how {
        Appearance::Pov => "POV",
        Appearance::Setting => "setting",
        Appearance::With => "with",
    }
}

/// One group of the rail: a manuscript's scenes, or the cut ones.
#[derive(Clone, Debug, PartialEq)]
pub struct RailGroup {
    /// The manuscript's root id; `None` for "Not in a manuscript".
    pub manuscript: Option<String>,
    pub title: String,
    /// The manuscript's place in the binder (its colour); `None` for the cut group.
    pub tone: Option<usize>,
    pub entries: Vec<RailScene>,
}

/// A note's "Appears in": every scene whose card names it, grouped (§4.2).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppearsView {
    pub groups: Vec<RailGroup>,
    /// Scenes a reader of a manuscript meets (excluded and cut ones are listed, not
    /// counted).
    pub scenes: usize,
    /// Of those, the ones told from the note's point of view.
    pub pov: usize,
}

impl AppearsView {
    /// "Appears in 14 scenes · POV in 9".
    pub fn heading(&self) -> String {
        let scenes = match self.scenes {
            0 => "Appears in no scene a reader meets".to_string(),
            1 => "Appears in 1 scene".to_string(),
            n => format!("Appears in {n} scenes"),
        };
        if self.pov > 0 { format!("{scenes} \u{b7} POV in {}", self.pov) } else { scenes }
    }
}

/// The colour a manuscript is drawn in: its place in the binder, four tones round.
pub const TONES: usize = 4;

/// Every node's label ("Chapter 2") in manuscript `root`, into `out`: its role, and its
/// number where the binder shows one (the deepest level of a stack of several is not
/// numbered there, so not here either).
pub fn labels_of(
    tree: &Tree,
    root: &str,
    meta: &ManuscriptMeta,
    numerals: &BTreeMap<NodeId, u32>,
    out: &mut BTreeMap<String, String>,
) {
    let deepest_hidden = (meta.levels.len() > 1).then(|| meta.levels.last().cloned()).flatten();
    for id in tree.subtree(root) {
        let Some(record) = tree.record(id.as_str()) else { continue };
        let Some(role) = record.role.as_ref() else { continue };
        let numeral = numerals.get(&id).filter(|_| deepest_hidden.as_deref() != Some(role.0.as_str()));
        let label = match numeral {
            Some(n) => format!("{} {n}", role.0),
            None => role.0.clone(),
        };
        out.insert(id.0, label);
    }
}

/// Every live scene, in the order "Appears in" lists them: each manuscript in binder
/// order and reading order (excluded subtrees included), then the notes tree's (cut).
pub fn scene_lines(tree: &Tree, labels: &BTreeMap<String, String>, statuses: &[Status]) -> Vec<SceneLine> {
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut walk = |id: &NodeId, manuscript: Option<&NodeId>, out: &mut Vec<SceneLine>| {
        if !tree.is_live(id.as_str()) || !cards::has_card(tree, id.as_str()) || !seen.insert(id.clone()) {
            return;
        }
        let Some(record) = tree.record(id.as_str()) else { return };
        let place = match manuscript {
            None => Place::Cut,
            Some(_) if tree.included(id.as_str()) => Place::Included,
            Some(_) => Place::Excluded,
        };
        out.push(SceneLine {
            id: id.0.clone(),
            place_label: if place == Place::Cut { String::new() } else { place_label(tree, id.as_str(), labels) },
            title: record.title.clone(),
            manuscript: manuscript.map(|m| m.0.clone()),
            place,
            label: labels.get(id.as_str()).cloned().unwrap_or_else(|| {
                record.role.as_ref().map(|r| r.0.clone()).unwrap_or_default()
            }),
            span: record.facets.span.clone(),
            relative: record.facets.relative.clone(),
            pov: record.card.pov.as_ref().map(|p| target_name(tree, p.as_str())),
            pov_id: record.card.pov.as_ref().map(|p| p.0.clone()),
            setting: record.card.setting.as_ref().map(|p| p.0.clone()),
            cast: record.card.cast_in_order(tree).iter().map(|c| c.0.clone()).collect(),
            synopsis: record.card.synopsis.clone(),
            status: record.card.status.as_deref().map(|k| status_view(statuses, k)),
            // Set by `binder_model::build`, which knows the units.
            unit: true,
        });
    };
    for root in tree.manuscripts() {
        for id in tree.subtree(root.as_str()) {
            walk(&id, Some(root), &mut out);
        }
    }
    for top in tree.top_notes() {
        for id in tree.subtree(top.as_str()) {
            walk(&id, None, &mut out);
        }
    }
    out
}

/// The manuscripts in binder order: (root id, title).
pub fn manuscript_titles(tree: &Tree) -> Vec<(String, String)> {
    tree.manuscripts()
        .iter()
        .map(|m| (m.0.clone(), tree.record(m.as_str()).map(|r| r.title.clone()).unwrap_or_default()))
        .collect()
}

/// Where a scene sits, as a rail entry says it: its parent's label when the parent is
/// a node with a role ("Chapter 2" for a scene in it), else its own ("Chapter 3" for a
/// chapter at the top of its manuscript).
fn place_label(tree: &Tree, scene: &str, labels: &BTreeMap<String, String>) -> String {
    let parent = tree.parent(scene).map(|p| p.as_str()).unwrap_or("");
    let parent_has_role = tree.record(parent).is_some_and(|r| r.kind == Kind::Node && r.role.is_some());
    let at = if parent_has_role { parent } else { scene };
    labels.get(at).cloned().unwrap_or_default()
}

/// Group rail entries (already in "Appears in" order) by manuscript, in binder order,
/// then the cut ones under "Not in a manuscript".
fn group(entries: Vec<(Option<String>, RailScene)>, manuscripts: &[(String, String)]) -> Vec<RailGroup> {
    let mut groups: Vec<RailGroup> = Vec::new();
    for (manuscript, entry) in entries {
        match groups.iter_mut().find(|g| g.manuscript == manuscript) {
            Some(g) => g.entries.push(entry),
            None => {
                let at = manuscript.as_ref().and_then(|m| manuscripts.iter().position(|(id, _)| id == m));
                let title = match (&manuscript, at) {
                    (None, _) => "Not in a manuscript".to_string(),
                    (Some(_), Some(i)) => manuscripts[i].1.clone(),
                    (Some(_), None) => String::new(),
                };
                groups.push(RailGroup { manuscript, title, tone: at.map(|i| i % TONES), entries: vec![entry] });
            }
        }
    }
    // Binder order, the cut group last (the walk already gives this; kept explicit).
    groups.sort_by_key(|g| match &g.manuscript {
        Some(m) => manuscripts.iter().position(|(id, _)| id == m).unwrap_or(usize::MAX - 1),
        None => usize::MAX,
    });
    groups
}

/// "Appears in" for every note some live card names, from one walk of the tree
/// ([`cards::appearances`]).
pub fn appears_views(tree: &Tree, labels: &BTreeMap<String, String>) -> BTreeMap<String, AppearsView> {
    let manuscripts = manuscript_titles(tree);
    cards::appearances(tree)
        .into_iter()
        .map(|(note, found)| {
            let entries = found
                .entries
                .iter()
                .map(|e| {
                    let place = match (&e.manuscript, e.unread) {
                        (None, _) => Place::Cut,
                        (Some(_), true) => Place::Excluded,
                        (Some(_), false) => Place::Included,
                    };
                    let title = tree.record(e.scene.as_str()).map(|r| r.title.clone()).unwrap_or_default();
                    let entry = RailScene {
                        scene: e.scene.0.clone(),
                        title: if title.trim().is_empty() { "Untitled".to_string() } else { title },
                        place_label: if place == Place::Cut {
                            String::new()
                        } else {
                            place_label(tree, e.scene.as_str(), labels)
                        },
                        how: Some(e.how),
                        place,
                    };
                    (e.manuscript.as_ref().map(|m| m.0.clone()), entry)
                })
                .collect();
            let view = AppearsView { groups: group(entries, &manuscripts), scenes: found.scenes, pov: found.pov };
            (note.0, view)
        })
        .collect()
}

/// The extent [`cards::during_event`] reads, from the one the ribbon draws: its end is
/// the first tick after the event, so the last tick in it is one before; an event that
/// runs on runs to the end of time.
pub fn during_extent(start: i64, end: Option<i64>) -> (i64, i64) {
    (start, end.map_or(i64::MAX, |e| e.saturating_sub(1)))
}

/// "Scenes during this event" (§4.3) from [`cards::during_event`]'s answer, as rail
/// groups (every scene it gives is included, so no cut group).
pub fn during_groups(ids: &[NodeId], scenes: &[SceneLine], manuscripts: &[(String, String)]) -> Vec<RailGroup> {
    let entries = ids
        .iter()
        .filter_map(|id| scenes.iter().find(|s| s.id == id.0))
        .map(|s| {
            (
                s.manuscript.clone(),
                RailScene {
                    scene: s.id.clone(),
                    title: s.shown_title(),
                    place_label: s.place_label.clone(),
                    how: None,
                    place: s.place,
                },
            )
        })
        .collect();
    group(entries, manuscripts)
}

/// The rail's groups as one flat list of rows (a group heading, then its entries), so
/// the page draws them in one keyed loop.
#[derive(Clone, Debug, PartialEq)]
pub enum RailRow {
    Group { title: String, tone: Option<usize> },
    Scene(RailScene),
}

pub fn rail_rows(groups: &[RailGroup]) -> Vec<RailRow> {
    let mut out = Vec::new();
    for g in groups {
        out.push(RailRow::Group { title: g.title.clone(), tone: g.tone });
        out.extend(g.entries.iter().cloned().map(RailRow::Scene));
    }
    out
}

#[cfg(test)]
mod tests;
