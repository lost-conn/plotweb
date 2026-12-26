//! The scene card's view (phase P, P8b; `docs/phase-p8-scene-card.md` §1, §2).
//!
//! Pure, like [`crate::binder_model`]: what a card shows (chips, the status pill, the
//! synopsis and any text another device wrote at the same time), what the pickers
//! offer, which [`CardPatch`] an edit makes, and the rescue's carrying of card work
//! onto the server's copy after a refusal ([`carry_cards`]). The page
//! (`pages::book::scene_card`) renders these and writes through
//! `crate::local_project::set_card`; nothing here touches a signal.
//!
//! **An edit writes only what changed.** Every patch builder answers `None` when the
//! card already holds what was asked, and a patch names only the fields that differ.
//! The server's push check refuses a freshly written POV, setting or cast key naming a
//! node the writer saw have a card of its own, so rewriting a key nobody changed could
//! turn an untouched card into a refusal (§2.9). The rescue follows the same rule.

use std::collections::{BTreeMap, BTreeSet};

use plotweb_common::tree::cards::{self, Status};
use plotweb_common::tree::Tree;
use plotweb_common::{RelativeTime, TimeSpan};
use plotweb_crdt::project::card::{self as card_op, CardPatch};
use plotweb_crdt::project::native::{self, NativeError};
use plotweb_crdt::project::Project;

/// What one node's card holds, as the binder view carries it (so the card redraws
/// exactly when something it shows changed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardData {
    pub pov: Option<String>,
    pub setting: Option<String>,
    /// In the order the members were added (`Card::cast_in_order`).
    pub cast: Vec<String>,
    pub status: Option<String>,
    pub synopsis: Option<String>,
    /// The other texts of a synopsis two devices wrote at once (shown until one is
    /// kept).
    pub also: Vec<String>,
    /// The *When*: the node's own time facets.
    pub span: Option<TimeSpan>,
    pub relative: Option<RelativeTime>,
    /// Not in the trash (a trashed node's card is read only).
    pub live: bool,
}

impl CardData {
    fn of(tree: &Tree, id: &str) -> CardData {
        let Some(record) = tree.record(id) else { return CardData::default() };
        let card = &record.card;
        CardData {
            pov: card.pov.as_ref().map(|n| n.0.clone()),
            setting: card.setting.as_ref().map(|n| n.0.clone()),
            cast: card.cast_in_order(tree).into_iter().map(|n| n.0).collect(),
            status: card.status.clone(),
            synopsis: card.synopsis.clone(),
            also: card.synopsis_also.clone(),
            span: record.facets.span.clone(),
            relative: record.facets.relative.clone(),
            live: tree.is_live(id),
        }
    }

    /// Nothing set, the *When* included.
    pub fn is_empty(&self) -> bool {
        self.pov.is_none()
            && self.setting.is_none()
            && self.cast.is_empty()
            && self.status.is_none()
            && self.synopsis.is_none()
            && self.also.is_empty()
            && self.span.is_none()
            && self.relative.is_none()
    }
}

/// What a node a card names is now (§2.5: read by id, nothing rewritten).
#[derive(Clone, Debug, PartialEq)]
pub enum Named {
    /// A live node, with its title.
    Live(String),
    /// In the trash, with its title.
    Trashed(String),
    /// No node of the project has the id (a damaged or hand-edited document).
    Missing,
}

/// Every card of the project (live and trashed nodes with a role), and what each node
/// they name is now. Built with the binder's rows ([`crate::binder_model::build`]).
pub fn collect(tree: &Tree) -> (BTreeMap<String, CardData>, BTreeMap<String, Named>) {
    let mut out = BTreeMap::new();
    let mut named = BTreeMap::new();
    for placed in tree.nodes() {
        let id = placed.record.id.as_str();
        if !cards::has_card(tree, id) {
            continue;
        }
        let data = CardData::of(tree, id);
        let targets = data
            .pov
            .iter()
            .chain(data.setting.iter())
            .chain(data.cast.iter())
            .chain(data.relative.iter().map(|r| &r.note_id));
        for target in targets {
            named.entry(target.clone()).or_insert_with(|| named_of(tree, target));
        }
        out.insert(id.to_string(), data);
    }
    (out, named)
}

