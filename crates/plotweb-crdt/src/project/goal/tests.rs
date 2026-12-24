//! Goals and progress on real documents: two devices' offline work adds up exactly, every
//! write passes `check_push`, bad shapes do not, and what a year of use costs.

use super::*;
use crate::BookStructure;
use crate::project::{PushRefusal, binder, check_legacy, check_push, legacy_view, native, project_from_book};
use plotweb_common::word_goal::{Progress, progress};

const MONDAY: Day = Day(20_808); // 2026-12-21

fn book() -> Project {
    let mut b = BookStructure { title: "Salt".into(), ..Default::default() };
    b.chapters = vec![("c1".into(), "One".into()), ("c2".into(), "Two".into())];
    project_from_book("b", &b).unwrap().project
}

fn copy(p: &mut Project) -> Project {
    Project::load(&p.save()).unwrap()
}

/// Merge `device` into `server` as a push the server checks.
fn push(server: &mut Project, device: &mut Project) -> Result<(), Vec<PushRefusal>> {
    let stored = server.doc().clone();
    server.merge(device).unwrap();
    check_push(&stored, server.doc(), |_| false)
}

fn daily(n: u64) -> WordGoal {
    WordGoal { daily: Some(n), ..Default::default() }
}

fn write(p: &mut Project, day: Day, writer: &str, rev: u64, net: i64, added: u64) {
    let mine = [((day, writer.to_string()), DayWords { rev, net, added })].into();
    p.change(|p| record(p, "b", &mine, day)).unwrap();
}

fn at(p: &Project, day: Day) -> Progress {
    progress(&entries(p, "b"), day, goal(p, "b").counting)
}

#[test]
fn the_test_monday_is_one() {
    assert_eq!(MONDAY.to_string(), "2026-12-21");
    assert_eq!(MONDAY.week_start(), MONDAY);
}

#[test]
fn a_goal_is_set_changed_and_removed() {
    let mut p = book();
    let bare = p.save();
    assert!(!goal(&p, "b").is_set());
    // With no goal nothing is recorded, not even a change.
    write(&mut p, MONDAY, "a", 1, 5, 5);
    assert_eq!(p.save(), bare);

    let both = WordGoal { daily: Some(500), weekly: Some(3000), counting: Counting::Added };
    p.change(|p| set(p, "b", &both)).unwrap();
    assert_eq!(goal(&p, "b"), both);
    let heads = p.doc_mut().get_heads();
    p.change(|p| set(p, "b", &both)).unwrap();
    assert_eq!(p.doc_mut().get_heads(), heads, "the same goal again writes nothing");
    p.change(|p| set(p, "b", &daily(200))).unwrap();
    assert_eq!(goal(&p, "b"), daily(200));

    write(&mut p, MONDAY, "a", 1, 50, 60);
    p.change(|p| set(p, "b", &WordGoal::default())).unwrap();
    assert!(!goal(&p, "b").is_set());
    let obj = manuscript_obj(p.doc(), "b").unwrap();
    let left: Vec<String> = p.doc().keys(&obj).filter(|k| is_goal_key(k)).collect();
    assert_eq!(left, ["words:2026-12-21:a"], "only the day's entry");

    for bad in [daily(0), daily(1_000_001)] {
        assert!(matches!(p.change(|p| set(p, "b", &bad)), Err(NativeError::Refused(_))));
    }
    assert!(matches!(p.change(|p| set(p, "nobody", &daily(5))), Err(NativeError::Refused(_))));
}

#[test]
fn two_devices_offline_add_up_exactly() {
    let mut server = book();
    server.change(|p| set(p, "b", &daily(500))).unwrap();
    let (mut a, mut b) = (copy(&mut server), copy(&mut server));
    for (rev, words) in [(1, 100), (2, 250), (3, 310)] {
        write(&mut a, MONDAY, "aa", rev, words, words as u64);
    }
    write(&mut b, MONDAY, "bb", 1, 40, 90);
    write(&mut b, Day(MONDAY.0 + 1), "bb", 1, -15, 5);
    // In either order, and again: the same sum.
    push(&mut server, &mut a).unwrap();
    push(&mut server, &mut b).unwrap();
    push(&mut server, &mut a).unwrap();
    a.merge(&mut b).unwrap();
    for p in [&server, &a] {
        assert_eq!(at(p, MONDAY), Progress { today: 350, week: 335 });
        assert_eq!(progress(&entries(p, "b"), MONDAY, Counting::Added), Progress { today: 400, week: 405 });
    }
}

