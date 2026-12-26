//! Word count goals in the project document: a manuscript's goal and the words written
//! toward it (the rules are [`plotweb_common::word_goal`]'s, pure).
//!
//! Keys on the manuscript's own settings map, `manuscripts.{root}`, beside `levels` and
//! the rest but no part of [`plotweb_common::tree::ManuscriptMeta`], so a settings write
//! never touches them:
//!
//! - `goal_day`, `goal_week`: the words aimed at, a positive integer; absent = none.
//! - `goal_count`: `"net"` or `"added"`, what counts; absent reads as `"net"`.
//! - `words:{YYYY-MM-DD}:{writer}`: what one writer did that day, the string
//!   `[rev,net,added]` ([`DayWords`]).
//!
//! All optional and additive, so `ROOT.schema` stays 1 and an older build leaves them as
//! they are. **One key per writer per day, and a writer writes only its own**: devices
//! working offline never write one key, so their merge is the exact sum. Where one key
//! still comes to hold two values (a writer's work carried onto the server's copy), the
//! one with the higher `rev` is read, so carrying never counts twice either.
//!
//! The only writers are [`set`] (the author's setting), [`record`] (this writer's
//! entries, whole), [`carry`] (the 409 rescue) and [`super::duplicate`] (a draft takes the
//! goal, never the progress). None relinks: nothing here changes the tree. No reading
//! surface, checkpoint or [`super::check_legacy`] reads any of it, and
//! [`moved_only_bookkeeping`] lets the server keep such a push out of "edited" dates and
//! version history. **Frozen format**: these keys, their shapes and bounds (what
//! `check_push` holds a push to), and "the higher `rev` wins".

use automerge::{AutoCommit, ChangeHash, ObjId, PatchAction, Prop, ROOT, ReadDoc, transaction::Transactable};

use plotweb_common::tree::NodeId;
use plotweb_common::word_goal::{Counting, Day, DayWords, Entries, KEEP_DAYS, WordGoal, is_goal, is_writer};

use super::native::NativeError;
use super::{Project, ProjectError, cast_order, get_obj, get_str};

const DAY: &str = "goal_day";
const WEEK: &str = "goal_week";
const COUNT: &str = "goal_count";
/// What every progress key starts with.
const WORDS: &str = "words:";

/// [`set`]: the manuscript is not in the project.
pub(super) const NO_MANUSCRIPT: &str = "that manuscript is not in this project";

fn words_key(day: Day, writer: &str) -> String {
    format!("{WORDS}{day}:{writer}")
}

fn parse_words_key(key: &str) -> Option<(Day, String)> {
    let (day, writer) = key.strip_prefix(WORDS)?.split_once(':')?;
    Some((Day::parse(day)?, writer.to_string())).filter(|_| is_writer(writer))
}

/// Whether a key of a manuscript's map is one of this module's.
fn is_goal_key(key: &str) -> bool {
    matches!(key, DAY | WEEK | COUNT) || key.starts_with(WORDS)
}

pub(super) fn manuscript_obj(doc: &AutoCommit, root: &str) -> Option<ObjId> {
    get_obj(doc, &get_obj(doc, &ROOT, "manuscripts")?, root)
}

/// A progress key's entry: of the values it holds, the one written last.
fn read_words(doc: &AutoCommit, obj: &ObjId, key: &str) -> Option<DayWords> {
    doc.get_all(obj, key)
        .ok()?
        .into_iter()
        .filter_map(|(v, _)| v.to_str().and_then(DayWords::from_json))
        .reduce(DayWords::later)
}

fn read_goal(doc: &AutoCommit, obj: &ObjId) -> WordGoal {
    let words = |key: &str| {
        let (value, _) = doc.get(obj, key).ok().flatten()?;
        cast_order(&value).filter(|n| is_goal(*n))
    };
    WordGoal {
        daily: words(DAY),
        weekly: words(WEEK),
        counting: get_str(doc, obj, COUNT).and_then(|w| Counting::parse(&w)).unwrap_or_default(),
    }
}