fn named_of(tree: &Tree, id: &str) -> Named {
    match tree.record(id) {
        Some(r) if tree.is_live(id) => Named::Live(r.title.clone()),
        Some(r) => Named::Trashed(r.title.clone()),
        None => Named::Missing,
    }
}

// ── Status ───────────────────────────────────────────────────────────────────

/// A status's colour: its place in the project's list, from dim to amber to teal
/// (§2.4), or a key the list no longer has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    First,
    Middle,
    Last,
    Unknown,
}

impl Tone {
    pub fn class(self) -> &'static str {
        match self {
            Tone::First => "s-first",
            Tone::Middle => "s-mid",
            Tone::Last => "s-last",
            Tone::Unknown => "s-unknown",
        }
    }
}

/// A status as shown: its label (the key itself when the list no longer has it) and
/// tone.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusView {
    pub key: String,
    pub label: String,
    pub tone: Tone,
}

pub fn status_view(statuses: &[Status], key: &str) -> StatusView {
    let at = statuses.iter().position(|s| s.key == key);
    let tone = match at {
        None => Tone::Unknown,
        Some(0) => Tone::First,
        Some(i) if i + 1 == statuses.len() => Tone::Last,
        Some(_) => Tone::Middle,
    };
    let label = at.map(|i| statuses[i].label.clone()).unwrap_or_else(|| key.to_string());
    StatusView { key: key.to_string(), label, tone }
}

// ── The status list editor (P8d) ─────────────────────────────────────────────

/// One edit of the project's status list, as the manuscript view's editor makes it.
#[derive(Clone, Debug, PartialEq)]
pub enum ListEdit {
    /// Show status `key` as `label` (every scene that has it reads the new label).
    Rename { key: String, label: String },
    /// A new status at the end, its key made from its label (`cards::status_key`) and
    /// free of the list's keys **and** of `held`, the keys scenes carry
    /// ([`held_keys`]): a new status never takes over a removed one's scenes (only
    /// **Add back** re-adopts a key, [`add_back`]).
    Add { label: String, held: Vec<String> },
    /// Take `key` out of the list (its scenes keep it, and show it as it is).
    Remove { key: String },
    /// One place up (`-1`) or down (`1`): a status's colour is its place.
    Move { key: String, by: isize },
}

/// The list after `edit`, or `None` when there is nothing to write (a label left as it
/// was or left empty, a status not in the list, a move past either end). What it gives
/// always passes `cards::check_status_list` when `list` does: keys are never changed,
/// and a new one is made to fit and to be free.
pub fn edit_list(list: &[Status], edit: ListEdit) -> Option<Vec<Status>> {
    let at = |key: &str| list.iter().position(|s| s.key == key);
    let mut out = list.to_vec();
    match edit {
        ListEdit::Rename { key, label } => {
            let i = at(&key)?;
            let label = label.trim();
            if label.is_empty() || out[i].label == label {
                return None;
            }
            out[i].label = label.to_string();
        }
        ListEdit::Add { label, held } => {
            let label = label.trim();
            if label.is_empty() {
                return None;
            }
            let mut taken = list.to_vec();
            taken.extend(held.iter().map(|k| Status { key: k.clone(), label: k.clone() }));
            out.push(Status { key: cards::status_key(label, &taken), label: label.to_string() });
        }
        ListEdit::Remove { key } => {
            out.remove(at(&key)?);
        }
        ListEdit::Move { key, by } => {
            let i = at(&key)?;
            let to = i.checked_add_signed(by).filter(|t| *t < list.len() && *t != i)?;
            let s = out.remove(i);
            out.insert(to, s);
        }
    }
    Some(out)
}

/// How many live scenes hold each status key (the editor says what a removal leaves).
pub fn status_uses(binder: &crate::binder_model::BinderView) -> BTreeMap<String, usize> {
    let mut out = BTreeMap::new();
    for card in binder.cards.values().filter(|c| c.live) {
        if let Some(key) = &card.status {
            *out.entry(key.clone()).or_insert(0) += 1;
        }
    }
    out
}