#[test]
fn an_older_copy_of_an_entry_never_replaces_a_later_one() {
    let mut p = book();
    p.change(|p| set(p, "b", &daily(500))).unwrap();
    let mut other = copy(&mut p);
    write(&mut p, MONDAY, "a", 2, 200, 200);
    write(&mut p, MONDAY, "a", 1, 100, 100);
    assert_eq!(at(&p, MONDAY).today, 200);
    // One key with two values (the same work written on two histories): the later.
    write(&mut other, MONDAY, "a", 3, 230, 230);
    p.merge(&mut other).unwrap();
    assert_eq!(at(&p, MONDAY).today, 230);
}

#[test]
fn old_entries_are_dropped_as_new_ones_are_written() {
    let mut p = book();
    p.change(|p| set(p, "b", &daily(500))).unwrap();
    for d in 0..40 {
        write(&mut p, Day(MONDAY.0 + d), "a", 1, 10, 10);
    }
    let days: Vec<i64> = entries(&p, "b").keys().map(|(d, _)| d.0 - MONDAY.0).collect();
    assert_eq!(days, (25..40).collect::<Vec<_>>());
    // A date no key can name is not written, so no push of it is ever refused.
    write(&mut p, Day(9_999_999), "a", 1, 10, 10);
    assert_eq!(entries(&p, "b").len(), 15);
}

#[test]
fn a_rescue_carries_goals_and_entries_once() {
    let mut base = book();
    base.change(|p| set(p, "b", &daily(500))).unwrap();
    write(&mut base, MONDAY, "a", 1, 100, 100);
    let mut ours = copy(&mut base);
    let mut fresh = copy(&mut base);
    write(&mut ours, MONDAY, "a", 2, 180, 180);
    ours.change(|p| set(p, "b", &daily(800))).unwrap();
    write(&mut fresh, MONDAY, "b", 1, 20, 20);
    carry(&base, &ours, &mut fresh).unwrap();
    assert_eq!((goal(&fresh, "b"), at(&fresh, MONDAY).today), (daily(800), 200));
    let heads = fresh.doc_mut().get_heads();
    carry(&base, &ours, &mut fresh).unwrap();
    assert_eq!(fresh.doc_mut().get_heads(), heads, "again: nothing");
    // A goal both sides changed keeps the server's.
    let mut theirs = copy(&mut base);
    theirs.change(|p| set(p, "b", &daily(300))).unwrap();
    carry(&base, &ours, &mut theirs).unwrap();
    assert_eq!((goal(&theirs, "b"), at(&theirs, MONDAY).today), (daily(300), 180));
}

/// `check_push`'s verdict on one raw write to manuscript b's map.
fn raw(key: &str, value: impl Into<automerge::ScalarValue>) -> Result<(), Vec<PushRefusal>> {
    let mut server = book();
    server.change(|p| set(p, "b", &daily(500))).unwrap();
    let mut device = copy(&mut server);
    let obj = manuscript_obj(device.doc(), "b").unwrap();
    device.doc_mut().put(&obj, key, value).unwrap();
    push(&mut server, &mut device)
}

#[test]
fn a_push_of_the_wrong_shape_is_refused() {
    raw("goal_day", 900u64).unwrap();
    raw("goal_week", 900i64).unwrap();
    raw("goal_count", "added").unwrap();
    raw("words:2026-12-21:ab12", "[1,-5,20]").unwrap();
    let refused = |key: &str, r: Result<(), Vec<PushRefusal>>| {
        assert_eq!(r, Err(vec![PushRefusal::WordGoal { manuscript: "b".into(), key: key.into() }]), "{key}");
    };
    refused("goal_day", raw("goal_day", 0u64));
    refused("goal_day", raw("goal_day", 1_000_001u64));
    refused("goal_day", raw("goal_day", "500"));
    refused("goal_week", raw("goal_week", -5i64));
    refused("goal_count", raw("goal_count", "pages"));
    refused("words:2026-12-21:ab12", raw("words:2026-12-21:ab12", "[1,5]"));
    refused("words:2026-12-21:ab12", raw("words:2026-12-21:ab12", 40u64));
    refused("words:2026-12-21:ab12", raw("words:2026-12-21:ab12", "[1,900000000,5]"));
    for key in ["words:2026-02-31:ab12", "words:today:ab12", "words:2026-12-21", "words:2026-12-21:AB:c", "words:"] {
        refused(key, raw(key, "[1,5,5]"));
    }
}

