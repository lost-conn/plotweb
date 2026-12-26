//! A project's list of presets as the author edits it, and as edits of two copies are put
//! together after a refused push. Pure; `plotweb_crdt::project::presets` stores what comes out.
//!
//! # An edit and what it meets
//!
//! An edit says what it changes ([`Change`]), never the whole preset as some row last showed
//! it, and is made on the preset as it is held at that moment:
//!
//! | the preset meanwhile | a change | a move | a delete | its Undo |
//! | --- | --- | --- | --- | --- |
//! | is as it was | made | made | made | the same id back |
//! | was changed elsewhere, in another field | made, theirs kept | made | made | |
//! | is gone (deleted elsewhere) | refused, and said | nothing | nothing | the same id back |
//! | is there again (edited elsewhere) | | | | theirs stays |
//!
//! # Two copies ([`carry`])
//!
//! Three-way, per preset and field, over the list both last shared. What both changed keeps the
//! other copy's and is named ([`Clash`]); a delete gives way to an edit, on either side.

use super::{Look, MAX_ORDER, MOST, Preset};

/// One field of a preset, as the author sets it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Name(String),
    /// `None`: as the text around it.
    Font(Option<String>),
    /// A step's key; `None`: as the text around it.
    Size(Option<String>),
}

impl Change {
    pub fn on(self, preset: &mut Preset) {
        match self {
            Change::Name(name) => preset.name = name,
            Change::Font(font) => preset.look.font = font,
            Change::Size(size) => preset.look.size = size,
        }
    }
}

/// The preset's place among the listed.
fn place(p: &Preset) -> (u64, &str) {
    (p.order, &p.id)
}

/// Give `list` orders that list it as it stands, changing as few as will do.
fn settle(list: &mut [Preset]) {
    for i in 1..list.len() {
        if place(&list[i]) <= place(&list[i - 1]) {
            list[i].order = list[i - 1].order + 1;
        }
    }
    if list.last().is_some_and(|p| p.order > MAX_ORDER) {
        for (i, p) in list.iter_mut().enumerate() {
            p.order = i as u64;
        }
    }
}

/// `list` with a new preset at its end.
pub fn with_new(list: &[Preset], id: &str, name: &str, look: Look) -> Vec<Preset> {
    let mut out = list.to_vec();
    out.push(Preset { id: id.to_string(), name: name.to_string(), look, order: 0 });
    settle(&mut out);
    out
}

/// `list` with the preset `id` one place up or down; as it was when there is none, or no place.
pub fn moved(list: &[Preset], id: &str, up: bool) -> Vec<Preset> {
    let mut out = list.to_vec();
    let at = out.iter().position(|p| p.id == id);
    let to = at.and_then(|at| if up { at.checked_sub(1) } else { Some(at + 1).filter(|to| *to < out.len()) });
    if let (Some(at), Some(to)) = (at, to) {
        out.swap(at, to);
        settle(&mut out);
    }
    out
}

/// The part of a preset both copies changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Name,
    Font,
    Size,
}

/// What [`carry`] could not make: the other copy's side is what is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Clash {
    /// Both copies changed this of the preset (named as the other copy has it).
    Changed { theirs: String, field: Field },
    /// Deleted here, changed there: it stays.
    DeletedHere { theirs: String },
    /// Changed here, deleted there: it stays deleted.
    DeletedThere { ours: String },
    /// Made here, and the other copy has all there may be.
    TooMany { ours: String },
    /// Both copies reordered the list, differently.
    Order,
}