/// Every status key a card holds, a trashed scene's too (it may come back): what a new
/// status's key must not be ([`ListEdit::Add`]).
pub fn held_keys(binder: &crate::binder_model::BinderView) -> Vec<String> {
    let keys: std::collections::BTreeSet<&str> = binder.cards.values().filter_map(|c| c.status.as_deref()).collect();
    keys.into_iter().map(str::to_string).collect()
}

/// The keys live scenes hold that the list no longer has, with how many hold each: what
/// the editor offers to add back.
pub fn stray_statuses(binder: &crate::binder_model::BinderView) -> Vec<(String, usize)> {
    status_uses(binder)
        .into_iter()
        .filter(|(k, _)| !binder.statuses.iter().any(|s| s.key == *k))
        .collect()
}

/// A stray key added back to the list: under its own key (so its scenes take it
/// again), labelled as the key; `None` if the list has it, or it would not be a key the
/// list may hold.
pub fn add_back(list: &[Status], key: &str) -> Option<Vec<Status>> {
    if list.iter().any(|s| s.key == key) {
        return None;
    }
    let mut out = list.to_vec();
    out.push(Status { key: key.to_string(), label: key.to_string() });
    cards::check_status_list(&out).ok()?;
    Some(out)
}

/// The status list (P8d) carried onto the server's copy in the rescue after a refusal
/// (`local_book::rescue`): this device's additions, removals and renames over the list
/// both copies last shared (`cards::carry_status_list`, reorders too), written only if
/// it changes `fresh`'s list. What both sides changed keeps the server's, one line each
/// (a name, a removal against a rename, the order); a list the op would refuse (none is
/// expected) is left as the server's, one line.
pub fn carry_statuses(base: &Project, ours: &Project, fresh: &mut Project) -> Vec<String> {
    let (base, ours_list) = (base.statuses(), ours.statuses());
    if base == ours_list {
        return Vec::new();
    }
    let theirs = fresh.statuses();
    let (list, conflicts) = cards::carry_status_list(&base, &ours_list, &theirs);
    let mut lines: Vec<String> = conflicts
        .into_iter()
        .map(|c| match c {
            cards::ListConflict::Renamed { ours } => {
                format!("the status name \"{ours}\" (it was changed on the server too; the server's is kept)")
            }
            cards::ListConflict::RemovedHereRenamedThere { theirs } => {
                format!("removing the status \"{theirs}\" (it was renamed on the server, so it stays)")
            }
            cards::ListConflict::RenamedHereRemovedThere { ours } => {
                format!("the status name \"{ours}\" (that status was removed on the server)")
            }
            cards::ListConflict::Order => {
                "the order of the statuses (it was changed on the server too; the server's is kept)".to_string()
            }
        })
        .collect();
    if list != theirs && card_op::set_statuses(fresh, &list).is_err() {
        lines.push("the changes made here to the status list".to_string());
    }
    lines
}

// ── The card ─────────────────────────────────────────────────────────────────

/// What a chip naming a note shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Chip {
    pub id: String,
    pub named: Named,
}

impl Chip {
    /// The chip's value: the note's title, "(in the trash)" after it, or a dim line for
    /// an id the project does not have.
    pub fn shown(&self) -> String {
        match &self.named {
            Named::Live(t) => untitled(t),
            Named::Trashed(t) => format!("{} (in the trash)", untitled(t)),
            Named::Missing => "A note that is no longer here".to_string(),
        }
    }

    /// A click on the value opens the note (a trashed or missing one has nothing to
    /// open: its ▾ offers Restore or Remove).
    pub fn opens(&self) -> bool {
        matches!(self.named, Named::Live(_))
    }

    pub fn class(&self) -> &'static str {
        match self.named {
            Named::Live(_) => "",
            Named::Trashed(_) => " gone",
            Named::Missing => " missing",
        }
    }
}

fn untitled(t: &str) -> String {
    if t.is_empty() { "Untitled".to_string() } else { t.to_string() }
}

/// One card, as the editor shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct CardView {
    pub id: String,
    /// Live (a trashed node's card is shown read only).
    pub editable: bool,
    pub pov: Option<Chip>,
    pub setting: Option<Chip>,
    /// The cast without the POV (named twice, the chip shows once).
    pub cast: Vec<Chip>,
    pub status: Option<StatusView>,
    pub synopsis: Option<String>,
    pub also: Vec<String>,
    pub data: CardData,
}