#[test]
fn a_bad_value_already_stored_is_not_held_against_a_later_push() {
    let mut server = book();
    let obj = manuscript_obj(server.doc(), "b").unwrap();
    server.doc_mut().put(&obj, "goal_day", "lots").unwrap();
    server.doc_mut().put(&obj, "words:whenever:x", "?").unwrap();
    assert!(!goal(&server, "b").is_set() && entries(&server, "b").is_empty(), "and reads as nothing");
    let mut device = copy(&mut server);
    device.change(|p| set(p, "b", &WordGoal { weekly: Some(9), ..Default::default() })).unwrap();
    write(&mut device, MONDAY, "a", 1, 3, 3);
    push(&mut server, &mut device).unwrap();
    assert_eq!(goal(&server, "b").daily, None);
}

#[test]
fn goals_are_no_part_of_the_book_and_survive_its_settings() {
    let mut p = book();
    let (view, tree, metas) = (legacy_view(&p), p.tree(), p.manuscripts());
    p.change(|p| set(p, "b", &daily(500))).unwrap();
    write(&mut p, MONDAY, "a", 1, 3, 3);
    assert_eq!((legacy_view(&p), p.tree(), p.manuscripts()), (view, tree, metas));
    check_legacy(&p).unwrap();
    native::apply(&mut p, |p| binder::set_levels(p, "b", &["Chapter".into(), "Scene".into()])).unwrap();
    native::apply(&mut p, |p| binder::delete(p, "b")).unwrap();
    native::apply(&mut p, |p| binder::restore(p, "b").map(|_| ())).unwrap();
    assert_eq!((goal(&p, "b"), at(&p, MONDAY).today), (daily(500), 3), "trashed and restored with it");
}

#[test]
fn bookkeeping_is_told_from_an_edit() {
    let mut p = book();
    let moved = |p: &mut Project, f: &dyn Fn(&mut Project)| {
        let before = p.doc_mut().get_heads();
        f(p);
        moved_only_bookkeeping(p.doc_mut(), &before)
    };
    let write_words = |p: &mut Project| write(p, MONDAY, "a", 1, 3, 3);
    let rename = |p: &mut Project| native::apply(p, |p| native::rename_chapter(p, "c1", "Uno")).unwrap();
    assert!(!moved(&mut p, &|_| ()), "nothing");
    assert!(moved(&mut p, &|p| p.change(|p| set(p, "b", &daily(500))).unwrap()));
    assert!(moved(&mut p, &write_words));
    assert!(moved(&mut p, &|p| p.change(|p| set(p, "b", &WordGoal::default())).unwrap()));
    assert!(!moved(&mut p, &rename));
    assert!(!moved(&mut p, &|p| native::apply(p, |p| binder::set_show_titles(p, "b", true)).unwrap()));
    assert!(!moved(&mut p, &|p| {
        p.change(|p| set(p, "b", &daily(9))).unwrap();
        native::apply(p, |p| native::rename_chapter(p, "c1", "Eins")).unwrap();
    }));
}

/// What a year of use adds to the document and to reading it: `writes` a day on each of
/// two devices, each day a session of its own. Run by hand (release), it prints:
/// see `CLAUDE.md`, "Word count goals".
#[test]
#[ignore = "a measurement"]
fn what_a_year_costs() {
    use std::time::Instant;
    for writes in [12u64, 24, 60, 120] {
        let mut p = book();
        p.change(|p| set(p, "b", &WordGoal { daily: Some(500), weekly: Some(3000), counting: Counting::Net })).unwrap();
        let start = p.save().len();
        for day in 0..365 {
            for device in ["a", "b"] {
                // A session is a load: an Automerge actor of its own.
                let mut session = copy(&mut p);
                let (mut net, mut added) = (0, 0);
                for k in 1..=writes {
                    net += (k * 7 % 23) as i64 - 3;
                    added += k * 7 % 23;
                    write(&mut session, Day(MONDAY.0 + day), &format!("{device}x{day:06}"), k, net, added);
                }
                p = session;
            }
        }
        let bytes = p.save();
        let t = Instant::now();
        let mut again = Project::load(&bytes).unwrap();
        let load = t.elapsed();
        let t = Instant::now();
        let n = entries(&again, "b").len();
        let read = t.elapsed();
        let t = Instant::now();
        write(&mut again, Day(MONDAY.0 + 365), "z", 1, 1, 1);
        println!(
            "{writes} writes a day a device: {} KB, load {load:?}, read {n} entries {read:?}, write {:?}",
            (bytes.len() - start) / 1024,
            t.elapsed()
        );
    }
}