/// Manuscript `root`'s goal; none set for one the project does not have.
pub fn goal(p: &Project, root: &str) -> WordGoal {
    manuscript_obj(p.doc(), root).map(|obj| read_goal(p.doc(), &obj)).unwrap_or_default()
}

/// Every entry of manuscript `root`'s progress, as stored (what does not read is left
/// out).
pub fn entries(p: &Project, root: &str) -> Entries {
    let Some(obj) = manuscript_obj(p.doc(), root) else { return Entries::new() };
    p.doc()
        .keys(&obj)
        .filter_map(|key| Some((parse_words_key(&key)?, read_words(p.doc(), &obj, &key)?)))
        .collect()
}

/// Set manuscript `root`'s goal, or with nothing in it remove it. Writes only what
/// differs. Entries already written stay: a goal set again the same day counts on.
pub fn set(p: &mut Project, root: &str, want: &WordGoal) -> Result<(), NativeError> {
    if [want.daily, want.weekly].into_iter().flatten().any(|n| !is_goal(n)) {
        return Err(NativeError::Refused("a goal is between 1 and 1,000,000 words".to_string()));
    }
    let obj = manuscript_obj(p.doc(), root).ok_or_else(|| NativeError::Refused(NO_MANUSCRIPT.to_string()))?;
    let have = read_goal(p.doc(), &obj);
    for (key, have, want) in [(DAY, have.daily, want.daily), (WEEK, have.weekly, want.weekly)] {
        match want {
            Some(n) if have != want => p.doc.put(&obj, key, n).map_err(ProjectError::from)?,
            None if holds(p.doc(), &obj, key) => p.doc.delete(&obj, key).map_err(ProjectError::from)?,
            _ => {}
        }
    }
    if !want.is_set() {
        if holds(p.doc(), &obj, COUNT) {
            p.doc.delete(&obj, COUNT).map_err(ProjectError::from)?;
        }
    } else if have.counting != want.counting || !holds(p.doc(), &obj, COUNT) {
        p.doc.put(&obj, COUNT, want.counting.as_str()).map_err(ProjectError::from)?;
    }
    Ok(())
}

pub(super) fn holds(doc: &AutoCommit, obj: &ObjId, key: &str) -> bool {
    doc.get(obj, key).ok().flatten().is_some()
}

/// Write a writer's own `mine` into manuscript `root`'s progress: each entry whole,
/// where it is later than the one stored, so writing one twice changes nothing. Then
/// drops entries more than [`KEEP_DAYS`] older than `today` (anyone's: nothing reads
/// them). Nothing for a manuscript with no goal, or an entry `check_push` would refuse.
pub fn record(p: &mut Project, root: &str, mine: &Entries, today: Day) -> Result<(), NativeError> {
    let Some(obj) = manuscript_obj(p.doc(), root).filter(|obj| read_goal(p.doc(), obj).is_set()) else {
        return Ok(());
    };
    if !merge_entries(p, &obj, mine)? {
        return Ok(());
    }
    let old: Vec<String> = p
        .doc()
        .keys(&obj)
        .filter(|key| parse_words_key(key).is_some_and(|(day, _)| day.0 < today.0 - KEEP_DAYS))
        .collect();
    for key in old {
        p.doc.delete(&obj, key.as_str()).map_err(ProjectError::from)?;
    }
    Ok(())
}

/// Put each of `from` that is later than what `obj` holds. Whether any was.
fn merge_entries(p: &mut Project, obj: &ObjId, from: &Entries) -> Result<bool, NativeError> {
    let mut wrote = false;
    for ((day, writer), words) in from {
        let key = words_key(*day, writer);
        let json = words.to_json();
        if parse_words_key(&key).is_none() || DayWords::from_json(&json).is_none() {
            continue;
        }
        let have = read_words(p.doc(), obj, &key);
        if have.is_none_or(|have| have != *words && have.later(*words) == *words) {
            p.doc.put(obj, key.as_str(), json).map_err(ProjectError::from)?;
            wrote = true;
        }
    }
    Ok(wrote)
}