/// Node `id`'s card from the binder view; `None` for a node without one.
pub fn view(binder: &crate::binder_model::BinderView, id: &str) -> Option<CardView> {
    let data = binder.cards.get(id)?.clone();
    let chip = |target: &String| Chip {
        id: target.clone(),
        named: binder.named.get(target).cloned().unwrap_or(Named::Missing),
    };
    Some(CardView {
        id: id.to_string(),
        editable: data.live,
        pov: data.pov.as_ref().map(chip),
        setting: data.setting.as_ref().map(chip),
        cast: data.cast.iter().filter(|c| Some(*c) != data.pov.as_ref()).map(chip).collect(),
        status: data.status.as_deref().map(|k| status_view(&binder.statuses, k)),
        synopsis: data.synopsis.clone(),
        also: data.also.clone(),
        data,
    })
}

/// The folded line a phone shows under the title (§1.3): POV, When and the status, as
/// (label, value) pairs; the status is given apart (a pill). `when` is the *When* as
/// the calendar writes it ("" when there is none).
pub fn folded(card: &CardView, when: &str) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    if let Some(pov) = &card.pov {
        out.push(("POV", pov.shown()));
    }
    if !when.is_empty() {
        out.push(("When", when.to_string()));
    }
    out
}

// ── Its place in the header ──────────────────────────────────────────────────

/// Where the card stands in the editor's header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaderPlace {
    /// At the right of the title, which has this many px (its back arrow included).
    Beside(u32),
    /// Under the title, the header's whole width.
    Below,
}

/// What the header has to find room for beside the title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CardShape<'a> {
    /// The one line of a short pane.
    Folded,
    /// The chips' widths ([`chip_px`]), and the synopsis.
    Whole(&'a [f32]),
    /// Two devices' synopses, both to be read.
    Conflict,
}

/// Its back arrow included: the least a title has beside a card, what one is never cut below
/// (a shorter one has what it needs), and what none is given beyond.
const TITLE_LEAST: f32 = 160.0;
const TITLE_MIN: f32 = 240.0;
const TITLE_MAX: f32 = 520.0;
/// The narrowest a synopsis is worth reading in, and a folded card.
const CARD_MIN: f32 = 420.0;
const FOLD_MIN: f32 = 220.0;
/// The header's own: its padding, the gap before the card, the collapse button.
const HEADER_OWN: f32 = 108.0;
/// Between two chips, and the widest one is drawn (`.scene-card .sc-chip`).
const CHIP_GAP: f32 = 6.0;
const CHIP_MAX: f32 = 280.0;

/// About how wide a chip is drawn: a guess from its letters, on the wide side, so that the
/// place is known before anything is drawn. Wrong, a chip is on a line more or fewer.
pub fn chip_px(label: &str, value: &str, edit: bool) -> f32 {
    let letters = (label.chars().count() + value.chars().count()) as f32;
    (letters * 7.4 + 24.0 + if edit { 20.0 } else { 0.0 }).min(CHIP_MAX)
}

/// How many lines chips this wide take in `width`.
fn lines(chips: &[f32], width: f32) -> usize {
    let (mut lines, mut at) = (1, 0.0);
    for chip in chips {
        if at > 0.0 && at + chip > width {
            lines += 1;
            at = 0.0;
        }
        at += chip + CHIP_GAP;
    }
    lines
}