/// The list edited here (`ours`) carried onto another copy's (`theirs`), both from the list
/// they last shared (`base`).
pub fn carry(base: &[Preset], ours: &[Preset], theirs: &[Preset]) -> (Vec<Preset>, Vec<Clash>) {
    let find = |list: &[Preset], id: &str| list.iter().position(|p| p.id == id);
    let same = |a: &Preset, b: &Preset| (&a.name, &a.look) == (&b.name, &b.look);
    let mut out = theirs.to_vec();
    let mut clashes = Vec::new();
    for gone in base.iter().filter(|b| find(ours, &b.id).is_none()) {
        match find(&out, &gone.id) {
            Some(at) if same(&out[at], gone) => {
                out.remove(at);
            }
            Some(at) => clashes.push(Clash::DeletedHere { theirs: out[at].name.clone() }),
            None => {}
        }
    }
    for (i, mine) in ours.iter().enumerate() {
        match (find(base, &mine.id).map(|b| &base[b]), find(&out, &mine.id)) {
            (Some(was), Some(at)) => {
                let held = &mut out[at];
                let mut clash = Vec::new();
                three_way(&was.name, &mine.name, &mut held.name, Field::Name, &mut clash);
                three_way(&was.look.font, &mine.look.font, &mut held.look.font, Field::Font, &mut clash);
                three_way(&was.look.size, &mine.look.size, &mut held.look.size, Field::Size, &mut clash);
                clashes.extend(clash.into_iter().map(|field| Clash::Changed { theirs: held.name.clone(), field }));
            }
            (Some(was), None) if !same(was, mine) => clashes.push(Clash::DeletedThere { ours: mine.name.clone() }),
            (None, None) if out.len() >= MOST => clashes.push(Clash::TooMany { ours: mine.name.clone() }),
            (None, None) => {
                let after = ours[..i].iter().rev().find_map(|p| find(&out, &p.id));
                out.insert(after.map_or(0, |at| at + 1), mine.clone());
            }
            _ => {}
        }
    }
    // The order, over what all three hold.
    let order = |list: &[Preset]| -> Vec<String> {
        let shared = |p: &&Preset| [base, ours, theirs].iter().all(|l| find(l, &p.id).is_some());
        list.iter().filter(shared).map(|p| p.id.clone()).collect()
    };
    let (b, o, t) = (order(base), order(ours), order(theirs));
    if o != b && o != t {
        if t == b {
            let mut sorted: Vec<Preset> = ours.iter().filter_map(|p| find(&out, &p.id).map(|at| out[at].clone())).collect();
            for (i, p) in out.iter().enumerate() {
                if find(&sorted, &p.id).is_none() {
                    let after = out[..i].iter().rev().find_map(|prev| find(&sorted, &prev.id));
                    sorted.insert(after.map_or(0, |at| at + 1), p.clone());
                }
            }
            out = sorted;
        } else {
            clashes.push(Clash::Order);
        }
    }
    settle(&mut out);
    (out, clashes)
}