/// Carry onto `fresh` (the server's copy) what `ours` did to goals and progress since
/// `base`, the state both last shared: a goal changed here and not there, and every
/// entry written here (the later copy of each, so none is lost or counted twice).
pub fn carry(base: &Project, ours: &Project, fresh: &mut Project) -> Result<(), NativeError> {
    fresh.change(|fresh| {
        for root in ours.manuscripts().keys().map(NodeId::as_str) {
            let Some(obj) = manuscript_obj(fresh.doc(), root) else { continue };
            let (was, now) = (goal(base, root), goal(ours, root));
            if was != now && goal(fresh, root) == was {
                set(fresh, root, &now)?;
            }
            let had = entries(base, root);
            let mine = entries(ours, root).into_iter().filter(|(k, w)| had.get(k) != Some(w)).collect();
            merge_entries(fresh, &obj, &mine)?;
        }
        Ok(())
    })
}

/// Whether everything that changed in `doc` since `before` is this module's keys or new
/// beta links' defaults ([`super::link_defaults`]) or a manuscript's spellcheck switch
/// ([`super::spellcheck`]), and something did: bookkeeping, not an
/// edit of the project.
pub fn moved_only_bookkeeping(doc: &mut AutoCommit, before: &[ChangeHash]) -> bool {
    let is_bookkeeping = |key: &str| is_goal_key(key) || super::link_defaults::is_key(key) || super::spellcheck::is_key(key);
    let now = doc.get_heads();
    let patches = doc.diff(before, &now);
    !patches.is_empty()
        && patches.iter().all(|patch| {
            let on_a_manuscript = matches!(
                patch.path.as_slice(),
                [(_, Prop::Map(section)), (_, Prop::Map(_))] if section == "manuscripts"
            );
            on_a_manuscript
                && match &patch.action {
                    PatchAction::PutMap { key, .. } | PatchAction::DeleteMap { key } => is_bookkeeping(key),
                    PatchAction::Conflict { prop: Prop::Map(key) } => is_bookkeeping(key),
                    _ => false,
                }
        })
}

/// The goal keys `after` holds a value for that `before` did not and that breaks this
/// module's format, as `(manuscript, key)` ([`super::check_push`]).
pub(super) fn bad_writes(before: &AutoCommit, after: &AutoCommit) -> Vec<(String, String)> {
    let mut bad = Vec::new();
    let Some(all) = get_obj(after, &ROOT, "manuscripts") else { return bad };
    for root in after.keys(&all) {
        let Some(obj) = get_obj(after, &all, &root) else { continue };
        let was = manuscript_obj(before, &root);
        for key in after.keys(&obj).filter(|k| is_goal_key(k)) {
            let old: Vec<ObjId> = was
                .as_ref()
                .and_then(|was| before.get_all(was, key.as_str()).ok())
                .unwrap_or_default()
                .into_iter()
                .map(|(_, op)| op)
                .collect();
            let reads = |value: &automerge::Value<'_>| match key.as_str() {
                DAY | WEEK => cast_order(value).is_some_and(is_goal),
                COUNT => value.to_str().is_some_and(|w| Counting::parse(w).is_some()),
                _ => parse_words_key(&key).is_some() && value.to_str().is_some_and(|w| DayWords::from_json(w).is_some()),
            };
            let values = after.get_all(&obj, key.as_str()).unwrap_or_default();
            if values.iter().any(|(value, op)| !old.contains(op) && !reads(value)) {
                bad.push((root.clone(), key.clone()));
            }
        }
    }
    bad
}

#[cfg(test)]
mod tests;