/// The card's place in the header of a pane drawn `pane` px wide. What gives way, in this
/// order: the title, down to its least; the chips, onto a second line; and then the card
/// goes under the title.
pub fn header_place(pane: f32, title: &str, card: CardShape) -> HeaderPlace {
    let room = pane - HEADER_OWN;
    // In steps, so that not every letter typed in the title moves the card.
    let wanted = ((title.chars().count() as f32 * 9.0 + 80.0) / 40.0).ceil() * 40.0;
    let least = wanted.clamp(TITLE_LEAST, TITLE_MIN);
    let wanted = wanted.clamp(TITLE_MIN, TITLE_MAX);
    let beside = |card: f32| HeaderPlace::Beside(wanted.min(room - card).max(least).floor() as u32);
    match card {
        CardShape::Conflict => HeaderPlace::Below,
        CardShape::Folded if room - FOLD_MIN < least => HeaderPlace::Below,
        CardShape::Folded => beside(FOLD_MIN),
        CardShape::Whole(chips) => {
            let one_line = chips.iter().map(|c| c + CHIP_GAP).sum::<f32>().max(CARD_MIN);
            if room - one_line >= least {
                beside(one_line)
            } else if room - CARD_MIN < least || lines(chips, room - least) > 2 {
                HeaderPlace::Below
            } else if room - wanted >= CARD_MIN && lines(chips, room - wanted) <= 2 {
                HeaderPlace::Beside(wanted as u32)
            } else {
                HeaderPlace::Beside(least as u32)
            }
        }
    }
}

/// How many lines the synopsis field opens with in `width` px: enough for `text`, within
/// reason.
pub fn field_rows(text: &str, width: f32) -> usize {
    let per_line = ((width - 18.0) / 7.0).max(20.0);
    let lines: f32 = text.split('\n').map(|l| (l.chars().count() as f32 / per_line).ceil().max(1.0)).sum();
    (lines as usize).clamp(2, 10)
}

/// The binder row's tooltip line for a card: "draft · POV Ines Varga" (Q6).
pub fn row_tip(status: Option<&StatusView>, pov: Option<&str>) -> String {
    let mut parts = Vec::new();
    if let Some(s) = status {
        parts.push(s.label.clone());
    }
    if let Some(p) = pov {
        parts.push(format!("POV {}", untitled(p)));
    }
    parts.join(" \u{b7} ")
}

// ── Pickers ──────────────────────────────────────────────────────────────────

/// Which part of a card a picker edits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    Pov,
    Setting,
    /// A cast member's ▾ (`Some`: replace or remove that member) or **+ With** (`None`).
    Cast(Option<String>),
    Status,
    When,
}

impl Field {
    pub fn label(&self) -> &'static str {
        match self {
            Field::Pov => "POV",
            Field::Setting => "Where",
            Field::Cast(_) => "With",
            Field::Status => "Status",
            Field::When => "When",
        }
    }

    /// The note the field names now, if it names one.
    pub fn current<'a>(&'a self, data: &'a CardData) -> Option<&'a String> {
        match self {
            Field::Pov => data.pov.as_ref(),
            Field::Setting => data.setting.as_ref(),
            Field::Cast(member) => member.as_ref(),
            Field::Status | Field::When => None,
        }
    }
}

/// A note a picker offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub entity: bool,
}

/// What POV, setting and cast may name for scene `scene` (Q4 (b)): every note without a
/// card of its own (wherever it is filed; never a scene, nor the scene itself),
/// entities first, then the rest, each by title; narrowed to titles containing `query`
/// (case and spacing ignored).
pub fn candidates(tree: &Tree, scene: &str, query: &str) -> Vec<Candidate> {
    let want = plotweb_common::fold_token(query);
    let mut out: Vec<Candidate> = native::notes(tree)
        .into_iter()
        .filter(|id| id != scene && !cards::has_card(tree, id))
        .filter_map(|id| {
            let r = tree.record(&id)?;
            Some(Candidate { title: r.title.clone(), entity: r.facets.entity, id })
        })
        .filter(|c| want.is_empty() || plotweb_common::fold_token(&c.title).contains(&want))
        .collect();
    out.sort_by(|a, b| {
        (!a.entity, a.title.to_lowercase(), &a.id).cmp(&(!b.entity, b.title.to_lowercase(), &b.id))
    });
    out
}

/// The "New note: …" a picker offers for what was typed: `None` when nothing is typed
/// or a candidate already has that title.
pub fn offers_new(query: &str, candidates: &[Candidate]) -> Option<String> {
    let name = query.trim();
    let key = plotweb_common::fold_token(name);
    if key.is_empty() || candidates.iter().any(|c| plotweb_common::fold_token(&c.title) == key) {
        return None;
    }
    Some(name.to_string())
}

// ── Patches: only what changes ───────────────────────────────────────────────