/// `held` (theirs) takes `mine` where only this copy changed it.
fn three_way<T: PartialEq + Clone>(was: &T, mine: &T, held: &mut T, field: Field, clash: &mut Vec<Field>) {
    if mine == was || mine == held {
        return;
    }
    if held == was {
        *held = mine.clone();
    } else {
        clash.push(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preset(id: &str, order: u64) -> Preset {
        Preset { id: id.into(), name: id.to_uppercase(), look: Look::default(), order }
    }

    fn abc() -> Vec<Preset> {
        vec![preset("a", 0), preset("b", 1), preset("c", 2)]
    }

    fn ids(list: &[Preset]) -> String {
        // As a project would list them again, from the orders alone.
        let mut list = list.to_vec();
        list.sort_by(|a, b| place(a).cmp(&place(b)));
        list.iter().map(|p| p.id.as_str()).collect()
    }

    fn set(list: &[Preset], id: &str, change: Change) -> Vec<Preset> {
        let mut out = list.to_vec();
        change.on(out.iter_mut().find(|p| p.id == id).unwrap());
        out
    }

    fn without(list: &[Preset], id: &str) -> Vec<Preset> {
        list.iter().filter(|p| p.id != id).cloned().collect()
    }

    fn font(name: &str) -> Change {
        Change::Font(Some(name.into()))
    }

    #[test]
    fn a_move_and_an_add_keep_their_places_when_read_again() {
        assert_eq!(ids(&moved(&abc(), "c", true)), "acb");
        assert_eq!(ids(&moved(&abc(), "a", false)), "bac");
        for (id, up) in [("a", true), ("c", false), ("gone", true)] {
            assert_eq!(moved(&abc(), id, up), abc());
        }
        // Two devices gave the same order: still parted by a move.
        let tied = vec![preset("a", 1), preset("b", 1), preset("c", 1)];
        assert_eq!(ids(&moved(&tied, "b", true)), "bac");
        assert_eq!(ids(&with_new(&tied, "0", "New", Look::default())), "abc0");
        assert_eq!(ids(&with_new(&[], "x", "New", Look::default())), "x");
        let far = vec![preset("a", 4), preset("b", MAX_ORDER)];
        let more = with_new(&far, "c", "New", Look::default());
        assert_eq!(ids(&more), "abc");
        assert!(more.iter().all(|p| p.order <= MAX_ORDER));
    }

    #[test]
    fn what_only_this_copy_did_is_made() {
        let mut ours = set(&abc(), "a", font("Lora"));
        ours = set(&without(&ours, "b"), "c", Change::Size(Some("huge".into())));
        ours = with_new(&ours, "d", "D", Look::default());
        let theirs = with_new(&set(&abc(), "a", Change::Name("Letter".into())), "e", "E", Look::default());
        let (got, clashes) = carry(&abc(), &ours, &theirs);
        assert_eq!(clashes, []);
        assert_eq!(ids(&got), "acde");
        assert_eq!((got[0].name.as_str(), got[0].look.family()), ("Letter", Some("Lora")));
        assert_eq!(got[1].look.size.as_deref(), Some("huge"));
        // Nothing done here: theirs, to the letter. Carried again: nothing more.
        assert_eq!(carry(&abc(), &abc(), &theirs), (theirs.clone(), vec![]));
        assert_eq!(carry(&abc(), &ours, &got), (got.clone(), vec![]));
    }

    #[test]
    fn a_clash_keeps_theirs_and_is_named() {
        let of = |ours: &[Preset], theirs: &[Preset]| {
            let (got, clashes) = carry(&abc(), ours, theirs);
            assert_eq!(got, theirs, "{clashes:?}");
            clashes
        };
        let theirs = set(&abc(), "a", font("Karla"));
        assert_eq!(
            of(&set(&abc(), "a", font("Lora")), &theirs),
            [Clash::Changed { theirs: "A".into(), field: Field::Font }]
        );
        assert_eq!(of(&set(&abc(), "a", font("Karla")), &theirs), []);
        assert_eq!(of(&without(&abc(), "a"), &theirs), [Clash::DeletedHere { theirs: "A".into() }]);
        assert_eq!(of(&theirs, &without(&abc(), "a")), [Clash::DeletedThere { ours: "A".into() }]);
        assert_eq!(of(&without(&abc(), "a"), &without(&abc(), "a")), []);
        // Only its place changed: no edit to keep it for.
        assert_eq!(of(&moved(&abc(), "a", false), &without(&abc(), "a")), []);
        assert_eq!(of(&moved(&abc(), "a", false), &moved(&abc(), "c", true)), [Clash::Order]);
        let full: Vec<Preset> = (0..MOST).map(|n| preset(&format!("p{n:03}"), n as u64)).collect();
        assert_eq!(
            carry(&[], &[preset("mine", 0)], &full),
            (full.clone(), vec![Clash::TooMany { ours: "MINE".into() }])
        );
    }

    #[test]
    fn a_new_order_is_made_round_what_the_other_copy_added() {
        let theirs = with_new(&abc(), "d", "D", Look::default());
        let (got, clashes) = carry(&abc(), &moved(&abc(), "c", true), &theirs);
        // What theirs added stays after what it followed there.
        assert_eq!((ids(&got).as_str(), clashes), ("acdb", vec![]));
        let (got, clashes) = carry(&abc(), &with_new(&abc(), "z", "Z", Look::default()), &moved(&abc(), "a", false));
        assert_eq!((ids(&got).as_str(), clashes), ("bacz", vec![]));
    }
}