/// Picking note `pick` in `field`'s picker; `None` when the card already says so.
pub fn pick_patch(data: &CardData, field: &Field, pick: &str) -> Option<CardPatch> {
    let pick = pick.to_string();
    match field {
        Field::Pov if data.pov.as_ref() != Some(&pick) => {
            Some(CardPatch { pov: Some(Some(pick)), ..Default::default() })
        }
        Field::Setting if data.setting.as_ref() != Some(&pick) => {
            Some(CardPatch { setting: Some(Some(pick)), ..Default::default() })
        }
        Field::Cast(None) if !data.cast.contains(&pick) => {
            Some(CardPatch { cast_add: vec![pick], ..Default::default() })
        }
        Field::Cast(Some(old)) if *old != pick => {
            let cast_add = if data.cast.contains(&pick) { Vec::new() } else { vec![pick] };
            Some(CardPatch { cast_remove: vec![old.clone()], cast_add, ..Default::default() })
        }
        _ => None,
    }
}

/// **Remove** in `field`'s picker; `None` when there is nothing to take off.
pub fn remove_patch(data: &CardData, field: &Field) -> Option<CardPatch> {
    match field {
        Field::Pov => data.pov.as_ref().map(|_| CardPatch { pov: Some(None), ..Default::default() }),
        Field::Setting => data.setting.as_ref().map(|_| CardPatch { setting: Some(None), ..Default::default() }),
        Field::Cast(Some(m)) if data.cast.contains(m) => {
            Some(CardPatch { cast_remove: vec![m.clone()], ..Default::default() })
        }
        Field::Cast(_) => None,
        Field::Status => data.status.as_ref().map(|_| CardPatch { status: Some(None), ..Default::default() }),
        Field::When => (data.span.is_some() || data.relative.is_some()).then(|| CardPatch {
            span: data.span.as_ref().map(|_| None),
            relative: data.relative.as_ref().map(|_| None),
            ..Default::default()
        }),
    }
}

/// A status picked (`None`: no status); `None` when it already has it.
pub fn status_patch(data: &CardData, key: Option<&str>) -> Option<CardPatch> {
    (data.status.as_deref() != key)
        .then(|| CardPatch { status: Some(key.map(str::to_string)), ..Default::default() })
}

/// The synopsis as typed; `None` when it reads as what the card holds (an empty or
/// blank text is no synopsis). Typing the winning text again does not settle a
/// conflict: keeping one is the author's explicit choice ([`keep_synopsis`]).
pub fn synopsis_patch(data: &CardData, text: &str) -> Option<CardPatch> {
    let (text, _) = cap_synopsis(text);
    let want = (!text.trim().is_empty()).then_some(text);
    (want != data.synopsis).then(|| CardPatch { synopsis: Some(want), ..Default::default() })
}

/// Escape in the synopsis field: put back `was` (what the synopsis said when the field
/// opened) only if the card still holds exactly what this field session last wrote
/// (`saved`; `None` when it wrote nothing) and no conflict is shown. Anything else (a
/// text from another device that arrived meanwhile, a conflict) is not this field's to
/// undo: the field just closes.
pub fn escape_patch(data: &CardData, was: &str, saved: Option<&Option<String>>) -> Option<CardPatch> {
    let saved = saved?;
    if &data.synopsis != saved || !data.also.is_empty() {
        return None;
    }
    synopsis_patch(data, was)
}

/// Whether a pause in typing saves the synopsis: not while a conflict is shown, so a
/// pause never settles one quietly (Enter, a click away and Keep still do).
pub fn pause_saves(data: &CardData) -> bool {
    data.also.is_empty()
}

/// Said when a synopsis was cut to its limit (the desktop field has no `maxlength`).
pub const SYNOPSIS_CUT_NOTICE: &str =
    "A synopsis holds at most 2,000 characters, so only the first 2,000 were saved.";

/// `text` cut to the synopsis limit ([`cards::MAX_SYNOPSIS_CHARS`] characters), and
/// whether it was cut. A longer one would be refused whole.
pub fn cap_synopsis(text: &str) -> (String, bool) {
    match text.char_indices().nth(cards::MAX_SYNOPSIS_CHARS) {
        Some((at, _)) => (text[..at].to_string(), true),
        None => (text.to_string(), false),
    }
}

/// A POV (or any card target) by name, as the binder's tooltip and the outline show
/// it: its title, "(in the trash)" after a trashed one's, and a note that is gone said
/// so.
pub fn target_name(tree: &Tree, id: &str) -> String {
    match tree.record(id) {
        Some(r) if tree.is_live(id) => untitled(&r.title),
        Some(r) => format!("{} (in the trash)", untitled(&r.title)),
        None => "a note that is no longer here".to_string(),
    }
}

/// What the author is told when a card write is refused, in its own words (the
/// structure notice; `None`: not a card refusal).
pub fn refusal_text(why: &str) -> Option<&'static str> {
    Some(match why {
        w if w == card_op::NOT_A_NOTE => "A scene card can name only a note, not a part of the manuscript.",
        w if w == card_op::UNKNOWN_STATUS => "That status is no longer in this project's list. Pick one from the list.",
        w if w == card_op::BAD_RELATIVE => "A scene can be placed in time only against another note or scene.",
        w if w == card_op::SYNOPSIS_TOO_LONG => "A synopsis holds at most 2,000 characters.",
        w if w == card_op::NO_CARD => "Only a part of the manuscript with a role has a scene card.",
        _ => return None,
    })
}

/// Keep `text` as the synopsis, settling a conflict between two devices' texts (a
/// write even when it is the winner's text).
pub fn keep_synopsis(text: &str) -> CardPatch {
    CardPatch { synopsis: Some(Some(text.to_string())), ..Default::default() }
}

/// The *When* typed into its field (both halves, as the note field writes them); only
/// the halves that change are in the patch, `None` when neither does.
pub fn when_patch(data: &CardData, span: Option<TimeSpan>, relative: Option<RelativeTime>) -> Option<CardPatch> {
    let span = (span != data.span).then_some(span);
    let relative = (relative != data.relative).then_some(relative);
    (span.is_some() || relative.is_some()).then(|| CardPatch { span, relative, ..Default::default() })
}

// ── The rescue after a refusal ───────────────────────────────────────────────

/// This device's card work carried onto `fresh` (the server's copy) after a refused
/// push, as `local_book::rescue_onto` carries the structure (P8b, §8): per node with a
/// card here, per field, three-way over `base` (the state both copies last shared).
/// A field this device did not change is never written (never even put in a patch),
/// whatever the server holds; one only this device changed is written; one both
/// changed differently keeps the server's, with a line. Cast is per member (adds and
/// removals both carried). A node the refusal named keeps the server's card. Each
/// node's fields go in one native change; if that is refused, field by field, and a
/// field still refused is left out with a line. Returns those lines.
pub fn carry_cards(base: &Project, ours: &Project, fresh: &mut Project, refused: &BTreeSet<String>) -> Vec<String> {
    let (bt, ot) = (base.tree(), ours.tree());
    let mut lines = Vec::new();
    for placed in ot.nodes() {
        let id = placed.record.id.as_str();
        if !cards::has_card(&ot, id) {
            continue;
        }
        let mine = CardData::of(&ot, id);
        let was = CardData::of(&bt, id);
        if same_card(&mine, &was) {
            continue;
        }
        let ft = fresh.tree();
        let theirs = CardData::of(&ft, id);
        // The server's title where it has the node (a rename made here may have been set
        // aside with the structure), else the shared state's, else this device's own.
        let title = untitled(
            ft.record(id).or_else(|| bt.record(id)).map_or(placed.record.title.as_str(), |r| r.title.as_str()),
        );
        if refused.contains(id) {
            lines.push(format!("a change to the scene card of \"{title}\" (the server refused it)"));
            continue;
        }
        // A node the server's copy does not have (its structure work set aside, or
        // removed there): one line for the card, not one per field.
        if ft.record(id).is_none() {
            lines.push(format!("the scene card of \"{title}\" (the server's copy does not have it)"));
            continue;
        }
        let (patches, conflicts) = three_way(&was, &mine, &theirs);
        for field in conflicts {
            lines.push(format!(
                "the {field} on the scene card of \"{title}\" (changed on another device too; that change was kept)"
            ));
        }
        if patches.is_empty() {
            continue;
        }
        let whole = patches.iter().fold(CardPatch::default(), |acc, (_, p)| merge(acc, p.clone()));
        if native::apply(fresh, |p| card_op::set(p, id, whole)).is_ok() {
            continue;
        }
        for (field, patch) in patches {
            if let Err(e) = native::apply(fresh, |p| card_op::set(p, id, patch)) {
                let why = match e {
                    NativeError::Refused(why) => why,
                    other => other.to_string(),
                };
                lines.push(format!("the {field} on the scene card of \"{title}\" ({why})"));
            }
        }
    }
    lines
}

/// Card fields compared (`live` is not a field).
fn same_card(a: &CardData, b: &CardData) -> bool {
    CardData { live: false, ..a.clone() } == CardData { live: false, ..b.clone() }
}

/// The per-field patches carrying `mine`'s changes over `was` onto `theirs`, and the
/// names of the fields both sides changed differently.
fn three_way(was: &CardData, mine: &CardData, theirs: &CardData) -> (Vec<(&'static str, CardPatch)>, Vec<&'static str>) {
    let mut patches = Vec::new();
    let mut conflicts = Vec::new();
    // One register: carried if only this device changed it.
    fn register<T: PartialEq + Clone>(was: &T, mine: &T, theirs: &T) -> Result<Option<T>, ()> {
        if mine == was || mine == theirs {
            Ok(None)
        } else if theirs == was {
            Ok(Some(mine.clone()))
        } else {
            Err(())
        }
    }
    let mut field = |name: &'static str, outcome: Result<Option<CardPatch>, ()>| match outcome {
        Ok(Some(p)) => patches.push((name, p)),
        Ok(None) => {}
        Err(()) => conflicts.push(name),
    };
    field("POV", register(&was.pov, &mine.pov, &theirs.pov).map(|v| v.map(|v| CardPatch { pov: Some(v), ..Default::default() })));
    field(
        "setting",
        register(&was.setting, &mine.setting, &theirs.setting)
            .map(|v| v.map(|v| CardPatch { setting: Some(v), ..Default::default() })),
    );
    field(
        "status",
        register(&was.status, &mine.status, &theirs.status)
            .map(|v| v.map(|v| CardPatch { status: Some(v), ..Default::default() })),
    );
    let syn = |d: &CardData| (d.synopsis.clone(), d.also.clone());
    field(
        "synopsis",
        register(&syn(was), &syn(mine), &syn(theirs))
            .map(|v| v.map(|(text, _)| CardPatch { synopsis: Some(text), ..Default::default() })),
    );
    field(
        "time",
        register(&was.span, &mine.span, &theirs.span).map(|v| v.map(|v| CardPatch { span: Some(v), ..Default::default() })),
    );
    field(
        "placing in time",
        register(&was.relative, &mine.relative, &theirs.relative)
            .map(|v| v.map(|v| CardPatch { relative: Some(v), ..Default::default() })),
    );
    // The cast, per member: an add here not on theirs, a removal here still on theirs.
    for member in mine.cast.iter().filter(|m| !was.cast.contains(m) && !theirs.cast.contains(m)) {
        patches.push(("cast", CardPatch { cast_add: vec![member.clone()], ..Default::default() }));
    }
    for member in was.cast.iter().filter(|m| !mine.cast.contains(m) && theirs.cast.contains(m)) {
        patches.push(("cast", CardPatch { cast_remove: vec![member.clone()], ..Default::default() }));
    }
    (patches, conflicts)
}

/// Two patches over different fields as one.
fn merge(a: CardPatch, b: CardPatch) -> CardPatch {
    let mut cast_remove = a.cast_remove;
    cast_remove.extend(b.cast_remove);
    let mut cast_add = a.cast_add;
    cast_add.extend(b.cast_add);
    CardPatch {
        pov: a.pov.or(b.pov),
        setting: a.setting.or(b.setting),
        cast_remove,
        cast_add,
        status: a.status.or(b.status),
        synopsis: a.synopsis.or(b.synopsis),
        span: a.span.or(b.span),
        relative: a.relative.or(b.relative),
    }
}

#[cfg(test)]
mod tests;
